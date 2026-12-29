"""Model-free tests of the optional authored workflow's input/output boundaries."""
import copy
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import authored_workflow as a
from test_authored_probe import good
from authored_probe import compare_result
from security import REV, expected_dependencies, STAGES, TOLS

COMMIT = 'a' * 40
OWNER = {'login': 'obra', 'id': 45416}
REPO = {'full_name': 'obra/photo-management', 'id': 1510560201,
        'private': False, 'fork': False, 'owner': OWNER}
WORKFLOW = Path(__file__).resolve().parents[2] / '.github/workflows/siglip2-authored-retrieval-proof.yml'


def event():
    return {'action': 'labeled', 'repository': REPO, 'sender': OWNER,
            'label': {'name': 'dot-qualify-authored-semantic'},
            'pull_request': {'state': 'open', 'draft': False, 'user': OWNER,
                'head': {'ref': 'dot/semantic-authored-retrieval-proof', 'repo': REPO, 'sha': COMMIT},
                'base': {'ref': 'main', 'repo': REPO}}}


def context(event_path):
    return {'GITHUB_EVENT_PATH': str(event_path), 'GITHUB_EVENT_NAME': 'pull_request',
            'GITHUB_REPOSITORY': 'obra/photo-management', 'GITHUB_REPOSITORY_ID': '1510560201',
            'GITHUB_REPOSITORY_OWNER': 'obra', 'GITHUB_REPOSITORY_OWNER_ID': '45416',
            'GITHUB_ACTOR': 'obra', 'GITHUB_ACTOR_ID': '45416',
            'GITHUB_TRIGGERING_ACTOR': 'obra', 'QUALIFICATION_SOURCE_COMMIT': COMMIT,
            'GITHUB_REF': 'refs/pull/47/merge'}


def stage(name):
    return {'stage': name, 'status': 'passed', 'exit_code': 0,
            'seconds': 2.0, 'peak_sampled_rss_bytes': 1000}


def paired_gate():
    def features(n):
        return {'per_row_cosine': [1.0] * n, 'per_row_raw_relative_l2': [0.0] * n,
                'per_row_max_abs_normalized_component': [0.0] * n,
                'min_cosine': 1.0, 'max_raw_relative_l2': 0.0, 'max_abs_normalized_component': 0.0}
    return {'pass': True, 'errors': [], 'thresholds': TOLS,
            'robust_top1_count': 8, 'robust_top1_preserved': 8, 'top3_overlap_mean': 1.0,
            'pixel_max_abs': 0.0, 'token_numeric_mismatch_count': 0,
            'image_features': features(8), 'text_features': features(13),
            'crossmodal_max_abs_score_delta': 0.0}


def paired():
    deps = expected_dependencies('linux-x86_64')
    rows = [stage(name) for name in STAGES]
    for row in rows:
        if row['stage'].startswith(('image-', 'text-')):
            row['native_timing'] = {'load_ms': 1., 'per_row_infer_ms': [1.] * (8 if row['stage'].startswith('image-') else 13)}
    sizes = {'model.safetensors': 1_500_800_904, 'config.json': 10, 'preprocessor_config.json': 10,
             'tokenizer.json': 34_363_039, 'tokenizer.model': 10, 'tokenizer_config.json': 10, 'special_tokens_map.json': 10}
    return {'schema': 1, 'qualification_only': True, 'platform': 'linux-x86_64',
            'status': 'passed', 'stage': 'paired_offline', 'source_revision': REV,
            'sizes_bytes': sizes, 'total_bytes': sum(sizes.values()), 'dependencies': deps,
            'resource_limits': {'rss_bytes': 7 * 1024**3, 'disk_free_bytes': 3 * 1024**3,
                                'rss_poll_seconds': .1, 'strict_stage_timeouts': True,
                                'network': 'runner namespace/profile boundary required; offline library flags additional'},
            'reference': {'runtime_versions': {x: deps[x] for x in ('transformers', 'torch', 'tokenizers', 'pillow', 'numpy')},
                          'processor_classes': {'processor': 'SiglipProcessor', 'image': 'SiglipImageProcessor', 'tokenizer': 'GemmaTokenizerFast'},
                          'official_special_ids': {'pad_token_id': 0, 'eos_token_id': 1, 'bos_token_id': 2, 'unk_token_id': 3},
                          'tensor_count': 408, 'image_count': 8, 'text_count': 13,
                          'timing': {'load_and_prepare_seconds': 1, 'image_infer_ms': [1] * 8, 'text_infer_ms': [1] * 13}},
            'stages': rows, 'gate-prepared': paired_gate(), 'gate-native': paired_gate()}


def authored():
    native = good()
    return {'schema': 1, 'scope': 'authored-controlled-research-only', 'platform': 'linux-x86_64',
            'source_revision': REV, 'status': 'passed', 'authored-native': stage('authored-native'),
            'authored-reference': stage('authored-reference'), 'native': native,
            'gate': compare_result(native, [.3001, .0999])}


class GuardTests(unittest.TestCase):
    def check(self, value, **overrides):
        # Execute the exact inline pre-check shipped in YAML; no checkout-derived
        # helper can influence approval before the trusted trigger is proved.
        lines = WORKFLOW.read_text().splitlines()
        begin = lines.index("          /usr/bin/python3 - <<'PY'")
        end = lines.index('          PY', begin+1)
        script = '\n'.join(line[10:] for line in lines[begin+1:end])
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / 'event.json'
            path.write_text(json.dumps(value))
            return subprocess.run([sys.executable, '-c', script], env=dict(context(path), **overrides),
                                  capture_output=True, check=False).returncode

    def test_exact_owner_ready_pr_only(self):
        self.assertEqual(self.check(event()), 0)
        for change in (
            lambda e: e.update(action='synchronize'),
            lambda e: e['label'].update(name='ci'),
            lambda e: e['sender'].update(login='Obra'),
            lambda e: e['pull_request'].update(draft=True),
            lambda e: e['pull_request']['head'].update(ref='dot/qualify-siglip2'),
            lambda e: e['pull_request']['head'].update(sha='b'*40),
            lambda e: e['pull_request']['head']['repo'].update(fork=True),
            lambda e: e['repository'].update(private=True),
            lambda e: e['pull_request']['base'].update(ref='other'),
            lambda e: e['pull_request']['user'].update(id=999),
        ):
            bad = copy.deepcopy(event())
            change(bad)
            self.assertNotEqual(self.check(bad), 0)
        for name, value in [('GITHUB_TRIGGERING_ACTOR','other'), ('GITHUB_EVENT_NAME','push'),
                            ('GITHUB_ACTOR_ID', '1'), ('GITHUB_REPOSITORY_ID', '0'),
                            ('GITHUB_EVENT_NAME', 'workflow_dispatch'), ('QUALIFICATION_SOURCE_COMMIT','x')]:
            self.assertNotEqual(self.check(event(), **{name: value}), 0)


class SelectionTests(unittest.TestCase):
    def fixture(self, root):
        root = Path(root)
        source = root / 'crates/engine/src/lib.rs'
        source.parent.mkdir(parents=True)
        source.touch()
        executable = root / 'target/x86_64-unknown-linux-gnu/debug/deps/lightcraft_engine-0123456789abcdef'
        executable.parent.mkdir(parents=True)
        executable.write_bytes(b'\x7fELF\x02\x01'+b'\0'*12+b'\x3e\x00'+b'\0'*44)
        executable.chmod(0o700)
        row = {'reason': 'compiler-artifact',
               'package_id': 'path+'+str((root/'crates/engine').as_uri())+'#lightcraft-engine@0.24.0',
               'manifest_path': str(root/'crates/engine/Cargo.toml'),
               'target': {'kind':['lib'], 'crate_types':['lib'], 'name':'lightcraft_engine', 'src_path':str(source), 'test':True},
               'profile': {'test':True}, 'features':['local-semantic-pilot'],
               'executable': str(executable)}
        return row, executable

    def records(self, *rows):
        return io.BytesIO(('\n'.join(json.dumps(row) for row in rows)+'\n').encode())

    def test_only_exact_test_artifact_and_successful_build(self):
        with tempfile.TemporaryDirectory() as temp:
            row, exe = self.fixture(temp)
            finish = {'reason':'build-finished', 'success':True}
            self.assertEqual(a.select_binary(self.records(row, finish), Path(temp)), exe)
            for rows in ([row], [row,row,finish], [row,dict(finish,success=False)],
                         [dict(row,features=[]),finish], [dict(row,profile={'test':False}),finish],
                         [dict(row,executable='/bin/true'),finish], [dict(row,package_id='registry+untrusted'),finish]):
                with self.assertRaises(ValueError):
                    a.select_binary(self.records(*rows), Path(temp))
            duplicated = json.dumps(row).replace('{', '{"reason":"compiler-artifact",', 1)
            with self.assertRaises(ValueError):
                a.select_binary(io.BytesIO((duplicated+'\n'+json.dumps(finish)+'\n').encode()), Path(temp))
            exe.unlink()
            exe.symlink_to('/bin/true')
            with self.assertRaises(ValueError):
                a.select_binary(self.records(row, finish), Path(temp))

    def test_cargo_1101_unit_build_directory(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            row, old = self.fixture(temp)
            exe = old.parent.parent / 'build/lightcraft-engine/0123456789abcdef/out' / old.name
            exe.parent.mkdir(parents=True)
            old.rename(exe)
            finish = {'reason':'build-finished', 'success':True}
            row.update(executable=str(exe))
            self.assertEqual(a.select_binary(self.records(row, finish), root), exe)
            for path in (
                exe.parent.parent.parent / 'ffffffffffffffff/out' / exe.name,
                exe.parent.parent.parent.parent / 'other/0123456789abcdef/out' / exe.name,
            ):
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(exe.read_bytes())
                path.chmod(0o700)
                with self.assertRaises(ValueError):
                    a.select_binary(self.records(dict(row, executable=str(path)), finish), root)

class ExportTests(unittest.TestCase):
    def test_exact_scalar_report(self):
        out = a.sanitize(authored(), paired(), COMMIT)
        self.assertEqual(out['source_commit'], COMMIT)
        self.assertTrue(out['gate']['pass'])
        self.assertEqual(out['native']['covered'], 2)
        self.assertTrue(out['paired_qualification_passed'])
        bad = authored()
        bad['gate']['reference_scores'] = [.3] * 768
        with self.assertRaises(ValueError):
            a.sanitize(bad, paired(), COMMIT)

    def test_invalid_gate_or_data_refused(self):
        for change in (
            lambda r: r.update(path='/private/local'),
            lambda r: r['native'].update(photo_path='/private/local'),
            lambda r: r['authored-native'].update(peak_sampled_rss_bytes=2*1024**3+1),
            lambda r: r['authored-reference'].update(seconds=901),
            lambda r: r['gate'].update(maximum_score_delta=.25),
            lambda r: r['gate'].update(native_red_first=1),
            lambda r: r['gate'].update(reference_red_margin=float('nan')),
            lambda r: r.update(source_revision='b'*40),
        ):
            bad = authored()
            change(bad)
            with self.assertRaises(ValueError):
                a.sanitize(bad, paired(), COMMIT)
        bad = paired()
        bad['status'] = 'failed'
        with self.assertRaises(ValueError):
            a.sanitize(authored(), bad, COMMIT)
        with self.assertRaises(ValueError):
            a.sanitize(authored(), paired(), '../private')

    def test_export_uses_owned_new_file_and_rejects_duplicate_keys(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            probe, prior, out = [root/n for n in ('probe.json','paired.json','out.json')]
            probe.write_text(json.dumps(authored()))
            prior.write_text(json.dumps(paired()))
            a.export_report(probe, prior, out, COMMIT)
            self.assertEqual(json.loads(out.read_text())['scope'], 'authored-controlled-research-only')
            self.assertEqual(out.stat().st_mode & 0o777, 0o600)
            with self.assertRaises(FileExistsError):
                a.export_report(probe, prior, out, COMMIT)
            alias = root/'alias.json'
            alias.symlink_to(out)
            with self.assertRaises(OSError):
                a.export_report(probe, prior, alias, COMMIT)
            x = json.dumps(authored())
            probe.write_text('{"schema":1,'+x[1:])
            with self.assertRaises(ValueError):
                a.export_report(probe, prior, root/'bad.json', COMMIT)

    def test_run_export_derives_fixed_private_destinations(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            work, prior, export = [root/n for n in ('teststrip-siglip2', 'teststrip-siglip2-report', 'teststrip-siglip2-export')]
            for p in (work, prior, export): p.mkdir(mode=0o700)
            (work/'authored-probe-report.json').write_text(json.dumps(authored()))
            (prior/'qualification.json').write_text(json.dumps(paired()))
            a.export_from_run(root, COMMIT)
            self.assertTrue((export/'authored-retrieval.json').is_file())
            (export/'authored-retrieval.json').unlink()
            export.rmdir()
            export.symlink_to(prior, target_is_directory=True)
            with self.assertRaises(ValueError):
                a.export_from_run(root, COMMIT)
            self.assertFalse((prior/'authored-retrieval.json').exists())

    def test_complete_but_failed_comparison_export_is_honest(self):
        bad = authored()
        bad['gate'] = compare_result(bad['native'], [.1,.3])
        bad['status'] = 'failed'
        result = a.sanitize(bad, paired(), COMMIT)
        self.assertEqual(result['status'], 'failed')
        self.assertFalse(result['gate']['pass'])


if __name__ == '__main__':
    unittest.main()
