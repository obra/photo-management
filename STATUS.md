# Teststrip: status and handover

*As of 25 December 2026 (evening). All six original foundation pull requests are integrated. Engine and interface validation continues.*

Teststrip is a photo manager for a lifetime of pictures: a million raws and JPEGs, many of them shot in bursts, most of them never culled.
(Culling is choosing the frames to keep and rejecting the rest.)
It is written in Rust and starts from [LightCraft](https://github.com/storytold/lightcraft), an open-source photo library and raw
developer. LightCraft already edits, exports, and handles maps, people and albums. Teststrip adds what a huge archive needs: fast culling
of bursts, speed at a million photos, and safety for the files themselves.

**Where it stands, in short**

- `main` contains the full LightCraft history plus all six reviewed Foundation PRs, ordered merge commits and integration/regression fixes.
- The [combined foundation CI](https://github.com/obra/photo-management/actions/runs/51867666221) passed lint and two test shards; five failures in the other two shards were investigated and fixed. Every failed case now passes in the [first](https://github.com/obra/photo-management/actions/runs/51877298224) and [second](https://github.com/obra/photo-management/actions/runs/51879354737) exact Linux regression checks. The repaired catalog suite passed 667 tests with three ignored and strict Clippy. This is a combined full run plus targeted repair verification, not a fresh green all-shards run on the repaired commit. A new main CI run follows the merge.
- Engine and interface work is on the private `dot/stage-final-integration` and `dot/stage-ux-integration` branches. A baseline real headless build passed 47 acceptance assertions; it also exposed seven additional engine/UI regression failures that received fixes. Native revalidation and the redesigned culling interface's actual visual proof are in progress. Temporary validation PRs #7 and #8 are not product merges.

New here? Read this page, then go to [Start from zero](#start-from-zero).

## Where everything is

| What | Where | State |
|---|---|---|
| The main line: LightCraft, the design, culling logic, preview storage | [#1](https://github.com/obra/photo-management/pull/1), `main` | Merged with full ancestry; [Linux lint and all four test shards passed](https://github.com/obra/photo-management/actions/runs/51861382341) |
| Name, icon, folders, packages | [#2](https://github.com/obra/photo-management/pull/2), `main` | Merged; settings isolation and DNG identity regression verified |
| Catalog storage | [#3](https://github.com/obra/photo-management/pull/3), `main` | Merged; storage and exclusive-lock review fixes, catalog tests passed |
| Search, lists, stacks, raw+JPEG pairs | [#4](https://github.com/obra/photo-management/pull/4), `main` | Merged; smart-album, tally and photo-retry regressions pass |
| Adding whole drives | [#5](https://github.com/obra/photo-management/pull/5), `main` | Merged; ingest review fixes, exact deterministic walk regressions pass |
| Measuring focus, shake, light and faces | [#6](https://github.com/obra/photo-management/pull/6), `main` | Merged; native focused tests pass; real-world measurement validation still required |
| Plans, research, audits, measurements | [`paused/notes`](https://github.com/obra/photo-management/tree/paused/notes) | Reference only, never merged |

The document that rules them all is
[`docs/design.md`](https://github.com/obra/photo-management/blob/claude/lucid-cray-w0bqot/docs/design.md): the product rules, the words the app uses,
the screens, and the contracts between the parts. Where anything else disagrees with it, it wins.

## Start from zero

### 1. Set up

You need [Rust](https://rustup.rs) 1.95 or newer, a C compiler, 16 GB of memory, and about 12 GB of free disk for the app and the command-line tool (all tests
need more than 20 GB). On Linux the window also needs a few system libraries. On Ubuntu 24.04 these were the missing ones:
`sudo apt install libxkbcommon-x11-0 mesa-vulkan-drivers`. `nix/package.nix` on the main line has the full list.

```sh
git clone https://github.com/obra/photo-management && cd photo-management
git switch main                         # integrated foundations
cargo run --release -p lightcraft -- --memory   # demo photos, saves nothing
```

> **Use `--memory` or a disposable, explicitly named library while testing.** Teststrip now has its own settings and ignores LightCraft's configuration and library environment overrides. It can still upgrade a library you explicitly open. Do not open your only archive for testing.

To keep a library of your own, give it its own folders (without `--no-demo` it starts filled with demo photos):

```sh
TESTSTRIP_CONFIG_DIR=~/teststrip-try/settings cargo run --release -p lightcraft -- --no-demo --library ~/teststrip-try/library
```

The first build takes about 20 minutes on four cores, and the command-line tool below about as long again, because the two share little. After that only
what you change is rebuilt. This was tested on 25 December 2026 from a fresh clone with nothing cached.

Without a screen, this draws the app into a picture:

```sh
cargo run --release -p lightcraft-cli -- snapshot --demo -o app.png
```

The parts still to be built need bursts to test with. This makes a shoot from a few of your own pictures, spoils some frames on purpose, and writes
down which ones are good (needs Python with `numpy` and `Pillow`):

```sh
python3 tools/make_shoot.py my-shoot one.jpg two.jpg three.jpg
```

### 2. Read, in this order

1. This page. It is only on `main`; from another branch, read it with `git show origin/main:STATUS.md`.
2. [`docs/design.md`](https://github.com/obra/photo-management/blob/claude/lucid-cray-w0bqot/docs/design.md), all of it. Section 2 explains the words: stack, stop, run, backlog.
3. [`AGENTS.md`](https://github.com/obra/photo-management/blob/claude/lucid-cray-w0bqot/AGENTS.md): the code rules, for people as much as for AI agents. Its last section says how
   the crates are layered and which checks to run.
4. For the part you pick up: its task in [`plan/`](https://github.com/obra/photo-management/tree/paused/notes/plan) and its audit in
   [`reports/`](https://github.com/obra/photo-management/tree/paused/notes/reports) (`<part>-stopped.md`). These document the original paused state, not necessarily today's defects; read the current validation notes and tests in the engine/interface integration branches too.
5. As you need them: the maps of LightCraft's code in [`research/`](https://github.com/obra/photo-management/tree/paused/notes/research). They save days of reading.

### 3. Do, in this order

1. **Get #1 through CI and merge it. Done.** The lint fixes and all four Linux test shards passed. The true merge commit preserves LightCraft's full history.
   - To start CI for later drafts, mark the pull request ready, or add the `ci` label. Do one of the two. **A new push does not start CI again**:
     remove the label and add it again. Each full start runs five jobs, which can take well over an hour on small runners.
2. **Finish and merge the five foundation parts. Done.** Ordered true merge commits retain each original PR's ancestry and the repaired combined tree.
3. **Build the engine**, then **the interface**, then **prove it**. Active private branches `dot/stage-final-integration` and `dot/stage-ux-integration` have actual source checks, cloud tests and UI redesign work. Keep safety pilot features and the UX candidate out of `main` until native runtime and real screenshot validation pass. See [What is planned](#what-is-planned).

### 4. Traps when merging the five

They conflict in only a few files, but some mistakes compile and do harm:

- **In #3, do not take clippy's `try_fold` suggestion** in `crates/catalog/src/lib.rs`. Repairing a damaged library would then drop part of the changes. Use
  a plain loop that applies every one.
- **#3 with #4, `Catalog::touch()`.** Both change it. Keep `self.stamps.mark(id)` from #3, or a save silently drops edits.
- **#3 with #4, settings.** The compiler will ask for `settings` in `tables_of()` (`crates/catalog/src/segments.rs`). Copy it there. Writing `settings: _` compiles, but
  the setting is lost on every save.
- **#3 with #5, order.** Photos must still reach the disk in id order; resuming an interrupted import depends on it.
- **#3 with #5, `DATA_FOLDERS`** in `crates/engine/src/library.rs`. Keep both new entries, or an import can walk into the library's own files.
- **#4 on its own.** It hides the camera JPEG beside a raw, but the engine does not know about pairs yet, so rejecting the raw leaves the JPEG behind.
  Turn `LibrarySettings::pairs` off by default until the engine handles both. A misspelt search field also finds nothing without saying why; show
  the error first.

### 5. Check your work

```sh
rustup target add wasm32-unknown-unknown                       # once
cargo xtask ci --quick                         # formatting, lints and tests of the packages you changed
cargo xtask ci                                                  # everything
```

Any change to `Cargo.toml` or `Cargo.lock` makes `--quick` test everything too.

About 9,000 of LightCraft's 12,000 tests were run on its unchanged code (engine, interface, app, command line, MCP), and all passed. The others, among
them catalog, raw, pipeline and GPU, were not. If one of those fails, see whether it also fails at `a85e76c7e`, the LightCraft import, before you look for
your own mistake.

To measure speed at a million photos (needs about 6 GB of memory and 7 GB of disk), name a new disposable folder on a real disk. The repaired benchmark refuses an existing destination and removes its own scratch library on completion:

```sh
cargo run --release -p lightcraft-catalog --example archive_bench -- ~/teststrip-bench 1000000
```

## What is done

**Finished, reviewed and in #1**

- **The design.** Rules, vocabulary, screens and contracts, based on the older Teststrip for Mac, whose culling layout the owner had approved, and on a
  study of what other tools do well and badly.
- **Culling logic** (`crates/cull`). Splits a library into stops: bursts, brackets, re-shoots, single photos. One key keeps a frame and rejects the rest. It
  never rejects a photo that a filter is hiding, and keeps a bracket whole. Includes the review board, the backlog, undo, and learning your taste. A
  million photos split in about 0.2 seconds. The reviewer found and fixed 14 defects.
- **Preview storage** (`crates/preview`, `pack`). A million thumbnails in a few large files instead of a million small ones. Killed 845 times
  while writing, without losing a picture. Opens in about 0.1 seconds.
- **Tools.** The million-photo benchmark, the burst-shoot maker, and one plain CI workflow.

**Foundations #2 to #6 integrated**, with resolved review and CI defects: see the table above. App-level engine and UX are still on validation branches.

**Speed at 1,000,000 photos** (4 cores, made-up library)

| | LightCraft | Now | Goal | Where |
|---|---|---|---|---|
| Open the library | 20.4 s | 3.7 s | 4 s | #3 |
| Write the catalog after a cull, in the background | 9.7 s | 0.13 s | 0.5 s | #3 |
| Catalog size per photo | 3,494 bytes | 73 bytes | 500 bytes | #3 |
| List everything by date | 1,017 ms | 4 ms | 60 ms | #4 |
| Flag a photo and update the list | 319 ms | 0.7 to 3 ms | 5 ms | #4 |

These are historical catalog measurements on separate branches, not the app. Later integrated candidate measurements on the Dot's Linux computer (also synthetic, not main or real archive guarantees): fresh library reopen 0.82 s, 69 bytes/photo on disk, warmed date query 1.8 ms, one flag-list patch 0.36 ms. Subsequent block-level snapshot ownership reduced the first write with a held background snapshot from 49.1 to 0.29 ms; one million-file pair-heavy benchmark found 300,000 expected companions and a 300-file flag batch took 1.39 ms. A pre-UX actual headless candidate passed 47 workflow assertions, with three cold preview trials 332–585 ms and median decision-quality walking about 20 ms on a deliberately synthetic JPEG shoot. These are controlled measurements, not general or native startup guarantees.

## What is planned

Each part has a full task description: what to build, what to measure, and what a reviewer should try to break.

**Engine** ([`plan/wave2.md`](https://github.com/obra/photo-management/blob/paused/notes/plan/wave2.md)). Start with `run` and `view`. `survey` and `oldlib` build on `run`.

| Part | What it does | Needs |
|---|---|---|
| `run` | Every culling action as a command, saved so you can quit or crash and carry on. Backlog, review board, learned taste | #3, #4 |
| `survey` | Reads each photo once in the background and makes its thumbnail, preview, face boxes and measurements, starting with the stack in front of you | #6, `run` |
| `view` | Uses the new fast lists throughout the engine, so the app itself is quick at a million photos. Makes every action treat a raw and its JPEG as one | #4 |
| `archive` | Recognises drives, checks files for damage, finds duplicates, cleans up rejects with a way to put everything back, backs up the library | #3, #4, #5; `survey` to find a picture saved twice |
| `oldlib` | Brings picks, stars, labels, keywords and people from the older Teststrip for Mac | #5, `run` |

**Interface** ([`plan/wave3.md`](https://github.com/obra/photo-management/blob/paused/notes/plan/wave3.md))

| Part | What it does |
|---|---|
| `cullview` | The culling screen, then the review board and the backlog calendar |
| `grid` | Scrolls a million photos at their true shapes, with a time rail and stacks |
| `shell` | Sources on the left, ways to look at the top, search, a loading screen; then import, drives, health, duplicates and cleanup |

**Proof.** Reviewers who did not write the code try to break the whole app. The million-photo measurements are repeated on the finished app. Then a user
guide with real screenshots.

Known problems in LightCraft to fix along the way: with automatic XMP sidecars switched on (small files beside each photo that carry its rating and
edits; off by default), every rating or flag searches the whole library (`run`); and libraries open on the window's own thread, so a big one looks frozen (`shell`).

## Decisions only the owner can make

1. **Should HEIC photos open by default?** #5 turns it on. LightCraft left it off because of patents.
2. **What should "camera shake" mean?** The rework in #6 never calls missed focus "shake", but names real shake less often.
3. **What if the camera's focus point is known, but each frame is sharp somewhere else?** #6 now calls it a tie.
4. **Should Teststrip use LightCraft's `LIGHTCRAFT_LIBRARY` setting?** Resolved safely: no. The integrated foundation ignores the upstream variable; use `TESTSTRIP_LIBRARY` for explicit Teststrip overrides.
5. **Should "Edit in PhotoCraft" stay?** It hands a photo to an editor by LightCraft's makers.
6. **How should a slow time-lapse be culled?** Frames more than two seconds apart each count as a stop of their own, so a time-lapse of 50,000 frames
   means 50,000 stops. Once `survey` can compare pictures, they could become one stack.
7. **Is the app id `org.teststrip.Teststrip` right,** and which version number should the first release have?

## What only real photos can settle

Everything so far was tested on made-up pictures and a handful of public-domain ones. Before trusting the recommendations or importing a real archive:

- **A few hundred real bursts** with a note of which frame was kept, to tune when two frames are "too close to call".
- **Photos with really closed eyes.** Eyes and smiles were tuned on drawings of faces.
- **Real camera files** for the fast import. `cargo xtask corpus --download` fetches samples; the test that needs them skips itself without them.
- **A real network drive and a real slow disk.**
- **Windows and macOS.** Everything was built and tested on Linux only.

Until then, **try it on copies, never on your only library**. Until `archive` adds backups, one damaged catalog file can also cost the ratings and
edits of up to 4,096 photos; the photos themselves are not touched.

## How the work was done

The initial work was led by Claude Code for Jesse ([@obra](https://github.com/obra)). On Dec 25, work resumed with Dot subagents, independent reviews, isolated worktrees, synthetic/open test data, Linux CI and actual cloud tests. The original paused plan files remain useful as historical task descriptions.

To carry on the same way, open Claude Code in a clone of this repository and say: *"Read STATUS.md and carry on from 'Do, in this order'."* The original
scripts are in [`plan/scripts/`](https://github.com/obra/photo-management/tree/paused/notes/plan/scripts), but they contain paths from a machine that is gone, so use them as text.

A page with a working model of the culling screen exists too; ask Jesse for access. Its source is in
[`progress-page/`](https://github.com/obra/photo-management/tree/paused/notes/progress-page).

**To bring in later LightCraft fixes:** `git remote add upstream https://github.com/storytold/lightcraft && git fetch --no-tags upstream`, then merge `upstream/main` in a branch of its own. The crates keep
their `lightcraft-` names so that this stays easy. Never push LightCraft's tags here.

## Keep this page true

When a part is merged or a decision is made, change this page in the same pull request. Once everything planned is done, delete it.
