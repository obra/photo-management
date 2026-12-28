"""Stage and smoke-test an experimental native build; no signing keys or releases."""

import argparse
import json
import os
from pathlib import Path
import platform
import shutil
import stat
import struct
import subprocess
import tarfile
import tempfile
import tomllib
import zipfile

ROOT = Path(__file__).resolve().parents[1]
PLATFORMS = {
    "linux-x86_64": ("Linux", "x86_64"),
    "macos-arm64": ("Darwin", "arm64"),
    "macos-x86_64": ("Darwin", "x86_64"),
    "windows-x64": ("Windows", "AMD64"),
}
WARN = """Experimental Teststrip alpha -- CI artifact, not a release.
Use only a new disposable library or --memory. Do not open your real photo archive.
These binaries have only been built and smoke-tested on the named GitHub-hosted runner.
No GUI, installer, archive-safety, GPU, or older-OS qualification is implied.
No publisher signature, notarization, installer or update channel. macOS is ad-hoc signed;
Gatekeeper may reject it. Windows SmartScreen may warn. Do not disable OS security.
Optional HEIF decoding and additional craft-fonts are not included in this portable alpha.
Some non-Latin text, notably Japanese/Chinese, may be missing glyphs.
"""


NIMA_LEGAL = ('LICENSE-APACHE-NIMA', 'NIMA-NOTICE.txt', 'NIMA-PROVENANCE.json')


def stage_nima_legal(data, stage, source):
    """Only approved generated legal/provenance metadata, never raw weights.
    The model's own bytes are immutable in the executable and exercised by
    native package smoke. No separate model path/import or digest here.
    """
    from nima_pack.proof_gate import check_provenance, RAW_BYTES
    require_files = {*NIMA_LEGAL, "model.onnx"}
    if not data.is_dir() or data.is_symlink() or {f.name for f in data.iterdir()} != require_files:
        raise ValueError("Unexpected NIMA build data")
    for name in require_files:
        st = (data / name).lstat()
        if not stat.S_ISREG(st.st_mode):
            raise ValueError("Nonregular NIMA build data")
        if name == "model.onnx":
            if st.st_size != RAW_BYTES:
                raise ValueError("Unexpected NIMA model length")
        elif not 0 < st.st_size <= 32 << 10:
            raise ValueError("Invalid NIMA legal/provenance file size")
    p = json.loads((data / "NIMA-PROVENANCE.json").read_text(encoding="utf8"))
    run = int(os.environ["GITHUB_RUN_ID"])
    check_provenance(p, source, run)
    license_text = (data / "LICENSE-APACHE-NIMA").read_text(encoding="utf8")
    if not all(s in license_text for s in ("Apache License", "Version 2.0", "idealo internet GmbH")):
        raise ValueError("Missing NIMA upstream licence")
    notice = (data / "NIMA-NOTICE.txt").read_text(encoding="utf8")
    if not all(s in notice for s in ("idealo", "AVA", "Apache", "disabled")):
        raise ValueError("Missing NIMA attribution/training-rights notice")
    for name in NIMA_LEGAL:
        shutil.copy2(data / name, stage / name)


def stage_payload(root, binaries, stage, target, source, *, cli_only=False, nima_data=None):
    """Create a fresh payload; keep exact upstream notice and licence texts."""
    if cli_only and target != "linux-x86_64":
        raise ValueError("CLI-only candidate proof is Linux x86-64 only")
    if nima_data is not None and (cli_only or target not in ("linux-x86_64", "macos-arm64")):
        raise ValueError("Embedded NIMA variant requires supported full native build")
    suffix = ".exe" if target.startswith("windows") else ""
    app_file = None if cli_only else binaries / ("teststrip" + suffix)
    cli_file = binaries / ("teststrip-cli" + suffix)
    for f in (app_file, cli_file):
        if f is not None and not f.is_file():
            raise FileNotFoundError(f)
    stage.mkdir()
    for src in (
        "README.md", "LICENSE-MIT", "LICENSE-APACHE", "NOTICE",
        "assets/ATTRIBUTION.md", "assets/fonts/OFL-Inter.txt", "assets/fonts/OFL-NotoSerif.txt", "assets/fonts/OFL-CormorantGaramond.txt",
    ):
        shutil.copy2(root / src, stage / Path(src).name)
    shutil.copy2(root / "assets/app-icon/LICENSE.txt", stage / "ICON-LICENSE.txt")
    warn = WARN if not cli_only else WARN + "\nPre-merge CLI proof only; not a full desktop alpha package.\n"
    if nima_data is not None:
        stage_nima_legal(nima_data, stage, source)
        warn += "\nThis explicit native variant includes the local NIMA model; disabled until licence-acknowledged Enable.\n"
    (stage / "ALPHA.txt").write_text(warn, encoding="utf-8")
    (stage / "BUILD-SOURCE.txt").write_text(f"{source}\n{target}\n", encoding="utf-8")
    if target.startswith("macos"):
        contents = stage / "Teststrip.app/Contents"
        bin_dir = contents / "MacOS"
        bin_dir.mkdir(parents=True)
        resources = contents / "Resources"
        resources.mkdir()
        licences = resources / "Licenses"
        licences.mkdir()
        for f in stage.iterdir():
            if f.is_file():
                shutil.copy2(f, licences / f.name)
        version = tomllib.loads((root / "Cargo.toml").read_text())["workspace"]["package"]["version"]
        plist = (root / "packaging/macos/Info.plist.in").read_text()
        for key, val in {"@VERSION@": version, "@SHORT_VERSION@": version.split("-")[0],
                         "@BUILD_SHA@": source}.items():
            plist = plist.replace(key, val)
        (contents / "Info.plist").write_text(plist, encoding="utf-8")
        (contents / "PkgInfo").write_bytes(b"APPL????")
        shutil.copy2(root / "assets/app-icon/teststrip.icns", resources / "Teststrip.icns")
        app = bin_dir / "Teststrip"
        cli = bin_dir / "teststrip-cli"
    else:
        app = None if cli_only else stage / app_file.name
        cli = stage / cli_file.name
    if app_file is not None:
        shutil.copy2(app_file, app)
    shutil.copy2(cli_file, cli)
    return app, cli


def run(*args, **kwargs):
    print("+", *map(str, args), flush=True)
    return subprocess.run(list(map(str, args)), check=True, timeout=60, **kwargs)


def check_native(app, cli, target):
    if app is None and target != "linux-x86_64":
        raise ValueError("CLI-only candidate proof is Linux x86-64 only")
    expected = PLATFORMS[target]
    if (platform.system(), platform.machine()) != expected:
        raise RuntimeError(f"native runner mismatch, expected {expected}")
    if target.startswith("macos"):
        arch = target.removeprefix("macos-")
        for exe in (app, cli):
            actual = run("lipo", "-archs", exe, capture_output=True, text=True).stdout.strip()
            if actual != arch:
                raise RuntimeError(f"wrong Mach-O architecture: {actual}")
        bundle = app.parents[2]
        run("plutil", "-lint", bundle / "Contents/Info.plist")
        # Apple silicon requires a code signature. This is only local ad-hoc signing.
        for exe in (cli, app, bundle):
            run("codesign", "--force", "--sign", "-", "--timestamp=none", "--options", "runtime",
                "--entitlements", ROOT / "packaging/macos/entitlements.plist", exe)
        run("codesign", "--verify", "--strict", "--deep", bundle)
    elif target == "windows-x64":
        for exe, subsystem in ((app, 2), (cli, 3)):
            with exe.open("rb") as f:
                if f.read(2) != b"MZ":
                    raise RuntimeError("bad DOS header")
                f.seek(0x3C)
                offset, = struct.unpack("<I", f.read(4))
                f.seek(offset)
                if f.read(4) != b"PE\x00\x00" or struct.unpack("<H", f.read(2))[0] != 0x8664:
                    raise RuntimeError("expected PE x64")
                f.seek(offset + 0x5C)
                if struct.unpack("<H", f.read(2))[0] != subsystem:
                    raise RuntimeError("wrong PE subsystem")
    else:
        for exe in ((cli,) if app is None else (app, cli)):
            with exe.open("rb") as f:
                header = f.read(20)
            if header[:6] != b"\x7fELF\x02\x01" or struct.unpack("<H", header[18:20])[0] != 62:
                raise RuntimeError("expected ELF x86-64")
            result = run("ldd", exe, text=True, capture_output=True)
            if "not found" in result.stdout:
                raise RuntimeError(result.stdout)


def smoke(app, cli, target, version, *, embedded_nima=False):
    with tempfile.TemporaryDirectory(prefix="teststrip-alpha-smoke-") as home:
        env = dict(os.environ)
        env.update(HOME=home, USERPROFILE=home, APPDATA=home, LOCALAPPDATA=home,
                   TESTSTRIP_CONFIG_DIR=home, XDG_CONFIG_HOME=home, XDG_CACHE_HOME=home,
                   XDG_DATA_HOME=home)
        for exe in ((cli,) if app is None else (app, cli)):
            for flag in ("--version", "--help"):
                out = run(exe, flag, env=env, capture_output=True, text=True)
                # Windows GUI subsystem deliberately produces no console output.
                if exe == app and target.startswith("windows"):
                    continue
                print(out.stdout, end="")
                if flag == "--version" and version not in out.stdout:
                    raise RuntimeError("unexpected version")
                if flag == "--help" and not out.stdout.strip():
                    raise RuntimeError("empty help")
            if embedded_nima:
                # This exercises the actual native packaged executable's
                # immutable model, not a separate fixture or downloaded path.
                from nima_pack.proof_gate import native_rows
                out = run(exe, "--aesthetic-self-test", env=env, text=True, capture_output=True)
                native_rows(json.loads(out.stdout))
                print(out.stdout, end="")


def archive_payload(stage, output, target):
    if output.exists():
        raise FileExistsError(output)
    if target.startswith("windows"):
        with zipfile.ZipFile(output, "x", compression=zipfile.ZIP_DEFLATED) as z:
            for f in sorted(stage.rglob("*")):
                if f.is_file():
                    z.write(f, f.relative_to(stage.parent))
    else:
        with tarfile.open(output, "x:gz") as tar:
            tar.add(stage, arcname=stage.name)
    return output


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", required=True, choices=PLATFORMS)
    parser.add_argument("--binaries", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--source", required=True)
    parser.add_argument("--cli-only", action="store_true", help="Linux pre-merge CLI candidate proof only")
    parser.add_argument("--nima-data-dir", type=Path, help="Only explicit qualified embedded NIMA variant")
    args = parser.parse_args()
    if args.cli_only and args.target != "linux-x86_64":
        parser.error("--cli-only requires --target linux-x86_64")
    # Source is the CI commit identifier (not a file digest), inserted into Info.plist.
    if len(args.source) != 40 or any(c not in "0123456789abcdef" for c in args.source):
        parser.error("--source must be a full Git commit ID")
    version = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]["version"]
    args.out.mkdir(parents=True, exist_ok=False)
    kind = "candidate-cli" if args.cli_only else "alpha-nima" if args.nima_data_dir is not None else "alpha"
    name = f"teststrip-{version}-{kind}-{args.target}"
    with tempfile.TemporaryDirectory(prefix="teststrip-alpha-stage-") as temp:
        stage = Path(temp) / name
        app, cli = stage_payload(ROOT, args.binaries.resolve(), stage, args.target, args.source, cli_only=args.cli_only, nima_data=args.nima_data_dir)
        check_native(app, cli, args.target)
        smoke(app, cli, args.target, version, embedded_nima=args.nima_data_dir is not None)
        suffix = ".zip" if args.target.startswith("windows") else ".tar.gz"
        print(archive_payload(stage, args.out.resolve() / (name + suffix), args.target))


if __name__ == "__main__":
    main()
