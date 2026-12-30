//! Explicit local, session-owned pinned data preparation; no background model download.
use super::{ApprovedInstalledSource,InstalledFiles,ReviewedInstall,QUALIFIED_COMMIT,QUALIFICATION_RUN,Refusal,memory_admission};
use crate::Session;
use lightcraft_fetch::http::{self,Url,Limits};
use lightcraft_semantic::{DESCRIPTOR,QualificationTower,QualificationTokenizer};
use rustix::fs::{self,AtFlags,Mode,OFlags};
use std::{fs::{DirBuilder,File},io::{Read,Write},os::unix::fs::{DirBuilderExt,MetadataExt},path::PathBuf,sync::{Arc,atomic::{AtomicBool,AtomicU64,Ordering}},thread::JoinHandle,time::{Duration,Instant,SystemTime,UNIX_EPOCH}};
use super::super::preview_worker::Slot;

const WEIGHTS:(&str,u64)=("model.safetensors",1_500_800_904);
const TOKENIZER:(&str,u64)=("tokenizer.json",34_363_039);
const TOTAL:u64=WEIGHTS.1+TOKENIZER.1;
const FLOOR:u64=3<<30;
const HOSTS:&[&str]=&["huggingface.co","us.aws.cdn.hf.co","cdn-lfs.huggingface.co","cdn-lfs-us-1.huggingface.co","cdn-lfs-eu-1.huggingface.co","cas-bridge.xethub.hf.co"];
#[derive(Clone,Debug,PartialEq,Eq)]
pub enum ModelPreparationStatus {NotPrepared,Downloading{bytes:u64,total:u64},Stopping,Ready,Failed(String)}
fn budget()->Result<u64,Refusal>{memory_admission(crate::memory::total_ram().map(|n|n as u64),crate::memory::available_ram(),crate::memory::budget() as u64,cfg!(target_os="linux"))}
fn checkpoint(cancel:&AtomicBool,deadline:Instant)->Result<(),String>{
 if cancel.load(Ordering::Acquire){return Err("Model preparation cancelled.".into())}
 if Instant::now()>=deadline{return Err("Model preparation timed out.".into())}
 Ok(())
}
fn allowed(u:&Url,name:&str)->bool{
 if !u.tls||u.port!=443||!HOSTS.contains(&u.host.as_str())||u.path.contains('#')||!matches!(name,"model.safetensors"|"tokenizer.json"){return false}
 if u.host!="huggingface.co"{return true}
 let p=u.path.split('?').next().unwrap_or_default();
 p==format!("/{}/resolve/{}/{name}",DESCRIPTOR.repo,DESCRIPTOR.revision)||p==format!("/api/resolve-cache/models/{}/{}/{name}",DESCRIPTOR.repo,DESCRIPTOR.revision)
}
fn response(name:&str,limits:&Limits)->Result<http::Response,String>{
 let mut url=Url::parse(&format!("https://huggingface.co/{}/resolve/{}/{name}",DESCRIPTOR.repo,DESCRIPTOR.revision)).map_err(|_|"Model source refused.")?;
 for _ in 0..=8 {
  if !allowed(&url,name){return Err("Model redirect refused.".into())}
  let r=http::get(&url,&[],limits).map_err(|_|"Model download failed.")?;
  if matches!(r.status,301|302|303|307|308){
   let loc=r.header_all("location");if loc.len()!=1{return Err("Model redirect refused.".into())}
   url=url.join(loc[0]).map_err(|_|"Model redirect refused.")?;
  }else if r.status==200 {
   if r.header_all("content-length").len()>1||(r.header("transfer-encoding").is_some()&&r.header("content-length").is_some())||r.header_all("content-encoding").iter().any(|v|!v.eq_ignore_ascii_case("identity")){return Err("Model framing refused.".into())}
   return Ok(r)
  }else{return Err(format!("Model download failed (HTTP {}).",r.status))}
 }
 Err("Model redirect limit.".into())
}
fn copy_exact(expected:u64,mut read:impl FnMut(&mut[u8])->Result<usize,String>,mut out:impl Write,cancel:&AtomicBool,deadline:Instant,mut progress:impl FnMut(u64)->Result<(),String>)->Result<(),String>{
 let mut total=0u64;let mut buf=[0u8;64*1024];
 loop{checkpoint(cancel,deadline)?;let cap=(expected.saturating_sub(total).saturating_add(1)).min(buf.len() as u64) as usize;let n=read(&mut buf[..cap])?;checkpoint(cancel,deadline)?;
  if n==0{break}if n>cap||total.checked_add(n as u64).is_none_or(|v|v>expected){return Err("Model response length refused.".into())}
  out.write_all(&buf[..n]).map_err(|_|"Model write failed.")?;total+=n as u64;progress(total)?;
 }
 if total!=expected{return Err("Model response length refused.".into())}Ok(())
}
static NEXT:AtomicU64=AtomicU64::new(1);
pub(super) struct Stage {root:File,path:PathBuf}
impl Stage{
 fn create()->Result<Self,String>{
  let now=SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_|"Model scratch unavailable.")?.as_nanos();
  let path=std::env::temp_dir().join(format!("teststrip-local-model-{}-{now}-{}",std::process::id(),NEXT.fetch_add(1,Ordering::Relaxed)));
  DirBuilder::new().mode(0o700).create(&path).map_err(|_|"Model scratch unavailable.")?;
  let root=match fs::open(&path,OFlags::RDONLY|OFlags::DIRECTORY|OFlags::NOFOLLOW|OFlags::CLOEXEC,Mode::empty()){
   Ok(fd)=>File::from(fd),Err(_)=>{let _=std::fs::remove_dir(&path);return Err("Model scratch unavailable.".into())}
  };
  let stage=Self{root,path};
  let m=stage.root.metadata().map_err(|_|"Model scratch unavailable.")?;
  if !m.is_dir()||m.uid()!=rustix::process::geteuid().as_raw()||m.mode()&0o7777!=0o700{return Err("Model scratch must be private.".into())}
  Ok(stage)
 }
 fn headroom(&self,needed:u64)->Result<(),String>{
  let v=fs::fstatvfs(&self.root).map_err(|_|"Model scratch space unknown.")?;
  if (v.f_bavail as u64).checked_mul(v.f_frsize as u64).is_none_or(|n|n<needed){return Err("Not enough model scratch space.".into())}Ok(())
 }
 fn asset(&self,name:&str,size:u64,cancel:&AtomicBool,deadline:Instant,base:u64,progress:&AtomicU64)->Result<File,String>{
  let limits=Limits{connect:Duration::from_secs(15),stall:Duration::from_secs(30),cancel,deadline:Some(deadline)};
  let mut incoming=response(name,&limits)?;
  if incoming.content_length().is_some_and(|n|n!=size){return Err("Model response length refused.".into())}
  let mut writer=File::from(fs::openat(&self.root,name,OFlags::WRONLY|OFlags::CREATE|OFlags::EXCL|OFlags::NOFOLLOW|OFlags::CLOEXEC,Mode::RUSR|Mode::WUSR).map_err(|_|"Model scratch write refused.")?);
  let mut next=64<<20;
  copy_exact(size,|buf|incoming.read(buf,&limits).map_err(|_|"Model download failed.".into()),&mut writer,cancel,deadline,|n|{
   progress.store(base+n,Ordering::Release);if n>=next{self.headroom(FLOOR+TOTAL-base-n)?;next=n.saturating_add(64<<20)}Ok(())
  })?;
  checkpoint(cancel,deadline)?;
  fs::fchmod(&writer,Mode::RUSR).map_err(|_|"Model read-only admission refused.")?;
  let reader=File::from(fs::openat(&self.root,name,OFlags::RDONLY|OFlags::NOFOLLOW|OFlags::CLOEXEC,Mode::empty()).map_err(|_|"Model handle refused.")?);
  let w=writer.metadata().map_err(|_|"Model handle refused.")?;let r=reader.metadata().map_err(|_|"Model handle refused.")?;
  let flags=fs::fcntl_getfl(&reader).map_err(|_|"Model handle refused.")?;
  if !r.is_file()||r.uid()!=rustix::process::geteuid().as_raw()||r.nlink()!=1||r.len()!=size||r.mode()&0o7777!=0o400||r.dev()!=w.dev()||r.ino()!=w.ino()||flags&OFlags::ACCMODE!=OFlags::RDONLY{return Err("Model handle refused.".into())}
  drop(writer);Ok(reader)
 }
}
impl Drop for Stage{fn drop(&mut self){for name in [WEIGHTS.0,TOKENIZER.0]{let _=fs::unlinkat(&self.root,name,AtFlags::empty());}let _=std::fs::remove_dir(&self.path);}}
struct Prepared{stage:Arc<Stage>,weights:File,tokenizer:Arc<[u8]>}
impl Prepared{fn issue(&self)->Result<ApprovedInstalledSource,Refusal>{budget()?;Ok(ApprovedInstalledSource{files:InstalledFiles{weights:self.weights.try_clone().map_err(|_|Refusal::InvalidSource)?,tokenizer:self.tokenizer.clone()},reviewed:ReviewedInstall{descriptor:DESCRIPTOR,source_commit:QUALIFIED_COMMIT,qualification_run:QUALIFICATION_RUN},_stage:Some(self.stage.clone())})}}
fn prepare(cancel:&AtomicBool,progress:&AtomicU64)->Result<Prepared,String>{
 let reserve=budget().map_err(|_|"Not enough memory for local search.")?;
 let deadline=Instant::now()+Duration::from_secs(600);checkpoint(cancel,deadline)?;
 let stage=Arc::new(Stage::create()?);stage.headroom(FLOOR+TOTAL)?;
 let weights=stage.asset(WEIGHTS.0,WEIGHTS.1,cancel,deadline,0,progress)?;
 let tok=stage.asset(TOKENIZER.0,TOKENIZER.1,cancel,deadline,WEIGHTS.1,progress)?;
 let mut bytes=Vec::new();bytes.try_reserve_exact(TOKENIZER.1 as usize).map_err(|_|"Tokenizer memory refused.")?;
 tok.take(TOKENIZER.1+1).read_to_end(&mut bytes).map_err(|_|"Tokenizer read refused.")?;if bytes.len() as u64!=TOKENIZER.1{return Err("Tokenizer length refused.".into())}
 checkpoint(cancel,deadline)?;
 QualificationTower::validate_opened_file(weights.try_clone().map_err(|_|"Model handle refused.")?,DESCRIPTOR.revision,reserve).map_err(|_|"Model schema refused.")?;
 QualificationTokenizer::from_approved_json(&bytes,DESCRIPTOR.revision).map_err(|_|"Tokenizer schema refused.")?;
 checkpoint(cancel,deadline)?;Ok(Prepared{stage,weights,tokenizer:bytes.into()})
}
struct Flight{cancel:Arc<AtomicBool>,progress:Arc<AtomicU64>,handle:JoinHandle<Result<Prepared,String>>,_slot:Arc<Slot>}
#[derive(Default)]
pub(crate) struct Owner{flight:Option<Flight>,prepared:Option<Prepared>,error:Option<String>}
impl Owner{
 fn reap(&mut self){if !self.flight.as_ref().is_some_and(|f|f.handle.is_finished()){return}if let Some(f)=self.flight.take(){let stopped=f.cancel.load(Ordering::Acquire);let result=f.handle.join().unwrap_or_else(|_|Err("Model preparation refused.".into()));if !stopped{match result{Ok(p)=>{self.prepared=Some(p);self.error=None},Err(e)=>self.error=Some(e)}}}}
 fn start(&mut self,consent:bool)->Result<(),String>{
  if !consent{return Err("Model download was not requested.".into())}self.reap();if self.prepared.is_some(){return Ok(())}if self.flight.is_some(){return Err("Previous model preparation is finishing.".into())}
  budget().map_err(|_|"Not enough memory for local search.")?;
  let slot=Slot::acquire().ok_or("Previous local model work is finishing.")?;let held=slot.clone();let cancel=Arc::new(AtomicBool::new(false));let stop=cancel.clone();let progress=Arc::new(AtomicU64::new(0));let written=progress.clone();
  let handle=std::thread::Builder::new().name("selected-preview-model-prepare".into()).spawn(move||{let _held=held;prepare(&stop,&written)}).map_err(|_|"Could not start model preparation.")?;
  self.error=None;self.flight=Some(Flight{cancel,progress,handle,_slot:slot});Ok(())
 }
 fn cancel(&mut self){if let Some(f)=&self.flight{f.cancel.store(true,Ordering::Release)}self.reap()}
 fn status(&mut self)->ModelPreparationStatus{self.reap();if self.prepared.is_some(){return ModelPreparationStatus::Ready}if let Some(f)=&self.flight{return if f.cancel.load(Ordering::Acquire){ModelPreparationStatus::Stopping}else{ModelPreparationStatus::Downloading{bytes:f.progress.load(Ordering::Acquire),total:TOTAL}}}self.error.clone().map_or(ModelPreparationStatus::NotPrepared,ModelPreparationStatus::Failed)}
 pub(in crate::semantic_service) fn issue(&mut self)->Result<ApprovedInstalledSource,Refusal>{self.reap();self.prepared.as_ref().ok_or(Refusal::Unqualified)?.issue()}
}
impl Drop for Owner{fn drop(&mut self){self.cancel()}}
impl Session{
 pub fn start_selected_preview_preparation(&mut self,consent:bool)->Result<(),String>{self.semantic_provision.start(consent)}
 pub fn selected_preview_preparation_status(&mut self)->ModelPreparationStatus{self.semantic_provision.status()}
 pub fn cancel_selected_preview_preparation(&mut self){self.semantic_provision.cancel()}
}
#[cfg(test)]
mod tests{
 use super::*;
 #[test]fn pinned_paths_and_exact_stream(){
  let good=Url::parse(&format!("https://huggingface.co/{}/resolve/{}/{}",DESCRIPTOR.repo,DESCRIPTOR.revision,WEIGHTS.0)).unwrap();assert!(allowed(&good,WEIGHTS.0));assert!(!allowed(&Url::parse("https://huggingface.co.evil.invalid/file").unwrap(),WEIGHTS.0));
  let stop=AtomicBool::new(false);for (bytes,ok) in [(vec![1u8;8],true),(vec![1u8;7],false),(vec![1u8;9],false)]{let mut source=&bytes[..];let mut out=Vec::new();assert_eq!(copy_exact(8,|b|source.read(b).map_err(|_|"read".into()),&mut out,&stop,Instant::now()+Duration::from_secs(1),|_|Ok(())).is_ok(),ok);assert!(out.len()<=8);}
  let mut owner=Owner::default();assert!(owner.start(false).is_err());assert!(owner.issue().is_err());assert_eq!(owner.status(),ModelPreparationStatus::NotPrepared);
 }
}
