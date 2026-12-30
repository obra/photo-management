"""Bounded build-artifact selection and scalar export for rooted authored research CI."""
import argparse
import json
import os
from pathlib import Path
import re
import stat
import sys

from authored_probe import compare_result, parse_native, ANONYMOUS_SCOPE, STAGE_COPY_BYTES
from runner import assert_offline, host_check, run_stage, save_report
from security import REV, read_report, validate_report, integer, number, keys, need, unique

GIB = 1024**3
RUNNER = 'ubuntu-24.04'
PLATFORM = 'linux-x86_64'
TARGET = 'x86_64-unknown-linux-gnu'
ROOTED_SCOPE = ANONYMOUS_SCOPE
PREFLIGHT_TEST = 'survey::native::tests::semantic_rooted_authored_anonymous_copy_owner_retirement_refuses_rank_publication'
PREFLIGHT_STAGE = 'rooted-owner-refusal'
PREFLIGHT_CAP = (2 * 1024**3, 90)
MAX_CARGO_BYTES = 64 * 1024**2
MAX_CARGO_LINE = 4 * 1024**2
STAGE_CAPS = {
    'authored-native': (2 * GIB, 180),
    'authored-reference': (7 * GIB, 900),
}
PAIR_SECONDS = {'reference': 900, 'prepare': 60,
                'image-prepared': 480, 'text-prepared': 480, 'gate-prepared': 60,
                'image-native': 480, 'text-native': 480, 'gate-native': 60}


def select_binary(stream, workspace):
    """Select one executable from the exact clean Cargo lib-test invocation.

    Read a bounded JSON stream, not guessed paths or ls/glob. Artifact filename
    convention is Cargo metadata, not a computed content check.
    """
    need(workspace.is_absolute() and workspace.resolve(strict=True) == workspace)
    engine = workspace / 'crates/engine'
    manifest = str(engine / 'Cargo.toml')
    package_pattern = re.escape('path+' + engine.as_uri() + '#lightcraft-engine@') + r'[0-9]+\.[0-9]+\.[0-9]+(?:-[A-Za-z0-9.-]+)?'
    target_dir = workspace / 'target' / TARGET / 'debug'
    total, candidate, finished = 0, None, False
    while True:
        line = stream.readline(MAX_CARGO_LINE + 1)
        if not line:
            break
        total += len(line)
        need(total <= MAX_CARGO_BYTES and len(line) <= MAX_CARGO_LINE)
        event = json.loads(line, object_pairs_hook=unique)
        need(type(event) is dict and not finished)
        if event.get('reason') == 'build-finished':
            need(event.get('success') is True)
            finished = True
            continue
        if event.get('reason') != 'compiler-artifact':
            continue
        if event.get('manifest_path') != manifest:
            continue
        target, profile = event.get('target', {}), event.get('profile', {})
        if target.get('kind') != ['lib'] or profile.get('test') is not True:
            continue
        need(candidate is None and target.get('name') == 'lightcraft_engine'
             and target.get('src_path') == str(engine / 'src/lib.rs')
             and target.get('crate_types') == ['lib'] and target.get('test') is True
             and type(event.get('package_id')) is str
             and re.fullmatch(package_pattern, event['package_id']) is not None
             and sorted(event.get('features', [])) == ['local-semantic-anonymous-install-qualification', 'local-semantic-pilot']
             and type(event.get('executable')) is str)
        exe = Path(event['executable'])
        # Cargo 1.101 can report its per-unit build output instead of the
        # conventional deps link. Bind both to the exact target and unit name.
        unit = re.fullmatch(r'lightcraft_engine-([0-9a-f]{16})', exe.name)
        need(unit is not None)
        need(exe.parent in (target_dir / 'deps',
                            target_dir / 'build/lightcraft-engine' / unit.group(1) / 'out')
             and exe.resolve(strict=True) == exe)
        fd = os.open(exe, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
        with os.fdopen(fd, 'rb') as f:
            st = os.fstat(f.fileno())
            # Minimal actual executable-type witness, not a content hash.
            header = f.read(20)
            need(stat.S_ISREG(st.st_mode) and st.st_uid == os.geteuid()
                 and st.st_mode & stat.S_IXUSR != 0 and 20 <= st.st_size <= GIB
                 and header[:6] == b'\x7fELF\x02\x01' and header[18:20] == b'\x3e\x00')
        candidate = exe
    need(finished and candidate is not None)
    return candidate


def selected_preflight_binary(work, workspace):
    # Only the fixed path written by this run's already successful selector;
    # no arbitrary path argument or model-path input.
    need(workspace.is_absolute() and workspace.resolve(strict=True) == workspace)
    fd = os.open(work / 'engine-test-path', os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, 'rb') as f:
        st = os.fstat(f.fileno())
        need(stat.S_ISREG(st.st_mode) and st.st_nlink == 1 and st.st_uid == os.geteuid()
             and st.st_mode & 0o077 == 0 and 0 < st.st_size <= 2048)
        raw = f.read(2049)
    need(len(raw) <= 2048 and raw.endswith(b'\n') and raw.count(b'\n') == 1)
    exe = Path(raw[:-1].decode('utf-8'))
    unit = re.fullmatch(r'lightcraft_engine-([0-9a-f]{16})', exe.name)
    target_dir = workspace / 'target' / TARGET / 'debug'
    need(unit is not None and exe.is_absolute()
         and exe.parent in (target_dir / 'deps',
                            target_dir / 'build/lightcraft-engine' / unit.group(1) / 'out')
         and exe.resolve(strict=True) == exe and exe.is_file())
    return exe


def validate_preflight(row):
    keys(row, {'stage', 'status', 'exit_code', 'seconds', 'peak_sampled_rss_bytes', 'test_count'})
    # A model-free test can exit before the first sampled RSS observation.
    # Zero is not evidence of zero memory use, only that no positive sample
    # was captured; the same polling cap remains in force.
    rss, seconds = PREFLIGHT_CAP
    need(row['stage'] == PREFLIGHT_STAGE and row['status'] == 'passed'
         and integer(row['exit_code'], 0, 0) and number(row['seconds'], 0, seconds)
         and integer(row['peak_sampled_rss_bytes'], 0, rss)
         and integer(row['test_count'], 1, 1))
    return row


def one_exact_native_test(raw):
    # libtest returns success even for zero matches. Require one observed
    # named test and its successful one-test summary, not exit code alone.
    need(len(raw) <= 4 * 1024**2)
    lines = raw.splitlines()
    need(lines.count('running 1 test') == 1
         and lines.count(f'test {PREFLIGHT_TEST} ... ok') == 1)
    summaries = [line for line in lines if line.startswith('test result:')]
    need(len(summaries) == 1 and re.fullmatch(
        r'test result: ok\. 1 passed; 0 failed; 0 ignored; 0 measured; [0-9]+ filtered out; finished in [0-9]+(?:\.[0-9]+)?s',
        summaries[0]) is not None)


def run_preflight(run_temp, workspace):
    need(run_temp.is_absolute() and run_temp.resolve(strict=True) == run_temp)
    work = run_temp / 'teststrip-siglip2'
    for path in (work, work / 'tmp'):
        st = path.lstat()
        need(stat.S_ISDIR(st.st_mode) and st.st_uid == os.geteuid() and st.st_mode & 0o077 == 0)
    need(os.environ.get('TMPDIR') == str(work / 'tmp'))
    need(not (work / 'source').exists() and not (work / 'rooted-owner-refusal.json').exists())
    exe = selected_preflight_binary(work, workspace)
    # Existing host admission with extra disk room for both named staged
    # source and anonymous copy, before fetching any model.
    host_check(work, PLATFORM, 7 * GIB)
    rss, seconds = PREFLIGHT_CAP
    row = run_stage(PREFLIGHT_STAGE, [str(exe), PREFLIGHT_TEST, '--exact', '--ignored',
                    '--test-threads=1', '--color', 'never'], work, rss, seconds)
    need(row['status'] == 'passed' and row['exit_code'] == 0)
    log = work / (PREFLIGHT_STAGE + '.log')
    need(log.stat().st_size <= 4 * 1024**2)
    one_exact_native_test(log.read_text(encoding='utf8'))
    row['test_count'] = 1
    validate_preflight(row)
    save_report(row, work / 'rooted-owner-refusal.json')


def sanitize(probe, paired, preflight, source_commit):
    """Emit only fixed scalars from a complete paired+authored run.

    A completed numerical comparison may legitimately fail; preserve that
    status. Incomplete/invalid setup or execution does not produce an artifact.
    """
    need(type(source_commit) is str and re.fullmatch('[0-9a-f]{40}', source_commit) is not None)
    validate_preflight(preflight)
    validate_report(paired, PLATFORM)
    need(paired['status'] == 'passed' and paired['source_revision'] == REV)
    for row in paired['stages']:
        need(number(row['seconds'], 0, PAIR_SECONDS[row['stage']])
             and integer(row['peak_sampled_rss_bytes'], 1, 7 * GIB))

    keys(probe, {'schema', 'scope', 'platform', 'source_revision', 'status',
                 'authored-native', 'authored-reference', 'native', 'gate'})
    need(type(probe['schema']) is int and probe['schema'] == 1
         and probe['scope'] == ROOTED_SCOPE
         and probe['platform'] == PLATFORM and probe['source_revision'] == REV
         and probe['status'] in ('passed', 'failed'))
    stages = {}
    for name, (rss, limit) in STAGE_CAPS.items():
        row = probe[name]
        keys(row, {'stage', 'status', 'exit_code', 'seconds', 'peak_sampled_rss_bytes'})
        need(row['stage'] == name and row['status'] == 'passed'
             and integer(row['exit_code'], 0, 0) and number(row['seconds'], 0, limit)
             and integer(row['peak_sampled_rss_bytes'], 1, rss))
        stages[name] = row

    native = parse_native('semantic_authored_anonymous_stage_copy ' + json.dumps(probe['native'], allow_nan=False), True)
    need(paired['sizes_bytes']['model.safetensors'] == 1_500_800_904
         and paired['sizes_bytes']['tokenizer.json'] == 34_363_039
         and native['stage_copy_bytes'] == STAGE_COPY_BYTES
         and native['stage_copy_ms'] + native['elapsed_ms'] <= 1000 * stages['authored-native']['seconds'] + 1000)
    gate = probe['gate']
    keys(gate, {'pass', 'reference_scores', 'maximum_score_delta', 'reference_red_margin',
                'robust_reference_red_first', 'native_red_first', 'score_delta_limit', 'reference_margin_floor'})
    for name in ('pass', 'robust_reference_red_first', 'native_red_first'):
        need(type(gate[name]) is bool)
    for name in ('maximum_score_delta', 'score_delta_limit', 'reference_margin_floor'):
        need(number(gate[name], 0, 2.000002))
    need(number(gate['reference_red_margin'], -2.000002, 2.000002))
    expected = compare_result(native, gate['reference_scores'])
    need(gate == expected and (probe['status'] == 'passed') == gate['pass'])
    return {
        'schema': 1, 'scope': ROOTED_SCOPE, 'platform': PLATFORM,
        'runner_label': RUNNER, 'source_commit': source_commit, 'source_revision': REV,
        'status': probe['status'], 'paired_qualification_passed': True,
        'rooted-owner-refusal': preflight,
        'paired_native_robust_top1_count': paired['gate-native']['robust_top1_count'],
        'paired_native_robust_top1_preserved': paired['gate-native']['robust_top1_preserved'],
        'authored-native': stages['authored-native'],
        'authored-reference': stages['authored-reference'],
        'native': native, 'gate': expected,
    }


def export_report(probe_path, paired_path, preflight_path, destination, source_commit):
    clean = sanitize(read_report(probe_path), read_report(paired_path), read_report(preflight_path), source_commit)
    raw = json.dumps(clean, allow_nan=False, indent=2).encode()
    need(len(raw) <= 8192)
    # Exactly one new regular JSON, never a directory or symlink.
    fd = os.open(destination, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
    with os.fdopen(fd, 'wb') as f:
        f.write(raw)


def export_from_run(run_temp, source_commit):
    """Only the fixed, privately created directories of this runner invocation."""
    need(run_temp.is_absolute() and run_temp.resolve(strict=True) == run_temp)
    work, prior, export = [run_temp / n for n in
                           ('teststrip-siglip2', 'teststrip-siglip2-report', 'teststrip-siglip2-export')]
    for path in (work, prior, export):
        st = path.lstat()
        need(stat.S_ISDIR(st.st_mode) and st.st_uid == os.geteuid() and st.st_mode & 0o077 == 0)
    export_report(work / 'authored-probe-report.json', prior / 'qualification.json',
                  work / 'rooted-owner-refusal.json', export / 'rooted-anonymous-stage-copy-retrieval.json', source_commit)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    sub = p.add_subparsers(dest='mode', required=True)
    select = sub.add_parser('select')
    select.add_argument('--workspace', type=Path, required=True)
    preflight = sub.add_parser('preflight')
    preflight.add_argument('--workspace', type=Path, required=True)
    preflight.add_argument('--run-temp', type=Path, required=True)
    export = sub.add_parser('export')
    export.add_argument('--run-temp', type=Path, required=True)
    export.add_argument('--source-commit', required=True)
    args = p.parse_args()
    try:
        if args.mode == 'select':
            print(select_binary(sys.stdin.buffer, args.workspace))
        elif args.mode == 'preflight':
            assert_offline(PLATFORM)
            run_preflight(args.run_temp, args.workspace)
        else:
            assert_offline(PLATFORM)
            export_from_run(args.run_temp, args.source_commit)
    except Exception as e:
        print('rooted authored workflow refused:', type(e).__name__, file=sys.stderr)
        return 1
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
