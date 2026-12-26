# Experimental native autobuilds

The `Experimental native autobuilds` GitHub Actions workflow produces a portable alpha for
each successful platform job. It does not create a GitHub Release, tag, installer, update feed,
publisher signature, or notarization submission. [Open the autobuild workflow](https://github.com/obra/photo-management/actions/workflows/autobuild.yml),
choose a recent main run, then the successful platform's **Artifacts** entry. GitHub requires a
signed-in account with repository read access. Extract the outer artifact ZIP and the inner
platform archive; an absent or expired artifact is not a successful downloadable build. Run/attempt and platform are in the artifact name; its inner archive includes the
workspace version and `BUILD-SOURCE.txt` with the exact Git commit and platform.

**Use a separate disposable library, never the primary archive.** Read
[STATUS.md](../STATUS.md) for current evidence and limitations. A native compile and a
`--version` / `--help` smoke test are not a native GUI, safety, GPU or filesystem qualification.

| Runner label | Native build | Archive contents |
|---|---|---|
| `ubuntu-24.04` | Linux x86-64 | .tar.gz; desktop and CLI executables |
| `macos-15` | macOS Apple silicon | .tar.gz; Teststrip.app with CLI |
| `macos-15-intel` | macOS Intel | .tar.gz; Teststrip.app with CLI |
| `windows-2025` | Windows x64 / MSVC | .zip; desktop and CLI executables |

All archives include the project's MIT and Apache licences, NOTICE, asset attribution,
embedded Inter OFL and app icon licence; macOS places these inside the app as well. This
small alpha omits optional HEIF and additional `craft-fonts` (the existing embedded fonts
remain); CJK and some other text may lack glyphs, including Japanese and Chinese.
It reuses the project's app icon, Info.plist template and entitlements; the
existing full distro packaging scripts are unchanged. macOS is ad-hoc signed only, which
is required for Apple silicon execution, **not** an Apple Developer ID signature. Gatekeeper
may reject the bundle and Windows SmartScreen may warn. Do not bypass security controls.
Linux compatibility depends on the runner's glibc and installed runtime libraries; older
Linux, macOS deployment minimum, and Windows installation behavior are unqualified.

## Trigger and resources

The workflow runs on a push to main or manual Actions dispatch in this repository
(`obra/photo-management`); it has no fork PR or tag trigger, requests only read access
to contents, drops checkout credentials, and does not use signing or publishing secrets.
The four jobs run at most two simultaneously, cancel superseded same-ref runs, time out
after 180 minutes each and keep successful artifacts for seven days (subject to the repo
retention limit). While private, these builds consume GitHub Actions minutes and artifact
storage; public standard hosted runner builds are free under GitHub's current policy.
Rust release code generation is expensive. Current standard private runners have 8 GB RAM on Linux/Windows,
7 GB on Apple silicon, and 14 GB on Intel Mac; all list 14 GB storage. One Cargo job is used on
Windows and Apple silicon, two on Linux and Intel Mac. Free disk is logged before and after
building; no preinstalled tools or compiler caches are deleted. Linux installs the upstream
Nix build's X11/Wayland headers and native runtime dependencies, but does not install GPU drivers. Do not automatically rerun a failed job before investigating its log.

Runner labels and retention policy:
[GitHub-hosted runners](https://docs.github.com/en/actions/reference/runners/github-hosted-runners),
[artifact retention](https://docs.github.com/en/actions/tutorials/store-and-share-data),
[artifact downloads](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/download-workflow-artifacts),
[workflow syntax](https://docs.github.com/en/actions/reference/workflows-and-actions/workflow-syntax).
They were checked 26 December 2026.

## Validate before distributing

The workflow pins Rust 1.101.0 (the version used by the latest tested Linux proof)
and builds the locked dependency graph in release mode. Native artifact staging checks the
ELF/Mach-O/PE architecture and Windows GUI/CLI subsystem, and checks Linux shared-library
resolution on the runner. It runs each staged executable with version and help parameters;
Windows GUI binaries are exit-status checked only because they do not print to a console.
No user photos, user credentials, or live catalog are involved.

Manual same-platform reproduction (Python 3.12+ and native toolchain installed):

```sh
rustup toolchain install 1.101.0 --profile minimal
export RUSTUP_TOOLCHAIN=1.101.0
# Pick exactly your native target: x86_64-unknown-linux-gnu,
# aarch64-apple-darwin, x86_64-apple-darwin, or x86_64-pc-windows-msvc.
# On macOS export MACOSX_DEPLOYMENT_TARGET=11.0.
# On Windows set CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS="-C target-feature=+crt-static"
# and LIGHTCRAFT_REQUIRE_WINRES=1 in PowerShell.
cargo build --locked --release --target <native-target> -p lightcraft -p lightcraft-cli
python -m unittest discover -s tools -p test_autobuild.py
python tools/autobuild.py --target <native-platform> --binaries target/<native-target>/release --out dist/autobuild --source <full-git-commit-id>
```

After a successful CI artifact, a separate authorized clean-machine test should extract the
archive, check both executables' help/version and run the GUI in `--memory` with no external
photo folders. A disposable persistent library test should follow, covering explicit import,
review, undo and reopen. Test application-window/keyboard/accessibility behavior separately.
No such build or native window test has run for this workflow at the time of preparation.
