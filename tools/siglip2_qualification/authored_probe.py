"""Optional explicit authored-fixture retrieval research; no product installer.

Run ONLY after the same owned private runner's controlled pinned fetch and
successful paired offline proof, with the exact prebuilt ignored engine unit
test. This does not authenticate an arbitrary installed/downloaded source.
Native code writes two authored canonical RGB buffers into private scratch;
the independent reference scores those exact pixels, exports only scalars.
No files from a photo library; no weights, images, vectors or logs exported.
"""
import argparse,json,math,os,stat,sys,platform as host_platform
from pathlib import Path
from runner import (REVISION,GIB,host_check,assert_offline,budget,
                    run_stage,mac_stage_command,bounded_json,save_report,validate_gate)

TEST='survey::native::tests::semantic_authored_two_jpeg_real_retrieval'
ROOTED_TEST='survey::native::tests::semantic_authored_two_rooted_jpeg_real_retrieval'
ANONYMOUS_TEST='survey::native::tests::semantic_authored_two_rooted_jpeg_anonymous_stage_copy_retrieval'
ANONYMOUS_SCOPE='rooted-authored-anonymous-stage-copy-research-only'
RETAINED_TEST='survey::native::tests::semantic_authored_retained_preview_real_retrieval'
RETAINED_SCOPE='retained-preview-only-authored-controlled-research'
WORKER_TEST='survey::native::tests::semantic_authored_retained_preview_worker_real_retrieval'
WORKER_SCOPE='retained-preview-only-async-worker-authored-research'
STAGE_COPY_BYTES=1_500_800_904+34_363_039
STAGE_COPY_MS_LIMIT=90_000
KEYS={'schema','eligible','covered','unsearchable','rank_slots','scores',
      'initial_ms','elapsed_ms','remaining_ms','image_load_ms','image_ms',
      'tokenizer_ms','text_load_ms','text_ms'}
DELTA=.003
MARGIN=2*DELTA

def no_duplicates(pairs):
 out={}
 for k,v in pairs:
  if k in out:raise ValueError('duplicate report member')
  out[k]=v
 return out

def scores_ok(s):
 return type(s) is list and len(s)==2 and all(type(v) in (int,float) and math.isfinite(v) and -1.000001<=v<=1.000001 for v in s)

def parse_native(raw,anonymous_stage_copy=False,retained_preview=False,retained_worker=False):
 if len(raw)>4*1024**2:raise ValueError('native log bound')
 linked,anonymous,retained,worker='semantic_authored_probe ','semantic_authored_anonymous_stage_copy ','semantic_retained_preview_probe ','semantic_retained_preview_worker_probe '
 if sum((anonymous_stage_copy,retained_preview,retained_worker))>1:raise ValueError('distinct research modes required')
 marker=worker if retained_worker else retained if retained_preview else anonymous if anonymous_stage_copy else linked
 others={linked,anonymous,retained,worker}-{marker}
 lines=raw.splitlines()
 matches=[line[len(marker):] for line in lines if line.startswith(marker)]
 if any(line.startswith(other) for line in lines for other in others) or len(matches)!=1 or len(matches[0])>4096:raise ValueError('exact bounded native record required')
 r=json.loads(matches[0],object_pairs_hook=no_duplicates)
 expected=KEYS|{'stage_copy_ms','stage_copy_bytes'} if anonymous_stage_copy else KEYS
 if retained_preview or retained_worker:expected=KEYS|{'preview_only','original_availability_verified'}
 if retained_worker:expected=expected|{'worker_joined'}
 if type(r) is not dict or set(r)!=expected:raise ValueError('native scalar schema')
 if retained_worker and r['worker_joined'] is not True:raise ValueError('actual joined worker required')
 if (retained_preview or retained_worker) and (r['preview_only'] is not True or r['original_availability_verified'] is not False):raise ValueError('historical preview scope must not assert source availability')
 if anonymous_stage_copy and (type(r['stage_copy_bytes']) is not int or r['stage_copy_bytes']!=STAGE_COPY_BYTES
    or type(r['stage_copy_ms']) is not int or not 0<=r['stage_copy_ms']<STAGE_COPY_MS_LIMIT):
  raise ValueError('anonymous stage copy bound')
 for k,v in [('schema',1),('eligible',2),('covered',2),('unsearchable',0)]:
  if type(r[k]) is not int or r[k]!=v:raise ValueError('authored coverage')
 if not scores_ok(r['scores']) or type(r['rank_slots']) is not list or len(r['rank_slots'])!=2 or any(type(v) is not int for v in r['rank_slots']) or sorted(r['rank_slots'])!=[0,1]:
  raise ValueError('authored rank/score bound')
 if r['scores'][r['rank_slots'][0]]<r['scores'][r['rank_slots'][1]]:raise ValueError('native score order mismatch')
 for k in ('initial_ms','elapsed_ms','remaining_ms','image_load_ms','tokenizer_ms','text_load_ms','text_ms'):
  if type(r[k]) is not int or not 0<=r[k]<=15000:raise ValueError('native timing bound')
 if not 0<r['remaining_ms']<=r['initial_ms']<=15000 or r['elapsed_ms']>=r['initial_ms'] or r['elapsed_ms']+r['remaining_ms']>r['initial_ms']+1:
  raise ValueError('original presence expiry missed')
 if type(r['image_ms']) is not list or len(r['image_ms'])!=2 or any(type(v) is not int or not 0<=v<=15000 for v in r['image_ms']):raise ValueError('image timing bound')
 return r

PHASES={'consent','memory_admission','stage_root','stage_source_directory','stage_output_directory',
        'stage_inventory','stage_weights','stage_tokenizer','tokenizer_bytes','retained_fixture','retained_rank',
        'image_load','image_inference','text_prepare','text_load','text_inference','publish_scalar'}
SAMPLE_KEYS={'total_bytes','available_bytes','available_kind','pressure_level','cache_bytes','research_floor_bytes',
             'product_floor_bytes','required_headroom_bytes','supervised_mac_research_only','product_admitted','research_admitted'}
def native_diagnostics(raw,stage_status):
 # Only fixed phase literals and exact bounded scalar samples, never raw
 # stdout, Rust errors, file names, paths, panic text, vectors or environment.
 try:
  if len(raw)>4*1024**2:raise ValueError('diagnostic size')
  phases=[];samples=[]
  for line in raw.splitlines():
   if line.startswith('semantic_authored_phase '):
    phase=line.removeprefix('semantic_authored_phase ')
    if phase not in PHASES or len(phases)>=32:raise ValueError('phase bound')
    phases.append(phase)
   elif line.startswith('semantic_authored_admission '):
    encoded=line.removeprefix('semantic_authored_admission ')
    if len(encoded)>1024 or len(samples)>=8:raise ValueError('sample bound')
    r=json.loads(encoded,object_pairs_hook=no_duplicates)
    if type(r) is not dict or set(r)!=SAMPLE_KEYS:raise ValueError('sample schema')
    for k in ('total_bytes','available_bytes','required_headroom_bytes'):
     if r[k] is not None and (type(r[k]) is not int or not 0<=r[k]<=1<<50):raise ValueError('measured bound')
    if type(r['cache_bytes']) is not int or not 0<=r['cache_bytes']<=1<<50:raise ValueError('cache bound')
    if r['pressure_level'] is not None and (type(r['pressure_level']) is not int or not 0<=r['pressure_level']<=8):raise ValueError('pressure bound')
    for k in ('supervised_mac_research_only','product_admitted','research_admitted'):
     if type(r[k]) is not bool:raise ValueError('boolean sample')
    small=r['supervised_mac_research_only']
    if r['product_floor_bytes']!=8*GIB or r['research_floor_bytes']!=(6 if small else 8)*GIB:raise ValueError('floor')
    if r['available_kind'] not in ('conservative_mac_file_backed_estimate','linux_effective_available','not_measured') or (r['available_kind']=='conservative_mac_file_backed_estimate')!=small:raise ValueError('measurement kind')
    if small:
     expected=r['total_bytes'] is not None and r['total_bytes']>=6*GIB and r['available_bytes'] is not None and r['required_headroom_bytes'] is not None and r['available_bytes']>=r['required_headroom_bytes'] and r['pressure_level']==1
     if r['research_admitted']!=expected:raise ValueError('measured research refusal')
    elif r['research_admitted']!=r['product_admitted']:raise ValueError('ordinary admission')
    samples.append(r)
  phase=phases[-1] if phases else 'not_started'
  if stage_status=='passed':failure=None
  elif stage_status in ('rss_cap','disk_cap','timeout','log_cap'):failure='supervisor_'+stage_status
  elif phase=='memory_admission' and samples and not samples[-1]['research_admitted']:failure='memory_admission_refused'
  elif phase=='not_started':failure='native_launch_or_before_marker'
  else:failure='native_'+phase
  return {'last_phase':phase,'failure_class':failure,'admission_samples':samples}
 except (ValueError,TypeError,KeyError):
  return {'last_phase':'unknown','failure_class':'diagnostics_invalid','admission_samples':[]}

def compare_result(native,reference):
 if not scores_ok(reference):raise ValueError('independent score bound')
 delta=max(abs(a-b) for a,b in zip(native['scores'],reference))
 ref_margin=reference[0]-reference[1]
 # Predeclared positive red-v-blue retrieval question. A weak or wrong
 # reference is not claimed as semantic correctness even if parity passes.
 robust=ref_margin>MARGIN
 return {
  'pass':bool(delta<=DELTA and robust and native['rank_slots']==[0,1]),
  'reference_scores':reference,'maximum_score_delta':delta,
  'reference_red_margin':ref_margin,'robust_reference_red_first':robust,
  'native_red_first':native['rank_slots']==[0,1],
  'score_delta_limit':DELTA,'reference_margin_floor':MARGIN}

def reference_stage(work):
 # Import the independent official runtime only in this child, under the
 # runner's existing offline/memory/time/process-group isolation.
 from reference_offline import model_inputs, TEXTS
 from transformers import SiglipImageProcessor
 from PIL import Image
 import numpy as np
 from paired_gate import normalized
 src=work/'source';folder=work/'authored-probe-pixels'
 if set(p.name for p in folder.iterdir())!={'red.rgb','blue.rgb','sizes.json'}:raise ValueError('authored canonical inventory refused')
 dims=bounded_json(folder/'sizes.json')
 if dims!=[[224,224],[224,224]]:raise ValueError('authored canonical dimensions refused')
 images=[]
 for name in ('red.rgb','blue.rgb'):
  path=folder/name;s=path.lstat()
  if not stat.S_ISREG(s.st_mode) or s.st_nlink!=1 or s.st_size!=224*224*3:raise ValueError('authored RGB bounds')
  with path.open('rb') as f:raw=f.read(224*224*3+1)
  if len(raw)!=224*224*3:raise ValueError('authored RGB read bound')
  images.append(Image.fromarray(np.frombuffer(raw,dtype=np.uint8).reshape(224,224,3),'RGB'))
 # model_inputs performs the existing official exact inventory/processor
 # checks and returns the fixed reference's token IDs. The first query is
 # exactly the Rust probe's authored prompt, not a user-provided prompt.
 if TEXTS[0]!='a picture of a red square':raise ValueError('fixture query contract refused')
 torch,model,_,ids,_=model_inputs(src)
 processor=SiglipImageProcessor.from_pretrained(str(src),local_files_only=True)
 pixels=processor(images=images,return_tensors='pt')['pixel_values'].cpu().float()
 if tuple(pixels.shape)!=(2,3,224,224):raise ValueError('independent prepared dimensions')
 with torch.inference_mode():
  im=model.get_image_features(pixel_values=pixels).cpu().float().numpy()
  tx=model.get_text_features(input_ids=ids[:1]).cpu().float().numpy()
 if im.shape!=(2,768) or tx.shape!=(1,768) or not np.isfinite(im).all() or not np.isfinite(tx).all():raise ValueError('independent feature bounds')
 result=(normalized(tx)@normalized(im).T)[0].tolist()
 if not scores_ok(result):raise ValueError('independent score bounds')
 # Exclusive local file; only two scalars retained. No output of model arrays.
 with (work/'authored-reference.json').open('x',encoding='utf8') as f:json.dump(result,f,allow_nan=False)

def private_directory(path):
 s=path.lstat()
 if not stat.S_ISDIR(s.st_mode) or s.st_mode&0o077 or s.st_uid!=os.geteuid():raise ValueError('private supervisor staging required')

def supervise(work,platform,binary,paired_report,rooted=False,anonymous_stage_copy=False,retained_preview=False,mac_retained_research_cap=False,retained_worker=False):
 if mac_retained_research_cap and not (platform=='macos-arm64' and (retained_preview or retained_worker)):raise ValueError('explicit Mac retained-only research scope required')
 if 'TESTSTRIP_SEMANTIC_MAC_RETAINED_RESEARCH_CAP' in os.environ:raise ValueError('research cap must be explicit supervisor option')
 if retained_worker and retained_preview:raise ValueError('distinct preview modes required')
 if (retained_preview or retained_worker) and (rooted or anonymous_stage_copy):raise ValueError('retained preview mode cannot assert current source')
 if anonymous_stage_copy and not rooted:raise ValueError('anonymous stage copy requires the rooted scope')
 if rooted and platform!='linux-x86_64':raise ValueError('rooted authored research is Linux x86-64 only')
 if not anonymous_stage_copy and 'TESTSTRIP_SEMANTIC_ANONYMOUS_STAGE_COPY' in os.environ:raise ValueError('anonymous stage copy requires exact dispatch')
 private_directory(work)
 private_directory(work/'source')
 # Must have been obtained during the current controlled acquisition and
 # offline proof in this private work directory. The report alone does
 # not authenticate another installed source, even if fields all match.
 prior=bounded_json(paired_report)
 if prior.get('qualification_only') is not True or prior.get('status')!='passed' or prior.get('stage')!='paired_offline' or prior.get('platform')!=platform or prior.get('source_revision')!=REVISION:
  raise ValueError('same-run paired prerequisite missing')
 for gate in ('gate-prepared','gate-native'):validate_gate(prior.get(gate,{}),require_success=True)
 # The staged reference stays named for the independent oracle. A second
 # disk-backed anonymous copy is admitted only with extra measured free space.
 host_check(work,platform,3*GIB+STAGE_COPY_BYTES if anonymous_stage_copy else 3*GIB)
 if platform=='linux-x86_64':assert_offline(platform)
 if not binary.is_absolute() or not binary.is_file():raise ValueError('prebuilt exact native engine test required')
 pixel_dir=work/'authored-probe-pixels';pixel_dir.mkdir(mode=0o700)
 # Fixed absent outputs/logs ensure single use (no overwrite/retry).
 report_path=work/'authored-probe-report.json'
 if report_path.exists():raise ValueError('authored runner output exists')
 os.environ.update(TESTSTRIP_SEMANTIC_QUALIFICATION_ONLY=REVISION,
                   TESTSTRIP_SEMANTIC_AUTHORED_RESEARCH='1',
                   TESTSTRIP_SEMANTIC_AUTHORED_WORK=str(work),
                   HF_HUB_OFFLINE='1',TRANSFORMERS_OFFLINE='1',HF_DATASETS_OFFLINE='1',
                   HF_HUB_DISABLE_TELEMETRY='1',TOKENIZERS_PARALLELISM='false',
                   RAYON_NUM_THREADS='2',OMP_NUM_THREADS='2',OPENBLAS_NUM_THREADS='1')
 if anonymous_stage_copy:os.environ['TESTSTRIP_SEMANTIC_ANONYMOUS_STAGE_COPY']='1'
 if mac_retained_research_cap:os.environ['TESTSTRIP_SEMANTIC_MAC_RETAINED_RESEARCH_CAP']='1'
 scope=WORKER_SCOPE if retained_worker else RETAINED_SCOPE if retained_preview else ANONYMOUS_SCOPE if anonymous_stage_copy else ('rooted-authored-controlled-research-only' if rooted else 'authored-controlled-research-only')
 report={'schema':1,'scope':scope,'platform':platform,'source_revision':REVISION,'status':'failed'}
 def stage(name,cmd,cap,seconds):
  result=run_stage(name,mac_stage_command(cmd) if platform=='macos-arm64' else cmd,work,cap,seconds)
  report[name]=result
  if (retained_preview or retained_worker) and name=='authored-native':
   local=work/'authored-native.log'
   if local.is_file() and local.stat().st_size<=4*1024**2:
    report['diagnostics']=native_diagnostics(local.read_text(encoding='utf8',errors='replace'),result['status'])
   else:
    report['diagnostics']={'last_phase':'unknown','failure_class':'native_log_unavailable','admission_samples':[]}
  if result['status']!='passed':raise ValueError('authored stage refused')
 try:
  # The native trial is single-process/synchronous research, not deployed
  # worker admission. Cap process-tree RSS at the 2 GiB nominal reservation.
  native_test=WORKER_TEST if retained_worker else RETAINED_TEST if retained_preview else ANONYMOUS_TEST if anonymous_stage_copy else (ROOTED_TEST if rooted else TEST)
  stage('authored-native',[str(binary),native_test,'--exact','--ignored','--nocapture','--test-threads=1'],2*GIB,180)
  log=work/'authored-native.log'
  if log.stat().st_size>4*1024**2:raise ValueError('authored native log bound')
  native=parse_native(log.read_text(encoding='utf8'),anonymous_stage_copy,retained_preview,retained_worker)
  report['native']=native
  stage('authored-reference',[sys.executable,str(Path(__file__).resolve()),'reference','--work',str(work)],budget(platform),900)
  oracle=bounded_json(work/'authored-reference.json')
  gate=compare_result(native,oracle)
  report['gate']=gate
  if gate['pass']:report['status']='passed'
  return gate['pass']
 finally:
  save_report(report,report_path)
  # Deliberately only this bounded report's scalar values may be shared.
  # Authored RGBs, logs and source remain in private runner scratch.

def main():
 p=argparse.ArgumentParser(description=__doc__)
 p.add_argument('mode',choices=['supervise','reference']);p.add_argument('--work',required=True,type=Path)
 p.add_argument('--platform',choices=['linux-x86_64','macos-arm64']);p.add_argument('--binary',type=Path);p.add_argument('--paired-report',type=Path)
 p.add_argument('--rooted',action='store_true');p.add_argument('--anonymous-stage-copy',action='store_true');p.add_argument('--retained-previews',action='store_true');p.add_argument('--mac-retained-research-cap',action='store_true');p.add_argument('--retained-worker',action='store_true')
 a=p.parse_args()
 try:
  if not a.work.is_absolute():raise ValueError('owned absolute work required')
  if a.mode=='reference':
   native={'Linux':'linux-x86_64','Darwin':'macos-arm64'}.get(host_platform.system())
   if native is None:raise ValueError('unsupported native reference')
   assert_offline(native)
   reference_stage(a.work);return 0
  if a.platform is None or a.binary is None or a.paired_report is None:raise ValueError('missing explicit arguments')
  return 0 if supervise(a.work,a.platform,a.binary,a.paired_report,a.rooted,a.anonymous_stage_copy,a.retained_previews,a.mac_retained_research_cap,a.retained_worker) else 1
 except Exception as e:
  print('authored research refused:',type(e).__name__,flush=True)
  return 1
if __name__=='__main__':raise SystemExit(main())
