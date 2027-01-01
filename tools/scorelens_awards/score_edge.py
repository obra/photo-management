"""Narrow reconstruction of author Edge-S code, Apache 2.0.
Source: Ray2627/ScoreLens d4091e4bca190c461e00ae05af8c5baf5cd8af82.
Exact Edge-only model and preprocess, avoids unrelated Qwen/PEFT/training path.
"""
import json,sys,time,os,math,pathlib,socket
from model_data import validate_header
DOMAINS=('tad66k','ava','flickr','koniq','spaq','kadid')
SPEC={'model_type':'scorelens_pe','student':'pe_s16','seed':42,'domains':list(DOMAINS),'domain_modulation':'film','max_pixels':200704}
def edge_size(width,height,budget=200704):
    tiles=budget//32**2
    h=min(tiles,max(1,math.isqrt(tiles*height//width)))
    w=min(tiles//h,max(1,math.isqrt(tiles*width//height)))
    return h*32,w*32
def boundary():
    if sys.platform!='linux' or {x[1] for x in socket.if_nameindex()}!={'lo'}:raise ValueError('network')
    if os.geteuid()==0:raise ValueError('root')
def run(root,preflight=False):
    boundary()
    import torch,timm,torchvision,safetensors,importlib.metadata as md
    from torchvision.transforms import functional as TF,InterpolationMode
    from PIL import Image
    from safetensors.torch import load_file
    if torch.__version__!='2.13.0+cpu' or torchvision.__version__!='0.28.0+cpu' or timm.__version__!='1.0.30' or safetensors.__version__!='0.8.0' or torch.version.cuda is not None:raise ValueError('runtime')
    if any((d.metadata.get('Name') or '').lower().startswith(('nvidia-','triton','pytorch-triton')) for d in md.distributions()):raise ValueError('accelerator')
    def denied(*args,**kwargs):raise RuntimeError('legacy forbidden')
    torch.load=denied
    torch.set_num_threads(1);torch.set_num_interop_threads(1);torch.manual_seed(42)
    torch.use_deterministic_algorithms(True)
    class EdgeStudent(torch.nn.Module):
        def __init__(self):
            super().__init__()
            net=timm.create_model('vit_pe_core_small_patch16_384.fb',pretrained=False,dynamic_img_size=True)
            self.backbone=net
            self.score_head=torch.nn.Linear(net.num_classes or net.num_features,51)
            torch.nn.init.normal_(self.score_head.weight,std=.02);torch.nn.init.zeros_(self.score_head.bias)
            beta=torch.randn(len(DOMAINS),net.num_features,generator=torch.Generator().manual_seed(1042))*.02
            self.domain_embedding=torch.nn.Embedding.from_pretrained(torch.cat((torch.zeros_like(beta),beta),dim=-1),freeze=False)
            for key in ('mean','std'):
                self.register_buffer(key,torch.tensor(net.pretrained_cfg[key]).view(1,3,1,1),persistent=False)
        def forward(self,pixel_values,domain_indices):
            net=self.backbone
            pixels=(pixel_values-self.mean)/self.std
            prompts=self.domain_embedding(domain_indices)[:,None]
            def inject(_module,args):
                tokens=args[0];prefix=net.num_prefix_tokens;patches=tokens[:,prefix:]
                gamma,beta=prompts.chunk(2,dim=-1)
                patches=(patches.float()*(1+gamma.float())+beta.float()).to(patches.dtype)
                return (torch.cat((tokens[:,:prefix],patches),dim=1),*args[1:])
            with net.blocks[0].register_forward_pre_hook(inject):
                features=net(pixels)
            return self.score_head(features).float()
    t=time.perf_counter();model=EdgeStudent().eval().requires_grad_(False)
    expected=model.state_dict()
    shapes={'domain_embedding.weight':(6,768),'score_head.weight':(51,512),'score_head.bias':(51,)}
    if len(expected)!=169 or any(tuple(expected[k].shape)!=v for k,v in shapes.items()) or any(v.dtype!=torch.float32 for v in expected.values()):raise ValueError('strict_schema')
    if preflight:
        print('{"cpu_architecture_preflight":true,"tensorEntries":169,"actualBins":51}')
        return
    path=root/'edge-s.safetensors';header=validate_header(path)
    if set(expected)!=set(header) or any(list(v.shape)!=header[k]['shape'] for k,v in expected.items()):raise ValueError('strict_schema')
    del expected
    weights=load_file(str(path),device='cpu')
    if any(v.dtype!=torch.float32 for v in weights.values()):raise ValueError('tensor_type')
    model.load_state_dict(weights,strict=True);del weights
    load_ms=(time.perf_counter()-t)*1000
    ids=json.loads((root/'images'/'available.json').read_text())
    if not ids or len(set(ids))!=len(ids) or any(type(i) is not int or not 1<=i<=47 for i in ids):raise ValueError('ids')
    rows=[];centers=torch.linspace(1,10,51)
    with torch.inference_mode():
        for repeat in (1,2):
            for i in ids:
                try:
                    with Image.open(root/'images'/f'{i:03}.jpg') as im:
                        image=im.convert('RGB')
                        pixels=TF.to_tensor(TF.resize(image,edge_size(*image.size),interpolation=InterpolationMode.BICUBIC)).unsqueeze(0)
                    for d,domain in enumerate(DOMAINS):
                        try:
                            start=time.perf_counter();logits=model(pixels,torch.tensor([d]))
                            p=logits.float().softmax(-1);score=(p*centers).sum(-1).item();ms=(time.perf_counter()-start)*1000
                            if tuple(p.shape)!=(1,51) or not math.isfinite(score) or not 1-1e-6<=score<=10+1e-6 or not bool(torch.isfinite(p).all()) or abs(p.sum().item()-1)>1e-5:raise ValueError('bins')
                            rows.append({'id':i,'pass':repeat,'domain':domain,'status':'ok','score':score,'ms':ms})
                        except Exception:rows.append({'id':i,'pass':repeat,'domain':domain,'status':'inference_failed'})
                except Exception:
                    for domain in DOMAINS:
                        if not any(r['id']==i and r['pass']==repeat and r['domain']==domain for r in rows):rows.append({'id':i,'pass':repeat,'domain':domain,'status':'decode_failed'})
    print(json.dumps({'strictLoad':True,'loadMs':load_ms,'rows':rows},allow_nan=False,separators=(',',':')))
if __name__=='__main__':
    try:run(pathlib.Path(sys.argv[1]),preflight=len(sys.argv)==3 and sys.argv[2]=='preflight')
    except (ValueError,OSError,RuntimeError,KeyError) as e:
        allowed={'network','root','runtime','accelerator','strict_schema','metadata','header_size','size','tensor_type','tensor_shape','tensor_length','head','ids'}
        print(json.dumps({'status':str(e) if type(e) is ValueError and str(e) in allowed else 'native_preflight_failed'}));sys.exit(2)
