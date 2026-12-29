"""Bounded build-artifact selection and scalar export for authored research CI."""
import argparse
import json
import os
from pathlib import Path
import re
import stat
import sys

from authored_probe import compare_result, parse_native
from runner import assert_offline
from security import REV, read_report, validate_report, integer, number, keys, need, unique

GIB = 1024**3
RUNNER = 'ubuntu-24.04'
PLATFORM = 'linux-x86_64'
TARGET = 'x86_64-unknown-linux-gnu'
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
             and event.get('features') == ['local-semantic-pilot']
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


def sanitize(probe, paired, source_commit):
    """Emit only fixed scalars from a complete paired+authored run.

    A completed numerical comparison may legitimately fail; preserve that
    status. Incomplete/invalid setup or execution does not produce an artifact.
    """
    need(type(source_commit) is str and re.fullmatch('[0-9a-f]{40}', source_commit) is not None)
    validate_report(paired, PLATFORM)
    need(paired['status'] == 'passed' and paired['source_revision'] == REV)
    for row in paired['stages']:
        need(number(row['seconds'], 0, PAIR_SECONDS[row['stage']])
             and integer(row['peak_sampled_rss_bytes'], 1, 7 * GIB))

    keys(probe, {'schema', 'scope', 'platform', 'source_revision', 'status',
                 'authored-native', 'authored-reference', 'native', 'gate'})
    need(type(probe['schema']) is int and probe['schema'] == 1
         and probe['scope'] == 'authored-controlled-research-only'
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

    native = parse_native('semantic_authored_probe ' + json.dumps(probe['native'], allow_nan=False))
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
        'schema': 1, 'scope': 'authored-controlled-research-only', 'platform': PLATFORM,
        'runner_label': RUNNER, 'source_commit': source_commit, 'source_revision': REV,
        'status': probe['status'], 'paired_qualification_passed': True,
        'paired_native_robust_top1_count': paired['gate-native']['robust_top1_count'],
        'paired_native_robust_top1_preserved': paired['gate-native']['robust_top1_preserved'],
        'authored-native': stages['authored-native'],
        'authored-reference': stages['authored-reference'],
        'native': native, 'gate': expected,
    }


def export_report(probe_path, paired_path, destination, source_commit):
    clean = sanitize(read_report(probe_path), read_report(paired_path), source_commit)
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
                  export / 'authored-retrieval.json', source_commit)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    sub = p.add_subparsers(dest='mode', required=True)
    select = sub.add_parser('select')
    select.add_argument('--workspace', type=Path, required=True)
    export = sub.add_parser('export')
    export.add_argument('--run-temp', type=Path, required=True)
    export.add_argument('--source-commit', required=True)
    args = p.parse_args()
    try:
        if args.mode == 'select':
            print(select_binary(sys.stdin.buffer, args.workspace))
        else:
            assert_offline(PLATFORM)
            export_from_run(args.run_temp, args.source_commit)
    except Exception as e:
        print('authored workflow refused:', type(e).__name__, file=sys.stderr)
        return 1
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
