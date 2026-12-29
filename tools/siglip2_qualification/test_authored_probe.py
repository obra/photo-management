"""Model-free schema tests for the optional authored probe supervisor."""
import unittest
import json
from authored_probe import parse_native, compare_result

def good():
 return dict(schema=1,eligible=2,covered=2,unsearchable=0,rank_slots=[0,1],
             scores=[.3,.1],initial_ms=15000,elapsed_ms=3100,remaining_ms=11900,
             image_load_ms=200,image_ms=[400,380],tokenizer_ms=700,text_load_ms=800,text_ms=130)

class AuthoredProbeTests(unittest.TestCase):
 def test_exact_native_schema_and_original_deadline(self):
  row=good()
  self.assertEqual(parse_native('semantic_authored_probe '+json.dumps(row)+'\n'),row)
  for field,value in [('covered',1),('elapsed_ms',15000),('remaining_ms',0),('rank_slots',[1,0]),('scores',[.2,float('nan')]),('image_ms',[3]),('schema',True),('photo_path','private')]:
   with self.subTest(field=field),self.assertRaises(ValueError):
    parse_native('semantic_authored_probe '+json.dumps(dict(row,**{field:value})))
  with self.assertRaises(ValueError):
   parse_native('\n'.join(['semantic_authored_probe '+json.dumps(row)]*2))
 def test_oracle_must_be_independent_and_robust(self):
  self.assertTrue(compare_result(good(),[.3001,.0999])['pass'])
  self.assertFalse(compare_result(good(),[.31,.1])['pass'])
  row=dict(good(),scores=[.101,.1])
  self.assertFalse(compare_result(row,[.101,.1])['pass'])
  row=dict(good(),rank_slots=[1,0],scores=[.1,.3])
  self.assertFalse(compare_result(row,[.1001,.3001])['pass'])
  with self.assertRaises(ValueError):compare_result(good(),[float('inf'),.1])
if __name__=='__main__':unittest.main()
