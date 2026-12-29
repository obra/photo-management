"""Qualification bridge for generated authored fixtures, not arbitrary user files.
Local runner only. No download, model execution or actual CI workflow submission.
"""
from pathlib import Path
import sys,json
import numpy as np
# Reuse source-only generator, not model runtime.
from reference_offline import image_patterns,TEXTS
from paired_gate import compare
def prepare(reference,dest):
 dest.mkdir()
 with np.load(reference,allow_pickle=False) as r:
  images=image_patterns()
  if len(r['pixels'])!=8 or len(r['input_ids'])!=13:raise ValueError('expected complete 8/13 fixture set')
  (dest/'fixture.json').write_text(json.dumps({'sizes':[list(im.size) for im in images],'texts':TEXTS},ensure_ascii=False))
  for i,(im,pix) in enumerate(zip(images,r['pixels'])):
   (dest/f'raw-{i:02}.rgb').write_bytes(np.asarray(im,dtype=np.uint8).tobytes())
   (dest/f'image-{i:02}.f32le').write_bytes(np.asarray(pix,dtype='<f4').tobytes())
  for i,ids in enumerate(r['input_ids']):
   (dest/f'text-{i:02}.u32le').write_bytes(np.asarray(ids,dtype='<u4').tobytes())
def assemble(reference,img_dir,txt_dir,out):
 with np.load(reference,allow_pickle=False) as r:
  ni=len(r['pixels']);nt=len(r['input_ids'])
  if (ni,nt)!=(8,13):raise ValueError('expected complete 8/13 fixture set')
  def read(path,dtype,n):
   if not path.is_file() or path.is_symlink() or path.stat().st_size!=np.dtype(dtype).itemsize*n:raise ValueError('unexpected candidate fixture size')
   return np.fromfile(path,dtype=dtype)
  candidate=dict(
   pixels=np.stack([read(img_dir/f'image-{i:02}.f32le','<f4',3*224*224).reshape(3,224,224) for i in range(ni)]),
   input_ids=np.stack([read(txt_dir/f'text-{i:02}.u32le','<u4',64).astype(np.int64) for i in range(nt)]),
   image_features=np.stack([read(img_dir/f'feature-{i:02}.f32le','<f4',768) for i in range(ni)]),
   text_features=np.stack([read(txt_dir/f'feature-{i:02}.f32le','<f4',768) for i in range(nt)]))
  result=compare({k:r[k] for k in r.files},candidate)
  np.savez(out/'candidate.npz',**candidate)
  (out/'gate-report.json').write_text(json.dumps(result,indent=2,allow_nan=False))
  print(json.dumps(result));return result['pass']
if __name__=='__main__':
 cmd,*raw=sys.argv[1:];p=list(map(Path,raw))
 if cmd=='prepare' and len(p)==2:prepare(*p)
 elif cmd=='assemble' and len(p)==4:raise SystemExit(0 if assemble(*p) else 1)
 else:raise SystemExit('prepare REF.npz FIXTURE_DIR | assemble REF.npz IMAGE_RESULT_DIR TEXT_RESULT_DIR REPORT_DIR')

