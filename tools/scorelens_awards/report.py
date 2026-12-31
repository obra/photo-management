"""Strict scalar-only report whitelist; no model or image dependencies."""
import json,sys,math,pathlib,statistics,collections
MAN=pathlib.Path(__file__).with_name('panel.json')
DOMAINS=('tad66k','ava','flickr','koniq','spaq','kadid')
def number(x,low,high):
    return type(x) in (int,float) and math.isfinite(x) and low<=x<=high
def validate(raw,ids):
    if len(raw)>100000:raise ValueError('size')
    doc=json.loads(raw)
    if set(doc)=={'status'} and doc['status'] in ('native_preflight_failed','network','root','runtime','accelerator','strict_schema','metadata','header_size','size','tensor_type','tensor_shape','tensor_length','head','ids'):return doc
    if set(doc)!={'strictLoad','loadMs','rows'} or doc['strictLoad'] is not True or not number(doc['loadMs'],0,600000) or type(doc['rows']) is not list:raise ValueError('header')
    seen=set()
    for r in doc['rows']:
        if type(r) is not dict or set(r)-{'id','pass','domain','status','score','ms'} or not {'id','pass','domain','status'}<=set(r):raise ValueError('schema')
        i,p,o,s=r['id'],r['pass'],r['domain'],r['status']
        if type(i) is not int or type(p) is not int or i not in ids or p not in (1,2) or o not in DOMAINS or (i,p,o) in seen:raise ValueError('key')
        seen.add((i,p,o))
        if s=='ok':
            if not number(r.get('score'),1-1e-6,10+1e-6) or not number(r.get('ms'),0,600000):raise ValueError('value')
        elif s not in ('decode_failed','inference_failed') or 'score' in r or 'ms' in r:raise ValueError('status')
    if seen!={(i,p,o) for i in ids for p in (1,2) for o in DOMAINS}:raise ValueError('coverage')
    return doc
def stat(x):
    a=sorted(x);return {'n':len(a),'median':statistics.median(a) if a else None,'p95':a[math.ceil(.95*len(a))-1] if a else None}
def summary(doc,panel):
    data={(r['id'],r['pass'],r['domain']):r for r in doc['rows'] if r['status']=='ok'}
    groups=collections.defaultdict(dict)
    for a in panel:
        if a['matched']:groups[a['pair']][a['label']]=a
    def tally(v):
        w,t,l=0,0,0;pos=[];neg=[];nima_pos=[];nima_neg=[];nw=nt=nl=0
        for g in groups.values():
            a,b=g['podium'],g['lower_finalist']
            if a['id'] not in v or b['id'] not in v:continue
            x,y=v[a['id']],v[b['id']];n,m=a['nimaScore'],b['nimaScore']
            w+=x>y;t+=x==y;l+=x<y;nw+=n>m;nt+=n==m;nl+=n<m
            pos.append(x);neg.append(y);nima_pos.append(n);nima_neg.append(m)
        def auc(xs,ys):
            return sum((x>y)+.5*(x==y) for x in xs for y in ys)/(len(xs)*len(ys)) if xs and ys else None
        return {'pairs':w+t+l,'wins':w,'ties':t,'losses':l,'auc':auc(pos,neg),'nimaWins':nw,'nimaTies':nt,'nimaLosses':nl,'nimaAuc':auc(nima_pos,nima_neg)}
    out={}
    for domain in DOMAINS:
        def vals(p):return {i:r['score'] for (i,k,d),r in data.items() if k==p and d==domain}
        a,b=vals(1),vals(2);shared=a.keys()&b.keys()
        out[domain]={'kind':'aesthetic' if domain in ('tad66k','ava','flickr') else 'technical',
                     'firstCoverage':len(a),'repeatCoverage':len(shared),'repeatMaxDelta':max((abs(a[i]-b[i]) for i in shared),default=None),
                     'paired':tally(a),'cohortScores':{k:stat([a[r['id']] for r in panel if r['label']==k and r['id'] in a]) for k in ('podium','lower_finalist')},
                     'pass1Ms':stat([r['ms'] for (i,p,d),r in data.items() if p==1 and d==domain]),
                     'pass2Ms':stat([r['ms'] for (i,p,d),r in data.items() if p==2 and d==domain])}
    return out
def main(root):
    ids=json.loads((root/'images'/'available.json').read_text())
    if not ids or len(set(ids))!=len(ids) or any(type(i) is not int or not 1<=i<=47 for i in ids):raise ValueError('ids')
    raw=(root/'raw.json').read_bytes();doc=validate(raw,ids)
    if 'status' in doc:print(json.dumps(doc));return 2
    result={'model':'ScoreLens-Edge-S-six-domain','revision':'221202fb147bb3f8a1f70d1e25115b178fd6ab66','arch':'linux-x86_64','threadCount':1,'numTensorEntries':169,'actualBins':51,'planned':47,'acquired':len(ids),'strictLoad':True,'loadMs':doc['loadMs'],'rows':doc['rows'],'summary':summary(doc,json.loads(MAN.read_text()))}
    print(json.dumps(result,allow_nan=False,separators=(',',':')))
    return 0 if len(ids)==47 and all(result['summary'][o]['repeatCoverage']==47 and result['summary'][o]['paired']['pairs']==14 for o in DOMAINS) else 2
if __name__=='__main__':
    try:sys.exit(main(pathlib.Path(sys.argv[1])))
    except Exception:print('{"status":"scalar_validation_failed"}');sys.exit(2)
