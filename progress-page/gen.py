import sys, json, random, io, math
sys.path.insert(0, '/home/user/photo-management/tools')
import numpy as np
from PIL import Image
import make_shoot as ms
S = '/tmp/claude-0/s/086213322344/scratchpad'
rng, noise = random.Random(3), np.random.default_rng(3)
eagle = Image.open(S+'/page/src/eagle.png').convert('RGB').crop((210, 330, 1740, 1350))
port = Image.open(S+'/src-img/astronaut.png').convert('RGB').crop((50, 0, 420, 462))
tet = Image.open(S+'/src-img/tetons.png').convert('RGB').crop((0, 60, 1790, 1253))
marble = Image.open(S+'/src-img/marble.png').convert('RGB')
rocket = Image.open(S+'/src-img/rocket.jpg').convert('RGB')
marks = [(202.3,100.3),(246.7,103),(223.3,123.3),(205,141.7),(243.3,142.7)]; box = (180, 67, 272, 178); off = (50, 0)
L = dict
stacks = [
 L(name='eagle', src=eagle, aim=(0,-.05), zoom=1.0, no=412, edge=2048, ev0=0.2, faces=False, looks=[L(blur=6.5),L(shake=20,angle=.35),L(blur=2.3),L(),L(ev=-2.2),L(blur=4.6)]),
 L(name='rocket', src=rocket, aim=(0,-.1), zoom=.95, no=418, edge=1024, ev0=0, faces=False, looks=[L()]),
 L(name='portrait', src=port, aim=(0,-.42), zoom=.95, no=419, edge=1024, ev0=0, faces=True, looks=[L(blur=9),L(),L(shake=26,angle=1.2),L(ev=1.9)]),
 L(name='river', src=tet, aim=(0,0), zoom=1.05, no=423, edge=2048, ev0=0.3, faces=False, looks=[L(),L(),L(),L()]),
 L(name='bracket', src=marble, aim=(0,0), zoom=.87, no=427, edge=2048, ev0=0, faces=False, looks=[L(ev=0),L(ev=-2),L(ev=2)], bias=[0,-6,6]),
]
for st in stacks:
    out = []
    for i, l in enumerate(st['looks']):
        still = st['name'] in ('bracket','rocket')
        j = 0 if still else .035
        look = dict(dx=st['aim'][0]+rng.uniform(-j,j), dy=max(-.5, st['aim'][1]+rng.uniform(-j,j)), zoom=st['zoom'], blur=0., shake=0., angle=0., ev=0.); look.update(l)
        look['ev'] += st['ev0']
        img = ms.frame(st['src'], rng, noise, st['edge'], look)
        buf = io.BytesIO(); img.save(buf, 'JPEG', quality=92); img = Image.open(buf).convert('RGB')
        name = f"DSC_{st['no']+i:04d}"
        raw = f"{S}/page/raw/{name}.rgb"; open(raw,'wb').write(img.tobytes())
        w, h = st['src'].size; keep = .86/look['zoom']; cw, ch = w*keep, h*keep; x, y = (w-cw)*(.5+look['dx']), (h-ch)*(.5+look['dy'])
        fx = lambda p: ((p[0]-off[0]-x)/cw, (p[1]-off[1]-y)/ch)
        faces = []
        if st['faces']:
            a, b = fx(box[:2]), fx(box[2:]); faces = [dict(rect=[*a, *b], marks=[fx(m) for m in marks])]
        out.append(dict(name=name, raw=raw, w=img.width, h=img.height, faces=faces, bias=st.get('bias', [None]*9)[i]))
        big = img.copy(); big.thumbnail((1240, 1240)); big.save(f'{S}/page/site/f/{name}.jpg', quality=80, optimize=True)
        th = img.copy(); th.thumbnail((300, 300)); th.save(f'{S}/page/site/t/{name}.jpg', quality=78, optimize=True)
        if faces:
            r = faces[0]['rect']; cx, cy, hw = (r[0]+r[2])/2*img.width, (r[1]+r[3])/2*img.height, .62*(r[3]-r[1])*img.height
            img.crop((int(cx-hw), int(cy-hw), int(cx+hw), int(cy+hw))).resize((168,168)).save(f'{S}/page/site/t/{name}-face.jpg', quality=82)
    json.dump(dict(name=st['name'], frames=out), open(f"{S}/page/raw/{st['name']}.json",'w'))
