import json,tempfile,unittest
from pathlib import Path
from select_preview_engine import select
class Selector(unittest.TestCase):
    def test_both_native_targets_and_wrong_features(self):
        with tempfile.TemporaryDirectory() as td:
            root=Path(td)
            for target in ('x86_64-unknown-linux-gnu','aarch64-apple-darwin'):
                exe=root/'target'/target/'debug/deps/lightcraft_engine-0123456789abcdef'
                exe.parent.mkdir(parents=True);exe.touch();exe.chmod(0o700)
                row=dict(reason='compiler-artifact',target=dict(name='lightcraft_engine',kind=['lib'],src_path=str(root/'crates/engine/src/lib.rs')),profile={'test':True},features=['local-semantic-pilot'],executable=str(exe))
                finish=json.dumps(dict(reason='build-finished',success=True))
                self.assertEqual(select([json.dumps(row),finish],root,target),exe)
                with self.assertRaises(ValueError):select([json.dumps(row)],root,target)
                row['features']=[]
                with self.assertRaises(ValueError):select([json.dumps(row),finish],root,target)
