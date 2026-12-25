# store: where it stopped

An audit of the branch `paused/store`, made on 25 December 2026 without changing it.

This part changes how Teststrip saves its photo catalog. A library with more than 2,000 saved settings becomes a small manifest (catalog.snap) plus compressed, never-changed files of 4,096 photo numbers each in catalog.segments/, and catalog.log holds the changes made since. A save writes only what changed, opening reads the files in parallel, and earlier states are kept cheaply so a mistake or a damaged file can be undone. The storage layer is finished and well tested: all 620 catalog unit tests pass, and I ran the million-photo benchmark to the end on the current state (open 3.7 s, 73 bytes per photo, save after a 300-photo cull 134 ms). It is not ready to merge: clippy fails with four errors from the reviewer's commit, the last speed-up is uncommitted on wip/store, and the branch is 19 commits behind the main line. No person can use the safety features yet, because no command or screen lists, restores or repairs a library, and the desktop app still opens libraries on its window thread. The code is on branch paused/store (commit 3054847ff), which matches the worktree exactly, uncommitted edits included.

## Done

- Immutable compressed segments of 4,096 ids, each with its own settings and mask-grid table, and a manifest as the only commit point: crates/catalog/src/segments.rs
- Dirty stamps, so a snapshot rewrites only the segments that changed: Stamps in crates/catalog/src/segments.rs, marked from touch() and pin_legacy_denoise() in crates/catalog/src/lib.rs
- Parallel loading on up to 8 threads, and parallel writing on up to 4: parallel() in crates/catalog/src/segments.rs
- The old catalog.snap is kept by hard link when a library is upgraded, with a copy where links don't work: Store::keep_as in crates/catalog/src/store.rs
- All of it is part of format 1001. LightCraft formats up to 30 are read and upgraded in place with the old files kept; 31 to 1000 are refused as newer: crates/catalog/src/journal.rs
- An interrupted upgrade leaves a library that LightCraft's own rules still accept. That is why the folder is catalog.segments and not segments: crates/catalog/src/segments.rs, tested in tests_crash.rs and tests_drive.rs
- Opening off the calling thread with progress (loaded, total, upgrading): LoadProgress in crates/catalog/src/segments.rs, start_opening and finish_opening in crates/engine/src/opening.rs
- The log writes each settings value once per record: encode_shared_record in crates/catalog/src/journal.rs and Table in crates/catalog/src/shared.rs
- Adding or removing album photos logs only the change: Op::ChangeAlbumPhotos in crates/catalog/src/album_photos.rs, used by the engine's album commands
- Earlier states are thinned as specified (newest 5, one a day for a week, one a week for a month), with an added disk budget of twice the library plus 256 MB: thin() and sweep() in crates/catalog/src/segments.rs
- List, open read-only and restore an earlier state. The current state is kept first, and restoring that one undoes the restore: Journal::points, open_point and restore in crates/catalog/src/journal.rs
- A missing, short or damaged file is refused by name with its photo range, and nothing is written: CatalogError::Damaged, tested in crates/catalog/src/tests_segments.rs
- Reviewer's addition: Journal::open_mended opens a damaged library, using the last whole copy of each bad file from an earlier state: mend() in crates/catalog/src/segments.rs
- Crash tests that stop at every write, rename, sync and delete during snapshot, upgrade, restore and mending: crates/catalog/src/tests_crash.rs
- Reviewer's independent tests on a failing drive: refused, half-done and unanswered calls, a full drive, two programs at once, every bit flipped, a segment from another library, extreme ids, upgrades from formats 1 to 30: crates/catalog/src/tests_drive.rs
- The benchmark measures opening alone with peak memory, a 300-photo cull, opening an earlier state, and an edit of every photo: crates/catalog/examples/archive_bench.rs
- Targets, from my one full run at 1,000,000 photos on the current worktree (load 4 to 7, shared 4-core machine): open 3.73 s (target under 4); cull snapshot 134 ms with 6.8 ms blocking (target 0.5 s); 73 bytes per photo, 76 with earlier states (target 500); peak 14 MB above the opened catalog (target 300 MB)
- Reviewer, committed after c3eb5027d in 8ea2250cd: open_mended replaces the author's open_at_point; a failed save removes the files it wrote; two programs no longer delete each other's files; earlier states of a newer format are refused; segments without a catalog.snap are never taken for a new library; a wrong clock no longer drops the newest states; changes holding NaN or infinity are refused; LightCraft is made to refuse logs holding photo facts it would drop. The reviewer broke seven of these on purpose and tests failed; that log is readable
- Reviewer, uncommitted: Table in crates/catalog/src/shared.rs remembers the last settings value, so giving one preset to many photos logs faster. I measured 2.0 s falling to 0.8 s at 200,000 photos, two runs each. The tests pass with it
- Reviewer, uncommitted: a new test, a_save_that_ends_while_we_tidy_up_keeps_its_files, and a rework of the fake drive in crates/catalog/src/tests_drive.rs. The reviewer checked that the test fails when the protection is removed
- Documents describe the format, earlier states and mending: docs/catalog-persistence.md and section 4.4 of docs/design.md

## Not done

- No way out for a person with a damaged library. The engine's LibraryStores::read (crates/engine/src/library.rs) only calls Journal::open_with; open_mended is called only by catalog tests. The reviewer also removed the count of earlier states from the error text, so the message no longer says that they exist. The specification asked for that list to be offered
- No engine command lists, opens or restores earlier states (the planned "Library backups on this drive"), and nothing shows LoadReport::lost. library.info does not include it
- start_opening and finish_opening are used only by their own tests. The desktop app still calls open_library on its window thread (apps/lightcraft/src/session.rs), so a large library still shows a dead window. The loading view was planned as later work
- finish_opening still runs adopt() (view queries) on the calling thread; its cost at a million photos has never been measured
- Not reached by the reviewer, going by the transcript: a read-only folder has no test; the web build was not re-checked after the changes (I checked that the catalog crate compiles for wasm, not the web app); no real LightCraft build was run against our files, only a small imitation of its rules in tests_drive.rs
- No review report exists. The reviewer was stopped while rebuilding the benchmark to measure the uncommitted speed-up, with the full tests and clippy queued after it
- Upgrading a million-photo LightCraft library (time and memory) has never been measured. Only new libraries were

## Open defects and doubts

- Clippy with -D warnings fails on the catalog crate with 4 errors, all from commit 8ea2250cd: crates/catalog/src/lib.rs line 1828 (needless let) and line 1827 (use try_fold), crates/catalog/src/tests_crash.rs line 517 (use next_back), crates/catalog/src/tests_drive.rs line 443 (unreachable!)
- Trap in that fix: do not take clippy's try_fold suggestion at lib.rs line 1827. It would stop at the first photo that is gone and drop the rest of the batch when a mended library replays its log. Use a plain loop that applies every change and remembers the first error
- The comment on replay_what_is_left (crates/catalog/src/lib.rs) says it errors when there was nothing to change. It errors when any part of a batch failed, so LoadReport::failed counts batches that were mostly applied
- Merge danger with paused/query: that branch rewrites Catalog::touch(). The merged version must keep self.stamps.mark(id) there and in pin_legacy_denoise(), and reset stamps in repair(). Without the mark, a snapshot reuses the old segment and then empties the log, which loses the edits
- Merge conflicts I found by trial merges in scratch: the main line (docs/design.md only); paused/query (catalog lib.rs, tests_format_version.rs, archive_bench.rs); paused/ingest (engine library.rs, the DATA_FOLDERS list); paused/brand (journal.rs and engine library.rs). paused/reads merges clean
- Design weakness: all earlier states share one copy of an unchanged segment. If that file is damaged, open_mended cannot recover its up to 4,096 photo records. Nothing re-checks segments between opens, and a snapshot takes a file over by name and length without checking its content. Library backups to another place, planned in wave 2, are the real answer
- Editing every photo of a million-photo library blocks the calling thread for about 12 s (7.2 s to apply, 4.4 s to log), then 0.4 s for the snapshot. Opening afterwards takes 5.4 s, over the 4 s target
- Opening depends on load: the author saw 3.5 to 4.3 s at load 6 to 9 and 4.8 to 6.9 s at load 19. The 4 s target has little margin
- open_mended reads the whole library about three times (find the damage, check each file, open), so expect it to be slow at a million photos. This is from reading the code; it was not measured
- The reviewer wrote down no remaining suspicions: the transcript holds commands and results, not reasoning. The last open line of work was the speed of editing every photo

## What to do next

1. On paused/store (or wip/store), fix the four clippy errors. Write replay_what_is_left as a loop that applies every change, correct its comment, then run clippy and the catalog tests again
2. Commit the two uncommitted files (crates/catalog/src/shared.rs and tests_drive.rs) as two commits: the faster settings table, with the 2.0 s to 0.8 s measurement, and the new two-program test
3. Merge the main line claude/lucid-cray-w0bqot into the branch and keep both sides of docs/design.md (our Journal API in 4.4, their section 4.5)
4. Merge with paused/query: keep self.stamps.mark(id) in touch(), list the new Catalog.settings field in segments::tables_of (it will not compile until you do), and give Op::ChangeAlbumPhotos and Op::SetLibrarySettings both format 1001. Then run the whole catalog suite
5. Run the full engine test suite and engine clippy on the merged result
6. Finish the review: add a test for a library in a read-only folder, check the web app still builds and opens a library, and if possible open an upgraded and an interrupted library with a real LightCraft 0.24 build
7. Add engine commands to list, preview and restore earlier states, and to open a damaged library with open_mended, reporting LoadReport::lost in plain words. After a restore, reopen the library so that nothing worked out from the old catalog remains
8. Make the desktop app open libraries with start_opening and finish_opening behind a loading view, and measure adopt() at a million photos
9. Measure upgrading a million-photo LightCraft library, for time and peak memory
10. In wave 2, build library backups to another drive, which cover the shared-segment weakness, and consider re-checking segment checksums in the background

## Checks

- passed: `cq test -p lightcraft-catalog (worktree with the uncommitted edits)`: 620 unit tests passed, 0 failed, 3 ignored (a timing measurement, a helper process and a 100k scale run); the separate test binary passed 1 of 1
- **NOT PASSED**: `cq clippy -p lightcraft-catalog --all-targets -- -D warnings`: 4 errors: 2 in crates/catalog/src/lib.rs, 1 in tests_crash.rs, 1 in tests_drive.rs. All came with commit 8ea2250cd
- passed: `cq check -p lightcraft-engine --tests`: Compiles with its tests against the reviewer's changed catalog API
- passed: `cq test -p lightcraft-engine --lib -- opening:: persist`: 69 passed, 0 failed, 3,926 filtered out
- passed: `cq check -p lightcraft-catalog --target wasm32-unknown-unknown`: Compiles
- passed: `cq fmt -p lightcraft-catalog -p lightcraft-engine -- --check`: No formatting differences
- passed: `archive_bench <scratch> 1000000 own-wb (release build of the current worktree, one run, load 4 to 7)`: Finished. Open alone 3,731 ms, open 3,783 ms, peak 1,965 MB for a 1,951 MB catalog, cull snapshot 6.8 ms blocking and 134 ms total, 73 bytes per photo, earlier state opened in 2,641 ms, edit of every photo 7,207 ms to apply and 4,408 ms to log, open after that 5,379 ms
- passed: `archive_bench <scratch> 200000 own-wb, without and with the uncommitted shared.rs edit, two runs each`: Logging an edit of every photo: 1,956 and 2,021 ms without, 750 and 800 ms with. Other timings showed no clear difference beyond the noise between runs
- **NOT PASSED**: `Full lightcraft-engine test suite and engine clippy`: Not run on this state. The author reported 3,984 engine library tests passing and clippy clean before the reviewer's changes
- **NOT PASSED**: `Tests of ui-egui, mcp, the command line and the web app; cargo xtask`: Not run, neither by me nor by the author

## API

```
Catalog crate (lightcraft_catalog):
Journal::open_with(store: Box<dyn Store>, policy: SnapshotPolicy, progress: &Arc<LoadProgress>, resolve: impl FnOnce() -> Result<DenoiseModelPin>) -> Result<(Journal, Catalog, LoadReport)>
Journal::open_mended(same arguments and result)  // damaged libraries; LoadReport::lost: Vec<Lost>
Journal::points(store: &mut dyn Store) -> Result<Vec<Point>>  // newest first
Journal::open_point(store: &mut dyn Store, name: &str, progress: &Arc<LoadProgress>) -> Result<Catalog>
Journal::restore(&mut self, current: &Catalog, name: &str, progress: &Arc<LoadProgress>) -> Result<Catalog>
Journal::snapshot(&mut self, &Catalog), snapshot_in_background(&mut self, &Catalog), poll(), wait(), snapshot_cost() -> u64
Point { name: String, at: i64, seq: u64, photos: u64, bytes: u64, missing: usize, kept: bool }
Lost { file: String, photos: Option<(u64, u64)>, as_of: Option<i64>, gone: u64 }
CatalogError::Damaged(Box<Damaged { file: String, photos: Option<(u64, u64)>, why: String }>)
LoadProgress: loaded() -> u64, total() -> Option<u64>, upgrading() -> bool
SnapshotPolicy gains inline_settings (default 2000); log_cap_bytes is now 64 MB
Op::ChangeAlbumPhotos { id, out: Vec<PhotoId>, put: Vec<AlbumRun> }, built with Album::add_op(&[PhotoId]) or Album::remove_op(&[PhotoId]) -> Option<Op>
Catalog::apply_new refuses changes that hold NaN or infinity
Store gains supports_folders, create_folder, list, write_new_file, sync_folder, keep_as, all with defaults
SEGMENTS_FOLDER = "catalog.segments"

Engine crate:
Session::start_opening(&mut self, dir, seed_demo: bool) -> Result<LibraryOpening>
LibraryOpening::progress() -> &Arc<LoadProgress>, is_ready() -> bool
Session::finish_opening(&mut self, LibraryOpening) -> Result<&LoadReport>

Benchmark: archive_bench <empty folder> [photos] [own-wb]
```

## Files

- crates/catalog/src/segments.rs: the file format, snapshot order, earlier states, clean-up and mending; read its header comment first
- crates/catalog/src/journal.rs: opening, the log, format versions, upgrade, restore
- crates/catalog/src/shared.rs: the settings table that writes each value once (uncommitted edit here)
- crates/catalog/src/album_photos.rs: album changes logged as what changed
- crates/catalog/src/store.rs: the drive interface with folders, and its file implementation
- crates/catalog/src/fault.rs: hooks that make a chosen file step fail in tests
- crates/catalog/src/lib.rs: touch(), pin_legacy_denoise(), repair(), apply_new() and replay_what_is_left(), the small edits this part needs there
- crates/catalog/src/tests_crash.rs: stops at every step of snapshot, upgrade, restore and mending
- crates/catalog/src/tests_drive.rs: the reviewer's failing drive and two-program tests (uncommitted edit here)
- crates/catalog/src/tests_segments.rs: segments, damage, thinning, restore, and a random-settings property test
- crates/catalog/examples/archive_bench.rs: the million-photo benchmark
- crates/engine/src/opening.rs: opening a library on its own thread
- crates/engine/src/library.rs: open_library, library_at, adopt, and the list of folders an import skips
- docs/catalog-persistence.md: the format and its rules in prose; its Measurements section predates segments
- docs/design.md, section 4.4: the contract for the rest of the app
- worktree store: the worktree, on branch wip/store
- $WORK/tmp/audit-store: logs of the checks reported here
