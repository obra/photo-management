"""Strict report export, exact installed-package metadata, no model data."""
import argparse, importlib.metadata as md, json, math, os, re, stat
from pathlib import Path
CAP=256*1024
REV='75de2d55ec2d0b4efc50b3e9ad70dba96a7b2fa2'
PLATS={'linux-x86_64','macos-arm64'}
STAGES=['reference','prepare','image-prepared','text-prepared','gate-prepared','image-native','text-native','gate-native']
FILES={'model.safetensors','config.json','preprocessor_config.json','tokenizer.json','tokenizer.model','tokenizer_config.json','special_tokens_map.json'}
TOLS={'pixel_abs':1e-6,'raw_relative_l2':.002,'min_cosine':.9999,'max_normalized_component':.002,'max_crossmodal_abs':.003}
def need(ok):
 if not ok:raise ValueError('qualification report/schema refusal')
def public_event(event):
 return event.get('repository',{}).get('private') is False
def canonical(n):return re.sub(r'[-_.]+','-',n).lower()
def expected_dependencies(plat):
 need(plat in PLATS)
 base=Path(__file__).resolve().parent
 paths=[base/('requirements-pypi-'+plat+'.txt')]
 if plat=='linux-x86_64':paths.append(base/'requirements-pytorch-linux-x86_64.txt')
 out={}
 for p in paths:
  for line in p.read_text().splitlines():
   if not line or line.startswith('#'):continue
   need(bool(re.fullmatch(r'[A-Za-z0-9_-]+==[A-Za-z0-9.+-]+',line)))
   n,v=line.split('==');n=canonical(n);need(n not in out);out[n]=v
 return out
def validate_installed(actual,plat):
 need(actual==expected_dependencies(plat))
def installed(plat):
 found={}
 for d in md.distributions():
  key=canonical(d.metadata['Name']);need(key not in found);found[key]=d.version
 validate_installed(found,plat)
 return found
def unique(pairs):
 d={}
 for k,v in pairs:
  need(k not in d);d[k]=v
 return d
def read_report(p):
 fd=os.open(p,os.O_RDONLY|os.O_NOFOLLOW|os.O_NONBLOCK)
 with os.fdopen(fd,'rb') as f:
  st=os.fstat(f.fileno())
  need(stat.S_ISREG(st.st_mode) and st.st_nlink==1 and 0<st.st_size<=CAP)
  buf=f.read(CAP+1);need(len(buf)<=CAP)
 return json.loads(buf,object_pairs_hook=unique,parse_constant=lambda _: (_ for _ in ()).throw(ValueError('nonfinite JSON')))
def integer(x,low=0,high=10**12):return type(x) is int and low<=x<=high
def number(x,lo=0,hi=10**12):return type(x) in (int,float) and math.isfinite(x) and lo<=x<=hi
def keys(d,required,optional=()):
 need(type(d) is dict and set(required)<=set(d)<=set(required)|set(optional))
def sequence(xs,n,lo=0,hi=10**12):
 need(type(xs) is list and len(xs)==n and all(number(x,lo,hi) for x in xs))
def validate_gate(g,require_success=False):
 fixed={'pass','errors','thresholds','robust_top1_count'}
 metrics={'pixel_max_abs','token_numeric_mismatch_count','image_features','text_features','crossmodal_max_abs_score_delta','robust_top1_preserved','top3_overlap_mean'}
 keys(g,fixed,metrics)
 need(type(g['pass']) is bool and g['thresholds']==TOLS and integer(g['robust_top1_count'],0,13))
 # Known literal error forms only. Never transmit arbitrary exception text.
 allowed={'paired array shape mismatch','prepared numerical pixels differ','token indices differ','crossmodal cosine delta exceeds ceiling','a robust top1 changed'}
 for feature in ('image_features','text_features'):
  allowed.update(feature+x for x in (' cosine below floor',' raw relative error exceeds ceiling',' normalized component error exceeds ceiling'))
 for side in ('reference','candidate'):
  allowed.update(side+': '+x for x in ('unknown or missing array key','feature/fixture count mismatch','pixels outside normalized contract','token outside pinned vocabulary'))
  for row in ('pixels','input_ids','image_features','text_features'):
   allowed.update(side+': '+row+x for x in (' bad shape/dtype/count',' nonfinite values',' zero norm'))
 need(type(g['errors']) is list and len(g['errors'])<=32 and all(type(e) is str and e in allowed for e in g['errors']))
 if require_success:need(g['pass'] is True)
 if g['pass']:need(not g['errors'] and metrics<=set(g))
 for k,n in [('image_features',8),('text_features',13)]:
  if k not in g:continue
  v=g[k];keys(v,{'per_row_cosine','per_row_raw_relative_l2','per_row_max_abs_normalized_component','min_cosine','max_raw_relative_l2','max_abs_normalized_component'})
  sequence(v['per_row_cosine'],n,-1.000001,1.000001)
  sequence(v['per_row_raw_relative_l2'],n);sequence(v['per_row_max_abs_normalized_component'],n,0,2.000001)
  need(number(v['min_cosine'],-1.000001,1.000001) and number(v['max_raw_relative_l2']) and number(v['max_abs_normalized_component'],0,2.000001))
  # Gate summary must satisfy its own thresholds when it claims success.
  if g['pass']:
   need(min(v['per_row_cosine'])>=.9999 and max(v['per_row_raw_relative_l2'])<=.002 and max(v['per_row_max_abs_normalized_component'])<=.002)
   need(v['min_cosine']>=.9999 and v['max_raw_relative_l2']<=.002 and v['max_abs_normalized_component']<=.002)
 for k in ('pixel_max_abs','crossmodal_max_abs_score_delta','top3_overlap_mean'):
  if k in g:need(number(g[k],0,2.000001 if k!='top3_overlap_mean' else 1.000001))
 for k in ('token_numeric_mismatch_count','robust_top1_preserved'):
  if k in g:need(integer(g[k],0,832 if k.startswith('token') else 13))
 if g['pass']:
  need(g['pixel_max_abs']<=1e-6 and g['token_numeric_mismatch_count']==0 and g['crossmodal_max_abs_score_delta']<=.003 and g['robust_top1_preserved']==g['robust_top1_count'])
 return g
def validate_report(r,plat):
 required={'schema','qualification_only','platform','status','stage'}
 optional={'source_revision','sizes_bytes','total_bytes','stages','resource_limits','reference','gate-prepared','gate-native','dependencies'}
 keys(r,required,optional)
 need(plat in PLATS and r['platform']==plat and type(r['schema']) is int and r['schema']==1 and r['qualification_only'] is True)
 need(r['status'] in ('failed','not_qualified','running','passed') and r['stage'] in ('setup','fetch','source_staged_before_offline_boundary','paired_offline'))
 if 'dependencies' in r:validate_installed(r['dependencies'],plat)
 if 'source_revision' in r:need(r['source_revision']==REV)
 if 'sizes_bytes' in r:
  keys(r['sizes_bytes'],FILES);need(all(integer(v,1,1_600_000_000) for v in r['sizes_bytes'].values()) and sum(r['sizes_bytes'].values())<=1_650_000_000 and r.get('total_bytes')==sum(r['sizes_bytes'].values()))
 if 'total_bytes' in r:need('sizes_bytes' in r and integer(r['total_bytes'],1,1_650_000_000))
 if 'resource_limits' in r:
  v=r['resource_limits'];keys(v,{'rss_bytes','disk_free_bytes','rss_poll_seconds','strict_stage_timeouts','network'})
  need(v=={'rss_bytes':int((4.5 if plat=='macos-arm64' else 7)*1024**3),'disk_free_bytes':3*1024**3,'rss_poll_seconds':.1,'strict_stage_timeouts':True,'network':'runner namespace/profile boundary required; offline library flags additional'})
 if 'stages' in r:
  rows=r['stages'];need(type(rows) is list and len(rows)<=len(STAGES))
  for index,v in enumerate(rows):
   keys(v,{'stage','status','exit_code','seconds','peak_sampled_rss_bytes'},{'native_timing'})
   need(v['stage']==STAGES[index] and v['status'] in ('passed','failed','rss_cap','timeout','log_cap','disk_cap') and integer(v['exit_code'],-255,255) and number(v['seconds'],0,3600) and integer(v['peak_sampled_rss_bytes']))
   if 'native_timing' in v:
    n=v['native_timing'];keys(n,{'load_ms','per_row_infer_ms'});need(v['stage'].startswith(('image-','text-')) and number(n['load_ms']))
    sequence(n['per_row_infer_ms'],8 if v['stage'].startswith('image-') else 13)
 if 'reference' in r:
  v=r['reference'];keys(v,{'runtime_versions','processor_classes','official_special_ids','tensor_count','image_count','text_count','timing'})
  deps=expected_dependencies(plat)
  need(v['runtime_versions']=={'transformers':deps['transformers'],'torch':deps['torch'],'tokenizers':deps['tokenizers'],'pillow':deps['pillow'],'numpy':deps['numpy']})
  need(v['processor_classes']=={'processor':'SiglipProcessor','image':'SiglipImageProcessor','tokenizer':'GemmaTokenizerFast'} and v['official_special_ids']=={'pad_token_id':0,'eos_token_id':1,'bos_token_id':2,'unk_token_id':3} and v['tensor_count']==408 and v['image_count']==8 and v['text_count']==13)
  t=v['timing'];keys(t,{'load_and_prepare_seconds','image_infer_ms','text_infer_ms'});need(number(t['load_and_prepare_seconds'],0,3600));sequence(t['image_infer_ms'],8);sequence(t['text_infer_ms'],13)
 for k in ('gate-prepared','gate-native'):
  if k in r:validate_gate(r[k],require_success=r['status']=='passed')
 if r['status']=='passed':
  need({'source_revision','sizes_bytes','total_bytes','resource_limits','reference','stages','gate-prepared','gate-native','dependencies'}<=set(r) and r['stage']=='paired_offline' and len(r['stages'])==8 and all(v['status']=='passed' and v['exit_code']==0 for v in r['stages']))
  need(all('native_timing' in v for v in r['stages'] if v['stage'].startswith(('image-','text-'))))
 return r
def export_report(source,destination,plat,source_commit,runner_label):
 r=validate_report(read_report(source),plat)
 need(bool(re.fullmatch('[0-9a-f]{40}',source_commit)) and runner_label=={'linux-x86_64':'ubuntu-24.04','macos-arm64':'macos-15'}[plat])
 # Only controlled event commit ID and declared runner; no computed hashes.
 r['source_commit']=source_commit;r['runner_label']=runner_label
 raw=json.dumps(r,allow_nan=False,indent=2).encode();need(len(raw)<=CAP)
 fd=os.open(destination,os.O_WRONLY|os.O_CREAT|os.O_EXCL|os.O_NOFOLLOW,0o600)
 with os.fdopen(fd,'wb') as f:f.write(raw)
if __name__=='__main__':
 p=argparse.ArgumentParser();p.add_argument('mode',choices=['dependencies','export']);p.add_argument('platform',choices=sorted(PLATS));p.add_argument('args',nargs='*');a=p.parse_args()
 if a.mode=='dependencies':
  need(not a.args);print(json.dumps(installed(a.platform),sort_keys=True))
 else:
  need(len(a.args)==4);export_report(Path(a.args[0]),Path(a.args[1]),a.platform,a.args[2],a.args[3])
