---
title: Install Teststrip
description: Build Teststrip for Windows, macOS or Linux, and open your photo library.
order: 10
---

There is no download yet. Teststrip runs from its source code, which needs [Rust](https://rustup.rs) and takes a while to build the first time.

1. Get the source: `git clone https://github.com/obra/photo-management`.
2. In that folder, run `cargo run --release -p lightcraft`. The program it builds is `target/release/teststrip`.

On Linux, Teststrip runs through XWayland on a Wayland desktop when it is available, because only X11 gives it file drag-and-drop.

## Next to LightCraft

Teststrip is based on LightCraft and can be installed beside it. By default, it has its own settings folder, cache and library. If you override the settings folder with `TESTSTRIP_CONFIG_DIR`, point it at a Teststrip-only directory; the override is used as given. The inherited `LIGHTCRAFT_CONFIG_DIR` is ignored because the old settings may reopen a LightCraft library.

|                 | Settings folder                                      | Default library                 |
|-----------------|------------------------------------------------------|---------------------------------|
| **Windows**     | `%APPDATA%\Teststrip`                                | `Pictures\Teststrip Library`    |
| **macOS**       | `~/Library/Application Support/org.teststrip.Teststrip` | `~/Pictures/Teststrip Library`  |
| **Linux**       | `~/.config/teststrip`                                | `~/Pictures/Teststrip Library`  |

To work on a LightCraft library, open it with **File** > **Open Library…**. Close it in LightCraft first: one program at a time has a library open. Open a copy: upgrading the catalog makes it unreadable to LightCraft (Teststrip keeps a backup of the old catalog). The inherited `LIGHTCRAFT_LIBRARY` variable is ignored; choose an explicit library with `--library` or `TESTSTRIP_LIBRARY`.

## First run

1. Start Teststrip. It opens your library at `~/Pictures/Teststrip Library`. A new library starts with demo photos.
2. To bring in your own photos, see [Import photos](../guides/import-photos.md).

## Still stuck?

See [Get help with a problem](../troubleshooting/get-help.md).
