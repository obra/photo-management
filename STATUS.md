# Teststrip: status and handover

*As of 25 December 2026. Work is paused.*

Teststrip is a photo manager for a lifetime of pictures: a million raws and JPEGs, many of them shot in bursts, most of them never culled.
(Culling is choosing the frames to keep and rejecting the rest.)
It is written in Rust and starts from [LightCraft](https://github.com/storytold/lightcraft), an open-source photo library and raw
developer. LightCraft already edits, exports, and handles maps, people and albums. Teststrip adds what a huge archive needs: fast culling
of bursts, speed at a million photos, and safety for the files themselves.

**Where it stands, in short**

- `main` holds only this file and a README. All code is in six open draft pull requests.
- The plan has four stages: foundations, engine, interface, proof. Only the foundations have been started: **two of seven parts are finished**, five are
  written but not ready to merge.
- **Nothing new is visible in the app yet.** Build it today and you get LightCraft, working. The new screens exist only as a design.

New here? Read this page, then go to [Start from zero](#start-from-zero).

## Where everything is

| What | Where | State |
|---|---|---|
| The main line: LightCraft, the design, culling logic, preview storage | [#1](https://github.com/obra/photo-management/pull/1), branch `claude/lucid-cray-w0bqot` | Finished. Lint errors in five LightCraft test files must be fixed before CI can pass |
| Name, icon, folders, packages | [#2](https://github.com/obra/photo-management/pull/2), `paused/brand` | Nearly done, not reviewed |
| Catalog storage | [#3](https://github.com/obra/photo-management/pull/3), `paused/store` | Built, review half done |
| Search, lists, stacks, raw+JPEG pairs | [#4](https://github.com/obra/photo-management/pull/4), `paused/query` | Fast lists built and measured, the rest written; nothing reviewed |
| Adding whole drives | [#5](https://github.com/obra/photo-management/pull/5), `paused/ingest` | Nearly complete, two serious bugs, not reviewed |
| Measuring focus, shake, light and faces | [#6](https://github.com/obra/photo-management/pull/6), `paused/reads` | Being reworked, 5 tests fail |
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
git switch claude/lucid-cray-w0bqot      # until #1 is merged; after that, stay on main
cargo run --release -p lightcraft -- --memory   # demo photos, saves nothing
```

> **Keep `--memory` if LightCraft is installed on your computer.** Until #2 is merged the app uses LightCraft's settings, and without that option it opens
> LightCraft's own library and upgrades it. LightCraft can then no longer open it (a backup of the old catalog is kept beside it). Also decline any update it
> offers: that would be LightCraft's own release.

To keep a library of your own, give it its own folders (without `--no-demo` it starts filled with demo photos):

```sh
LIGHTCRAFT_CONFIG_DIR=~/teststrip-try/settings cargo run --release -p lightcraft -- --no-demo --library ~/teststrip-try/library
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
   [`reports/`](https://github.com/obra/photo-management/tree/paused/notes/reports) (`<part>-stopped.md`). The audit lists the known defects and the next steps. The engine and
   interface parts have no audit, because nobody has started them; read the reports of the parts they build on.
5. As you need them: the maps of LightCraft's code in [`research/`](https://github.com/obra/photo-management/tree/paused/notes/research). They save days of reading.

### 3. Do, in this order

1. **Get #1 through CI and merge it.** CI has never run on it.
   - Expect the lint job to fail first: with a current Rust, about 20 `drop_non_drop` errors in five LightCraft test files under `crates/ui-egui/src`
     (`icon_button_tests.rs`, `tests_text_button.rs`, `interaction_tests.rs`, `history_sdk_action_tests.rs`, `point_color_controls_tests.rs`). Fix those lines;
     do not switch the lint off. Until then `cargo xtask ci` stops there, before any test.
   - To start CI, mark the pull request ready, or add a label called `ci` (create it first). Do one of the two. **A new push does not start CI again**:
     remove the label and add it again. Each start runs five jobs, up to an hour each, on the owner's GitHub Actions minutes, so ask first.
   - The four test jobs may run out of memory or disk on GitHub's small machines for private repositories. If a job dies without a failed test, that is the
     likely reason. Then use a larger runner, or run `cargo xtask ci` on a computer with 16 GB.
   - Merge with **"Create a merge commit"**. Squashing would drop LightCraft's 12,000 commits, so later fixes from LightCraft could no longer be merged,
     and the other five pull requests would conflict.
2. **Finish and merge the five foundation parts**, one at a time: #2, #3, #4, #5. #6 can go in at any point before `survey` needs it, since nothing
   conflicts with it. Each pull request has a checklist, and each still needs a review. After each merge, bring `main` into the next branch. (Some audits suggest
   another order; this one replaces it.) In #3, opening libraries in the background and the commands for earlier states can wait for `shell` and `archive`.
3. **Build the engine**, then **the interface**, then **prove it**. See [What is planned](#what-is-planned).

The best first task for a newcomer is **#2**: the open items are small, and it teaches you the layout of the code. The review is its largest item, and someone
else should do it. Its questions for the owner need not hold it up. Until there is an answer, stop using `LIGHTCRAFT_LIBRARY` (one line in `library_override()`), which is
the safe choice, and leave the rest as it is.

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
cargo xtask ci --quick --base origin/claude/lucid-cray-w0bqot   # formatting, lints and tests of the packages you changed
cargo xtask ci                                                  # everything
```

Once #1 is merged, leave out `--base`. Any change to `Cargo.toml` or `Cargo.lock` makes `--quick` test everything too; #2 and #3 have one.

About 9,000 of LightCraft's 12,000 tests were run on its unchanged code (engine, interface, app, command line, MCP), and all passed. The others, among
them catalog, raw, pipeline and GPU, were not. If one of those fails, see whether it also fails at `a85e76c7e`, the LightCraft import, before you look for
your own mistake.

To measure speed at a million photos (needs about 6 GB of memory and 7 GB of disk). **It deletes the folder you name, before and after**, so name one that
does not exist yet, on a real disk (some systems keep `/tmp` in memory):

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

**Written, not ready** (#2 to #6): see the table above and each pull request.

**Speed at 1,000,000 photos** (4 cores, made-up library)

| | LightCraft | Now | Goal | Where |
|---|---|---|---|---|
| Open the library | 20.4 s | 3.7 s | 4 s | #3 |
| Write the catalog after a cull, in the background | 9.7 s | 0.13 s | 0.5 s | #3 |
| Catalog size per photo | 3,494 bytes | 73 bytes | 500 bytes | #3 |
| List everything by date | 1,017 ms | 4 ms | 60 ms | #4 |
| Flag a photo and update the list | 319 ms | 0.7 to 3 ms | 5 ms | #4 |

These are catalog measurements on separate branches, not the app. The very first list after opening is slower, about half a second, because it
prepares the fast lists. The #4 numbers are from before stacks and raw+JPEG pairs were added to that branch, so measure them again. The app does not
use the fast lists yet.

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
4. **Should Teststrip use LightCraft's `LIGHTCRAFT_LIBRARY` setting?** #2 does. It then upgrades that library, and LightCraft can no longer open it
   (a backup of the old file is kept). Until you decide, the answer is no.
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

One AI agent (Claude Code) led, working for Jesse ([@obra](https://github.com/obra)). For each part, one agent builds it in its own branch from a written task. Then a second one, which has not
seen the work, tries to break it and fixes what it finds. Only the culling logic and the preview storage went through both steps before the pause. The plan
files are those tasks, and they work just as well for a person.

To carry on the same way, open Claude Code in a clone of this repository and say: *"Read STATUS.md and carry on from 'Do, in this order'."* The original
scripts are in [`plan/scripts/`](https://github.com/obra/photo-management/tree/paused/notes/plan/scripts), but they contain paths from a machine that is gone, so use them as text.

A page with a working model of the culling screen exists too; ask Jesse for access. Its source is in
[`progress-page/`](https://github.com/obra/photo-management/tree/paused/notes/progress-page).

**To bring in later LightCraft fixes:** `git remote add upstream https://github.com/storytold/lightcraft && git fetch --no-tags upstream`, then merge `upstream/main` in a branch of its own. The crates keep
their `lightcraft-` names so that this stays easy. Never push LightCraft's tags here.

## Keep this page true

When a part is merged or a decision is made, change this page in the same pull request. Once everything planned is done, delete it.
