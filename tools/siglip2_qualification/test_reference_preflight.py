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
 def test_publisher_chat_metadata_not_runtime_input(self):
  from pathlib import Path
  from reference_offline import PUBLISHED_CHAT_TEMPLATE, tokenizer_kwargs
  t=dict(EXPECTED_TOK,chat_template=PUBLISHED_CHAT_TEMPLATE)
  validate_configs(EXPECTED_CONFIG,EXPECTED_PREP,t)
  for bad in [dict(t,chat_template=PUBLISHED_CHAT_TEMPLATE+'x'),dict(t,auto_map={'AutoTokenizer':'malicious'}),dict(t,tokenizer_file='/tmp/x')]:
   with self.assertRaises(ValueError):validate_configs(EXPECTED_CONFIG,EXPECTED_PREP,bad)
  kw=tokenizer_kwargs(Path('/approved'))
  self.assertNotIn('chat_template',kw)
  self.assertNotIn('auto_map',kw)
  self.assertEqual(kw['model_input_names'],['input_ids'])
  self.assertEqual(kw['tokenizer_file'],'/approved/tokenizer.json')
  self.assertTrue(kw['add_eos_token']);self.assertFalse(kw['add_bos_token'])
 def test_published_template_decoded_json_lf(self):
  from reference_offline import PUBLISHED_CHAT_TEMPLATE
  # Published tokenizer_config decoded as JSON contains three actual LF characters.
  self.assertEqual(len(PUBLISHED_CHAT_TEMPLATE),591)
  self.assertEqual(PUBLISHED_CHAT_TEMPLATE.count(chr(10)),3)
  self.assertNotIn(chr(92)+'n',PUBLISHED_CHAT_TEMPLATE)
  self.assertIn("'<start_of_turn>' + role + '"+chr(10)+"' + message",PUBLISHED_CHAT_TEMPLATE)
  validate_configs(EXPECTED_CONFIG,EXPECTED_PREP,dict(EXPECTED_TOK,chat_template=PUBLISHED_CHAT_TEMPLATE))
  with self.assertRaises(ValueError):
   validate_configs(EXPECTED_CONFIG,EXPECTED_PREP,dict(EXPECTED_TOK,chat_template=PUBLISHED_CHAT_TEMPLATE.replace(chr(10),chr(92)+'n')))
 def test_inventory(self):
  validate_inventory({'a':[2,3],'b':[1]}, {'a':[2,3],'b':[1]})
  for observed in ({'a':[2,3]}, {'a':[2,3],'b':[2]}, {'a':[2,3],'b':[1],'x':[1]}):
   with self.assertRaises(ValueError):validate_inventory(observed,{'a':[2,3],'b':[1]})
if __name__=='__main__':unittest.main()
