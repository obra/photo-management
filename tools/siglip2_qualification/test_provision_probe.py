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
