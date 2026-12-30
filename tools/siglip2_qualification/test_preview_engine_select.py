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
    def test_compiler_error_diagnostic_survives_bounded_selector(self):
        import contextlib,io
        from select_preview_engine import select_combined
        record=dict(reason='compiler-message',message=dict(level='error',rendered='error[E0616]: private field\n'+'x'*40000))
        for fn,target in ((select,'x86_64-unknown-linux-gnu'),(select_combined,'x86_64-unknown-linux-gnu')):
            stderr=io.StringIO()
            with contextlib.redirect_stderr(stderr),self.assertRaises(ValueError):
                fn(map(json.dumps,[record,dict(reason='build-finished',success=False)]),Path('/owned'),target)
            self.assertIn('error[E0616]: private field',stderr.getvalue())
            self.assertLessEqual(len(stderr.getvalue()),16384)
    def test_combined_cargo_build_out_exact_package_and_executable_hash(self):
        from select_preview_engine import select_combined
        import contextlib,io
        with tempfile.TemporaryDirectory() as td:
            root=Path(td);target='x86_64-unknown-linux-gnu';debug=root/'target'/target/'debug';rows=[]
            for name,package,folder,features in [('lightcraft_engine','lightcraft-engine','engine',['denoise','local-semantic-pilot']),('lightcraft_ui_egui','lightcraft-ui-egui','ui-egui',['local-semantic-preview'])]:
                suffix='0123456789abcdef'
                exe=debug/'build'/package/suffix/'out'/(name+'-'+suffix)
                exe.parent.mkdir(parents=True);exe.touch();exe.chmod(0o700)
                rows.append(dict(reason='compiler-artifact',target=dict(name=name,kind=['lib'],src_path=str(root/'crates'/folder/'src/lib.rs')),profile={'test':True},features=features,executable=str(exe)))
            finish=dict(reason='build-finished',success=True)
            self.assertEqual(select_combined(map(json.dumps,rows+[finish]),root,target),tuple(Path(r['executable']) for r in rows))
            for bad_parent in (debug/'build'/'other-package'/'0123456789abcdef'/'out',debug/'build'/'lightcraft-engine'/'1111111111111111'/'out'):
                bad_parent.mkdir(parents=True);bad=bad_parent/'lightcraft_engine-0123456789abcdef';bad.touch();bad.chmod(0o700)
                record=dict(rows[0],executable=str(bad));drained=[]
                def records():
                    for r in (record,rows[1],finish):
                        drained.append(r);yield json.dumps(r)
                stderr=io.StringIO()
                with contextlib.redirect_stderr(stderr),self.assertRaises(ValueError):
                    select_combined(records(),root,target)
                self.assertEqual(len(drained),3)
                self.assertIn('wrong combined executable',stderr.getvalue())
                self.assertLess(len(stderr.getvalue()),1024)
