import json, tempfile, unittest
from pathlib import Path
from security import validate_report, read_report, validate_gate, validate_installed, expected_dependencies, public_event
from runner import check_url
PLAT='linux-x86_64'
class Security(unittest.TestCase):
 def base(self):
  return {'schema':1,'qualification_only':True,'platform':PLAT,'status':'failed','stage':'setup'}
 def test_public_only(self):
  for p in (None,0,'false',True):
   self.assertFalse(public_event({'repository':{'private':p}}))
  self.assertTrue(public_event({'repository':{'private':False}}))
 def test_report_schema(self):
  r=self.base();validate_report(r,PLAT)
  for change in [{'model':'rawbytes'},{'status':'anything'},{'platform':'linux-arm64'},{'status':'passed'},{'qualification_only':1}]:
   with self.assertRaises(ValueError):validate_report(dict(r,**change),PLAT)
 def test_read_reports_regular_only(self):
  with tempfile.TemporaryDirectory() as td:
   p=Path(td)/'report.json';p.write_text(json.dumps(self.base()));read_report(p)
   link=Path(td)/'link';link.symlink_to(p)
   with self.assertRaises((ValueError,OSError)):read_report(link)
   link.unlink();link.hardlink_to(p)
   with self.assertRaises(ValueError):read_report(p)
   link.unlink();p.write_text('{"a":1,"a":2}')
   with self.assertRaises(ValueError):read_report(p)
   p.write_text('x'*(256*1024+1))
   with self.assertRaises(ValueError):read_report(p)
 def test_dependency_exact(self):
  d=expected_dependencies(PLAT);validate_installed(d,PLAT)
  for invalid in [dict(d,unexpected='1.0'),dict(d,torch='2.6.0'),{k:v for k,v in d.items() if k!='numpy'}]:
   with self.assertRaises(ValueError):validate_installed(invalid,PLAT)
 def test_gate_fail_and_missing(self):
  for g in [{},{'pass':False},{'pass':True}]:
   with self.assertRaises(ValueError):validate_gate(g,require_success=True)
 def test_complete_gate_rows(self):
  import numpy as np
  from paired_gate import compare
  a=dict(pixels=np.zeros((8,3,224,224),np.float32),input_ids=np.zeros((13,64),np.int64),image_features=np.ones((8,768),np.float32),text_features=np.ones((13,768),np.float32))
  g=compare(a,a);self.assertTrue(g['pass']);validate_gate(g,True)
  g['text_features']['per_row_cosine'].pop()
  with self.assertRaises(ValueError):validate_gate(g,True)
 def test_safe_export(self):
  from security import export_report
  with tempfile.TemporaryDirectory() as td:
   src=Path(td)/'src';dst=Path(td)/'dst'
   src.write_text(json.dumps(dict(self.base(),model='payload')))
   with self.assertRaises(ValueError):export_report(src,dst,PLAT,'a'*40,'ubuntu-24.04')
   self.assertFalse(dst.exists())
   src.write_text(json.dumps(self.base()));export_report(src,dst,PLAT,'a'*40,'ubuntu-24.04')
   self.assertEqual(json.loads(dst.read_text())['status'],'failed')
 def test_source_path(self):
  with self.assertRaises(ValueError):check_url('https://huggingface.co/another/repo/resolve/main/model.safetensors')
if __name__=='__main__':unittest.main()
