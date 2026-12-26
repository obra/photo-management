# Teststrip

A photo manager for a lifetime of pictures: a million raws and JPEGs, many of them in bursts, most of them never culled.
Written in Rust, targeting macOS, Windows and Linux. Editing is non-destructive; explicit import, sidecar and bounded archive actions have separate file-operation safeguards. The Linux alpha has been tested on disposable fixtures; macOS and Windows are not yet qualified.

> **Experimental alpha, not a production-ready photo archive.** This is a fork under construction. [`docs/design.md`](docs/design.md) says what is being built and the rules it keeps.
> [`STATUS.md`](STATUS.md) records measured validation, limitations and next steps.

## Run it

```sh
cargo run --release -p lightcraft -- --memory   # demo photos, saves nothing
```

For a first persistent trial, use an isolated library: `--no-demo --library /path/to/new-teststrip-library`. Teststrip has its own settings namespace. Use disposable data or copies, never irreplaceable originals or a catalog you rely on. Keep an independent backup of originals and sidecars. Opening a supported older catalog can upgrade it; a catalog-only backup does not back up your photos or sidecars. Managed-original quarantine remains a bounded Linux-only pilot. Automated unsigned builds, if available, are test artifacts, not signed production releases.

The first build takes a while. `cargo run --release -p lightcraft-cli -- --help` lists the command line; everything the app does is
also a command there.

## Experimental autobuilds

After a native build succeeds, [open the autobuild workflow](https://github.com/obra/photo-management/actions/workflows/autobuild.yml),
choose its recent run on main, and download the Linux x86-64 or macOS Apple silicon archive under **Artifacts** (sign in to GitHub).
No Intel Mac or Windows autobuilds are offered; source build support is unchanged.
Extract the downloaded artifact ZIP, then the inner platform archive. These seven-day builds are experimental,
not officially signed/notarized releases or installers. See [autobuilds](docs/autobuilds.md) for available
platforms, font/HEIF limitations and how to try a disposable library safely. For a first trial, from the extracted folder use
`open -n "./Teststrip.app" --args --memory` on macOS or `./teststrip --memory` on Linux; a
normal launch could open a previous catalog. Do not bypass OS security controls.

## Where it comes from

Teststrip is based on LightCraft by the ArtCraft team (<https://github.com/storytold/lightcraft>), a pure-Rust photo library and
non-destructive raw developer. The editor, export, maps, people and Lightroom import are theirs. The culling, burst, archive and
large-library work is what this fork adds. Crates keep their `lightcraft-` names so that upstream fixes merge cleanly.

The culling design comes from an earlier Mac app, also called Teststrip.

## Licence

MIT or Apache-2.0, at your choice, like LightCraft, except `crates/segment`, which is Apache-2.0-only. Bundled third-party material has its own terms. See [`LICENSE-MIT`](LICENSE-MIT), [`LICENSE-APACHE`](LICENSE-APACHE), [`NOTICE`](NOTICE) and [`assets/ATTRIBUTION.md`](assets/ATTRIBUTION.md).

SAM 3 and AI-denoise model weights are not bundled; optional model downloads have separate terms and require user choice.

For contributions and security reports, see [CONTRIBUTING.md](CONTRIBUTING.md) and [SECURITY.md](SECURITY.md).
