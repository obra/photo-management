"""Frozen eight-photo, thirteen-query controlled SigLIP2 quality experiment.
Same paired reference/native runtime on the same RGBs, not catalog search.
Only final scalar JSON leaves the existing offline runner. No model fetching.
"""
from pathlib import Path
import argparse,json,math,os,stat,sys,time
from runner import (REVISION,GIB,host_check,assert_offline,budget,run_stage,
                    numeric_native_log,bounded_json,validate_gate)

# Frozen before inference. Slots map to natural_photos/SOURCES.json.
# Targets are visually inspectable. No metadata/title/location clues.
# Broad prompt q08 deliberately has two acceptable answers. Absence probes
# include two visually plausible conjunctions and one unrelated scene.
QUERIES=(
 ("a tiny sail far away in still gray-blue water", (0,), (1,3)),
 ("a sailing boat in warm evening light with birds overhead", (1,), (0,3)),
 ("a sunny tree-lined sidewalk with parked cars", (2,), (6,5)),
 ("a coastal city viewed from above with cruise ships in the harbor", (3,), (1,4)),
 ("passenger airplanes parked next to airport gates", (4,), (3,6)),
 ("several overlapping bicycles by a flowering bush", (5,), (2,6)),
 ("a red single-decker city bus beside a stone building", (6,), (2,5)),
 ("a lamb and sheep grazing beside a shallow river", (7,), ()),
 ("a sailboat on the water", (0,1), (3,)),
 ("a street scene with yellow road markings and stone steps", (6,), (2,)),
 ("a red double-decker bus on a snowy street", (), (6,2)),
 ("a sailboat on a lake surrounded by snow-covered mountains", (), (0,1)),
 ("a birthday cake with lit candles on a table", (), ()),
)
SCORE_FLOORS=(.05,.10,.15,.20,.25,.30)
MARGIN_FLOORS=(0.,.01,.03)
SLOTS=tuple(range(8))
SCOPE='natural-photo-eight-fixture-native-reference-research-only'

def metrics(scores):
    if len(scores)!=len(QUERIES) or any(len(row)!=8 for row in scores):
        raise ValueError('complete score matrix required')
    if any(type(v) not in (float,int) or not math.isfinite(v) or not -1.000001<=v<=1.000001 for row in scores for v in row):
        raise ValueError('score bounds')
    rows=[]
    for i,(query,targets,hard) in enumerate(QUERIES):
        row=scores[i]
        rank=sorted(SLOTS,key=lambda j:(-row[j],j))
        first=next((k+1 for k,j in enumerate(rank) if j in targets),None)
        rows.append(dict(query_id=i,targets=list(targets),hard_negatives=list(hard),rank=rank,
                         top_score=row[rank[0]],top_margin=row[rank[0]]-row[rank[1]],
                         first_relevant_rank=first,
                         hard_negative_above_all_targets=bool(targets and hard and max(row[j] for j in hard)>=max(row[j] for j in targets))))
    pos=[r for r in rows if r['targets']]
    absent=[r for r in rows if not r['targets']]
    sweeps=[]
    for score in SCORE_FLOORS:
        for margin in MARGIN_FLOORS:
            accepted=[r for r in rows if r['top_score']>=score and r['top_margin']>=margin]
            correct=sum(bool(r['targets']) and r['rank'][0] in r['targets'] for r in accepted)
            wrong_positive=sum(bool(r['targets']) and r['rank'][0] not in r['targets'] for r in accepted)
            false_absent=sum(not r['targets'] for r in accepted)
            sweeps.append(dict(score_floor=score,margin_floor=margin,accepted=len(accepted),correct_positive=correct,
                wrong_positive=wrong_positive,false_absence_accepts=false_absent,abstained_absence=len(absent)-false_absent,
                abstained_positive=len(pos)-correct-wrong_positive))
    return dict(positive_queries=len(pos),absence_queries=len(absent),
                top1=sum(r['first_relevant_rank']==1 for r in pos),
                top3=sum(r['first_relevant_rank']<=3 for r in pos),
                mrr=sum(1/r['first_relevant_rank'] for r in pos)/len(pos),
                hard_negative_errors=sum(r['hard_negative_above_all_targets'] for r in pos),
                hard_negative_queries=sum(bool(r['hard_negatives']) for r in pos),
                by_query=rows,abstention_operating_points=sweeps)

def reference(work):
    import numpy as np
    from PIL import Image
    from transformers import SiglipImageProcessor,GemmaTokenizerFast
    from reference_offline import model_inputs,tokenizer_kwargs
    assert_offline('linux-x86_64')
    folder=Path(__file__).resolve().parent/'natural_photos'
    manifest=bounded_json(folder/'SOURCES.json')
    if len(manifest)!=8 or [m['file'] for m in manifest]!=[f'{i:02}.jpg' for i in SLOTS]:
        raise ValueError('exact natural fixture inventory')
    fixtures=work/'natural-fixtures';fixtures.mkdir(mode=0o700)
    images=[]
    for i,m in enumerate(manifest):
        p=folder/m['file'];s=p.lstat()
        if not stat.S_ISREG(s.st_mode) or not 0<s.st_size<=400_000 or m['license'] not in ('CC0','PD-self'):
            raise ValueError('natural fixture bound')
        with Image.open(p) as im:
            if im.format!='JPEG' or list(im.size)!=m['derivative_size'] or max(im.size)>768:
                raise ValueError('natural fixture geometry')
            images.append(im.convert('RGB'))
        (fixtures/f'raw-{i:02}.rgb').write_bytes(np.asarray(images[-1],dtype=np.uint8).tobytes())
    texts=[q[0] for q in QUERIES]
    (fixtures/'fixture.json').write_text(json.dumps({'sizes':[list(im.size) for im in images],'texts':texts}))
    src=work/'source';start=time.monotonic()
    torch,model,_,_,_=model_inputs(src)
    ip=SiglipImageProcessor.from_pretrained(str(src),local_files_only=True)
    tok=GemmaTokenizerFast(**tokenizer_kwargs(src))
    pixels=ip(images=images,return_tensors='pt')['pixel_values'].cpu().float().contiguous()
    ids=tok(texts,padding='max_length',truncation=True,max_length=64,return_tensors='pt')['input_ids'].cpu().long().contiguous()
    timing={'load_prepare_seconds':time.monotonic()-start,'image_ms':[],'text_ms':[]}
    def rows(items,tower):
        out=[]
        for item in items:
            at=time.monotonic()
            v=model.get_image_features(pixel_values=item.unsqueeze(0)) if tower=='image' else model.get_text_features(input_ids=item.unsqueeze(0))
            out.append(v.cpu().float().numpy())
            timing[tower+'_ms'].append((time.monotonic()-at)*1000)
        return np.concatenate(out,axis=0)
    with torch.inference_mode():
        im=rows(pixels,'image');tx=rows(ids,'text')
    data=dict(pixels=pixels.numpy(),input_ids=ids.numpy(),image_features=im,text_features=tx)
    from paired_gate import validate
    if validate(data) or im.shape!=(8,768) or tx.shape!=(13,768):
        raise ValueError('natural reference numerical shape')
    with (work/'natural-reference.npz').open('xb') as f:np.savez(f,**data)
    with (work/'natural-reference-timing.json').open('x') as f:json.dump(timing,f,allow_nan=False)

def assemble(work):
    import numpy as np
    from paired_gate import compare,normalized
    with np.load(work/'natural-reference.npz',allow_pickle=False) as ref:
        a={k:ref[k] for k in ref.files}
    im,tx=work/'natural-image',work/'natural-text'
    def read(path,dtype,count):
        s=path.lstat()
        if not stat.S_ISREG(s.st_mode) or s.st_size!=np.dtype(dtype).itemsize*count:
            raise ValueError('native exact output bound')
        return np.fromfile(path,dtype=dtype)
    b=dict(pixels=np.stack([read(im/f'image-{i:02}.f32le','<f4',3*224*224).reshape(3,224,224) for i in SLOTS]),
        input_ids=np.stack([read(tx/f'text-{i:02}.u32le','<u4',64).astype(np.int64) for i in range(13)]),
        image_features=np.stack([read(im/f'feature-{i:02}.f32le','<f4',768) for i in SLOTS]),
        text_features=np.stack([read(tx/f'feature-{i:02}.f32le','<f4',768) for i in range(13)]))
    parity=compare(a,b)
    def score(x):
        return (normalized(x['text_features'])@normalized(x['image_features']).T).tolist()
    report=dict(parity=parity,reference=metrics(score(a)),native=metrics(score(b)))
    with (work/'natural-scalar-analysis.json').open('x') as f:json.dump(report,f,allow_nan=False)

def supervise(work,binary,paired_report,dest):
    assert_offline('linux-x86_64');host_check(work,'linux-x86_64')
    prior=bounded_json(paired_report)
    if prior.get('qualification_only') is not True or prior.get('status')!='passed' or prior.get('stage')!='paired_offline' or prior.get('source_revision')!=REVISION:
        raise ValueError('same-run paired proof required')
    for gate in ('gate-prepared','gate-native'):validate_gate(prior[gate],require_success=True)
    if not binary.is_file() or dest.exists():raise ValueError('native witness or new report required')
    os.environ.update(TESTSTRIP_SEMANTIC_QUALIFICATION_ONLY=REVISION,
        HF_HUB_OFFLINE='1',TRANSFORMERS_OFFLINE='1',HF_DATASETS_OFFLINE='1',TOKENIZERS_PARALLELISM='false',
        HF_HUB_DISABLE_TELEMETRY='1',RAYON_NUM_THREADS='2',OMP_NUM_THREADS='2',OPENBLAS_NUM_THREADS='1')
    py=sys.executable;script=str(Path(__file__).resolve())
    source=work/'source';fixture=work/'natural-fixtures'
    report=dict(schema=1,scope=SCOPE,source_revision=REVISION,platform='linux-x86_64',status='incomplete',
        fixture_count=8,query_count=13,stages=[],paired_source_qualification=True)
    stages=[
        ('natural-reference',[py,script,'reference','--work',str(work)],budget('linux-x86_64'),900),
        ('natural-image',[str(binary),'image','native',str(source),str(fixture),str(work/'natural-image'),str(2*GIB)],2*GIB,180),
        ('natural-text',[str(binary),'text','native',str(source),str(fixture),str(work/'natural-text'),str(2*GIB)],2*GIB,180),
        ('natural-analysis',[py,script,'assemble','--work',str(work)],2*GIB,60),
    ]
    try:
        for name,cmd,rss,seconds in stages:
            r=run_stage(name,cmd,work,rss,seconds);report['stages'].append(r)
            if r['status']!='passed':return False
            if name in ('natural-image','natural-text'):
                r['native_timing']=numeric_native_log(work/(name+'.log'),name.split('-')[-1])
        report['reference_timing']=bounded_json(work/'natural-reference-timing.json')
        report.update(bounded_json(work/'natural-scalar-analysis.json'))
        report['status']='complete' if report['parity']['pass'] else 'numerical_parity_failed'
        return report['parity']['pass']
    finally:
        # Report contains only known fixture slot numbers, scalar findings,
        # and fixed scope/status labels. No source paths, RGBs or vectors.
        raw=json.dumps(report,indent=2,allow_nan=False).encode()
        if len(raw)>64*1024:raise ValueError('scalar report bound')
        fd=os.open(dest,os.O_WRONLY|os.O_CREAT|os.O_EXCL|os.O_NOFOLLOW,0o600)
        with os.fdopen(fd,'wb') as f:f.write(raw)

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode',choices=['reference','assemble','supervise'])
    parser.add_argument('--work',required=True,type=Path)
    parser.add_argument('--binary',type=Path)
    parser.add_argument('--paired-report',type=Path)
    parser.add_argument('--report',type=Path)
    a=parser.parse_args()
    try:
        if not a.work.is_absolute():raise ValueError('absolute private work required')
        assert_offline('linux-x86_64')
        if a.mode=='reference':reference(a.work);return 0
        if a.mode=='assemble':assemble(a.work);return 0
        if not all(p and p.is_absolute() for p in (a.binary,a.paired_report,a.report)):
            raise ValueError('explicit absolute supervisor inputs')
        return 0 if supervise(a.work,a.binary,a.paired_report,a.report) else 1
    except Exception as e:
        print('natural challenge refused:',type(e).__name__,flush=True)
        return 1
if __name__=='__main__':raise SystemExit(main())
