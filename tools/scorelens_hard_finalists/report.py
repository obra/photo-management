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
EDITIONS=(2022,2023,2024)
def auc(pos,neg):
    if not pos or not neg:return None
    return sum((x>y)+.5*(x==y) for x in pos for y in neg)/(len(pos)*len(neg))
def counts(pairs):
    return {'wins':sum(x>y for x,y in pairs),'ties':sum(x==y for x,y in pairs),'losses':sum(x<y for x,y in pairs)}
def agreement(pairs):
    return sum((x>y)+.5*(x==y) for x,y in pairs)/len(pairs) if pairs else None
def matched_eval(values,panel):
    strata=[];per={};all_pairs=[];orientation=[]
    for year in EDITIONS:
        pairs=[]
        for a,b in zip(panel[::2],panel[1::2]):
            if a['year']!=year or a['id'] not in values or b['id'] not in values:continue
            pair=(values[a['id']],values[b['id']]);pairs.append(pair)
            orientation_match=(a['displayDimensions'][0]>a['displayDimensions'][1])==(b['displayDimensions'][0]>b['displayDimensions'][1])
            if orientation_match:orientation.append(pair)
        x=[a for a,b in pairs];y=[b for a,b in pairs]
        per[str(year)]={'nPairs':len(pairs),'pairAgreement':agreement(pairs),'withinEditionAuc':auc(x,y),**counts(pairs),'winnerScores':stat(x),'finalistScores':stat(y)}
        strata.append(pairs);all_pairs.extend(pairs)
    full=len(all_pairs)==24
    x=[a for a,b in all_pairs];y=[b for a,b in all_pairs]
    return {'complete':full,'editions':per,'nPairs':len(all_pairs),'pairedAgreement':agreement(all_pairs) if full else None,**counts(all_pairs),
            'equalEditionAuc':statistics.mean(v['withinEditionAuc'] for v in per.values()) if full else None,
            'pooledAuc':auc(x,y) if full else None,'orientationSensitivity':{'nPairs':len(orientation),'agreement':agreement(orientation) if full else None,**counts(orientation)}},strata
def paired_bootstrap(strata,n=10000,seed=20261231):
    if list(map(len,strata))!=[10,8,6]:return None
    rng=random.Random(seed);p=[];a=[]
    for _ in range(n):
        sampled=[rng.choices(rows,k=len(rows)) for rows in strata]
        total=[pair for rows in sampled for pair in rows]
        p.append(agreement(total));a.append(statistics.mean(auc([v[0] for v in rows],[v[1] for v in rows]) for rows in sampled))
    def interval(x):
        x=sorted(x);return [x[int(.025*(len(x)-1))],x[int(.975*(len(x)-1))]]
    return {'repeats':n,'seed':seed,'pairedAgreement95':interval(p),'equalEditionAuc95':interval(a)}
def summary(doc,panel):
    data={(r['id'],r['pass'],r['domain']):r for r in doc['rows'] if r['status']=='ok'}
    out={}
    for domain in DOMAINS:
        def vals(p):return {i:r['score'] for (i,k,d),r in data.items() if k==p and d==domain}
        a,b=vals(1),vals(2);shared=a.keys()&b.keys()
        compare,strata=matched_eval(a,panel)
        out[domain]={'role':'primary' if domain=='ava' else 'secondary_aesthetic' if domain in ('tad66k','flickr') else 'technical_control',
                     'firstCoverage':len(a),'repeatCoverage':len(shared),'repeatMaxDelta':max((abs(a[i]-b[i]) for i in shared),default=None),
                     'comparison':compare,
                     'pass1Ms':stat([r['ms'] for (i,p,d),r in data.items() if p==1 and d==domain]),
                     'pass2Ms':stat([r['ms'] for (i,p,d),r in data.items() if p==2 and d==domain])}
        if domain=='ava':out[domain]['pairedBootstrap']=paired_bootstrap(strata)
    return out
def main(root):
    ids=json.loads((root/'images'/'available.json').read_text())
    if not ids or len(set(ids))!=len(ids) or any(type(i) is not int or not 1<=i<=48 for i in ids):raise ValueError('ids')
    raw=(root/'raw.json').read_bytes();doc=validate(raw,ids)
    if 'status' in doc:print(json.dumps(doc));return 2
    result={'model':'ScoreLens-Edge-S-six-domain','revision':'221202fb147bb3f8a1f70d1e25115b178fd6ab66','arch':'linux-x86_64','threadCount':1,'numTensorEntries':169,'actualBins':51,'planned':48,'primaryDomain':'ava','primaryMetric':'pairedAgreement','panel':'WLM_2022_2023_2024_hard_finalists','nimaSamePanelMeasured':False,'acquired':len(ids),'strictLoad':True,'loadMs':doc['loadMs'],'rows':doc['rows'],'summary':summary(doc,json.loads(MAN.read_text()))}
    print(json.dumps(result,allow_nan=False,separators=(',',':')))
    return 0 if len(ids)==48 and all(result['summary'][o]['repeatCoverage']==48 and result['summary'][o]['repeatMaxDelta']==0 and result['summary'][o]['comparison']['complete'] for o in DOMAINS) else 2
if __name__=='__main__':
    try:sys.exit(main(pathlib.Path(sys.argv[1])))
    except Exception:print('{"status":"scalar_validation_failed"}');sys.exit(2)
