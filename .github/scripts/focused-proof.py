#!/usr/bin/env python3
"""Build exactly the linked runtime proof targets, not a complete workspace shard."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

root = Path.cwd().resolve()
bundle = Path(sys.argv[1]).resolve()
diagnostics = Path(sys.argv[2]).resolve()
diagnostics.mkdir(parents=True, exist_ok=True)
assert not bundle.exists(), "use a fresh proof directory"
cargo = os.environ["REAL_CARGO"]
target = "x86_64-unknown-linux-gnu"
packages = {
    "lightcraft-catalog": "crates/catalog/Cargo.toml",
    "lightcraft-engine": "crates/engine/Cargo.toml",
    "lightcraft-ui-egui": "crates/ui-egui/Cargo.toml",
    "lightcraft-cli": "apps/lightcraft-cli/Cargo.toml",
}
required = {
    "lightcraft-catalog/lib/lightcraft_catalog",
    "lightcraft-engine/lib/lightcraft_engine",
    "lightcraft-engine/test/it",
    "lightcraft-ui-egui/lib/lightcraft_ui_egui",
    "lightcraft-ui-egui/test/it",
    "lightcraft-cli/test/it",
}
by_manifest = {str(root / p): k for k, p in packages.items()}
args = [cargo, "test", "--locked", "--no-run", "--target", target, "--lib", "--test", "it", "--message-format=json-render-diagnostics"]
for package in packages:
    args += ["-p", package]
print("Focused shared-feature test targets:", *args, flush=True)
tests = {}
ordinary = None
with (diagnostics / "cargo-messages.jsonl").open("w") as messages:
    proc = subprocess.Popen(args, stdout=subprocess.PIPE, text=True, env={**os.environ, "CARGO_BUILD_JOBS": "1"})
    assert proc.stdout is not None
    for line in proc.stdout:
        messages.write(line)
        try:
            msg = json.loads(line)
        except json.JSONDecodeError:
            print(line.rstrip(), flush=True)
            continue
        if msg.get("reason") == "compiler-message":
            rendered = msg.get("message", {}).get("rendered")
            if rendered:
                print(rendered, file=sys.stderr, end="", flush=True)
        if msg.get("reason") != "compiler-artifact" or not msg.get("executable"):
            continue
        package = by_manifest.get(msg.get("manifest_path"))
        if package is None:
            continue
        exe = Path(msg["executable"])
        kind = msg["target"]["kind"][0]
        name = msg["target"]["name"]
        key = f"{package}/{kind}/{name}"
        if msg["profile"]["test"] and key in required:
            if key in tests and tests[key] != exe:
                raise RuntimeError(f"ambiguous artifact: {key}")
            tests[key] = exe
        elif not msg["profile"]["test"] and key == "lightcraft-cli/bin/teststrip-cli":
            if ordinary is not None and ordinary != exe:
                raise RuntimeError("ambiguous ordinary CLI")
            ordinary = exe
    rc = proc.wait()
    if rc:
        raise SystemExit(f"focused cargo test link exited {rc}; rendered diagnostics saved")
if set(tests) != required or ordinary is None:
    raise SystemExit(f"incomplete targeted proof: missing {sorted(required-set(tests))}; ordinary CLI present {ordinary is not None}")
bundle.mkdir()
bin_dir = bundle / "bin"
bin_dir.mkdir()
manifest = {"binaries": [], "bins": {}, "test_targets": {k: [] for k in packages}}
names = set()
def copy_exe(path):
    if path.name in names or not path.is_file() or not os.access(path, os.X_OK):
        raise RuntimeError(f"missing or duplicate executable: {path}")
    names.add(path.name)
    shutil.copy2(path, bin_dir / path.name)
    return path.name
for key, exe in sorted(tests.items()):
    package = key.split("/")[0]
    manifest["binaries"].append(dict(key=key, package=package, manifest=packages[package], exe=copy_exe(exe)))
    manifest["test_targets"][package].append(key)
manifest["bins"]["teststrip-cli"] = copy_exe(ordinary)
(bundle / "tests.json").write_text(json.dumps(manifest, indent=2))
print("Actual targeted executables:", sorted(tests), "ordinary CLI", ordinary.name, flush=True)
