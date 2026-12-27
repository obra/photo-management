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

Intel Mac and Windows are not autobuild targets. Their source and local packaging support are unchanged.

All archives include the project's MIT and Apache licences, NOTICE, asset attribution,
embedded Inter OFL and app icon licence; macOS places these inside the app as well. This
small alpha omits optional HEIF and additional `craft-fonts` (the existing embedded fonts
remain); CJK and some other text may lack glyphs, including Japanese and Chinese.
It reuses the project's app icon, Info.plist template and entitlements; the
existing full distro packaging scripts are unchanged. macOS is ad-hoc signed only, which
is required for Apple silicon execution, **not** an Apple Developer ID signature. Gatekeeper
may reject the bundle. Do not bypass security controls.
Linux compatibility depends on the runner's glibc and installed runtime libraries; older
Linux and macOS deployment minimum are unqualified.

## First trial after extracting the archive

From a terminal in the extracted platform folder, start a fresh in-memory session:

```sh
# macOS Apple silicon
open -n "./Teststrip.app" --args --memory

# Linux x86-64
./teststrip --memory
```

Use the command for your platform rather than launching the app normally for the first trial.
A normal launch can use the `TESTSTRIP_LIBRARY` environment setting or reopen the last library.
The `--memory` option starts a nonpersistent catalog with procedural demo photos and avoids
opening a previous catalog; do not pass personal files or folders. Quit to discard the session.
If macOS blocks the ad-hoc-signed app, do not bypass OS security controls. These commands
describe the intended launch; actual native graphical startup of the autobuild artifacts
has not yet been tested.

A copy of a catalog directory is **not** isolated from the original photographs: its
stored paths still refer to the original files and its preferences may retain an
automatic XMP-writing opt-in. For a workflow trial use a fresh library and separate
copies of a few photographs. To inspect a copied catalog, keep the real media offline
or genuinely read-only initially; do not write sidecars or run cleanup on the only
copy of an archive.

## Trigger and resources

The workflow runs on a push to main or manual Actions dispatch in this repository
(`obra/photo-management`); it has no fork PR or tag trigger, requests only read access
to contents, drops checkout credentials, and does not use signing or publishing secrets.
The two jobs may run simultaneously, cancel superseded same-ref runs, time out
after 180 minutes each and keep successful artifacts for seven days (subject to the repo
retention limit). While private, these builds consume GitHub Actions minutes and artifact
storage; public standard hosted runner builds are free under GitHub's current policy.
Rust release code generation is expensive. Current standard private runners have 8 GB RAM on Linux
and 7 GB on Apple silicon; both list 14 GB storage. One Cargo job is used on Apple silicon, two on Linux. Free disk is logged before and after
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
ELF/Mach-O architecture and Linux shared-library resolution on the runner. It runs each staged
executable with version and help parameters.
No user photos, user credentials, or live catalog are involved.

Manual reproduction of the two autobuild targets (Python 3.12+ and native toolchain installed):

```sh
rustup toolchain install 1.101.0 --profile minimal
export RUSTUP_TOOLCHAIN=1.101.0
# Pick exactly your native target: x86_64-unknown-linux-gnu or aarch64-apple-darwin.
# On macOS export MACOSX_DEPLOYMENT_TARGET=11.0.
cargo build --locked --release --target <native-target> -p lightcraft -p lightcraft-cli
python -m unittest discover -s tools -p test_autobuild.py
python tools/autobuild.py --target <native-platform> --binaries target/<native-target>/release --out dist/autobuild --source <full-git-commit-id>
```

After a successful CI artifact, a separate authorized clean-machine test should extract the
archive, check both executables' help/version and run the GUI in `--memory` with no external
photo folders. A disposable persistent library test should follow, covering explicit import,
review, undo and reopen. Test application-window/keyboard/accessibility behavior separately.
Native window tests have not yet run for these autobuild artifacts.

## First successful autobuilds — 26 December 2026

[Actions run 51966962903](https://github.com/obra/photo-management/actions/runs/51966962903)
built both requested targets from main commit `d9ff02c0`. The normal seven-day artifact
retention still applies; select a newer successful run when the files expire.

- **Linux x86-64:** native release compilation, staging, shared-library resolution and
  help/version checks passed in CI. The downloaded archive was independently unpacked on
  Dot cloud: both executables ran help/version, the CLI imported three newly generated
  synthetic JPEGs into a disposable catalog, reopened it with all three records, and produced
  a 1280×800 CPU-rendered headless UI with their thumbnails.
- **macOS Apple silicon:** native release compilation, Mach-O architecture check (`lipo`),
  ad-hoc signing and `codesign --verify`, staging, and help/version checks passed on the GitHub
  macOS runner. Independent inspection of the downloadable archive on Linux found the expected
  Teststrip.app bundle, arm64 Mach-O executables, embedded signature load commands, bundle
  metadata and licence files. That inspection did not execute either macOS binary or independently
  validate the signature cryptographically.

These results are build and limited startup/CLI evidence, not native graphical, real-library,
GPU, compatibility, installation or file-operation safety qualification. No personal archive
was accessed. Follow the disposable-library guidance above.
