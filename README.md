# Teststrip

A photo manager for a lifetime of pictures: a million raws and JPEGs, many of them in bursts, most of them never culled.
Written in Rust, targeting macOS, Windows and Linux. Editing is non-destructive; explicit import, sidecar and bounded archive actions have separate file-operation safeguards. The Linux private alpha has been tested on disposable fixtures; macOS and Windows are not yet qualified.

> This is a fork under construction. [`docs/design.md`](docs/design.md) says what is being built and the rules it keeps.
> [`STATUS.md`](https://github.com/obra/photo-management/blob/main/STATUS.md) says what is done, what is left and how to pick it up.

## Run it

```sh
cargo run --release -p lightcraft -- --memory   # demo photos, saves nothing
```

For a first persistent trial, use an isolated library: `--no-demo --library /path/to/new-teststrip-library`. Teststrip has its own settings namespace. Do not point this private alpha at a library you rely on. Opening a supported older catalog can upgrade it; the old catalog backup does not back up your original photos.

The first build takes a while. `cargo run --release -p lightcraft-cli -- --help` lists the command line; everything the app does is
also a command there.

## Experimental autobuilds

When a native build succeeds, download its disposable-library alpha artifact from the Actions run. See [autobuilds](docs/autobuilds.md) for platforms and limitations. These are not signed releases.

## Where it comes from

Teststrip is based on LightCraft by the ArtCraft team (<https://github.com/storytold/lightcraft>), a pure-Rust photo library and
non-destructive raw developer. The editor, export, maps, people and Lightroom import are theirs. The culling, burst, archive and
large-library work is what this fork adds. Crates keep their `lightcraft-` names so that upstream fixes merge cleanly.

The culling design comes from an earlier Mac app, also called Teststrip.

## Licence

MIT or Apache-2.0, at your choice, like LightCraft. See [`NOTICE`](NOTICE) and
[`assets/ATTRIBUTION.md`](assets/ATTRIBUTION.md) for the parts made by others.
