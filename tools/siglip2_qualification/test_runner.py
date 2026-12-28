import io, tempfile, unittest
from pathlib import Path
from runner import check_url, copy_bounded, budget, run_stage, numeric_native_log, FETCH_HOSTS
class RunnerTests(unittest.TestCase):
 def test_approved_https(self):
  for h in FETCH_HOSTS-{'huggingface.co'}:check_url('https://'+h+'/file')
  from runner import REVISION,REPO
  check_url(f'https://huggingface.co/{REPO}/resolve/{REVISION}/config.json')
 def test_redirect_escape(self):
  for u in ['http://huggingface.co/a','https://huggingface.co.evil.org/a','https://x@huggingface.co/a','https://huggingface.co:444/a','file:///etc/passwd']:
   with self.assertRaises(ValueError):check_url(u)
 def test_bounded(self):
  out=io.BytesIO();self.assertEqual(copy_bounded(io.BytesIO(b'abc'),out,3,lambda:None),3)
  self.assertEqual(out.getvalue(),b'abc')
  with self.assertRaises(ValueError):copy_bounded(io.BytesIO(b'abc'),io.BytesIO(),2,lambda:None)
  with self.assertRaises(ValueError):copy_bounded(io.BytesIO(b''),io.BytesIO(),3,lambda:None)
 def test_platform_budget(self):
  self.assertGreater(budget('linux-x86_64'),budget('macos-arm64'))
  with self.assertRaises(ValueError):budget('linux-arm64')
 def test_native_timing_parser(self):
  with tempfile.TemporaryDirectory() as t:
   p=Path(t)/'timing.log';p.write_text('load_ms 123.000\n'+''.join(f'image {i} infer_ms 1.000\n' for i in range(8)))
   self.assertEqual(numeric_native_log(p,'image')['load_ms'],123)
   p.write_text('load_ms 123.000\nimage 0 infer_ms 1.000\n')
   with self.assertRaises(ValueError):numeric_native_log(p,'image')
 def test_subprocess_success_and_timeout(self):
  import sys
  with tempfile.TemporaryDirectory() as t:
   r=run_stage('synthetic',[sys.executable,'-c','print(42)'],Path(t),512*1024**2,3)
   self.assertEqual(r['status'],'passed')
   r=run_stage('timeout',[sys.executable,'-c','import time;time.sleep(6)'],Path(t),512*1024**2,.2)
   self.assertEqual(r['status'],'timeout')
 def test_successful_parent_retires_background_process(self):
  import sys,time
  with tempfile.TemporaryDirectory() as t:
   work=Path(t);sentinel=work/'orphan-escaped'
   child='import time;from pathlib import Path;time.sleep(1);Path('+repr(str(sentinel))+').write_text("escaped")'
   parent='import subprocess,sys;subprocess.Popen([sys.executable,"-c",'+repr(child)+'])'
   r=run_stage('successful-parent',[sys.executable,'-c',parent],work,512*1024**2,3)
   self.assertEqual((r['status'],r['exit_code']),('passed',0))
   time.sleep(1.2)
   self.assertFalse(sentinel.exists())
 def test_final_log_and_disk_caps_after_child_observation(self):
  import sys
  from unittest.mock import patch
  from collections import namedtuple
  import runner
  Usage=namedtuple('Usage','total used free')
  with tempfile.TemporaryDirectory() as t:
   work=Path(t);original=runner.stage_child_exited
   def final_write(pid):
    exited=original(pid)
    if exited:
     # Inject write exactly AFTER preceding sample, BEFORE success.
     with (work/'final-log.log').open('ab') as f:f.write(b'x'*(4*1024**2+1))
    return exited
   with patch.object(runner,'stage_child_exited',side_effect=final_write):
    r=run_stage('final-log',[sys.executable,'-c','pass'],work,512*1024**2,3)
   self.assertEqual(r['status'],'log_cap')
   observed_exit=False
   def disk_state(pid):
    nonlocal observed_exit
    observed_exit=original(pid)
    return observed_exit
   def usage(_):
    return Usage(10*1024**3,0,2*1024**3 if observed_exit else 9*1024**3)
   with patch.object(runner,'stage_child_exited',side_effect=disk_state),patch.object(runner.shutil,'disk_usage',side_effect=usage):
    r=run_stage('final-disk',[sys.executable,'-c','pass'],work,512*1024**2,3)
   self.assertEqual(r['status'],'disk_cap')
if __name__=='__main__':unittest.main()
