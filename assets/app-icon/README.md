# Teststrip app icon

A **darkroom test strip**: one small scene (sky, sun, two ridges) printed in five vertical bands of rising
exposure, on a near-black rounded square. Greys only, slightly warm, as the app keeps colour for meaning.

## Geometry

`viewBox="0 0 512 512"`, a rounded-square tile with `rx=112`, `#0e0e10`. The strip is 320 x 384 at (96, 64), five
bands of 64: two whole pixels each at 16 px, so the bands stay apart in a file list or a title bar.
macOS files (`.icns`, `teststrip-macos-512.png`) add Apple's transparent margin (an 824/1024 body); Windows and
Linux files use the full-bleed tile. Only plain shapes, no clips or filters, so every SVG renderer (QtSvg too)
draws the same picture.

## Provenance

Original work for this repository, computed and written as SVG by its contributors: no photo, trace or third-party
material. Licence: `LICENSE.txt` (MIT OR Apache-2.0, like the repo).

## Files

| File | What |
|---|---|
| `teststrip.svg` | the artwork; every other file is made from it |
| `teststrip-1024.png` | 1024 px render (store listings, docs) |
| `teststrip-macos-512.png` | runtime window/Dock icon on macOS (embedded by `apps/lightcraft/src/main.rs`) |
| `teststrip.icns` | macOS bundle icon (`CFBundleIconFile`) |
| `teststrip.ico` | Windows icon, 16-256 px, embedded in `teststrip.exe` by `apps/lightcraft/build.rs` |
| `hicolor/<n>x<n>/apps/org.teststrip.Teststrip.png` | Linux icon theme, 16-512 px; the 256 px one is also the runtime window icon on Windows and Linux |
| `hicolor/scalable/apps/org.teststrip.Teststrip.svg` | Linux scalable icon, a copy of `teststrip.svg` |

The app id is `org.teststrip.Teststrip` (`lightcraft_product::ID`): the Wayland app id, the `.desktop` file
(`packaging/linux/org.teststrip.Teststrip.desktop`) and the hicolor icon name. To install on Linux, copy `hicolor/`
into `/usr/share/icons/hicolor/` (or `~/.local/share/icons/hicolor/`) and the `.desktop` file into `applications/`.

## Regenerate

Edit `teststrip.svg`, then run `packaging/icons.sh` (needs `resvg` and `python3`; the `.ico` is packed by
`cargo xtask ico`). Every output is committed.
