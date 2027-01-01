"""Strict scalar-only report whitelist; no model or image dependencies."""
import json,sys,math,pathlib,statistics,collections,random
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
GENRES=('macro','landscape','architecture')
def auc(pos,neg):
    if not pos or not neg:return None
    return sum((x>y)+.5*(x==y) for x in pos for y in neg)/(len(pos)*len(neg))
def counts(pos,neg):
    return {'wins':sum(x>y for x in pos for y in neg),'ties':sum(x==y for x in pos for y in neg),'losses':sum(x<y for x in pos for y in neg)}
def macro_eval(values,panel):
    per={};strata=[];all_pos=[];all_neg=[];nima_pos=[];nima_neg=[]
    for genre in GENRES:
        pos=[(values[r['id']],r['nimaScore']) for r in panel if r['category']==genre and r['label']=='award_positive' and r['id'] in values]
        neg=[(values[r['id']],r['nimaScore']) for r in panel if r['category']==genre and r['label']=='ordinary_entry' and r['id'] in values]
        x=[a for a,b in pos];y=[a for a,b in neg];nx=[b for a,b in pos];ny=[b for a,b in neg]
        per[genre]={'nAward':len(x),'nOrdinary':len(y),'auc':auc(x,y),'nimaAuc':auc(nx,ny),**counts(x,y),'awardScores':stat(x),'ordinaryScores':stat(y)}
        strata.append((pos,neg));all_pos.extend(x);all_neg.extend(y);nima_pos.extend(nx);nima_neg.extend(ny)
    present=all(v['auc'] is not None and v['nimaAuc'] is not None for v in per.values())
    macro=statistics.mean(v['auc'] for v in per.values()) if present else None
    base=statistics.mean(v['nimaAuc'] for v in per.values()) if present else None
    return {'genres':per,'equalGenreAuc':macro,'nimaEqualGenreAuc':base,'equalGenreDelta':macro-base if present else None,
            'pooledAuc':auc(all_pos,all_neg),'nimaPooledAuc':auc(nima_pos,nima_neg)},strata
def paired_bootstrap(strata,n=2000,seed=513042):
    # Independent photographs sampled within genre and label; identical indices for both models.
    if any(not p or not q for p,q in strata):return None
    rng=random.Random(seed);d=[];a=[]
    for _ in range(n):
        av=[];nv=[]
        for pos,neg in strata:
            p=rng.choices(pos,k=len(pos));q=rng.choices(neg,k=len(neg))
            av.append(auc([x[0] for x in p],[x[0] for x in q]))
            nv.append(auc([x[1] for x in p],[x[1] for x in q]))
        a.append(statistics.mean(av));d.append(statistics.mean(av)-statistics.mean(nv))
    def interval(x):
        x=sorted(x);return [x[int(.025*(len(x)-1))],x[int(.975*(len(x)-1))]]
    return {'repeats':n,'seed':seed,'equalGenreAuc95':interval(a),'pairedDelta95':interval(d)}
def summary(doc,panel):
    data={(r['id'],r['pass'],r['domain']):r for r in doc['rows'] if r['status']=='ok'}
    out={}
    for domain in DOMAINS:
        def vals(p):return {i:r['score'] for (i,k,d),r in data.items() if k==p and d==domain}
        a,b=vals(1),vals(2);shared=a.keys()&b.keys()
        compare,strata=macro_eval(a,panel)
        out[domain]={'role':'primary' if domain=='ava' else 'secondary_aesthetic' if domain in ('tad66k','flickr') else 'technical_control',
                     'firstCoverage':len(a),'repeatCoverage':len(shared),'repeatMaxDelta':max((abs(a[i]-b[i]) for i in shared),default=None),
                     'comparison':compare,
                     'pass1Ms':stat([r['ms'] for (i,p,d),r in data.items() if p==1 and d==domain]),
                     'pass2Ms':stat([r['ms'] for (i,p,d),r in data.items() if p==2 and d==domain])}
        if domain=='ava':out[domain]['pairedBootstrap']=paired_bootstrap(strata)
    return out
def main(root):
    ids=json.loads((root/'images'/'available.json').read_text())
    if not ids or len(set(ids))!=len(ids) or any(type(i) is not int or not 1<=i<=50 for i in ids):raise ValueError('ids')
    raw=(root/'raw.json').read_bytes();doc=validate(raw,ids)
    if 'status' in doc:print(json.dumps(doc));return 2
    result={'model':'ScoreLens-Edge-S-six-domain','revision':'221202fb147bb3f8a1f70d1e25115b178fd6ab66','arch':'linux-x86_64','threadCount':1,'numTensorEntries':169,'actualBins':51,'planned':50,'primaryDomain':'ava','primaryMetric':'equalGenreAuc','panel':'2023_balanced_award_vs_ordinary','acquired':len(ids),'strictLoad':True,'loadMs':doc['loadMs'],'rows':doc['rows'],'summary':summary(doc,json.loads(MAN.read_text()))}
    print(json.dumps(result,allow_nan=False,separators=(',',':')))
    return 0 if len(ids)==50 and all(result['summary'][o]['repeatCoverage']==50 and result['summary'][o]['comparison']['equalGenreAuc'] is not None for o in DOMAINS) else 2
if __name__=='__main__':
    try:sys.exit(main(pathlib.Path(sys.argv[1])))
    except Exception:print('{"status":"scalar_validation_failed"}');sys.exit(2)
