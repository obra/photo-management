"""Only the pinned publisher safetensors object, exact bounded bytes, no pickle."""
import json,sys,urllib.request,urllib.parse,struct,pathlib,math,shutil,time
URL='https://huggingface.co/YeolJoo/Personalized-Aesthetics/resolve/3182876518a239ff4b90758d662bd999e5ca188d/clip_B_3fc_tad.safetensors'
SIZE=599591436
META={'prediction_type':'classification','model_type':'3fc','clip_pretrained':'laion2b_s34b_b88k','num_classes':'14','clip_model':'ViT-B-16','hidden_dim':'512'}
HOSTS={'huggingface.co','us.aws.cdn.hf.co','cas-bridge.xethub.hf.co'}
def unique(items):
    result={}
    for k,v in items:
        if k in result:raise ValueError('duplicate')
        result[k]=v
    return result
def validate_header(path):
    if path.stat().st_size!=SIZE:raise ValueError('size')
    with path.open('rb') as f:
        n=struct.unpack('<Q',f.read(8))[0]
        if n!=37336:raise ValueError('header_size')
        obj=json.loads(f.read(n),object_pairs_hook=unique)
    if obj.pop('__metadata__',None)!=META or len(obj)!=306:raise ValueError('metadata')
    cursor=0
    for name,t in sorted(obj.items(),key=lambda kv:kv[1]['data_offsets'][0]):
        if not name.startswith(('backbone.','score_predictor.')) or set(t)!={'dtype','shape','data_offsets'} or t['dtype']!='F32':raise ValueError('tensor_type')
        shape=t['shape']; a,b=t['data_offsets']
        if not isinstance(shape,list) or len(shape)>4 or any(type(s) is not int or s<=0 for s in shape) or type(a) is not int or type(b) is not int or a!=cursor or b-a!=4*math.prod(shape):raise ValueError('tensor_shape')
        cursor=b
    if cursor!=SIZE-8-n:raise ValueError('tensor_length')
    expected={'score_predictor.projection.0.weight':[512,512],'score_predictor.projection.0.bias':[512],'score_predictor.projection.3.weight':[10,512],'score_predictor.projection.3.bias':[10]}
    if any(obj.get(k,{}).get('shape')!=v for k,v in expected.items()):raise ValueError('head')
    return obj
class Redirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self,req,fp,code,msg,headers,newurl):
        u=urllib.parse.urlsplit(newurl)
        if u.scheme!='https' or u.hostname not in HOSTS or u.username or u.password or u.port:raise ValueError('redirect')
        return super().redirect_request(req,fp,code,msg,headers,newurl)
def download(root):
    if shutil.disk_usage(root).free<2*1024**3:raise ValueError('disk')
    p=root/'tad.safetensors'
    if p.exists():raise ValueError('not_fresh')
    req=urllib.request.Request(URL,headers={'User-Agent':'Teststrip-Aesthetic-Research/0.1 (https://github.com/obra/photo-management)','Accept-Encoding':'identity'})
    start=time.monotonic()
    try:
        with urllib.request.build_opener(Redirect()).open(req,timeout=25) as r, p.open('xb') as f:
            if r.status!=200 or int(r.headers.get('Content-Length','0'))!=SIZE or r.headers.get_content_type()!='application/octet-stream':raise ValueError('response')
            total=0
            while total<SIZE:
                if time.monotonic()-start>210:raise ValueError('deadline')
                b=r.read(min(1024*1024,SIZE-total))
                if not b:raise ValueError('truncated')
                f.write(b);total+=len(b)
            if r.read(1):raise ValueError('oversize')
        validate_header(p);p.chmod(0o400)
    except BaseException:
        p.unlink(missing_ok=True);raise
if __name__=='__main__':
    try:download(pathlib.Path(sys.argv[1]));print('{"model_acquired":true}')
    except Exception:print('{"model_acquired":false}');sys.exit(2)
