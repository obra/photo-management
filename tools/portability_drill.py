#!/usr/bin/env python3
"""Disposable catalog backup, offline restore, relink and XMP semantics drill.

Uses only authored JPEG fixtures in a freshly-created output directory.
Requires Pillow and a supplied native Teststrip CLI; no network.
"""
from pathlib import Path
import argparse, json, subprocess, os
from PIL import Image, ImageDraw
parser=argparse.ArgumentParser(description=__doc__)
parser.add_argument("--cli",required=True,type=Path)
parser.add_argument("--out",required=True,type=Path,help="new, disposable output directory")
args=parser.parse_args()
cli=args.cli.resolve(strict=True)
work=args.out.resolve()
work.mkdir(exist_ok=False,parents=True)
for folder in ('source','before','restored','profiles','backup'): (work/folder).mkdir()
def profile(name):
    h=work/'profiles'/name
    for d in ('home','config','cache','data','tmp'): (h/d).mkdir(parents=True)
    env={k:v for k,v in os.environ.items() if not k.startswith(('LIGHTCRAFT_','TESTSTRIP_','XDG_','LC_'))}
    env.update(HOME=str(h/'home'),XDG_CONFIG_HOME=str(h/'config'),XDG_CACHE_HOME=str(h/'cache'),XDG_DATA_HOME=str(h/'data'),TESTSTRIP_CONFIG_DIR=str(h/'config'),TMPDIR=str(h/'tmp'),LIGHTCRAFT_GPU='0')
    return env
before=profile('before'); fresh=profile('fresh')
def run(label,lib,env,steps):
    f=work/(label+'.jsonl')
    f.write_text(''.join(json.dumps({'command':c,'params':d},ensure_ascii=False)+'\n' for c,d in steps))
    q=subprocess.run([str(cli),'run','--library',str(lib),'--script',str(f)],env=env,text=True,capture_output=True,timeout=120)
    (work/(label+'.stdout')).write_text(q.stdout); (work/(label+'.stderr')).write_text(q.stderr)
    lines=[json.loads(l) for l in q.stdout.splitlines()]
    errors=[r.get('error') for r in lines if not r.get('ok')]
    print(label,q.returncode,errors,flush=True)
    assert q.returncode==0 and len(lines)==len(steps) and not errors, (label,q.returncode,errors)
    return lines
def get(rows,i=0): 
    assert rows[i]['ok'],rows[i]
    return rows[i]['result']
a=work/'source'/'alpha.jpg'; b=work/'source'/'beta.jpg'
for idx,path in enumerate((a,b)):
    im=Image.new('RGB',(320,240),[(100,180,200),(70,20,180)][idx]); ImageDraw.Draw(im).rectangle((30,40+idx*30,100,130),fill='white'); im.save(path)
truth={'photos':{'alpha.jpg':{'rating':5,'flag':'reject','label':'blue'},'beta.jpg':{'rating':0,'flag':'pick','label':None}},'album':'Unicode – 東京'}
(work/'truth.json').write_text(json.dumps(truth,indent=2,ensure_ascii=False))
bdir=work/'before'; rdir=work/'restored'
r=run('01-import',bdir,before,[('library.xmpPreferences',{'autoWrite':False}),('library.import',{'paths':[str(a),str(b)],'mode':'add'}),('catalog.query',{'filter':{},'limit':10})])
ids={r['fileName']:r['id'] for r in get(r,2)['photos']}
i,j=ids['alpha.jpg'],ids['beta.jpg']
r=run('02-decisions',bdir,before,[('photo.rate',{'ids':[i],'rating':5}),('photo.flag',{'ids':[i],'flag':'reject'}),('photo.label',{'ids':[i],'label':'blue'}),('photo.flag',{'ids':[j],'flag':'pick'}),('photo.setMeta',{'ids':[i],'title':'東京 – alpha','caption':'Café fixture','keywords':['Trips|Japan','Archive'],'gps':[35.7,139.7]}),('photo.virtualCopy',{'ids':[i],'name':'Proof copy'}),('album.create',{'name':truth['album']})])
copy=get(r,5)['ids'][0]; album=get(r,6)['id']
q=[('catalog.query',{'filter':{},'limit':20}),('photo.inspect',{'id':i}),('photo.inspect',{'id':j}),('photo.inspect',{'id':copy}),('catalog.query',{'filter':{'album':album},'limit':20}),('library.pairs',{})]
r=run('03-backup',bdir,before,[('album.addPhotos',{'id':album,'ids':[j,i,copy]}),('library.pairs',{'on':True}),('develop.set',{'ids':[i],'control':'light.exposure','value':0.75}),('develop.set',{'ids':[copy],'control':'light.exposure','value':-0.5}),*q,('library.backupNow',{'directory':str(work/'backup')}),('library.backups',{'directory':str(work/'backup')})])
for z in r: assert z['ok'],z
point=get(r,-2)['backup']['point']
print('BACKUP',get(r,-2))
(work/'source').rename(work/'relocated')
r=run('04-offline-restore',rdir,fresh,[('catalog.stats',{}),('library.restoreBackup',{'directory':str(work/'backup'),'point':point,'confirm':True}),*q,('library.missing',{})])
print('RESTORE',get(r,1),'MISSING',get(r,-1))
r=run('05-relink',rdir,fresh,[('photo.relink',{'id':i,'path':str(work/'relocated'/'alpha.jpg')}),('photo.inspect',{'id':i}),('photo.inspect',{'id':copy}),('edit.undo',{}),('photo.inspect',{'id':i}),('edit.redo',{}),('photo.inspect',{'id':i}),('photo.relink',{'id':j,'path':str(work/'relocated'/'beta.jpg')}),('library.missing',{})])
for z in r: print(z['command'],z['ok'],str(z.get('result',z.get('error')))[:300])
r=run('06-reopen',rdir,fresh,[*q,('library.missing',{})])
print('FINAL MISSING',get(r,-1))
r=run('07-relink-copy',rdir,fresh,[('photo.relink',{'id':copy,'path':str(work/'relocated'/'alpha.jpg')}),('library.missing',{})])
assert get(r,1)==[]
r=run('08-final-reopen',rdir,fresh,[*q,('library.missing',{})])
assert get(r,-1)==[]
def read(label): return [json.loads(s) for s in (work/(label+'.stdout')).read_text().splitlines()]
ledger=[]
def disposition(name,expected,actual):
    ledger.append({'field':name,'expected':expected,'actual':actual,'disposition':'exact' if expected==actual else 'FAIL'})
for label,offset in [('04-offline-restore',2),('08-final-reopen',0)]:
    rows=read(label); photos={v['id']:v for v in get(rows,offset)['photos']}
    for id,expected in [(i,truth['photos']['alpha.jpg']),(j,truth['photos']['beta.jpg']),(copy,truth['photos']['alpha.jpg'])]:
        for key,val in expected.items(): disposition(f'{label}.{id}.{key}',val,photos[id][key])
    disposition(f'{label}.records',3,len(photos))
    disposition(f'{label}.virtual.copyOf',i,photos[copy]['copyOf'])
    disposition(f'{label}.virtual.copyName','Proof copy',photos[copy]['copyName'])
    for id in (i,copy):
        disposition(f'{label}.{id}.title','東京 – alpha',photos[id]['title'])
        disposition(f'{label}.{id}.keywords',['Trips|Japan','Archive'],photos[id]['keywords'])
    disposition(f'{label}.album.members',sorted([i,j,copy]),sorted(x['id'] for x in get(rows,offset+4)['photos']))
    disposition(f'{label}.pairing',True,get(rows,offset+5)['on'])
    for id,n in [(i,'alpha.jpg'),(j,'beta.jpg'),(copy,'alpha.jpg')]:
        disposition(f'{label}.{id}.path',str(work/('source' if offset else 'relocated')/n),photos[id]['path'])
    disposition(f'{label}.missing',3 if offset else 0,len(get(rows,-1)))
r=read('05-relink')
for ix,expected in [(1,'relocated'),(4,'source'),(6,'relocated')]:
    disposition(f'relink.step{ix}.path',str(work/expected/'alpha.jpg'),get(r,ix)['source']['path'])
disposition('relink.parent_only.copy_still_missing',[copy],[x['id'] for x in get(r,-1)])
(work/'ledger.json').write_text(json.dumps(ledger,indent=2,ensure_ascii=False))
print('LEDGER',len(ledger),sum(x['disposition']=='exact' for x in ledger))
assert all(x['disposition']=='exact' for x in ledger)
for label,offset in [('04-offline-restore',2),('08-final-reopen',0)]:
    rows=read(label)
    for idx,id in [(1,i),(3,copy)]:
        meta=get(rows,offset+idx)['meta']
        disposition(f'{label}.{id}.caption','Café fixture',meta['caption'])
        disposition(f'{label}.{id}.gps',[35.7,139.7],meta['gps'])
        disposition(f'{label}.{id}.exposure',0.75 if id==i else -0.5,get(rows,offset+idx)['develop']['light']['exposure'])
# explicit sidecar write and independent namespace-aware parsing on the relocated beta file.
r=run('09-sidecar',rdir,fresh,[('photo.saveMetadataToFile',{'ids':[j]})])
print('SIDECAR',get(r))
import xml.etree.ElementTree as ET
sidecar=work/'relocated'/'beta.xmp'
root=ET.parse(sidecar).getroot()
values={}
for e in root.iter():
    values.update({k:v for k,v in e.attrib.items() if k.endswith(('}Rating','}good','}pick'))})
    if e.tag.endswith(('}Rating','}good','}pick')): values[e.tag]=e.text
print('XMP semantic fields',values)
nsx='http://ns.adobe.com/xap/1.0/'
nsdm='http://ns.adobe.com/xmp/1.0/DynamicMedia/'
disposition('sidecar.beta.rating','0',values.get('{'+nsx+'}Rating'))
disposition('sidecar.beta.pick','1',values.get('{'+nsdm+'}pick'))
(work/'ledger.json').write_text(json.dumps(ledger,indent=2,ensure_ascii=False))
print('FINAL LEDGER',len(ledger),sum(x['disposition']=='exact' for x in ledger))
assert all(x['disposition']=='exact' for x in ledger)
# Another fresh isolated catalog reads the produced beta packet via explicit command.
third=profile('sidecar-reader')
thirdlib=work/'sidecar-library'; thirdlib.mkdir()
rows=run('10-sidecar-read',thirdlib,third,[('library.xmpPreferences',{'autoWrite':False}),('library.import',{'paths':[str(work/'relocated'/'beta.jpg')],'mode':'add'}),('photo.readMetadataFromFile',{'ids':[1]}),('photo.inspect',{'id':1})])
get(rows,2)
disposition('sidecar.fresh.reader.rating',0,get(rows,3)['rating'])
disposition('sidecar.fresh.reader.flag','pick',get(rows,3)['flag'])
(work/'ledger.json').write_text(json.dumps(ledger,indent=2,ensure_ascii=False))
print('COMPLETE LEDGER',len(ledger),sum(x['disposition']=='exact' for x in ledger))
assert all(x['disposition']=='exact' for x in ledger)
