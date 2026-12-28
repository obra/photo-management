import unittest
from copy import deepcopy
from reference_offline import validate_configs, validate_inventory, EXPECTED_CONFIG, EXPECTED_PREP, EXPECTED_TOK
class Preflight(unittest.TestCase):
 def test_exact(self):
  validate_configs(EXPECTED_CONFIG,EXPECTED_PREP,EXPECTED_TOK)
 def test_unexpected_model_dimension(self):
  c=deepcopy(EXPECTED_CONFIG);c['text_config']['hidden_size']=999999999
  with self.assertRaises(ValueError):validate_configs(c,EXPECTED_PREP,EXPECTED_TOK)
 def test_processor_mismatch(self):
  p=dict(EXPECTED_PREP,do_resize=False)
  with self.assertRaises(ValueError):validate_configs(EXPECTED_CONFIG,p,EXPECTED_TOK)
 def test_mask_mismatch(self):
  t=dict(EXPECTED_TOK,model_input_names=['input_ids','attention_mask'])
  with self.assertRaises(ValueError):validate_configs(EXPECTED_CONFIG,EXPECTED_PREP,t)
 def test_chat_template(self):
  t=dict(EXPECTED_TOK,chat_template='anything')
  with self.assertRaises(ValueError):validate_configs(EXPECTED_CONFIG,EXPECTED_PREP,t)
 def test_inventory(self):
  validate_inventory({'a':[2,3],'b':[1]}, {'a':[2,3],'b':[1]})
  for observed in ({'a':[2,3]}, {'a':[2,3],'b':[2]}, {'a':[2,3],'b':[1],'x':[1]}):
   with self.assertRaises(ValueError):validate_inventory(observed,{'a':[2,3],'b':[1]})
if __name__=='__main__':unittest.main()
