# Packaging Teststrip

There is no release pipeline: nothing is published automatically, the app looks for no updates, and the only workflow
is the gate in `.github/workflows/ci.yml`. The scripts in [`packaging/`](../packaging/) build the installable files on
a machine of the platform they are for, and write them to `dist/release/`. The version is `[workspace.package]
version` in `Cargo.toml` (`cargo xtask version set 1.2.0`; `LIGHTCRAFT_VERSION` overrides it for one build).

## What the scripts build

- macOS, `packaging/macos/package.sh`: the app as a DMG and the command line program as a ZIP. The DMG window's
  layout is described in `packaging/macos/dmg/README.md`.
- Windows, `packaging/windows/package.ps1 -Arch x64|x86|arm64`: an MSI installer and a portable ZIP.
- Linux, `packaging/linux/package.sh`: AppImage, `.deb`, `.rpm` and `.tar.gz` for the host's architecture, or a
  `.tar.gz` for riscv64 when cross-compiled (the `CROSS_*` variables). The AppImage names no update source. Built on
  Ubuntu 22.04 the binaries need glibc 2.35 or newer.
- Flatpak: a single-file bundle from the Linux tarball (`packaging/linux/flatpak-bundle.sh` with
  `packaging/linux/flatpak/org.teststrip.Teststrip.bundle.yml`; no Rust build), or a build from source with
  `org.teststrip.Teststrip.yml`. `packaging/check-app-specific.sh` checks that the two agree on their runtime and
  `finish-args`.
- FreeBSD, `packaging/freebsd/package.sh`: a `/usr/local`-style tree as a `.tar.gz`. Install with
  `tar -xzf <file> --strip-components 1 -C /usr/local`.
- Web, `packaging/web/package.sh`: `teststrip-web-<version>.zip`, a static site.

The app's id is `org.teststrip.Teststrip` everywhere: bundle id, `.desktop` file, icon name and Flatpak id. The
Windows installer has an upgrade code of its own, so it neither updates nor removes an installed LightCraft.

## Fonts

The macOS, Linux and Windows scripts use the sibling `../craft-fonts` checkout, or clone
[`storytold/craft-fonts`](https://github.com/storytold/craft-fonts) at the revision pinned in `packaging/fonts.sh` and
`packaging/windows/fonts.ps1` (keep the two the same). Set `CRAFT_FONTS_DIR` to use another checkout; relative paths
start at the workspace root. They require the fonts (`CRAFT_FONTS_REQUIRED=1`) and put their OFL licences in the
package. Bump the pin when craft-fonts adds a face a shipped language needs: a stale pin still builds, but shows boxes
instead of letters. `CRAFT_FONTS_DIR=../craft-fonts cargo test -p lightcraft-ui-egui i18n` checks the glyphs.

`--skip-build` (`-SkipBuild` on Windows) packages existing binaries without fetching fonts or changing what they
embed; pass the `CRAFT_FONTS_DIR` they were compiled with, so its licences ship.

## Signing

Signing is optional: without credentials in the environment the scripts warn and leave the files unsigned.

- **macOS:** `MACOS_SIGN_IDENTITY` (`packaging/macos/import-cert.sh` makes a keychain from a certificate).
  Notarization also needs `APPLE_ID`, `APPLE_PASSWORD` (an app-specific password) and `APPLE_TEAM_ID`.
- **Windows:** `WINDOWS_CERTIFICATE` and `WINDOWS_CERTIFICATE_PASSWORD`, or Azure Trusted Signing with
  `AZURE_TENANT_ID`, `AZURE_CLIENT_ID`, `AZURE_CLIENT_SECRET`, `AZURE_SIGNING_ENDPOINT`, `AZURE_SIGNING_ACCOUNT` and
  `AZURE_CERT_PROFILE`.
