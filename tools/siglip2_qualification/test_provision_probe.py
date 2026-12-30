import json,unittest
from provision_probe import parse,NATIVE,UI,CAPACITY,TOTAL
class Integrated(unittest.TestCase):
    def test_separate_records(self):
        n=dict(schema=1,prepared_bytes=TOTAL,eligible=2,covered=2,prepare_ms=1000,search_ms=2000,repeat_ms=2000,rank_slots=[0,1],scores=[.3,.1],repeat_rank_correct=True,preview_only=True,original_availability_verified=False,session_only=True,worker_joined=True)
        u=dict(schema=1,ranked_thumbnails=2,clicked_rank=2,selected_exact_exposure=True,grid_view=True,marks_unchanged=True,originals_absent=True,original_availability_verified=False,ticket_retired=True,textures_retired=True)
        raw=NATIVE+json.dumps(n)+'\n'+UI+json.dumps(u)
        self.assertEqual(parse(raw,'linux-x86_64')['status'],'passed')
        for bad in (NATIVE+json.dumps(n),raw+'\n'+raw,NATIVE+json.dumps(n)+'\n'+UI+json.dumps(dict(u,marks_unchanged=False)),raw+'\n'+CAPACITY+'{}'):
            with self.assertRaises(ValueError):parse(bad,'linux-x86_64')
        c=dict(schema=1,total_bytes=7*1024**3,product_floor_bytes=8*1024**3,download_started=False,production_available=False)
        self.assertEqual(parse(CAPACITY+json.dumps(c),'macos-arm64')['status'],'capacity_refused')
        with self.assertRaises(ValueError):parse(CAPACITY+json.dumps(c)+'\n'+raw,'macos-arm64')

    def test_bounded_phase_diagnostics_do_not_export_private_log(self):
        from provision_probe import diagnostics
        raw='secret example /private/input with token\nsemantic_provision_phase fixture_scan\nsemantic_provision_phase prepare_start\nsemantic_provision_failure memory_refused\n'
        got=diagnostics(raw,'failed')
        self.assertEqual(got,dict(last_phase='prepare_start',failure_class='memory_refused'))
        self.assertNotIn('private',json.dumps(got))
        self.assertEqual(diagnostics('secret payload','failed'),dict(last_phase='not_started',failure_class='native_launch_or_before_marker'))
        self.assertEqual(diagnostics('semantic_provision_phase fixture_scan\nsemantic_provision_phase /private/path','failed'),dict(last_phase='unknown',failure_class='diagnostics_invalid'))
        self.assertEqual(diagnostics('semantic_provision_failure evil-private-token','failed'),dict(last_phase='unknown',failure_class='diagnostics_invalid'))
        self.assertEqual(diagnostics('semantic_provision_phase prepare_wait','rss_cap'),dict(last_phase='prepare_wait',failure_class='supervisor_rss_cap'))

    def test_real_owner_paint_diagnostics_are_fixed_bounded_prefix(self):
        from provision_probe import diagnostics
        marker='semantic_real_owner_paint_event '
        def snapshot(phase, **updates):
            r=dict(phase=phase,preparation='ready',coverage=[2,2],ui_ticket_present=True,
                dialog=True,textures=0,registered_hits=0)
            r.update(updates);return r
        def line(r):return marker+json.dumps(r)
        prefix=[snapshot('before_constructor'),snapshot('after_constructor'),dict(phase='before_frame1'),
            snapshot('after_frame1'),dict(phase='before_frame2'),snapshot('after_frame2',textures=0)]
        failure=dict(phase='paint_failed_owner',owner='stopped',ready_counts=None)
        raw='semantic_provision_phase ui_paint\n'+'\n'.join(map(line,prefix+[failure]))+'\nprivate arbitrary token /pc/file'
        got=diagnostics(raw,'failed')
        self.assertEqual(got['last_phase'],'ui_paint')
        self.assertEqual(got['failure_class'],'native_ui_paint')
        self.assertEqual(got['paint_observations'],prefix+[failure])
        self.assertNotIn('private',json.dumps(got))
        # A failure/panic after the "before_frame2" marker remains an honest prefix.
        half=diagnostics('semantic_provision_phase ui_paint\n'+'\n'.join(map(line,prefix[:5])),'failed')
        self.assertEqual(half['paint_observations'],prefix[:5])
        # Full click path; no model/search success may be inferred from these observations.
        more=[dict(phase='before_click'),dict(phase='click_returned',ok=True),
            dict(phase='before_click_frame'),snapshot('after_click_frame',coverage=[1,1],ui_ticket_present=False,dialog=False)]
        self.assertEqual(diagnostics('semantic_provision_phase ui_paint\n'+'\n'.join(map(line,prefix))+'\nsemantic_provision_phase ui_click\n'+'\n'.join(map(line,more)),'passed')['paint_observations'],prefix+more)
        bads=[
            [snapshot('before_constructor',preparation='private-secret')],
            [snapshot('before_constructor',coverage=[2,3])],
            [snapshot('before_constructor',registered_hits=100)],
            [snapshot('before_constructor',ui_ticket_present=1)],
            [snapshot('before_constructor',raw='/private/file')],
            [dict(phase='after_constructor')],
            prefix+[failure,dict(phase='before_click')],
            prefix+[dict(phase='paint_failed_owner',owner='ready',ready_counts=None)],
            prefix+[dict(phase='paint_failed_owner',owner='stopped',ready_counts=[2,2,2])],
            prefix+[dict(phase='paint_failed_owner',owner='ready',ready_counts=[2,2,99])],
            prefix+[dict(phase='paint_failed_owner',owner='external-token',ready_counts=None)],
        ]
        for records in bads:
            with self.subTest(records=records):
                got=diagnostics('semantic_provision_phase ui_paint\n'+'\n'.join(map(line,records)),'failed')
                self.assertEqual(got,dict(last_phase='unknown',failure_class='diagnostics_invalid'))
        for invalid in [marker+'{"phase":"before_frame1","phase":"before_frame2"}',
                        marker+'{"phase":"'+('a'*1025)+'"}',
                        marker+'not-json']:
            self.assertEqual(diagnostics(invalid,'failed'),dict(last_phase='unknown',failure_class='diagnostics_invalid'))
