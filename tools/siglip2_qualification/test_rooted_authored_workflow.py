"""Model-free tests of the rooted-only authored workflow's input/output boundaries."""
import copy
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import rooted_authored_workflow as a
from test_authored_probe import good
from authored_probe import compare_result, ANONYMOUS_SCOPE, STAGE_COPY_BYTES
from security import REV, expected_dependencies, STAGES, TOLS

COMMIT = 'a' * 40
OWNER = {'login': 'obra', 'id': 45416}
REPO = {'full_name': 'obra/photo-management', 'id': 1510560201,
        'private': False, 'fork': False, 'owner': OWNER}
WORKFLOW = Path(__file__).resolve().parents[2] / '.github/workflows/siglip2-rooted-authored-retrieval-proof.yml'


def event():
    return {'action': 'labeled', 'repository': REPO, 'sender': OWNER,
            'label': {'name': 'dot-qualify-anonymous-semantic'},
            'pull_request': {'state': 'open', 'draft': False, 'user': OWNER,
                'head': {'ref': 'dot/semantic-anonymous-rooted-retrieval-proof', 'repo': REPO, 'sha': COMMIT},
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
            'seconds': 6.0 if name == 'authored-native' else 2.0, 'peak_sampled_rss_bytes': 1000}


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
    native = dict(good(), stage_copy_bytes=STAGE_COPY_BYTES, stage_copy_ms=2100)
    return {'schema': 1, 'scope': ANONYMOUS_SCOPE, 'platform': 'linux-x86_64',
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
            lambda e: e['label'].update(name='dot-qualify-authored-semantic'),
            lambda e: e['label'].update(name='dot-qualify-rooted-semantic'),
            lambda e: e['sender'].update(login='Obra'),
            lambda e: e['pull_request'].update(draft=True),
            lambda e: e['pull_request']['head'].update(ref='dot/qualify-siglip2'),
            lambda e: e['pull_request']['head'].update(ref='dot/semantic-authored-retrieval-proof'),
            lambda e: e['pull_request']['head'].update(ref='dot/semantic-rooted-authored-retrieval-proof'),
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
               'profile': {'test':True}, 'features':['local-semantic-anonymous-install-qualification', 'local-semantic-pilot'],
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
                         [dict(row,features=[]),finish], [dict(row,features=['local-semantic-pilot']),finish], [dict(row,profile={'test':False}),finish],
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

def preflight():
    return dict(stage(a.PREFLIGHT_STAGE), test_count=1)


def exact_preflight_log():
    return ('running 1 test\n'
            f'test {a.PREFLIGHT_TEST} ... ok\n'
            'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 4279 filtered out; finished in 0.02s\n')


class PreflightTests(unittest.TestCase):
    def test_zero_or_wrong_test_and_duplicate_summary_refused(self):
        raw = exact_preflight_log()
        a.one_exact_native_test(raw)
        for altered in (raw.replace('running 1 test', 'running 0 tests'),
                        raw.replace(a.PREFLIGHT_TEST, 'other_test'),
                        raw.replace('1 passed', '0 passed'),
                        raw.replace('... ok', '... FAILED'), raw + raw):
            with self.subTest(altered=altered), self.assertRaises(ValueError):
                a.one_exact_native_test(altered)

    def test_rooted_real_test_is_only_capped_command_before_fetch(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            work = root/'teststrip-siglip2'
            work.mkdir(mode=0o700)
            (work/'tmp').mkdir(mode=0o700)
            _, exe = SelectionTests().fixture(root)
            selected = work/'engine-test-path'
            selected.write_text(str(exe)+'\n')
            selected.chmod(0o600)
            def run(name, cmd, where, rss, seconds):
                self.assertEqual(name, a.PREFLIGHT_STAGE)
                self.assertEqual(cmd, [str(exe), a.PREFLIGHT_TEST, '--exact', '--ignored',
                                       '--test-threads=1', '--color', 'never'])
                self.assertEqual(where, work)
                self.assertEqual((rss, seconds), a.PREFLIGHT_CAP)
                self.assertFalse((work/'source').exists())
                (work/(name+'.log')).write_text(exact_preflight_log())
                return stage(name)
            with patch.dict(os.environ, {'TMPDIR':str(work/'tmp')}), patch.object(a, 'host_check') as host, patch.object(a, 'run_stage', side_effect=run) as trial:
                a.run_preflight(root, root)
                host.assert_called_once_with(work, a.PLATFORM, 7*a.GIB)
                self.assertEqual(json.loads((work/'rooted-owner-refusal.json').read_text()), preflight())
                with self.assertRaises(ValueError):
                    a.run_preflight(root, root)
                self.assertEqual(trial.call_count, 1)
                (work/'rooted-owner-refusal.json').unlink()
                (work/'source').mkdir(mode=0o700)
                with self.assertRaises(ValueError):
                    a.run_preflight(root, root)
                self.assertEqual(trial.call_count, 1)
                (work/'source').rmdir()
                selected.write_text('/bin/true\n')
                with self.assertRaises(ValueError):
                    a.run_preflight(root, root)
                self.assertEqual(trial.call_count, 1)

    def test_preflight_failed_or_excess_stage_refused(self):
        a.validate_preflight(preflight())
        a.validate_preflight(dict(preflight(), peak_sampled_rss_bytes=0))
        for wrong in (dict(preflight(), test_count=0), dict(preflight(), test_count=True),
                      dict(preflight(), seconds=91), dict(preflight(), peak_sampled_rss_bytes=2*1024**3+1),
                      dict(preflight(), status='failed'), dict(preflight(), extra='/private')):
            with self.assertRaises(ValueError):
                a.validate_preflight(wrong)


class ExportTests(unittest.TestCase):
    def test_exact_scalar_report(self):
        out = a.sanitize(authored(), paired(), preflight(), COMMIT)
        self.assertEqual(out['source_commit'], COMMIT)
        self.assertTrue(out['gate']['pass'])
        self.assertEqual(out['native']['covered'], 2)
        self.assertTrue(out['paired_qualification_passed'])
        self.assertEqual(out['rooted-owner-refusal'], preflight())
        with self.assertRaises(ValueError):
            a.sanitize(authored(), paired(), dict(preflight(),test_count=0), COMMIT)
        for wrong_scope in ('authored-controlled-research-only', 'rooted-authored-controlled-research-only'):
            with self.assertRaises(ValueError):
                a.sanitize(dict(authored(),scope=wrong_scope), paired(), preflight(), COMMIT)
        bad = authored()
        bad['gate']['reference_scores'] = [.3] * 768
        with self.assertRaises(ValueError):
            a.sanitize(bad, paired(), preflight(), COMMIT)

    def test_invalid_gate_or_data_refused(self):
        for change in (
            lambda r: r.update(path='/private/local'),
            lambda r: r['native'].update(photo_path='/private/local'),
            lambda r: r['native'].update(stage_copy_bytes=1),
            lambda r: r['native'].update(stage_copy_ms=89_999),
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
                a.sanitize(bad, paired(), preflight(), COMMIT)
        bad = paired()
        bad['status'] = 'failed'
        with self.assertRaises(ValueError):
            a.sanitize(authored(), bad, preflight(), COMMIT)
        with self.assertRaises(ValueError):
            a.sanitize(authored(), paired(), preflight(), '../private')

    def test_export_uses_owned_new_file_and_rejects_duplicate_keys(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            probe, prior, rooted, out = [root/n for n in ('probe.json','paired.json','rooted.json','out.json')]
            probe.write_text(json.dumps(authored()))
            prior.write_text(json.dumps(paired()))
            rooted.write_text(json.dumps(preflight()))
            a.export_report(probe, prior, rooted, out, COMMIT)
            self.assertEqual(json.loads(out.read_text())['scope'], ANONYMOUS_SCOPE)
            self.assertEqual(out.stat().st_mode & 0o777, 0o600)
            with self.assertRaises(FileExistsError):
                a.export_report(probe, prior, rooted, out, COMMIT)
            alias = root/'alias.json'
            alias.symlink_to(out)
            with self.assertRaises(OSError):
                a.export_report(probe, prior, rooted, alias, COMMIT)
            x = json.dumps(authored())
            probe.write_text('{"schema":1,'+x[1:])
            with self.assertRaises(ValueError):
                a.export_report(probe, prior, rooted, root/'bad.json', COMMIT)

    def test_run_export_derives_fixed_private_destinations(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            work, prior, export = [root/n for n in ('teststrip-siglip2', 'teststrip-siglip2-report', 'teststrip-siglip2-export')]
            for p in (work, prior, export): p.mkdir(mode=0o700)
            (work/'authored-probe-report.json').write_text(json.dumps(authored()))
            (prior/'qualification.json').write_text(json.dumps(paired()))
            with self.assertRaises(FileNotFoundError):
                a.export_from_run(root,COMMIT)
            (work/'rooted-owner-refusal.json').write_text(json.dumps(preflight()))
            a.export_from_run(root, COMMIT)
            self.assertTrue((export/'rooted-anonymous-stage-copy-retrieval.json').is_file())
            (export/'rooted-anonymous-stage-copy-retrieval.json').unlink()
            export.rmdir()
            export.symlink_to(prior, target_is_directory=True)
            with self.assertRaises(ValueError):
                a.export_from_run(root, COMMIT)
            self.assertFalse((prior/'rooted-anonymous-stage-copy-retrieval.json').exists())

    def test_complete_but_failed_comparison_export_is_honest(self):
        bad = authored()
        bad['gate'] = compare_result(bad['native'], [.1,.3])
        bad['status'] = 'failed'
        result = a.sanitize(bad, paired(), preflight(), COMMIT)
        self.assertEqual(result['status'], 'failed')
        self.assertFalse(result['gate']['pass'])


if __name__ == '__main__':
    unittest.main()
