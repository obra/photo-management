"""Provisional same-generation FP32 numeric gate. Never blesses weights/model kind.
Inputs are authored fixture tensors plus paired reference and candidate embeddings.
No model download, no file-content identity checks. Exact numerical input parity is
an inference contract test; not an original photo integrity check.
"""
import numpy as np
KEYS={'pixels','input_ids','image_features','text_features'}
MAX=128
TOL=dict(pixel_abs=1e-6,raw_relative_l2=0.002,min_cosine=.9999,max_normalized_component=.002,max_crossmodal_abs=.003)
def validate(x):
 if set(x)!=KEYS:return 'unknown or missing array key'
 for key,dtype,tail in [('pixels',np.float32,(3,224,224)),('input_ids',np.int64,(64,)),('image_features',np.float32,(768,)),('text_features',np.float32,(768,))]:
  a=x[key]
  if not isinstance(a,np.ndarray) or a.dtype!=dtype or a.ndim!=len(tail)+1 or a.shape[1:]!=tail or not 1<=a.shape[0]<=MAX:return key+' bad shape/dtype/count'
  if not np.isfinite(a).all():return key+' nonfinite values'
 if x['pixels'].shape[0]!=x['image_features'].shape[0] or x['input_ids'].shape[0]!=x['text_features'].shape[0]:return 'feature/fixture count mismatch'
 if x['pixels'].min()<-1.000001 or x['pixels'].max()>1.000001:return 'pixels outside normalized contract'
 if x['input_ids'].min()<0 or x['input_ids'].max()>=256000:return 'token outside pinned vocabulary'
 for k in ['image_features','text_features']:
  if (np.linalg.norm(x[k].astype(np.float64),axis=1)<=1e-12).any():return k+' zero norm'
 return None
def normalized(v):
 a=v.astype(np.float64);return a/np.linalg.norm(a,axis=1,keepdims=True)
def compare(ref,candidate):
 report={'pass':False,'errors':[],'thresholds':TOL.copy(),'robust_top1_count':0}
 for name,d in [('reference',ref),('candidate',candidate)]:
  reason=validate(d)
  if reason:report['errors'].append(name+': '+reason)
 if report['errors']:return report
 if any(ref[k].shape!=candidate[k].shape for k in KEYS):report['errors'].append('paired array shape mismatch');return report
 pixel=float(np.max(np.abs(ref['pixels']-candidate['pixels'])));tokens=int(np.count_nonzero(ref['input_ids']!=candidate['input_ids']))
 report['pixel_max_abs']=pixel;report['token_numeric_mismatch_count']=tokens
 if pixel>TOL['pixel_abs']:report['errors'].append('prepared numerical pixels differ')
 if tokens:report['errors'].append('token indices differ')
 for k in ['image_features','text_features']:
  a=ref[k].astype(np.float64);b=candidate[k].astype(np.float64)
  an,bn=normalized(a),normalized(b)
  cosine=np.sum(an*bn,axis=1);rel=np.linalg.norm(a-b,axis=1)/np.linalg.norm(a,axis=1);md=np.max(np.abs(an-bn),axis=1)
  report[k]={'per_row_cosine':cosine.tolist(),'per_row_raw_relative_l2':rel.tolist(),'per_row_max_abs_normalized_component':md.tolist(),'min_cosine':float(cosine.min()),'max_raw_relative_l2':float(rel.max()),'max_abs_normalized_component':float(md.max())}
  if float(cosine.min())<TOL['min_cosine']:report['errors'].append(k+' cosine below floor')
  if float(rel.max())>TOL['raw_relative_l2']:report['errors'].append(k+' raw relative error exceeds ceiling')
  if float(md.max())>TOL['max_normalized_component']:report['errors'].append(k+' normalized component error exceeds ceiling')
 a=normalized(ref['text_features'])@normalized(ref['image_features']).T;b=normalized(candidate['text_features'])@normalized(candidate['image_features']).T
 delta=float(np.max(np.abs(a-b)));report['crossmodal_max_abs_score_delta']=delta
 if delta>TOL['max_crossmodal_abs']:report['errors'].append('crossmodal cosine delta exceeds ceiling')
 ra=np.argsort(-a,axis=1,kind='stable');rb=np.argsort(-b,axis=1,kind='stable')
 robust=[]
 if a.shape[1]>=2:
  for i in range(len(a)):
   if a[i,ra[i,0]]-a[i,ra[i,1]]>2*TOL['max_crossmodal_abs']:robust.append(i)
 report['robust_top1_count']=len(robust);report['robust_top1_preserved']=sum(int(ra[i,0]==rb[i,0]) for i in robust)
 if report['robust_top1_preserved']!=len(robust):report['errors'].append('a robust top1 changed')
 k=min(3,a.shape[1]);report['top3_overlap_mean']=float(np.mean([len(set(ra[i,:k])&set(rb[i,:k]))/k for i in range(len(a))]))
 report['pass']=not report['errors'];return report
if __name__=='__main__':
 import sys,json,pathlib,zipfile,stat
 def load(p):
  p=pathlib.Path(p);s=p.lstat()
  if not stat.S_ISREG(s.st_mode) or s.st_nlink!=1 or s.st_size>100*1024**2:raise ValueError('bounded local fixture NPZ required')
  with zipfile.ZipFile(p) as z:
   files=z.infolist()
   if len(files)!=len(KEYS) or {f.filename for f in files}!={k+'.npy' for k in KEYS} or sum(f.file_size for f in files)>100*1024**2:raise ValueError('bounded exact NPZ members required')
  with np.load(p,allow_pickle=False) as a:return {k:a[k] for k in KEYS}
 if len(sys.argv)!=4:raise SystemExit('usage: paired_gate.py REFERENCE.npz CANDIDATE.npz REPORT.json')
 report=compare(load(sys.argv[1]),load(sys.argv[2]));pathlib.Path(sys.argv[3]).write_text(json.dumps(report,indent=2,allow_nan=False))
 print(json.dumps(report));raise SystemExit(0 if report['pass'] else 1)

