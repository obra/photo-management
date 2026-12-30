"""Explicit Linux current-session preparation and UI selection; Mac capacity-only refusal."""
import argparse,json,math,os
from pathlib import Path
from runner import REVISION,GIB,host_check,run_stage,mac_stage_command,bounded_json,validate_gate,save_report
UI_TEST='tests::preview_search::selected_preview_ranked_thumbnails_select_library_exposure'
MAC_TEST='survey::native::tests::semantic_real_preparation_capacity_only'
NATIVE='semantic_real_preparation_preview '
UI='semantic_real_preparation_ui '
CAPACITY='semantic_real_preparation_capacity_refused '
TOTAL=1_535_163_943
def unique(pairs):
    d={}
    for k,v in pairs:
        if k in d:raise ValueError('duplicate member')
        d[k]=v
    return d
def row(raw,marker):
    if len(raw)>4*1024**2:raise ValueError('log bound')
    lines=[s[len(marker):] for s in raw.splitlines() if s.startswith(marker)]
    if len(lines)!=1 or len(lines[0])>4096:raise ValueError('one exact scalar record required')
    result=json.loads(lines[0],object_pairs_hook=unique)
    if type(result) is not dict:raise ValueError('scalar object')
    return result
def scope(r,counts,yes,no,extra=()):
    if set(r)!=set(counts)|set(yes)|set(no)|set(extra):raise ValueError('scalar schema')
    if any(type(r[k]) is not int or r[k]!=v for k,v in counts.items()) or any(r[k] is not True for k in yes) or any(r[k] is not False for k in no):raise ValueError('scalar scope')
def parse(raw,platform):
    if platform=='macos-arm64':
        if any(s.startswith((NATIVE,UI)) for s in raw.splitlines()):raise ValueError('capacity cannot claim preparation')
        c=row(raw,CAPACITY);scope(c,{'schema':1,'product_floor_bytes':8*GIB},[],['download_started','production_available'],['total_bytes'])
        if type(c['total_bytes']) is not int or not 0<c['total_bytes']<8*GIB:raise ValueError('actual below floor')
        return {'status':'capacity_refused','capacity':c}
    if platform!='linux-x86_64' or any(s.startswith(CAPACITY) for s in raw.splitlines()):raise ValueError('exact Linux actual UI')
    n=row(raw,NATIVE);u=row(raw,UI)
    scope(n,{'schema':1,'prepared_bytes':TOTAL,'eligible':2,'covered':2},['repeat_rank_correct','preview_only','session_only','worker_joined'],['original_availability_verified'],['prepare_ms','search_ms','repeat_ms','rank_slots','scores'])
    if any(type(n[k]) is not int or not 0<n[k]<limit for k,limit in [('prepare_ms',610001),('search_ms',15000),('repeat_ms',15000)]):raise ValueError('timing bounds')
    if n['rank_slots']!=[0,1] or any(type(v) is not int for v in n['rank_slots']):raise ValueError('rank slots')
    s=n['scores']
    if type(s) is not list or len(s)!=2 or any(type(v) not in (float,int) or not math.isfinite(v) or not -1.000001<=v<=1.000001 for v in s) or s[0]-s[1]<=.006:raise ValueError('robust scores')
    scope(u,{'schema':1,'ranked_thumbnails':2,'clicked_rank':2},['selected_exact_exposure','grid_view','marks_unchanged','originals_absent','ticket_retired','textures_retired'],['original_availability_verified'])
    return {'status':'passed','native':n,'ui':u}
def supervise(work,platform,paired,binary,dest):
    if any(k in os.environ for k in ('TESTSTRIP_SEMANTIC_MAC_RETAINED_RESEARCH_CAP','TESTSTRIP_SEMANTIC_AUTHORED_RESEARCH','TESTSTRIP_SEMANTIC_QUALIFICATION_ONLY','TESTSTRIP_SEMANTIC_PROVISION_CAPACITY_ONLY')):raise ValueError('retained research environment forbidden')
    prior=bounded_json(paired)
    if prior.get('qualification_only') is not True or prior.get('status')!='passed' or prior.get('stage')!='paired_offline' or prior.get('source_revision')!=REVISION or prior.get('platform')!=platform:raise ValueError('same-run paired prerequisite')
    for gate in ('gate-prepared','gate-native'):validate_gate(prior[gate],require_success=True)
    mac=platform=='macos-arm64';host_check(work,platform,3*GIB+(0 if mac else TOTAL))
    if not binary.is_absolute() or not binary.is_file() or dest.exists():raise ValueError('exact native test and new report')
    tmp=work/'provision-tmp';tmp.mkdir(mode=0o700)
    os.environ.update(TMPDIR=str(tmp),TESTSTRIP_SEMANTIC_PROVISION_QUALIFICATION=REVISION,RUST_MIN_STACK='16777216',RAYON_NUM_THREADS='2',OMP_NUM_THREADS='2',OPENBLAS_NUM_THREADS='1')
    if mac:os.environ['TESTSTRIP_SEMANTIC_PROVISION_CAPACITY_ONLY']='1'
    report={'schema':1,'scope':'product-preparation-capacity-refusal-research-only' if mac else 'actual-pinned-https-session-prepare-repeat-and-ranked-ui-selection-research-only','platform':platform,'source_revision':REVISION,'status':'failed','paired_offline_prior_passed':True,'production_available':False,'network_isolation':'Mac capacity-only deny-network sandbox' if mac else 'not kernel-enforced in native preparation trial; pinned TLS path only'}
    try:
        cmd=[str(binary),MAC_TEST if mac else UI_TEST,'--exact','--ignored','--nocapture','--test-threads=1']
        result=run_stage('provision-native',mac_stage_command(cmd) if mac else cmd,work,2*GIB,680)
        report['native_stage']=result
        if result['status']!='passed':return False
        report.update(parse((work/'provision-native.log').read_text(encoding='utf8'),platform));return True
    finally:save_report(report,dest)
def main():
    p=argparse.ArgumentParser();p.add_argument('--work',type=Path,required=True);p.add_argument('--platform',choices=['linux-x86_64','macos-arm64'],required=True);p.add_argument('--paired-report',type=Path,required=True);p.add_argument('--binary',type=Path,required=True);p.add_argument('--report',type=Path,required=True)
    a=p.parse_args()
    try:return 0 if supervise(a.work,a.platform,a.paired_report,a.binary,a.report) else 1
    except Exception as e:print('provision research refused:',type(e).__name__,flush=True);return 1
if __name__=='__main__':raise SystemExit(main())
