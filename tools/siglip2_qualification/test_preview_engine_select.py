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
    def test_exact_combined_linux(self):
        from select_preview_engine import select_combined
        with tempfile.TemporaryDirectory() as td:
            root=Path(td);target='x86_64-unknown-linux-gnu';deps=root/'target'/target/'debug/deps';deps.mkdir(parents=True);rows=[]
            for name,folder,features in [('lightcraft_engine','engine',['denoise','local-semantic-pilot']),('lightcraft_ui_egui','ui-egui',['local-semantic-preview'])]:
                exe=deps/(name+'-0123456789abcdef');exe.touch();exe.chmod(0o700)
                rows.append(dict(reason='compiler-artifact',target=dict(name=name,kind=['lib'],src_path=str(root/'crates'/folder/'src/lib.rs')),profile={'test':True},features=features,executable=str(exe)))
            finish=dict(reason='build-finished',success=True)
            run=lambda data:select_combined(map(json.dumps,data),root,target)
            self.assertEqual(run(rows+[finish]),tuple(Path(r['executable']) for r in rows))
            for bad in ([rows[0],finish],rows+[rows[0],finish],rows,[dict(rows[0],features=['local-semantic-pilot']),rows[1],finish]):
                with self.assertRaises(ValueError):run(bad)
