import json, datetime, re
V={}
for l in open('verdicts.jsonl'): d=json.loads(l); V[d['stack']]=d
info={'eagle':('Eagle on its perch','14:02'),'rocket':('Rocket at dusk','14:09'),'portrait':('Portrait','14:31'),'river':('Mountains and river','15:10'),'bracket':('Earth, three exposures','15:26')}
stops=[]
for k,(what,t) in info.items():
    ids=[f['name'] for f in json.load(open(f'raw/{k}.json'))['frames']]; v=V[k]
    fr=[dict(id=i,standing=round(f['standing'],2) if f['standing'] is not None else None,word=f['word'],note=f['note'],focus=f['focus'],motion=f['motion'],light=f['light'],faces=f['faces']) for i,f in zip(ids,v['frames'])]
    if v['best'] is None and len(fr)>1:
        for f in fr:
            if f['word']=='Tied': f['word']=v['reason']
    stops.append(dict(what=what,time=t,best=v['best'],reason=v['reason'],frames=fr))
byId={f['id']:f"Frame {i+1}" if len(s['frames'])>1 else 'Photo' for s in stops for i,f in enumerate(s['frames'])}
stages=[
 dict(name='Foundations',state='Being built now',o=0,items=[
  ['Culling logic','Bursts, brackets and re-shoots found; keep one, reject the rest; undo. Written, in testing.'],
  ['Photo measuring','Focus, shake, light and faces, compared within a burst. Written, in testing.'],
  ['Storage','Compressed, saves only what changed, earlier states to go back to. Written, in testing.'],
  ['Search and lists','Instant sorting and filtering of a million photos. Running, being tidied.'],
  ['Previews','Thumbnails packed into a few files instead of millions. Written, in testing.'],
  ['Adding whole drives','Photos usable while the drive is still being read. Written, not yet tested.'],
  ['Name, icon, settings','The app is Teststrip everywhere. Written, not yet tested.']]),
 dict(name='Engine',state='Next, plan written',o=.62,items=[
  ['Culling commands','Everything the keys do, also from the command line.'],
  ['Background reading','Measures the stack in front of you first, then the rest.'],
  ['Archive safety','Drives, damage checks, duplicates, cleanup with a way back.'],
  ['Your old library','Imports the Swift app’s picks, stars, labels and people.']]),
 dict(name='Interface',state='After that, plan written',o=.8,items=[
  ['Cull view','The screen above, for real, with side-by-side and a zoom that steps from face to face.'],
  ['Review board and backlog','Many stacks on a page; every unculled day on a calendar.'],
  ['Grid','Scrolling a million photos at their true shapes, with a time rail.'],
  ['Archive views','Drives, health, storage, duplicates and cleanup.']]),
 dict(name='Proof',state='Last',o=.91,items=[
  ['Hostile review','Fresh reviewers try to break each part and fix what they find.'],
  ['Million-photo runs','The same measurements again, on the finished app.'],
  ['Documentation','A guide with real screenshots, and the pull request ready to merge.']])]
nums=[
 ['Show all photos by capture date',1017,'1,017 ms',5.5,'6 ms',60,'60 ms'],
 ['Flag a photo and update the list',319,'319 ms',1.9,'2 ms',5,'5 ms'],
 ['Open the library',20.4,'20.4 s',None,'',4,'4 s'],
 ['Save after culling',9.7,'9.7 s',None,'',.5,'0.5 s'],
 ['Catalog space on disk, per photo',3494,'3,494 bytes',None,'',500,'500 bytes']]
h=open('page.html').read()
h=h.replace('/*DATA*/',json.dumps(dict(stops=stops,byId=byId,stages=stages,nums=nums),ensure_ascii=False,separators=(',',':')).replace('</','<\\/'))
now=datetime.datetime.now(datetime.timezone.utc)
h=re.sub(r'(<span id="asof">)[^<]*',lambda m:m[1]+f"{now.day} {now:%B %Y, %H:%M} UTC",h)
open('site/index.html','w').write(h)
