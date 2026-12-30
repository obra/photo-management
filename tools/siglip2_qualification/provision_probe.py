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
PHASES={'qualification','fixture_create','fixture_library','fixture_import','fixture_marks','fixture_scan','fixture_detach','fixture_visible','modal_open','scope_coverage','consent_refusal','prepare_start','prepare_wait','prepare_ready','search_first','search_repeat','ui_paint','ui_click','ui_postcondition','publish_scalar','preflight_complete'}
FAILURES={'memory_refused','busy','prepare_start_failed','cancelled','deadline','scratch_refused','disk_refused','publisher_refused','transport_failed','length_or_framing','descriptor_refused','tokenizer_memory','tokenizer_read','schema_refused','http_refused','prepare_failed','search_submit_refused','search_failed'}
PAINT_EVENT='semantic_real_owner_paint_event '
PAINT_BASE=('before_constructor','after_constructor','before_frame1','after_frame1',
            'before_frame2','after_frame2')
PAINT_CLICK=('before_click','click_returned','before_click_frame','after_click_frame')
PAINT_FAILURE=('paint_failed_owner',)
PAINT_SNAPSHOTS={'before_constructor','after_constructor','after_frame1','after_frame2','after_click_frame'}
PAINT_STAGES={'before_frame1','before_frame2','before_click','before_click_frame'}
def parse_paint_observation(raw):
    # These can contain only fixed literals, bools or small bounded counts.
    # No raw path, query, score, image, error message or free-form field.
    if len(raw)>1024:raise ValueError('paint observation bound')
    r=json.loads(raw,object_pairs_hook=unique)
    if type(r) is not dict or type(r.get('phase')) is not str:raise ValueError('paint observation')
    phase=r['phase']
    def count(v,limit):return type(v) is int and 0<=v<=limit
    if phase in PAINT_SNAPSHOTS:
        if set(r)!={'phase','preparation','coverage','ui_ticket_present','dialog','textures','registered_hits'}:raise ValueError('paint snapshot schema')
        if r['preparation'] not in ('ready','unprepared','downloading','stopping','failed'):raise ValueError('paint model status')
        if type(r['ui_ticket_present']) is not bool or type(r['dialog']) is not bool:raise ValueError('paint snapshot bool')
        if not count(r['textures'],64) or not count(r['registered_hits'],64):raise ValueError('paint display counts')
        c=r['coverage']
        if c is not None and (type(c) is not list or len(c)!=2 or not all(count(v,8) for v in c) or c[1]>c[0]):raise ValueError('paint coverage')
    elif phase in PAINT_STAGES:
        if set(r)!={'phase'}:raise ValueError('paint stage schema')
    elif phase=='click_returned':
        if set(r)!={'phase','ok'} or type(r['ok']) is not bool:raise ValueError('paint click result')
    elif phase=='paint_failed_owner':
        if set(r)!={'phase','owner','ready_counts'} or r['owner'] not in ('ready','stopped','running','failed'):raise ValueError('paint owner status')
        c=r['ready_counts']
        if r['owner']=='ready':
            if type(c) is not list or len(c)!=3 or not all(count(v,8) for v in c) or not 0<=c[2]<=c[1]<=c[0]:raise ValueError('paint owner counts')
        elif c is not None:raise ValueError('unexpected paint owner counts')
    else:raise ValueError('paint observation phase')
    return r

def diagnostics(raw,stage_status):
    """No native private log leaves scratch: fixed literal phase/category only."""
    invalid=dict(last_phase='unknown',failure_class='diagnostics_invalid')
    if len(raw)>4*1024**2:return invalid
    phases=[];failures=[];paint=[]
    for line in raw.splitlines():
        if line.startswith('semantic_provision_phase '):
            v=line.removeprefix('semantic_provision_phase ')
            if v not in PHASES or len(phases)>=32:return invalid
            phases.append(v)
        elif line.startswith('semantic_provision_failure '):
            v=line.removeprefix('semantic_provision_failure ')
            if v not in FAILURES or failures:return invalid
            failures.append(v)
        elif line.startswith(PAINT_EVENT):
            try:
                if len(paint)>=len(PAINT_BASE+PAINT_CLICK):return invalid
                event=parse_paint_observation(line.removeprefix(PAINT_EVENT))
                expected='ui_click' if event['phase'] in PAINT_CLICK else 'ui_paint'
                if not phases or phases[-1]!=expected:return invalid
                paint.append(event)
            except (ValueError,TypeError,KeyError,RecursionError):return invalid
    order=tuple(r['phase'] for r in paint)
    if order and not any(order==whole[:len(order)] for whole in (PAINT_BASE+PAINT_CLICK,PAINT_BASE+PAINT_FAILURE)):return invalid
    phase=phases[-1] if phases else 'not_started'
    if stage_status=='passed':category=None
    elif stage_status in ('rss_cap','disk_cap','timeout','log_cap'):category='supervisor_'+stage_status
    elif failures:category=failures[0]
    elif phase=='not_started':category='native_launch_or_before_marker'
    else:category='native_'+phase
    result=dict(last_phase=phase,failure_class=category)
    if paint:result['paint_observations']=paint
    return result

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
        native_log=work/'provision-native.log'
        if native_log.is_file() and native_log.stat().st_size<=4*1024**2:
            raw=native_log.read_text(encoding='utf8',errors='replace')
            report['diagnostics']=diagnostics(raw,result['status'])
        else:
            raw=''
            report['diagnostics']=dict(last_phase='unknown',failure_class='native_log_unavailable')
        if result['status']!='passed':return False
        report.update(parse(native_log.read_text(encoding='utf8'),platform));return True
    finally:save_report(report,dest)
def main():
    p=argparse.ArgumentParser();p.add_argument('--work',type=Path,required=True);p.add_argument('--platform',choices=['linux-x86_64','macos-arm64'],required=True);p.add_argument('--paired-report',type=Path,required=True);p.add_argument('--binary',type=Path,required=True);p.add_argument('--report',type=Path,required=True)
    a=p.parse_args()
    try:return 0 if supervise(a.work,a.platform,a.paired_report,a.binary,a.report) else 1
    except Exception as e:print('provision research refused:',type(e).__name__,flush=True);return 1
if __name__=='__main__':raise SystemExit(main())
