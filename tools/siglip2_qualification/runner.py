"""Reports-only, one-purpose controlled runner, no project or personal input."""
from pathlib import Path
from urllib.parse import urlsplit
from urllib.request import Request, build_opener, HTTPRedirectHandler, ProxyHandler
import argparse, errno, json, math, os, platform, re, shutil, signal, socket, stat, subprocess, sys, time
REVISION='75de2d55ec2d0b4efc50b3e9ad70dba96a7b2fa2'
REPO='google/siglip2-base-patch16-224'
FILES={'model.safetensors':1_600_000_000,'config.json':16_384,'preprocessor_config.json':16_384,'tokenizer.json':36_000_000,'tokenizer.model':4_500_000,'tokenizer_config.json':100_000,'special_tokens_map.json':16_384}
FETCH_HOSTS={'us.aws.cdn.hf.co','huggingface.co','cdn-lfs.huggingface.co','cdn-lfs-us-1.huggingface.co','cdn-lfs-eu-1.huggingface.co','cas-bridge.xethub.hf.co'}
from security import installed, validate_gate, read_report
GIB=1024**3
REPORT_CAP=256*1024
def budget(plat):
 if plat=='macos-arm64':return int(4.5*GIB)
 if plat=='linux-x86_64':return 7*GIB
 raise ValueError('unsupported platform')
class FetchRefusal(ValueError):
 """Controlled diagnostic only; never include URLs or server response text."""
def check_url(url,expected_name=None):
 u=urlsplit(url)
 if u.scheme!='https' or u.hostname not in FETCH_HOSTS or u.username or u.password or u.port not in (None,443) or u.fragment:raise FetchRefusal('redirect_host_or_transport')
 if expected_name is not None and expected_name not in FILES:raise FetchRefusal('unknown_approved_file')
 if u.hostname=='huggingface.co':
  names=FILES if expected_name is None else (expected_name,)
  # Exact public resolver and observed same-repo/revision cache redirect;
  # never allow a different file during one approved file acquisition.
  paths={p for name in names for p in (f'/{REPO}/resolve/{REVISION}/{name}',f'/api/resolve-cache/models/{REPO}/{REVISION}/{name}')}
  if u.path not in paths:raise FetchRefusal('publisher_path')
class Redirect(HTTPRedirectHandler):
 def __init__(self,expected_name):
  super().__init__();self.expected_name=expected_name
 def redirect_request(self,req,fp,code,msg,headers,newurl):
  check_url(newurl,self.expected_name)
  return super().redirect_request(req,fp,code,msg,headers,newurl)
def copy_bounded(src,dst,cap,guard):
 n=0
 while True:
  guard()
  b=src.read(min(1024**2,cap-n+1))
  if not b:break
  n+=len(b)
  if n>cap:raise FetchRefusal('body_size_bound')
  dst.write(b)
 if not n:raise FetchRefusal('empty_download')
 return n
def host_check(work,plat,floor=3*GIB):
 expected={'linux-x86_64':('Linux','x86_64'),'macos-arm64':('Darwin','arm64')}
 if (platform.system(),platform.machine())!=expected.get(plat):raise ValueError('native platform mismatch')
 if shutil.disk_usage(work).free<floor:raise ValueError('scratch disk floor')
 if plat=='linux-x86_64':
  mem={line.split(':')[0]:int(line.split()[1])*1024 for line in Path('/proc/meminfo').read_text().splitlines() if line.startswith(('MemTotal:','MemAvailable:'))}
  if mem['MemTotal']<8*GIB or mem['MemAvailable']<budget(plat)+GIB:raise ValueError('Linux memory headroom')
 else:
  total=int(subprocess.check_output(['sysctl','-n','hw.memsize'],text=True))
  if total<6*GIB:raise ValueError('Mac physical memory headroom')
def open_private_output(path):
 # Explicit rather than inheriting per-step runner umask; no named retry.
 return os.fdopen(os.open(path,os.O_WRONLY|os.O_CREAT|os.O_EXCL|os.O_NOFOLLOW,0o600),'wb')
def fetch(work,plat):
 host_check(work,plat,5*GIB)
 src=work/'source';src.mkdir(mode=0o700)
 deadline=time.monotonic()+600
 def guard():
  if time.monotonic()>deadline or shutil.disk_usage(work).free<3*GIB:raise FetchRefusal('download_time_or_disk_bound')
 total=0
 print('fetch headroom passed',flush=True)
 for name,cap in FILES.items():
  opener=build_opener(ProxyHandler({}),Redirect(name))
  url=f'https://huggingface.co/{REPO}/resolve/{REVISION}/{name}'
  check_url(url,name);guard()
  print('fetch approved file',name,flush=True)
  p=src/name
  with opener.open(Request(url,headers={'User-Agent':'Teststrip-local-qualification','Accept-Encoding':'identity'}),timeout=30) as response:
   check_url(response.geturl(),name)
   length=response.headers.get('Content-Length')
   remaining=min(cap,1_650_000_000-total)
   if length is not None and not 0<int(length)<=remaining:raise FetchRefusal('declared_file_size_bound')
   with open_private_output(p) as f:count=copy_bounded(response,f,remaining,guard)
   total+=count
   print('fetch completed file',name,count,flush=True)
 return {'source_revision':REVISION,'sizes_bytes':{p.name:p.stat().st_size for p in src.iterdir()},'total_bytes':total}
def process_tree_rss(pid):
 lines=subprocess.check_output(['ps','-axo','pid=,ppid=,rss='],text=True).splitlines()
 rows=[tuple(map(int,line.split())) for line in lines if len(line.split())==3]
 descendants={pid}
 while True:
  expanded=descendants|{p for p,parent,_ in rows if parent in descendants}
  if expanded==descendants:break
  descendants=expanded
 return sum(rss*1024 for p,_,rss in rows if p in descendants)
def stage_child_exited(pid):
 # Observe without reaping: the child PID (also its process group ID)
 # remains reserved until after killpg. Do not use Popen.poll here.
 if hasattr(os,'waitid') and hasattr(os,'WNOWAIT'):
  return os.waitid(os.P_PID,pid,os.WEXITED|os.WNOHANG|os.WNOWAIT) is not None
 # Python builds without waitid (including some Darwin builds): a terminated
 # unreaped child is a zombie. Refuse an ambiguous/missing observation rather
 # than treating it as success. ps is available on both supported runners.
 state=subprocess.check_output(['ps','-o','stat=','-p',str(pid)],text=True).strip()
 if not state:raise ValueError('stage child state unavailable')
 return state.startswith('Z')
def group_is_zombie_only(pgid):
 # macOS can return EPERM signaling an exited, unreaped zombie-only group.
 # The reserved leader must still be visible as a zombie, and no live group
 # member may remain. A malformed/incomplete ps observation is not consent.
 try:
  lines=subprocess.check_output(['ps','-axo','pid=,pgid=,stat='],text=True).splitlines()
  leader=False
  for line in lines:
   parts=line.split()
   if len(parts)!=3:return False
   p,g=int(parts[0]),int(parts[1]);state=parts[2]
   if g!=pgid:continue
   if not state.startswith('Z'):return False
   if p==pgid:leader=True
  return leader
 except (OSError,ValueError,subprocess.SubprocessError):
  return False
def run_stage(name,cmd,work,rss_cap,seconds):
 start=time.monotonic();peak=0;status='failed';code=None
 # Trusted scripts log locally, never attach logs/model/fixtures as artifacts.
 log=work/(name+'.log')
 with log.open('xb') as f:
  proc=subprocess.Popen(cmd,cwd=work,stdout=f,stderr=subprocess.STDOUT,start_new_session=True)
  exited=False;cleanup_ok=True
  try:
   while True:
    peak=max(peak,process_tree_rss(proc.pid))
    if peak>rss_cap:status='rss_cap';break
    if time.monotonic()-start>seconds:status='timeout';break
    if log.stat().st_size>4*1024**2:status='log_cap';break
    if shutil.disk_usage(work).free<3*GIB:status='disk_cap';break
    if stage_child_exited(proc.pid):
     exited=True;break
    time.sleep(.1)
  finally:
   # Retire the entire owned group even if its leader already exited. The
   # leader is not reaped by stage_child_exited, so no recycled PID/PGID is
   # targeted. SIGKILL of the already-dead leader preserves its exit status.
   try:
    try:os.killpg(proc.pid,signal.SIGKILL)
    except ProcessLookupError:pass
    except PermissionError:
     # Only tolerate denial when the unreaped leader was already observed
     # exited and the reserved group has no live process. Active/unknown or
     # live descendant denial fails closed; never continue the proof.
     cleanup_ok=exited and group_is_zombie_only(proc.pid)
     if not cleanup_ok:
      print('stage cleanup refused: active or unknown group member',flush=True)
      if not exited:
       try:proc.kill()
       except ProcessLookupError:pass
   finally:
    # Always reap the direct child, including when group cleanup is denied.
    code=proc.wait(timeout=10)
  if not cleanup_ok:status='failed'
  elif exited:
   # A fast final write may have occurred after the last sample.
   if log.stat().st_size>4*1024**2:status='log_cap'
   elif shutil.disk_usage(work).free<3*GIB:status='disk_cap'
   else:status='passed' if code==0 else 'failed'
 # RSS samples of process tree include shared pages, conservative but polling not hard kernel enforcement.
 return {'stage':name,'status':status,'exit_code':code,'seconds':round(time.monotonic()-start,3),'peak_sampled_rss_bytes':peak}
def bounded_json(p):
 s=p.lstat()
 if not stat.S_ISREG(s.st_mode) or s.st_nlink!=1 or not 0<s.st_size<=REPORT_CAP:raise ValueError('report file bound')
 with p.open() as f:return json.load(f)
def save_report(report,path):
 # Only this explicit JSON file is uploaded. No model payload or arbitrary paths.
 raw=json.dumps(report,indent=2,allow_nan=False).encode()
 if len(raw)>REPORT_CAP:raise ValueError('report too large')
 tmp=path.with_suffix('.tmp');tmp.write_bytes(raw);tmp.replace(path)
def assert_offline(plat):
 # Check boundary without any external network traffic.
 if plat=='linux-x86_64':
  if any(name!='lo' for _,name in socket.if_nameindex()):raise ValueError('non-loopback network interface in offline proof')
 else:
  try:
   with socket.socket(socket.AF_INET,socket.SOCK_STREAM) as sock:sock.bind(('127.0.0.1',0))
  except OSError as e:
   if e.errno in (errno.EPERM,errno.EACCES):return
   raise
  raise ValueError('Mac network bind not denied')
MAC_PROFILE='(version 1)(allow default)(deny network*)'
REFERENCE_PHASES={'imports','preflight','preflight_files','preflight_config','preflight_specials','preflight_tensor_header','preflight_tensor_schema','preflight_tensor_count','preflight_tensor_ranges','preflight_tensor_anchors','architecture','processor','inputs','weights','inference'}
def mac_stage_command(cmd):
 # Supervisor uses no network or model runtime; every workload exec is inside the same deny-network profile.
 return ['/usr/bin/sandbox-exec','-p',MAC_PROFILE,sys.executable,str(Path(__file__).resolve()),'mac-child',*cmd]
def print_reference_phases(path):
 if not path.is_file() or path.stat().st_size>4*1024**2:return
 for line in path.read_text(errors='replace').splitlines():
  if line.startswith('reference_phase ') and line[16:] in REFERENCE_PHASES:print(line,flush=True)
def numeric_native_log(path,tower):
 if path.stat().st_size>4*1024**2:raise ValueError('log bound')
 loads=[];items={}
 for line in path.read_text(errors='replace').splitlines():
  m=re.fullmatch(r'load_ms ([0-9]+\.[0-9]+)',line)
  if m:loads.append(float(m.group(1)))
  m=re.fullmatch(tower+r' ([0-9]+) infer_ms ([0-9]+\.[0-9]+)',line)
  if m:
   idx=int(m.group(1))
   if idx in items:raise ValueError('duplicate timing row')
   items[idx]=float(m.group(2))
 count=8 if tower=='image' else 13
 if len(loads)!=1 or set(items)!=set(range(count)) or not all(math.isfinite(x) for x in loads+list(items.values())):raise ValueError('missing timing rows')
 return {'load_ms':loads[0],'per_row_infer_ms':[items[i] for i in range(count)]}
def offline_proof(work,plat,binary,report_path):
 tools=Path(__file__).resolve().parent
 print('proof host check',flush=True)
 host_check(work,plat)
 print('proof network boundary check',flush=True)
 if plat=='macos-arm64':
  # Prove the exact child invocation and profile before any model access.
  r=run_stage('mac-boundary',mac_stage_command(['/usr/bin/true']),work,budget(plat),10)
  if r['status']!='passed':raise ValueError('Mac stage boundary refused')
 else:assert_offline(plat)
 print('proof boundary passed',flush=True)
 result=bounded_json(report_path);result['status']='running';result['stage']='paired_offline';result['stages']=[]
 result['resource_limits']={'rss_bytes':budget(plat),'disk_free_bytes':3*GIB,'rss_poll_seconds':.1,'strict_stage_timeouts':True,'network':'runner namespace/profile boundary required; offline library flags additional'}
 py=sys.executable
 source=work/'source';scratch=work/'scratch';scratch.mkdir(mode=0o700)
 fixture=scratch/'fixtures'
 env_key='TESTSTRIP_SEMANTIC_QUALIFICATION_ONLY';os.environ[env_key]=REVISION
 stages=[('reference',[py,str(tools/'reference_offline.py'),'--revision',REVISION,'--source-dir',str(source),'--scratch',str(scratch),'reference'],900),
 ('prepare',[py,str(tools/'native_fixture_bridge.py'),'prepare',str(scratch/'reference.npz'),str(fixture)],60)]
 for mode in ['prepared','native']:
  im=scratch/('image-'+mode);tx=scratch/('text-'+mode);out=scratch/('paired-'+mode);out.mkdir()
  stages.extend([(f'image-{mode}',[str(binary),'image',mode,str(source),str(fixture),str(im),str(2*GIB)],480),
                 (f'text-{mode}',[str(binary),'text',mode,str(source),str(fixture),str(tx),str(2*GIB)],480),
                 (f'gate-{mode}',[py,str(tools/'native_fixture_bridge.py'),'assemble',str(scratch/'reference.npz'),str(im),str(tx),str(out)],60)])
 try:
  for name,cmd,secs in stages:
   print('proof starting',name,flush=True)
   r=run_stage(name,mac_stage_command(cmd) if plat=='macos-arm64' else cmd,work,budget(plat),secs);result['stages'].append(r)
   if name=='reference':print_reference_phases(work/'reference.log')
   if name=='reference' and r['status']=='passed':
    m=bounded_json(scratch/'reference-metadata.json')
    result['reference']={'runtime_versions':m['source']['runtime_versions'],'processor_classes':m['source']['processor_classes'],'official_special_ids':m['source']['official_special_ids'],'tensor_count':m['source']['tensor_count'],'image_count':8,'text_count':13,'timing':m['timing']}
   if r['status']=='passed' and name.startswith(('image-','text-')):
    r['native_timing']=numeric_native_log(work/(name+'.log'),name.split('-')[0])
   if name.startswith('gate-'):
    gate_path=scratch/('paired-'+name[5:])/'gate-report.json'
    # A zero exit alone is never sufficient; all numeric rows must be present and pass.
    if gate_path.exists() or r['status']=='passed':
     result[name]=validate_gate(read_report(gate_path),require_success=r['status']=='passed')

   result['status']='failed' if r['status']!='passed' else 'running';save_report(result,report_path)
   print(name,r['status'],r['seconds'],r['peak_sampled_rss_bytes'],flush=True)
   if r['status']!='passed':return False
  result['status']='passed';return True
 finally:
  if result['status']=='running':result['status']='failed'
  save_report(result,report_path)
def main():
 if len(sys.argv)>1 and sys.argv[1]=='mac-child':
  if platform.system()!='Darwin' or len(sys.argv)<3 or not os.path.isabs(sys.argv[2]):return 1
  assert_offline('macos-arm64')
  os.execv(sys.argv[2],sys.argv[2:])
 p=argparse.ArgumentParser();p.add_argument('mode',choices=['fetch','proof','boundary']);p.add_argument('--work',type=Path,required=True);p.add_argument('--platform',choices=['linux-x86_64','macos-arm64'],required=True);p.add_argument('--report',type=Path,required=True);p.add_argument('--binary',type=Path)
 a=p.parse_args()
 try:
  if a.mode=='boundary':
   host_check(a.work,a.platform,5*GIB);assert_offline(a.platform);return 0
  if a.mode=='fetch':
   result={'schema':1,'qualification_only':True,'platform':a.platform,'status':'failed','stage':'fetch'}
   try:result['dependencies']=installed(a.platform);result.update(fetch(a.work,a.platform));result['status']='not_qualified';result['stage']='source_staged_before_offline_boundary'
   finally:save_report(result,a.report)
  else:
   if a.binary is None or not a.binary.is_file():raise ValueError('native binary missing')
   if not offline_proof(a.work,a.platform,a.binary,a.report):return 1
 except FetchRefusal as e:
  print('qualification fetch refused:',str(e),flush=True)
  return 1
 except Exception as e:
  # Do not log download URL, credential, untrusted exception payload.
  print('qualification failed:',type(e).__name__,flush=True)
  return 1
 return 0
if __name__=='__main__':raise SystemExit(main())
