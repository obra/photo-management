"""Offline source-only candidate harness for future isolated CI — NOT run on a model here.
Inputs must be owner/reviewer-approved staged official Google directory at exact
revision 75de2d55ec2d0b4efc50b3e9ad70dba96a7b2fa2. No downloads.
Run reference then two independent export processes; validate exports in separate
processes before any runtime downstream. No model or tensor uploads.
"""
from pathlib import Path
import argparse,json,math,stat,struct,os,shutil,time
import numpy as np
from PIL import Image
REVISION='75de2d55ec2d0b4efc50b3e9ad70dba96a7b2fa2'
REPO='google/siglip2-base-patch16-224'
FILES={'model.safetensors':1_600_000_000,'config.json':16_384,'preprocessor_config.json':16_384,'tokenizer.json':36_000_000,'tokenizer.model':4_500_000,'tokenizer_config.json':100_000,'special_tokens_map.json':16_384}
# Source media are authored numerical test patterns; no person, photos or dataset.
TEXTS=['a picture of a red square','A Picture Of A Red Square','blue and green stripes','黄色い四角','緑色の縞模様','café  café','  café\tblue\nred  ','a cat beside a red chair','雪の上の黄色い車','a dog 🐾','é and e\u0301','hello '*100,'']
EXPECTED_CONFIG={"initializer_factor":1.0,"model_type":"siglip","text_config":{"model_type":"siglip_text_model","vocab_size":256000},"transformers_version":"4.49.0.dev0","vision_config":{"model_type":"siglip_vision_model"}}
EXPECTED_PREP={"do_convert_rgb":None,"do_resize":True,"size":{"height":224,"width":224},"resample":2,"do_rescale":True,"rescale_factor":1/255,"do_normalize":True,"image_mean":[.5,.5,.5],"image_std":[.5,.5,.5],"image_processor_type":"SiglipImageProcessor"}
EXPECTED_TOK={"tokenizer_class":"GemmaTokenizer","add_eos_token":True,"add_bos_token":False,"do_lower_case":True,"model_input_names":["input_ids"],"padding_side":"right","model_max_length":1000000000000000019884624838656}
# Publisher's Gemma metadata happens to include this inert, unrelated chat template.
# JSON decodes its three newline escapes to literal LF characters.
# It is never passed to the runtime tokenizer, parsed as Jinja, or executed.
PUBLISHED_CHAT_TEMPLATE = """{{ bos_token }}{% if messages[0]['role'] == 'system' %}{{ raise_exception('System role not supported') }}{% endif %}{% for message in messages %}{% if (message['role'] == 'user') != (loop.index0 % 2 == 0) %}{{ raise_exception('Conversation roles must alternate user/assistant/user/assistant/...') }}{% endif %}{% if (message['role'] == 'assistant') %}{% set role = 'model' %}{% else %}{% set role = message['role'] %}{% endif %}{{ '<start_of_turn>' + role + '\n' + message['content'] | trim + '<end_of_turn>\n' }}{% endfor %}{% if add_generation_prompt %}{{'<start_of_turn>model\n'}}{% endif %}"""
def tokenizer_kwargs(src):
 # Explicit allowlist: no downloaded config kwargs or template are consumed.
 # GemmaTokenizerFast accepts do_lower_case metadata as a kwarg but does not
 # implement native lowercasing. Preserve the exact pinned backend behavior.
 return dict(tokenizer_file=str(src/'tokenizer.json'),vocab_file=str(src/'tokenizer.model'),
             add_bos_token=False,add_eos_token=True,do_lower_case=True,padding_side='right',
             model_input_names=['input_ids'],model_max_length=EXPECTED_TOK['model_max_length'],
             additional_special_tokens=['<start_of_turn>','<end_of_turn>'],
             unk_token='<unk>',bos_token='<bos>',eos_token='<eos>',pad_token='<pad>',
             clean_up_tokenization_spaces=False)
def phase(name):
 print('reference_phase '+name,flush=True)
def validate_configs(cfg,prep,tok):
 if cfg!=EXPECTED_CONFIG:raise ValueError('unexpected sparse model config')
 if any(key not in prep or prep[key]!=value for key,value in EXPECTED_PREP.items()):raise ValueError('unexpected image preprocessor')
 if set(prep)-set(EXPECTED_PREP)-{'processor_class'} or prep.get('processor_class','SiglipProcessor')!='SiglipProcessor':raise ValueError('unexpected processor fields')
 if any(key not in tok or tok[key]!=value for key,value in EXPECTED_TOK.items()):raise ValueError('unexpected tokenizer config')
 if tok.get('chat_template') not in (None,PUBLISHED_CHAT_TEMPLATE) or any(tok.get(k) is not None for k in {'auto_map','chat_template_file','tokenizer_file','vocab_file','merges_file'}):raise ValueError('unsupported tokenizer code/path/template')
def validate_inventory(observed,expected):
 if observed!=expected:raise ValueError('exact built-in model state_dict inventory mismatch')
def no_duplicates(pairs):
 d={}
 for k,v in pairs:
  if k in d:raise ValueError('duplicate JSON key')
  d[k]=v
 return d
def parse_json(path):
 with path.open('rb') as f:return json.load(f,object_pairs_hook=no_duplicates)
def staged_files(src):
 phase('preflight_files')
 if not stat.S_ISDIR(src.lstat().st_mode):raise ValueError('approved local real directory required')
 # Reject any repo code, extra files, nested directories, or symlinks in narrowly staged input.
 if set(p.name for p in src.iterdir())!=set(FILES):raise ValueError('stage only the exact seven public filenames')
 sizes={}
 for name,cap in FILES.items():
  p=src/name;s=p.lstat()
  if not stat.S_ISREG(s.st_mode) or s.st_nlink!=1 or not 0<s.st_size<=cap:raise ValueError('regular file size bound '+name)
  sizes[name]=s.st_size
 phase('preflight_config')
 cfg=parse_json(src/'config.json')
 prep=parse_json(src/'preprocessor_config.json')
 tok=parse_json(src/'tokenizer_config.json')
 validate_configs(cfg,prep,tok)
 phase('preflight_specials')
 specials=parse_json(src/'special_tokens_map.json')
 if set(specials)!={'pad_token','eos_token','bos_token','unk_token','additional_special_tokens'} or specials['additional_special_tokens']!=['<start_of_turn>','<end_of_turn>']:raise ValueError('unexpected special token map')
 for k,name in [('pad_token','<pad>'),('eos_token','<eos>'),('bos_token','<bos>'),('unk_token','<unk>')]:
  if specials[k]!={'content':name,'lstrip':False,'normalized':False,'rstrip':False,'single_word':False}:raise ValueError('unexpected special token definition')
 # Data-only safetensors metadata check prior to model construction; no tensor content reading here.
 phase('preflight_tensor_header')
 p=src/'model.safetensors'
 with p.open('rb') as f:
  h=struct.unpack('<Q',f.read(8))[0]
  if not 0<h<=4*1024**2 or h+8>=sizes[p.name]:raise ValueError('safetensors header bound')
  ts=json.loads(f.read(h),object_pairs_hook=no_duplicates)
 phase('preflight_tensor_schema')
 ranges=[];shapes={}
 for name,entry in ts.items():
  if name=='__metadata__':
   if not isinstance(entry,dict) or len(entry)>32 or any(not isinstance(k,str) or not isinstance(v,str) or len(k)>256 or len(v)>4096 for k,v in entry.items()):raise ValueError('invalid metadata')
   continue
  if not isinstance(name,str) or len(name)>256 or not isinstance(entry,dict) or set(entry)!={'dtype','shape','data_offsets'}:raise ValueError('tensor metadata')
  if entry['dtype']!='F32' or not isinstance(entry['shape'],list) or len(entry['shape'])>8 or any(type(d)!=int or d<=0 or d>256000 for d in entry['shape']) or math.prod(entry['shape'])>200_000_000:raise ValueError('unexpected tensor dtype or shape '+name)
  off=entry['data_offsets']
  if not isinstance(off,list) or len(off)!=2 or any(type(d)!=int for d in off):raise ValueError('offset schema')
  a,b=off
  if not 0<=a<b<=sizes[p.name]-8-h or b-a!=4*math.prod(entry['shape']):raise ValueError('tensor bounds '+name)
  shapes[name]=entry['shape'];ranges.append((a,b))
 phase('preflight_tensor_count')
 if len(shapes)!=408:raise ValueError('tensor count cap')
 # No overlapping/gapped ranges; scalar shape [] yields 1 element.
 phase('preflight_tensor_ranges')
 pos=0
 for a,b in sorted(ranges):
  if a!=pos:raise ValueError('overlapping/gapped tensor bytes')
  pos=b
 if pos!=sizes[p.name]-8-h:raise ValueError('unclaimed bytes')
 phase('preflight_tensor_anchors')
 if 'text_model.embeddings.token_embedding.weight' not in ts or ts['text_model.embeddings.token_embedding.weight']['shape']!=[256000,768]:raise ValueError('wrong SigLIP2 text embedding table')
 if 'vision_model.embeddings.patch_embedding.weight' not in ts or ts['vision_model.embeddings.patch_embedding.weight']['shape']!=[768,3,16,16]:raise ValueError('wrong SigLIP2 vision patches')
 return {'repo':REPO,'revision':REVISION,'sizes_bytes':sizes,'tensor_count':len(shapes),'tensor_header_bytes':h,'source_type':'staged approved local data; origin must be established by runner receipt, not this check'},shapes
def image_patterns():
 items=[]
 for i,(w,h) in enumerate([(224,224),(31,97),(97,31),(1,17),(257,173),(640,120),(181,299),(224,224)]):
  yy,xx=np.mgrid[0:h,0:w]
  a=np.stack(((xx*7+yy*3+i*41)%256,(xx*2+yy*11+i*73)%256,((xx//3+yy//4)%2)*255),axis=-1).astype(np.uint8)
  if i==0:a[:]=[255,0,0]
  if i==7:a[:]=[0,127,255]
  items.append(Image.fromarray(a,'RGB'))
 return items
def model_inputs(src):
 # This guard is not a sandbox: enforce no-network at runner process/OS separately.
 os.environ['HF_HUB_OFFLINE']='1';os.environ['TRANSFORMERS_OFFLINE']='1';os.environ['HF_DATASETS_OFFLINE']='1';os.environ['TOKENIZERS_PARALLELISM']='false'
 phase('imports')
 import torch,transformers,tokenizers,PIL
 from transformers import SiglipConfig,SiglipModel,SiglipImageProcessor,SiglipProcessor,GemmaTokenizerFast
 if transformers.__version__!='4.50.3':raise ValueError('reference source version mismatch')
 torch.set_num_threads(2);torch.set_num_interop_threads(1)
 phase('preflight')
 manifest,observed=staged_files(src)
 phase('architecture')
 c=SiglipConfig.from_dict(EXPECTED_CONFIG)
 for t in [c.text_config,c.vision_config]:
  if (t.hidden_size,t.intermediate_size,t.num_hidden_layers,t.num_attention_heads,t.hidden_act,t.layer_norm_eps,t.attention_dropout)!=(768,3072,12,12,'gelu_pytorch_tanh',1e-6,0.0):raise ValueError('architecture defaults disagree')
 if (c.text_config.vocab_size,c.text_config.max_position_embeddings,c.text_config.projection_size,c.vision_config.image_size,c.vision_config.patch_size,c.vision_config.num_channels)!=(256000,64,768,224,16,3):raise ValueError('unexpected fixed-shape model config')
 # Allocation-free independent built-in architecture establishes exact key/shape inventory before real model allocation.
 with torch.device('meta'):
  skeleton=SiglipModel(c)
 expected={k:list(v.shape) for k,v in skeleton.state_dict().items()}
 validate_inventory(observed,expected)
 del skeleton
 manifest['expanded_text_config']=c.text_config.to_dict();manifest['expanded_vision_config']=c.vision_config.to_dict()
 # Explicit built-in slow PIL image and fast Gemma tokenizer; no dynamic Auto class or template.
 phase('processor')
 ip=SiglipImageProcessor.from_pretrained(str(src),local_files_only=True)
 tokenizer=GemmaTokenizerFast(**tokenizer_kwargs(src))
 processor=SiglipProcessor(image_processor=ip,tokenizer=tokenizer)
 if type(processor) is not SiglipProcessor or type(processor.image_processor) is not SiglipImageProcessor or type(processor.tokenizer) is not GemmaTokenizerFast:raise ValueError('processor class mismatch')
 actual_ids={k:getattr(tokenizer,k,None) for k in ['pad_token_id','eos_token_id','bos_token_id','unk_token_id']}
 if actual_ids!={'pad_token_id':0,'eos_token_id':1,'bos_token_id':2,'unk_token_id':3} or tokenizer.padding_side!='right' or tokenizer.model_input_names!=['input_ids'] or tokenizer.add_bos_token or not tokenizer.add_eos_token or tokenizer.chat_template is not None:raise ValueError('actual tokenizer contract mismatch')
 manifest['official_special_ids']=actual_ids
 manifest['runtime_versions']={'transformers':transformers.__version__,'torch':torch.__version__,'tokenizers':tokenizers.__version__,'pillow':PIL.__version__,'numpy':np.__version__}
 manifest['processor_classes']={'processor':type(processor).__name__,'image':type(ip).__name__,'tokenizer':type(tokenizer).__name__}
 phase('inputs')
 im=processor(images=image_patterns(),return_tensors='pt')
 tx=processor(text=TEXTS,padding='max_length',truncation=True,max_length=64,return_tensors='pt')
 # Confirm actual official path rather than assuming old CLIP or pilot tokenizer.
 if set(im.keys())!={'pixel_values'} or set(tx.keys())!={'input_ids'}:
  raise ValueError('processor emitted additional fields; revise exact static manifest/attention-mask contract before running')
 pixels=im['pixel_values'].cpu().float().contiguous()
 ids=tx['input_ids'].cpu().long().contiguous()
 if tuple(pixels.shape)!=(8,3,224,224) or tuple(ids.shape)!=(len(TEXTS),64):raise ValueError('processor shape mismatch')
 if torch.equal(ids[0],ids[1]):raise ValueError('pinned Gemma case-preserving fixture mismatch')
 if not torch.isfinite(pixels).all() or pixels.min()<-1.000001 or pixels.max()>1.000001 or ids.min()<0 or ids.max()>=256000:raise ValueError('processor numerical bounds')
 phase('weights')
 model,load_info=SiglipModel.from_pretrained(str(src),config=c,local_files_only=True,trust_remote_code=False,use_safetensors=True,attn_implementation='eager',torch_dtype=torch.float32,output_loading_info=True)
 if any(load_info.get(k) for k in ['missing_keys','unexpected_keys','mismatched_keys','error_msgs']):raise ValueError('checkpoint load incomplete')
 model=model.cpu().eval()
 if not isinstance(model,SiglipModel):raise ValueError('not built-in SiglipModel')
 phase('inference')
 return torch,model,pixels,ids,manifest
def reference(src,out):
 start=time.monotonic()
 torch,m,pixels,ids,manifest=model_inputs(src)
 timing={'load_and_prepare_seconds':time.monotonic()-start,'image_infer_ms':[],'text_infer_ms':[]}
 def tower(rows,kind):
  features=[]
  for row in rows:
   start=time.monotonic()
   result=m.get_image_features(pixel_values=row.unsqueeze(0)) if kind=='image' else m.get_text_features(input_ids=row.unsqueeze(0))
   features.append(result.cpu().float().numpy())
   timing[kind+'_infer_ms'].append((time.monotonic()-start)*1000)
  return np.concatenate(features,axis=0)
 with torch.inference_mode():
  im=tower(pixels,'image');tx=tower(ids,'text')
 bundle=dict(pixels=pixels.numpy(),input_ids=ids.numpy(),image_features=im,text_features=tx)
 from paired_gate import validate
 problem=validate(bundle)
 if problem:raise ValueError(problem)
 np.savez(out/'reference.npz',**bundle)
 (out/'reference-metadata.json').write_text(json.dumps({'source':manifest,'text_queries':TEXTS,'timing':timing,'torch_version':torch.__version__,'platform':os.uname().machine,'status':'reference raw pooled vectors; private authored fixtures'},indent=2))
def export(src,out,kind):
 torch,m,pixels,ids,manifest=model_inputs(src)
 class ImageTower(torch.nn.Module):
  def __init__(self,model):
   super().__init__();self.model=model.vision_model
  def forward(self,pixel_values):
   return self.model(pixel_values=pixel_values,return_dict=False)[1]
 class TextTower(torch.nn.Module):
  def __init__(self,model):
   super().__init__();self.model=model.text_model
  def forward(self,input_ids):
   return self.model(input_ids=input_ids,return_dict=False)[1]
 name,mod,inp=('pixel_values',ImageTower(m),pixels[:1]) if kind=='image' else ('input_ids',TextTower(m),ids[:1])
 mod.eval()
 # Do not retain reference's other tower in exporter.
 del m
 if shutil.disk_usage(out).free<3*1024**3:raise RuntimeError('insufficient scratch for temporary static export')
 with torch.no_grad():
  torch.onnx.export(mod,(inp,),str(out/(kind+'.onnx')),input_names=[name],output_names=['embedding'],opset_version=17,dynamic_axes=None,do_constant_folding=True,dynamo=False,external_data=False)
 print('exported static candidate; MUST separately check graph and compare same tensors to reference')
if __name__=='__main__':
 p=argparse.ArgumentParser();p.add_argument('--revision',required=True,choices=[REVISION]);p.add_argument('--source-dir',required=True,type=Path);p.add_argument('--scratch',required=True,type=Path);p.add_argument('mode',choices=['reference','image','text'])
 a=p.parse_args()
 if not a.scratch.is_dir() or shutil.disk_usage(a.scratch).free<3*1024**3:raise SystemExit('scratch capacity guard')
 if a.mode=='reference':reference(a.source_dir,a.scratch)
 else:export(a.source_dir,a.scratch,a.mode)

