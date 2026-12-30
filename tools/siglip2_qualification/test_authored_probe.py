"""Model-free schema tests for the optional authored probe supervisor."""
import unittest
import json
from authored_probe import parse_native, compare_result, STAGE_COPY_BYTES, STAGE_COPY_MS_LIMIT

def good():
 return dict(schema=1,eligible=2,covered=2,unsearchable=0,rank_slots=[0,1],
             scores=[.3,.1],initial_ms=15000,elapsed_ms=3100,remaining_ms=11900,
             image_load_ms=200,image_ms=[400,380],tokenizer_ms=700,text_load_ms=800,text_ms=130)

class AuthoredProbeTests(unittest.TestCase):
 def test_retained_preview_marker_never_asserts_current_original(self):
  row=dict(good(),preview_only=True,original_availability_verified=False)
  marker='semantic_retained_preview_probe '
  self.assertEqual(parse_native(marker+json.dumps(row),retained_preview=True),row)
  for field,value in [('preview_only',False),('original_availability_verified',True)]:
   with self.assertRaises(ValueError):parse_native(marker+json.dumps(dict(row,**{field:value})),retained_preview=True)
  with self.assertRaises(ValueError):parse_native(marker+json.dumps(row))
  with self.assertRaises(ValueError):parse_native('semantic_authored_probe '+json.dumps(good()),retained_preview=True)

 def test_exact_native_schema_and_original_deadline(self):
  row=good()
  self.assertEqual(parse_native('semantic_authored_probe '+json.dumps(row)+'\n'),row)
  for field,value in [('covered',1),('elapsed_ms',15000),('remaining_ms',0),('rank_slots',[1,0]),('scores',[.2,float('nan')]),('image_ms',[3]),('schema',True),('photo_path','private')]:
   with self.subTest(field=field),self.assertRaises(ValueError):
    parse_native('semantic_authored_probe '+json.dumps(dict(row,**{field:value})))
  with self.assertRaises(ValueError):
   parse_native('\n'.join(['semantic_authored_probe '+json.dumps(row)]*2))
 def test_anonymous_stage_copy_requires_distinct_record_and_fixed_bytes(self):
  row=dict(good(),stage_copy_bytes=STAGE_COPY_BYTES,stage_copy_ms=2100)
  marker='semantic_authored_anonymous_stage_copy '
  record=marker+json.dumps(row)
  self.assertEqual(parse_native(record,True),row)
  for bad in ('semantic_authored_probe '+json.dumps(row),record+'\nsemantic_authored_probe '+json.dumps(good()),
              marker+json.dumps(good()),record+'\n'+record):
   with self.assertRaises(ValueError):parse_native(bad,True)
  with self.assertRaises(ValueError):parse_native(record)
  for field,value in [('stage_copy_bytes',STAGE_COPY_BYTES-1),('stage_copy_ms',STAGE_COPY_MS_LIMIT),
                      ('stage_copy_ms',True),('stage_copy_ms',-1),('source_path','private')]:
   with self.subTest(field=field),self.assertRaises(ValueError):
    parse_native(marker+json.dumps(dict(row,**{field:value})),True)
 def test_oracle_must_be_independent_and_robust(self):
  self.assertTrue(compare_result(good(),[.3001,.0999])['pass'])
  self.assertFalse(compare_result(good(),[.31,.1])['pass'])
  row=dict(good(),scores=[.101,.1])
  self.assertFalse(compare_result(row,[.101,.1])['pass'])
  row=dict(good(),rank_slots=[1,0],scores=[.1,.3])
  self.assertFalse(compare_result(row,[.1001,.3001])['pass'])
  with self.assertRaises(ValueError):compare_result(good(),[float('inf'),.1])
if __name__=='__main__':unittest.main()
