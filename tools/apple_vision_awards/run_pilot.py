"""Mac-only, ephemeral, no network during inference, scalar-only output."""
import collections,json,math,os,pathlib,platform,socket,statistics,subprocess,sys,tempfile,time
from acquire import validate,MAN
HERE=pathlib.Path(__file__).resolve().parent
POLICY='(version 1) (allow default) (deny network*)'
def safe_run(argv,env,seconds=60):
    return subprocess.run(argv,env=env,capture_output=True,timeout=seconds,check=False)
def network_test(env):
    # Only loopback, no destination outside this disposable process.
    with socket.socket() as listener:
        listener.bind(('127.0.0.1',0)); listener.listen(2)
        cmd=[sys.executable,'-c','import socket,sys; s=socket.socket(); s.settimeout(2); s.connect(("127.0.0.1",int(sys.argv[1]))); s.close()',str(listener.getsockname()[1])]
        if safe_run(cmd,env,5).returncode!=0:return False
        listener.settimeout(2); conn,_=listener.accept(); conn.close()
        denied=safe_run(['/usr/bin/sandbox-exec','-p',POLICY,*cmd],env,5)
        # Require specifically an OS denial, not arbitrary process failure.
        if denied.returncode==0:return False
        return b'PermissionError' in denied.stderr or b'Operation not permitted' in denied.stderr or b'Permission denied' in denied.stderr
def finite(x,lo,hi):
    return isinstance(x,(float,int)) and not isinstance(x,bool) and math.isfinite(x) and lo<=x<=hi
def scrub_report(blob,mode,ids):
    if len(blob)>100000:raise ValueError('oversize')
    x=json.loads(blob)
    if set(x)!={'revision','mode','deviceAvailable','rows'} or x['revision']!=1 or x['mode']!=mode or type(x['deviceAvailable']) is not bool or type(x['rows']) is not list:raise ValueError('header')
    if not x['deviceAvailable']:
        if x['rows']:raise ValueError('unavailable_rows')
        return x
    seen=set(); clean=[]
    for a in x['rows']:
        if not isinstance(a,dict) or set(a)-{'id','pass','status','score','utility','ms'} or not {'id','pass','status'}<=set(a):raise ValueError('row_schema')
        i,p,s=a['id'],a['pass'],a['status']
        if type(i) is not int or type(p) is not int or i not in ids or p not in (1,2) or (p,i) in seen:raise ValueError('row_key')
        seen.add((p,i))
        if s not in ('ok','no_observation','request_failed','decode_failed'):raise ValueError('status')
        if s=='ok':
            if not finite(a.get('score'),-1,1) or type(a.get('utility')) is not bool or not finite(a.get('ms'),0,600000):raise ValueError('value')
        elif a.get('score') is not None or a.get('utility') is not None or (a.get('ms') is not None and not finite(a['ms'],0,600000)):raise ValueError('error_value')
        clean.append({k:a[k] for k in ('id','pass','status','score','utility','ms') if k in a})
    if seen!={(p,i) for p in (1,2) for i in ids}:raise ValueError('coverage_schema')
    return {'revision':1,'mode':mode,'deviceAvailable':True,'rows':clean}
def compare(rows,panel):
    vals={a['id']:a for a in rows if a['pass']==1 and a['status']=='ok'}
    second={a['id']:a for a in rows if a['pass']==2 and a['status']=='ok'}
    matching=collections.defaultdict(dict)
    for p in panel:
        if p['matched']:matching[p['pair']][p['label']]=p
    c=collections.Counter();n=collections.Counter()
    def label(a,b):
        return 'win' if a>b else 'loss' if a<b else 'tie'
    for v in matching.values():
        a,b=v['podium'],v['lower_finalist']
        if a['id'] in vals and b['id'] in vals:
            c[label(vals[a['id']]['score'],vals[b['id']]['score'])]+=1
            n[label(a['nimaScore'],b['nimaScore'])]+=1
    # Same exact successfully scored rows for comparison to rounded NIMA.
    cohort={}
    for typ in ('podium','lower_finalist'):
        selected=[vals[p['id']] for p in panel if p['label']==typ and p['id'] in vals]
        scores=[a['score'] for a in selected]
        cohort[typ]={'n':len(scores),'median':statistics.median(scores) if scores else None,'mean':statistics.mean(scores) if scores else None,'utility':sum(a['utility'] for a in selected)}
    ms=[a['ms'] for a in vals.values()]
    warm=[a['ms'] for a in second.values()]
    def stats(x):
        x=sorted(x)
        return {'n':len(x),'median':statistics.median(x) if x else None,'p95':x[math.ceil(.95*len(x))-1] if x else None}
    repeated=vals.keys()&second.keys()
    return {'matchedPairs':sum(c.values()),'visionWins':c['win'],'visionTies':c['tie'],'visionLosses':c['loss'],'nimaWins':n['win'],'nimaTies':n['tie'],'nimaLosses':n['loss'],'cohorts':cohort,'firstSuccessfulPerformMs':next(iter(vals.values()))['ms'] if vals else None,'pass1PerformMs':stats(ms),'pass2PerformMs':stats(warm),'repeatCoverage':len(repeated),'repeatMaxScoreDelta':max((abs(vals[i]['score']-second[i]['score']) for i in repeated),default=None),'repeatUtilityDifferences':sum(vals[i]['utility']!=second[i]['utility'] for i in repeated)}
def read_platform(env):
    def cmd(argv):
        r=safe_run(argv,env,15)
        if r.returncode:raise ValueError('platform')
        return r.stdout.decode('ascii').strip()
    os_version=cmd(['/usr/bin/sw_vers','-productVersion']); build=cmd(['/usr/bin/sw_vers','-buildVersion']); sdk=cmd(['/usr/bin/xcrun','--sdk','macosx','--show-sdk-version'])
    import re
    if not re.fullmatch(r'15(?:\.\d+){1,2}',os_version) or not re.fullmatch(r'[0-9A-Z]+',build) or not re.fullmatch(r'\d+(?:\.\d+){1,2}',sdk):raise ValueError('platform')
    return {'osVersion':os_version,'osBuild':build,'sdk':sdk,'arch':'arm64'}
def main():
    if sys.platform!='darwin' or platform.machine()!='arm64' or os.getenv('GITHUB_ACTIONS')!='true' or os.getenv('GITHUB_REPOSITORY')!='obra/photo-management':raise ValueError('host')
    panel=validate(json.loads(MAN.read_text()))
    # No tokens, secrets, repository identity or caller environment passed to inference.
    with tempfile.TemporaryDirectory(prefix='vision-awards-') as d:
        work=pathlib.Path(d); home=work/'home';home.mkdir();root=work/'images';exe=work/'vision-score'
        env={'PATH':'/usr/bin:/bin:/usr/sbin:/sbin','HOME':str(home),'TMPDIR':str(work),'LANG':'C','LC_ALL':'C'}
        info=read_platform(env)
        compiled=safe_run(['/usr/bin/xcrun','swiftc','-swift-version','5','-target','arm64-apple-macos15.0','-O',str(HERE/'VisionScore.swift'),'-o',str(exe)],env,90)
        if compiled.returncode:raise ValueError('compile_failed')
        if not network_test(env):raise ValueError('network_policy_failed')
        acquired=safe_run([sys.executable,str(HERE/'acquire.py'),str(root)],env,360)
        if acquired.returncode:raise ValueError('acquisition_failed')
        ids=json.loads((root/'available.json').read_text())
        if not ids or len(set(ids))!=len(ids) or not all(type(i) is int and 1<=i<=47 for i in ids):raise ValueError('input_availability')
        result={'platform':info,'planned':47,'acquired':len(ids),'plannedMatchedPairs':14,'networkPolicyLoopbackDenied':True,'modes':[]}
        for mode in ('default','cpu'):
            try:
                p=safe_run(['/usr/bin/sandbox-exec','-p',POLICY,str(exe),str(root),mode],env,420)
                if p.returncode:raise ValueError('inference_failed')
                x=scrub_report(p.stdout,mode,ids)
                x['comparison']=compare(x['rows'],panel)
                result['modes'].append(x)
            except (ValueError,subprocess.TimeoutExpired):
                result['modes'].append({'mode':mode,'status':'failed'})
        print(json.dumps(result,separators=(',',':'),allow_nan=False))
        default=result['modes'][0]
        # Partial or unsupported default is reported but not a qualification pass.
        if not default.get('deviceAvailable') or default['comparison']['repeatCoverage']!=47 or default['comparison']['matchedPairs']!=14:return 2
        return 0
if __name__=='__main__':
    try:sys.exit(main())
    except (ValueError, OSError, subprocess.TimeoutExpired) as err:
        allowed={'host','platform','compile_failed','network_policy_failed','acquisition_failed','input_availability','panel_size','panel_ids','labels','rights','source','dims','nima','pairs'}
        code=str(err) if isinstance(err,ValueError) and str(err) in allowed else 'pilot_preflight_failed'
        print(json.dumps({'status':code}));sys.exit(2)
