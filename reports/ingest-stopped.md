# ingest: where it stopped

An audit of the branch `paused/ingest`, made on 25 December 2026 without changing it.

This part lets Teststrip add whole drives and folders to a library in place, without copying files. The engine walks any number of files, reads only the start (and end) of each photo, adds photos in bulk, and keeps a record beside the library (`ingests/<id>.jsonl`) of what became of what it found. It is started and steered with the `ingest.*` commands. The window runs it in the background from its frame loop, but there is no screen, menu item or dialog for it yet: a person can only start it from the command line, MCP or the control server. The code is close to complete against its specification, everything is committed, and every check I ran passes. It is not ready to merge: nobody had reviewed it, and this audit reproduced several real defects with the built command line app. The worst are that one Undo after retrying an old import removes every photo of that import including rated ones, and that resuming while the drive is unplugged marks the import finished with photos still missing. The faster header reading has only been tested on made-up files, never on real camera files, because the sample files were not on this machine.

## Done

- Streaming walk with no entry limit, cancellable, unreadable folders reported and not fatal, no loops through links, default exclusions plus the person's own names, patterns and whole paths: worktree ingest/crates/engine/src/walk.rs (`stream`, `LeaveOut`, `SYSTEM_FOLDERS`)
- Header-only description of raws, TIFF, JPEG, HEIF and PSD, falling back to the whole file when parts can't vouch for it. NEF-like formats are described twice, with the unread bytes zero and then 0xFF: crates/engine/src/files/header.rs
- Quick hash (SHA-256 of size plus first and last 64 KB), and a re-run that costs one stat per known file. A known file whose size or date differs is named as changed: crates/engine/src/files/header.rs, crates/engine/src/ingest/run.rs (`look`)
- Full content hash later, throttled, stoppable and resumable, as functions another part will call (`pending`, `hash_pending`, `keep`): crates/engine/src/ingest/hashing.rs
- One reader queue per drive (solid 8, spinning 2, network 16, unknown 4 readers). A hung read is named as stuck, replaced, and refused after 60 s. A silent or removed drive ends the import as interrupted, not as refused files: crates/engine/src/ingest/lanes.rs, volume.rs, plan.rs
- Bulk commits every 2,000 photos or 200 ms, one undo step per import, one `imported` stamp per import, and the photo list worked out again at most about twice a second: crates/engine/src/ingest/run.rs, undo.rs, crates/engine/src/ingest.rs (`Arrivals`), crates/engine/src/lib.rs (`revision_to_show`)
- Append-only record per import with a reason for each refused file. It survives a cut at any byte, and folders whose photos were lost in a crash are walked again: crates/engine/src/ingest/ledger.rs
- All eight specified commands plus `ingest.pump`, with a `wait` option for scripts, and reports as json, text or csv: crates/engine/src/cmd/ingest.rs, crates/engine/src/ingest/report.rs
- Progress row in the activity stack (kind `ingest`), and a pump called from the window's frame loop: crates/engine/src/ingest/run.rs, crates/ui-egui/src/ingest.rs
- `content_key` prefers the quick hash, so derived files are not orphaned when the full hash arrives. Reloading a changed file gives it a new key: crates/engine/src/media/quick.rs, crates/engine/src/cmd/convert.rs
- HEIC/HEIF decoding on by default in the desktop app and the command line app; builds without it refuse the file with a reason: apps/lightcraft/Cargo.toml, apps/lightcraft-cli/Cargo.toml
- Videos, sidecars, hidden and other files are counted, not dropped. XMP sidecars are read for photos found through a folder: crates/engine/src/ingest/plan.rs (`Found`)
- Copies (same bytes elsewhere) are compared by their ends and samples, not added, and named in the report: crates/engine/src/ingest/disk.rs (`alike`), run.rs (`meet`)
- Proof tests asked for: 200,000 photos at a steady rate (in-memory library, made-up drive), 12 imports cut at random points then resumed with an identical library, and a drive whose reads never return: crates/engine/src/ingest/tests.rs
- Benchmark and numbers. Author's log, small JPEGs 7,900/s and 24 MB raws 1,900/s against 40/s with `library.import`. I measured 100,000 tiny files in one folder in 9.4 s with all counted: crates/engine/examples/ingest_bench.rs
- Docs for the commands and the background task: docs/control-protocol.md, docs/background-tasks.md

## Not done

- The review stage never happened. The scenario list for it is the `review:` text of the `ingest` entry in $WORK/wf/wave1.js.
- Real camera files: `camera_files_read_in_part_say_what_the_whole_file_says` exists but skips itself because `corpus/raw` is not on this machine. The claim that a header read gives the same facts as a full read is proven only on synthesised files.
- Drive kinds outside Linux: on macOS and Windows, disk type is not detected. External drives and /Volumes network shares count as unknown (4 readers), so a NAS on a Mac does not get the intended 16. Only Windows UNC paths are recognised as network.
- 'A hung read never stalls the others' holds only between chosen roots. There is one walk per chosen root's drive, so choosing /Volumes or /mnt walks all drives below it in sequence. A hung listing on one stops finding on the rest, and resume hangs at the same place (read in crates/engine/src/ingest/plan.rs, not reproduced).
- Nothing calls the background full hash yet (`hashing::pending`, `hash_pending`, `keep`). That is by design (the archive.verify part should), but no photo over 512 KB that was read in part gets a full checksum until someone does.
- The steady-rate test uses an in-memory library with a made-up drive. The largest run on disk is 100,000 photos. A million files, a real NAS, a real spinning disk, and speed when only the window pumps (8 ms every 50 ms) were never measured.
- No interface: no menu item, dialog, folder picker, end card, resume prompt or refused list. It is planned in the `second` stage of the shell entry in $WORK/wf/wave3.js. The existing Import dialog and drag and drop still use `library.import`, with its whole-file reads and one-million-entry limit.
- docs/design.md does not list the `ingest.*` commands, the record format or the words used. docs/parity-checklist.md and docs/gaps.md are not updated either.

## Open defects and doubts

- SEVERE, reproduced: after the app is reopened, `ingest.retry` (or resume) of an old import makes a new undo step for the whole import. One `edit.undo` then removes every photo that import ever added, ratings and edits included, not just the retried files. Test: 5 photos rated 5 stars, 1 bad file, reopen, retry, undo, 0 photos left. Only redo brings them back. Cause: `undo::begin` and `undo::prepare` in crates/engine/src/ingest/undo.rs select by import number alone.
- SEVERE, reproduced: resuming while the drive is unplugged marks the import `finished`. With an empty mount point left behind, 26,257 of 30,000 photos were in the library, the record said finished with found 26,200 and no unreadable folder, resume was refused, and retry had nothing to do. With the mount point gone it also says finished, but retry recovers because the root is listed as unreadable. The record should remember each root's drive identity and stay interrupted.
- Reproduced: photos in Recently Deleted count as 'already here' with no hint (added 0, here 1, photo still deleted). `library.import` restores them by default for exactly this reason (see `OnDeleted` in crates/engine/src/import/types.rs). `look_through` in plan.rs ignores `deleted`.
- Reproduced: `ingest.cancel` does not start the next queued import. State stays `active: false, next: [2]` for good. Undoing the running import takes the same path (`stop` in ingest.rs).
- Reproduced: pausing an import and then calling `ingest.start` with `wait: true` never returns (`finish` loops for ever behind the paused run). On the desktop control server this would freeze the window.
- Reproduced: a photo chosen as a single file ignores its XMP sidecar (rating 0; the same photo added through its folder, or by `library.import`, gets 4). Cause: `Walk::go` in plan.rs builds a listing with only the chosen files.
- Reproduced: the count is lost for folders whose names are not UTF-8 and differ only in the undecodable byte. 11 photos were on disk, 8 counted as found. Records are keyed by the lossy folder name. Retrying a file with such a name would also look for the wrong name (read, not run).
- Reproduced as an undercount: after an interruption the record leaves out folders that were only partly done (26,200 recorded, 26,257 in the library). By reading, cancel does the same, so cancelling inside one folder of 100,000 files would report 0 added.
- By reading: a drive pulled from below a wider chosen root (/mnt with several drives) is not noticed, because only the chosen root's device is checked. Its queued files are refused one by one as gone.
- By reading: after a drive returns under another mount point, adding it again counts every photo as a copy of the old path. Nothing relinks them.
- By reading: a queued import that begins in the background adds an undo step on top of whatever the person did last and clears redo.
- By reading: `ingest.sessions` reads and parses every record whole on each call, and copies the running one. The interface must not call it every frame.
- By reading: only the photo list is throttled while photos arrive. Other panels that follow `catalog.revision` work again after every commit, up to five times a second. Not measured on a large library.
- By reading: `Listed.modified` in walk.rs is filled with an extra stat per folder and used by nothing.
- Decision for the owner: HEVC decoding is now shipped by default. The old comment left it off because of patents.
- Merging, tried in memory: clean with claude/lucid-cray-w0bqot, paused/reads and paused/query. Small conflicts with paused/store (crates/engine/src/library.rs, `DATA_FOLDERS`: keep both additions) and paused/brand (import lists in crates/ui-egui/src/app.rs and app/frame.rs). After merging store, check that photos still reach the disk in id order, since the crash logic in ledger.rs (`Line::Opened`) depends on it.

## What to do next

1. Fix undo after retry or resume in a later session (crates/engine/src/ingest/undo.rs). Give the step the first photo id of this session and take out only photos from there on, or refuse to remove photos the person has since rated, flagged or edited. Test: import, rate, reopen, retry, undo, rated photos stay.
2. Fix resume without the drive. Write each root's drive identity into the record at first start, and end as interrupted when a root can't be reached or is another device. Test both the empty mount point and the missing one. While there, check attachment per mounted drive, not per chosen root.
3. Fix the queue: `ingest.cancel` and undo of the running import must begin the next one, and `wait` must not loop behind a paused import (resume it, or return an error). Both are in crates/engine/src/ingest.rs.
4. Decide and implement what happens to photos in Recently Deleted: restore as `library.import` does, or count and name them separately in the report.
5. Read sidecars for single chosen files. Key folders by something lossless when a name is not UTF-8. Write a line for partly done folders at cancel or interruption so the count matches the library.
6. Fetch the camera samples (`cargo xtask corpus --download`, needs network) and run the test `camera_files_read_in_part_say_what_the_whole_file_says` before trusting header reads on a real archive. Measure NEF speed, which takes the slower checked path.
7. Work through the rest of the review list in wf/wave1.js: folder changing while walked, file replaced between read and commit, clock skew, quit during a commit, disk full, two imports of the same tree, remounted drive.
8. Merge in the order that `STATUS.md` gives (the original order was reads, query, store, ingest, brand). Resolve the three known conflicts, then rerun the engine suite, especially `an_import_cut_short_anywhere_ends_as_one_that_was_not` on the new storage.
9. Measure on disk at a million files and through the window's pump. Detect network and spinning drives on macOS.
10. Update docs/design.md (commands, record format, one walk per drive) and ask the owner about shipping HEVC decoding by default. The interface comes later, in wave 3.

## Checks

- passed: `cq test -p lightcraft-engine -- ingest:: walk:: header import quick`: 605 passed, 0 failed, 1 ignored, 3,419 filtered out. The real-camera-file test counts as passed but skipped itself (no corpus/raw folder).
- passed: `cq clippy -p lightcraft-engine --all-targets -- -D warnings`: Clean, exit 0
- passed: `cq check -p lightcraft-ui-egui -p lightcraft-mcp -p lightcraft-cli -p lightcraft`: All four compile, exit 0
- passed: `cq test -p lightcraft-ui-egui --lib -- ingest:: red_eye_controls_flow`: 12 passed, 0 failed, including photos_arrive_while_the_window_draws, which the author was still waiting on when stopped
- passed: `cq test -p lightcraft-cli --no-run`: Built, exit 0. The binary was used to reproduce the defects. The command line app's own tests were not run.
- passed: `cq fmt -p lightcraft-engine -p lightcraft-ui-egui -- --check`: No differences, exit 0
- passed: `cq check -p lightcraft-engine --target wasm32-unknown-unknown`: Compiles, exit 0. 5 engine and 1 preview warnings, all in files this part does not own.
- **NOT PASSED**: `lightcraft-cli run --script against throw-away libraries (9 scenarios of my own)`: 7 defects reproduced: undo after retry, resume with the drive absent, Recently Deleted, queue after cancel, wait behind a paused import, sidecar of a single file, undercount after an interruption
- **NOT PASSED**: `ingest_bench on awkward folders (existing binary)`: Mixed folder (empty, cut, junk, broken link, loops, pipe): all 14 accounted for. 100,000 files in one folder: all added. Two folders with non-UTF-8 names: 8 of 11 photos counted.
- **NOT PASSED**: `Whole engine suite, cq test -p lightcraft-engine`: not run by me. The author's log of 02:53 UTC, built from the final engine sources, says 4,014 passed, 0 failed, 11 ignored.
- **NOT PASSED**: `cq test -p lightcraft-mcp --lib`: not run by me. The author's log says 112 passed, 1 ignored.
- **NOT PASSED**: `cargo xtask ci, layers, parity, assets, roots; release benchmark; real camera corpus`: not run

## API

```
Commands: `ingest.start {paths, exclude?, keywords?, album?, wait?}`, `ingest.state {}`, `ingest.pump {budgetMs?}`, `ingest.pause {}`, `ingest.resume {id?, wait?}`, `ingest.cancel {}`, `ingest.sessions {}`, `ingest.report {id, format?: json|text|csv}`, `ingest.retry {id, wait?}`. At any moment found = added + here + refused + waiting.

Rust, `lightcraft_engine::ingest` (native only): `start(&mut Session, Request) -> Result<u32>`, `pump(&mut Session, Option<Duration>) -> bool`, `finish`, `pause`, `resume(&mut Session, Option<u32>)`, `retry(&mut Session, u32) -> Result<u64>`, `cancel -> Option<u32>`, `state -> Value`, `sessions -> Vec<Value>`, `report(&mut Session, u32, Format) -> Result<Value>`.

Full hashing: `ingest::hashing::{pending(&Session, Option<PhotoId>, usize) -> Vec<Pending>, hash_pending(Vec<Pending>, Throttle, &AtomicBool, &mut dyn FnMut(Hashed) -> bool), keep(&mut Session, &[Hashed]) -> Result<usize>}`.

Test seam: `ingest::disk::Disk` trait (volume, mark, walk, stat, probe, alike), with `Files` as the real one.

Header reads: `lightcraft_engine::files::{probe_header(&str, &mut dyn ReadAt) -> Result<HeaderProbe, HeaderError>, quick_hash(u64, &[u8], &[u8]) -> String}`.

Walk: `walk::stream(&Path, Option<&Path>, &LeaveOut, &mut dyn FnMut(Streamed) -> bool)`.

Catalog: `Catalog::next_photo_id()`. `media::content_key` now prefers `quick_hash`.

Record file: `<library>/ingests/<id>.jsonl`, one JSON line per finished folder.
```

## Files

- worktree ingest/crates/engine/src/ingest.rs: module root; start, pump, pause, resume, retry, cancel, view throttling
- worktree ingest/crates/engine/src/ingest/run.rs: the import under way; taking in reads, copies, commits, when it is over
- worktree ingest/crates/engine/src/ingest/plan.rs: walks, what the library already has, sorting a folder, sidecars
- worktree ingest/crates/engine/src/ingest/lanes.rs: readers per drive, stuck and silent drives
- worktree ingest/crates/engine/src/ingest/ledger.rs: the record on disk and its counts
- worktree ingest/crates/engine/src/ingest/undo.rs: one undo step per import (holds the worst defect)
- worktree ingest/crates/engine/src/ingest/disk.rs: file access, refusal reasons, comparing copies
- worktree ingest/crates/engine/src/ingest/volume.rs: which drive a folder is on, and its kind
- worktree ingest/crates/engine/src/ingest/hashing.rs: whole-file hashes later; no caller yet
- worktree ingest/crates/engine/src/ingest/report.rs: json, text and csv reports
- worktree ingest/crates/engine/src/ingest/tests.rs: scenario tests with made-up drives
- worktree ingest/crates/engine/src/files/header.rs (and header_tests.rs): describing a photo from parts of its file, quick hash
- worktree ingest/crates/engine/src/walk.rs: `stream` and the exclusions
- worktree ingest/crates/engine/src/cmd/ingest.rs: the commands
- worktree ingest/crates/engine/src/import/commit.rs: `photo_in_place`, the record of a photo added in place
- worktree ingest/crates/engine/examples/ingest_bench.rs: benchmark; also adds any folder you name to a throw-away library
- worktree ingest/crates/ui-egui/src/ingest.rs: the window's pump and its test
- worktree ingest/docs/control-protocol.md: how the commands are described to others
- $WORK/tmp/audit-ingest/py/repro.py and repro3.py: scripts that reproduce the defects (arguments: the audit-ingest folder and the path of lightcraft-cli); the scratch folder is not permanent
