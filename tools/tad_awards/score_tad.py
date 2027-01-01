"""Official author architecture/inference reproduced solely from pinned inspected source.
No external code/weights loaded by OpenCLIP. Execute inside fresh isolated net namespace.
MIT source: YeolJ00/Personalized-Aesthetics aec56a5e9a07f48195cebc9a950263b6dd43506b.
"""
import json,sys,time,os,math,pathlib,socket
from model_data import validate_header
def boundary():
    # New Linux net namespace has only loopback (not active); fail if another interface exists.
    if sys.platform!='linux' or {x[1] for x in socket.if_nameindex()}!={'lo'}:raise ValueError('network')
    # Interface listing and fresh namespace, do not connect to any external address.
    if os.geteuid()==0:raise ValueError('root')
def run(root,preflight=False):
    boundary()
    import torch
    import open_clip
    from torchvision import transforms
    import torchvision
    from PIL import Image
    from safetensors.torch import load_file
    import safetensors, importlib.metadata as md
    if torch.__version__!='2.9.1+cpu' or torchvision.__version__!='0.24.1+cpu' or md.version('open_clip_torch')!='3.2.0' or safetensors.__version__!='0.8.0' or torch.version.cuda is not None:raise ValueError('runtime')
    if any((d.metadata.get('Name') or '').lower().startswith(('nvidia-','triton','pytorch-triton')) for d in md.distributions()):raise ValueError('accelerator')
    # Fail if anything attempts pickle/legacy torch checkpoint ingestion.
    def denied(*args,**kwargs):raise RuntimeError('legacy forbidden')
    torch.load=denied
    torch.set_num_threads(1);torch.set_num_interop_threads(1);torch.manual_seed(0)
    torch.use_deterministic_algorithms(True)
    class Head(torch.nn.Module):
        def __init__(self):
            super().__init__()
            self.projection=torch.nn.Sequential(torch.nn.Linear(512,512),torch.nn.GELU(),torch.nn.Dropout(.5),torch.nn.Linear(512,10),torch.nn.Sigmoid())
        def forward(self,x):
            x=self.projection(x);return x/torch.sum(x,dim=1,keepdim=True)
    class Model(torch.nn.Module):
        def __init__(self):
            super().__init__()
            # laion2b_s34b_b88k has no QuickGELU override in official OpenCLIP v3.2.0.
            # Full backbone text and visual tensors included in exact author checkpoint.
            self.backbone=open_clip.create_model('ViT-B-16',pretrained=None,load_weights=False,precision='fp32',device='cpu',pretrained_image=False,pretrained_text=False)
            self.score_predictor=Head()
        def forward(self,x):
            return self.score_predictor(self.backbone.encode_image(x))
    start=time.perf_counter()
    model=Model().eval()
    expected=model.state_dict()
    if preflight:
        if len(expected)!=306 or tuple(expected['score_predictor.projection.3.weight'].shape)!=(10,512) or any(t.dtype!=torch.float32 for t in expected.values()):raise ValueError('strict_schema')
        print('{"cpu_architecture_preflight":true,"tensorEntries":306,"actualBins":10}')
        return
    path=root/'tad.safetensors';header=validate_header(path)
    if set(expected)!=set(header) or any(list(t.shape)!=header[k]['shape'] or t.dtype!=torch.float32 for k,t in expected.items()):raise ValueError('strict_schema')
    del expected
    state=load_file(str(path),device='cpu')
    if any(t.dtype!=torch.float32 for t in state.values()):raise ValueError('tensor_type')
    model.load_state_dict(state,strict=True);del state
    load_ms=(time.perf_counter()-start)*1000
    # Exact author DEFAULT_TRANSFORM with both possible RandomHorizontalFlip branches made explicit.
    spatial=transforms.Compose([transforms.Resize(256,interpolation=transforms.InterpolationMode.BICUBIC),transforms.CenterCrop((224,224))])
    to_tensor=transforms.Compose([transforms.ToTensor(),transforms.Normalize([0.48145466,0.4578275,0.40821073],[0.26862954,0.26130258,0.27577711])])
    ids=json.loads((root/'images'/'available.json').read_text())
    if not ids or len(set(ids))!=len(ids) or any(type(i) is not int or not 1<=i<=47 for i in ids):raise ValueError('ids')
    template=torch.arange(1,11,dtype=torch.float32);rows=[]
    with torch.inference_mode():
        for repeat in (1,2):
            for i in ids:
                try:
                    with Image.open(root/'images'/f'{i:03}.jpg') as im:
                        pic=spatial(im.convert('RGB'))
                        for orientation,variant in (('original',pic),('flip',transforms.functional.hflip(pic))):
                            x=to_tensor(variant).unsqueeze(0)
                            try:
                                t=time.perf_counter();p=model(x);score=(p@template).item();ms=(time.perf_counter()-t)*1000
                                if tuple(p.shape)!=(1,10) or not math.isfinite(score) or not 1-1e-6<=score<=10+1e-6 or not bool(torch.isfinite(p).all()) or not bool((p>=0).all()) or abs(p.sum().item()-1)>1e-5:raise ValueError('bins')
                                rows.append({'id':i,'pass':repeat,'orientation':orientation,'status':'ok','score':score,'ms':ms})
                            except Exception:rows.append({'id':i,'pass':repeat,'orientation':orientation,'status':'inference_failed'})
                except Exception:
                    for orientation in ('original','flip'):
                        if not any(r['id']==i and r['pass']==repeat and r['orientation']==orientation for r in rows):rows.append({'id':i,'pass':repeat,'orientation':orientation,'status':'decode_failed'})
    print(json.dumps({'strictLoad':True,'loadMs':load_ms,'rows':rows},allow_nan=False,separators=(',',':')))
if __name__=='__main__':
    try:run(pathlib.Path(sys.argv[1]),preflight=len(sys.argv)==3 and sys.argv[2]=="preflight")
    except (ValueError,OSError,RuntimeError) as e:
        allowed={'network','root','runtime','accelerator','strict_schema','metadata','header_size','size','tensor_type','tensor_shape','tensor_length','head','ids'}
        print(json.dumps({'status':str(e) if type(e) is ValueError and str(e) in allowed else 'native_preflight_failed'}))
        sys.exit(2)
