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
