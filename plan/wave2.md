# Wave 2: Engine

The task given to each builder, and what its reviewer was told to attack. Made from `scripts/wave2.js`. Section numbers are those of `docs/design.md`; `research/` is beside this folder.

Order: `run` and `view` first. `survey` needs the reads crate (pull request 6) and `run`. `archive` needs the storage, search and ingest branches, and `survey` for finding a picture that was saved twice. `oldlib` needs ingest, and changes the same file as `run` (`engine/src/sidecar.rs`). For the APIs under `run`, read `reports/cull-reviewed.md` and the API section of `reports/query-stopped.md`. Where a task says "own-file list", it means the folders and files an import must stay out of (`DATA_FOLDERS` in `engine/src/library.rs`). In `cull.option`, `plain` hides everything the machine says: standings, recommendations and issues.


## run

### What to build

Part: **runs in the engine**: docs/design.md 5, 7.1, 8.2 to 8.5. You own engine/src/cull_run/ (new), engine/src/cmd/cull_run.rs, cmd/backlog.rs (new), the small hooks for undo, and the auto-write queue in sidecar.rs.
Notes: research/engine-commands-tests.md sections 2 to 9, 13, 15, 16; research/teststrip-product.md sections 2.2, 5, 10; research/gaps.md sections 2.5, 3; research/culling-existing.md sections 3, 6, 7.
Build:
- Session holds at most one open run built on `lightcraft_cull::run::Run` over the catalog's stops (restricted to the run's photos, frozen at start). Every command in design 7.1, each returning the state a front end or a script needs after it (place, counts, what changed, what Return would do now), cheap enough for a key press at a million photos: no scan of the library, no scan of the run.
- Decisions are ordinary flag/rating/label ops on the photo and its companion, one undo step per gesture; the undo entry remembers the run's place before and after, so undo and redo from anywhere (Ctrl+Z in the grid too) put the run back where it was; decisions made elsewhere (grid, loupe, MCP, sidecar re-read, another undo) reach the run through the catalog's change tracking.
- `cull.commit` takes the photo the person was looking at and refuses, changing nothing, if that is not the staged frame. It never rejects a frame hidden by the scope or left out of the run. The result says what it did in data ("kept", "alsoKept", "rejected", "wasRejected", "leftOut").
- Persistence beside the library (`cull-runs/`): membership once, place and seen/skipped sets often and cheaply (debounced, atomic, on a worker), so a crash loses at most a second of "seen", never a decision. Runs have names from their source ("Import of 12 March", "2016, picks from Nikon D850"), progress, last touched. Starting a run on a source with an open run resumes it unless asked otherwise. Files must be known to the library's own-file list so they are backed up and moved with it.
- Finishing: `cull.summary` in disjoint buckets with the photo ids behind each bucket available on request; follow-ups as ordinary commands (put picks in an album, show rejects, export picks).
- The review board: `cull.board` / `cull.boardCommit` over `lightcraft_cull::board`, one undo step per page.
- Backlog: `backlog.summary`, `backlog.shoots`, `backlog.days` (per-day counts for a calendar), `backlog.sitting` from the catalog's columns and tallies; the person's pace persisted per library.
- Verdicts: take them through a small trait or function pointer on the session (`stack verdict for this stop, if known`), because the reads worker is being built by someone else at the same time. Recommendations only affect where a stop is entered and what the board proposes.
- Taste: feed committed stacks to `lightcraft_cull::taste` when reads for all frames exist; `cull.taste` reports what it learned and how often it agreed; `cull.tasteReset`.
- Auto-write XMP (gaps.md 2.5): finding a sidecar's owner must not walk the library, and the writes go through a queue on a worker with an activity row, retry, and a flush on quit. A hung network folder must not slow a key press.
- Everything works from `lightcraft-cli` scripts and MCP; add a scenario test that drives a whole run through commands only: start, walk, pick, commit, undo, scope, quit, reopen, resume, finish.
Bench: extend an engine example or test (ignored by default) that opens a synthetic million-photo library and times `cull.start` (all undecided), `cull.commit`, `cull.nextStop`, undo. Budget: start under 1.5 s, the others under 5 ms in release.

### What the reviewer attacks

You are the second pair of eyes on one part of Teststrip, and you fix what you find. First read plan/BRIEF.md, docs/design.md and reports/wave1.md, in the worktree worktree run (branch wip/run; its target folder is already set up).
The part was just written by someone else. Look at it with `git log --oneline claude/lucid-cray-w0bqot..HEAD` and `git diff claude/lucid-cray-w0bqot...HEAD`. Do not trust its author's claims or comments.
Try to break it: random scripts of commands, undo, redo, grid flags, stack edits, deletions and reopening, compared with a slow model; a run whose photos were deleted, restacked, re-flagged from outside; undo after the run was closed, discarded or another was started; two runs over overlapping photos; commit with a stale photo id; scope Picks then Return; a companion JPEG with its own flag; a read-only library; a full disk while saving the place; a sidecar folder that hangs; a run of one photo; empty search. Check with the accessibility of data: could a script reproduce every on-screen fact in docs/design.md 8.2 from the command results alone?
Also check: does the public API match docs/design.md (or is the difference better, and is the document updated)? Is anything claimed but not done? Is there needless complexity that a simpler design removes? Are there tests that would pass with the feature deleted?
For each defect: write the failing test first, then fix it. Improve what is mediocre; leave what is good alone. Do not rewrite for taste.
Finish as the brief says. Report: defects found and fixed (one line each), defects left and why, numbers you measured yourself, and the exact API another engineer will call (commands with their arguments and results, Rust signatures).


## survey

### What to build

Part: **the survey**: one background pass that reads each photo once and makes everything the culler shows: 256 px thumbnail, 2048 px cull preview, face boxes with landmarks, reads, look-alike hash. You own engine/src/survey/ (new), engine/src/reads/ (new: the store and commands), engine/src/cmd/reads.rs, and the image delivery path: engine/src/media/{session,quick}.rs, engine/src/prep.rs, engine/src/focus_scan.rs as a template, crates/preview glue.
Notes: research/previews-and-speed.md completely; research/faces-ml.md sections 1, 2, 3, 7, 8; research/engine-commands-tests.md sections 6, 8; research/gaps.md 3.6 to 3.8, 4; research/teststrip-product.md 2.3, 5.5.
Build:
- The survey worker: job order = the staged stack, the rest of the open run in walking order, then what is on screen, new imports, recent undecided photos, then the rest of the library newest first; one file read and one decode per photo makes every product; raws use the camera's embedded preview when it is large enough (at least 1600 px), JPEGs their own pixels (scaled decode), otherwise a render; interrupted and resumed without repeating work; pauses for typing and slider work like the existing workers; one reader pool per volume width; offline photos are skipped and picked up when the drive returns; shows as an activity row with an honest estimate.
- Products go into `lightcraft_preview`'s pack store (thumbnails for everything; cull previews within a byte budget, default 20 GB or 10 % of the free space, whichever is smaller, with the open run never evicted). The old per-file thumbnail cache is still read, and no longer written for these products. A photo that has been edited shows its edited render, never a camera preview, and says so in the source label.
- The reads store beside the library (`reads/`): compact, append-only with an index, versioned by `lightcraft_reads::VERSION` and content key; loads for a million photos in under a second or lazily; look-alike hashes given to the catalog (`set_look_hashes`) in batches so stops change rarely.
- Verdicts per stop computed on a worker as soon as all frames have summaries (full `Frame`s when in memory: keep the staged stack's and the next stacks'), cached by stop key and reads generation; `Session::verdict_of(stop)`; commands `reads.state`, `reads.of {id}`, `reads.stack {id}` (verdict, issues, reason text, faces matched across frames), `reads.scan {ids?, wait?}`, `reads.pause {on}`, `reads.forget {id}` (the person says "not this": never shown again for that photo). Reads never touch the catalog, its log or the undo history.
- Faces: use the existing YuNet detector without needing the face-recognition embedder, keep the five landmarks, share results with the People feature so nothing is detected twice. Where the detector's model is not installed, everything else still works and the answer is "faces not analyzed".
- Image delivery for the culler: `cull_picture(id, target)` returns the best picture at hand at once and its quality (Stand-in, Decision, Full), so the interface can enforce "a decision needs a frame seen at decision quality" (at least 1600 px on the long edge, or the picture's own size). Look-ahead follows `Run::warm`; costs are measured, not guessed; decoded frames kept in a byte-bounded cache; a 100 % view decodes the camera's full-size preview or the JPEG itself.
Prove: a synthetic library of bursts (write JPEGs and raws with embedded previews with the crates' own writers): after the survey of a 20-frame stack, walking it at 10 steps a second shows every frame at decision quality without a miss; killing the worker at random and resuming never repeats or loses a photo; a hung drive does not stop the others. Report photos per second of the survey here, per stage.

### What the reviewer attacks

You are the second pair of eyes on one part of Teststrip, and you fix what you find. First read plan/BRIEF.md, docs/design.md and reports/wave1.md, in the worktree worktree survey (branch wip/survey; its target folder is already set up).
The part was just written by someone else. Look at it with `git log --oneline claude/lucid-cray-w0bqot..HEAD` and `git diff claude/lucid-cray-w0bqot...HEAD`. Do not trust its author's claims or comments.
Try to break it: a folder that vanishes mid-survey, files replaced while they are being read, corrupt embedded previews, portrait-orientation raws and JPEGs (is the preview upright, are face boxes in the right place?), wide-gamut and grey pictures, 1x1 and 100-megapixel pictures, edited and cropped photos, virtual copies, companions, two photos with identical bytes, a full disk, a cache folder deleted while running, budget smaller than one run, the reads version changing, a million store entries. Check that no path writes a flag, rating or label; that memory stays bounded while surveying 10,000 photos; and that the honesty words are right for every missing read.
Also check: does the public API match docs/design.md (or is the difference better, and is the document updated)? Is anything claimed but not done? Is there needless complexity that a simpler design removes? Are there tests that would pass with the feature deleted?
For each defect: write the failing test first, then fix it. Improve what is mediocre; leave what is good alone. Do not rewrite for taste.
Finish as the brief says. Report: defects found and fixed (one line each), defects left and why, numbers you measured yourself, and the exact API another engineer will call (commands with their arguments and results, Rust signatures).


## view

### What to build

Part: **the engine's view at a million photos**: what is shown, selected and counted. You own engine/src/lib.rs's visible list and selection, engine/src/view.rs, cmd/select*.rs and library navigation, and the caches in crates/ui-egui/src/caches.rs that depend on generations.
Notes: research/queries-and-grid.md completely (especially 3, 5, 6, 7), research/gaps.md 2.6, 2.8, 3; research/engine-commands-tests.md section 5; research/catalog-core.md section 9.
Build on the catalog's new columns, change tracking, list patches, stops and pairs:
- The visible list keeps its generation when an edit changes nothing in it, and is patched by position otherwise; separate generations for "which photos, in what order" and "how a cell looks".
- Collapsing stacks uses the catalog's stops: automatic stacks and hand-made ones alike shown as one cell, expanded state is view state (not a catalog op, not in undo), remembered by the stack's first frame. Commands on a collapsed stack act on the photo shown, and say so when the person selected a stack and rejects: provide `targets` that can expand to whole stacks explicitly ("Reject the whole stack" is its own command).
- `Selection` as a set with a generation, cheap for a million selected photos, order kept where commands need it, "invert", "all", ranges.
- Queries over large libraries run on a worker with cancellation, the old list shown meanwhile and marked as updating; small ones stay immediate; scripts and tests can ask to wait. Search text goes through the new search language; parse errors reach the interface as data.
- The account of the current source (design 8.1): `library.account` with photos, stacks, picked, rejected, undecided, skipped in the open run, hidden by filters, companions folded away.
- Navigation: next/previous undecided, next/previous stack, first/last, jump to a date, all without copying the list.
- Counters for the sidebar (folders, dates, keywords, cameras, albums) follow edits.
- *Added after the pause, because no part owned it:* **raw+JPEG pairs outside a run.** Flags, stars, labels, deleting, putting back, renaming and moving carry both files; about 60 loops over `catalog.photos()` in the engine still count the JPEG as a photo of its own (details in `reports/query-stopped.md`). Turn `LibrarySettings::pairs` on by default only when this is done.
Budget at 1,000,000 photos in release, measured by an ignored engine test or example that you add: flag one photo with the grid's list and all counters up to date under 6 ms; expand a stack under 10 ms; change of source or sort under 8 ms on the calling thread; select all then flag responds within 100 ms on the calling thread.
Run the engine's and ui-egui's suites at the end; upstream tests that assert a catalog op for collapsing stacks change on purpose.

### What the reviewer attacks

You are the second pair of eyes on one part of Teststrip, and you fix what you find. First read plan/BRIEF.md, docs/design.md and reports/wave1.md, in the worktree worktree view (branch wip/view; its target folder is already set up).
The part was just written by someone else. Look at it with `git log --oneline claude/lucid-cray-w0bqot..HEAD` and `git diff claude/lucid-cray-w0bqot...HEAD`. Do not trust its author's claims or comments.
Try to break it: random edits, filters, sorts, stack expansion and selections compared with a fresh computation each time; a selection made before a filter hides part of it (what do commands act on? it must be what the person can see, and the count shown must match); undo while a query runs on the worker; a source deleted while shown; view files from older versions; custom order albums; deleted and local photos; a stack partly outside the source; delete with stacks collapsed (the property test: exactly the listed ids are touched in every view, filter, stack and pair state). Profile at 1M and remove the largest cost.
Also check: does the public API match docs/design.md (or is the difference better, and is the document updated)? Is anything claimed but not done? Is there needless complexity that a simpler design removes? Are there tests that would pass with the feature deleted?
For each defect: write the failing test first, then fix it. Improve what is mediocre; leave what is good alone. Do not rewrite for taste.
Finish as the brief says. Report: defects found and fixed (one line each), defects left and why, numbers you measured yourself, and the exact API another engineer will call (commands with their arguments and results, Rust signatures).


## archive

### What to build

Part: **archive safety** (docs/design.md 7.3): drives, integrity, duplicates, storage, cleanup, backups. You own engine/src/archive/ (new), engine/src/cmd/archive.rs (new), trash.rs and trash_job.rs, availability.rs, and the library backup code.
Notes: research/import-archive.md sections 3, 4, 5, 6; research/landscape.md sections 5, 6, 7 (failures seen in the wild are your test cases); research/teststrip-algorithms.md sections 11 and 14; research/gaps.md sections 3, 4 (D4, D6, D8).
Build:
- Volumes: identity (file-system id or UUID where the platform tells, else label + size + a marker the person may allow), mount path, last seen, space, online state; a photo on an absent volume is offline, never missing; a volume that comes back under another path is recognised and relinked without a prompt after sampling a few files.
- Integrity: full content hash (and SHA-256 for manifests) of every file, resumable and throttled, oldest-checked first; results ok, edited elsewhere (time and bytes changed), DAMAGED (bytes changed, time did not), missing, offline; a manifest that other tools can check (`sha256sum -c` format) per folder tree; `archive.health` summary.
- Duplicates over the whole library: identical bytes (by quick hash, confirmed by full hash before anything may act on it) and the same picture saved again (look-alike hash plus capture time and camera, different size or format); grouped with the suggested keeper and why (raw over JPEG, larger, edited, rated, in albums, original folder), bytes to win back; never a flag, never automatic.
- Storage: bytes by drive, year, camera, format, state (rejected, companions, duplicates, videos), from columns, instantly.
- Cleanup: a plan is an explicit list of ids and files saved before anything moves, built only from what the person rejected or confirmed as duplicates. It reports count and bytes per drive, and warnings: last copy, rated, labelled, edited, in an album, the only frame left of its stack, on an offline drive (waits). Moving to the system Trash or a folder of the person's choice on the same drive, with sidecars and companions, in chunks, resumable, each step journalled before it happens; a receipt that can put everything back, also after a restart, also partly; never overwrites on the way back. The person's original bytes are never modified.
- Property test that matters most: over random libraries, views, filters, stacks, pairs and selections, a cleanup touches exactly the files of the listed ids and nothing else; crash at every file operation, then put back, and every byte and every catalog fact is as before.
- Backups of the library itself: rolling, verified, to a folder or another drive on a schedule while the app runs, incremental thanks to immutable segments, plus the point-in-time copies the catalog keeps; list, verify, restore (keeping the current state).
Commands as named in design 7.3, all usable from the command line and MCP; long ones show in the activity stack. Files beside the library are in its own-file list.

### What the reviewer attacks

You are the second pair of eyes on one part of Teststrip, and you fix what you find. First read plan/BRIEF.md, docs/design.md and reports/wave1.md, in the worktree worktree archive (branch wip/archive; its target folder is already set up).
The part was just written by someone else. Look at it with `git log --oneline claude/lucid-cray-w0bqot..HEAD` and `git diff claude/lucid-cray-w0bqot...HEAD`. Do not trust its author's claims or comments.
Try to break it: you are protecting a person's only copies. Crash, unplug and fill the disk at every step; Trash on another file system; a folder without a Trash; two photos sharing one sidecar; a companion rejected but its raw not; virtual copies of one file where only one copy is rejected; hard links and symlinks; a file changed between plan and move; names differing only in case; a put-back whose place is taken; a receipt from an older session; a plan made before an undo; a volume with the same label as another; a clock change; a flipped bit against an edit; a backup target that runs full halfway; restore of a damaged backup. Any path that can lose a byte or a decision is a defect of the highest order.
Also check: does the public API match docs/design.md (or is the difference better, and is the document updated)? Is anything claimed but not done? Is there needless complexity that a simpler design removes? Are there tests that would pass with the feature deleted?
For each defect: write the failing test first, then fix it. Improve what is mediocre; leave what is good alone. Do not rewrite for taste.
Finish as the brief says. Report: defects found and fixed (one line each), defects left and why, numbers you measured yourself, and the exact API another engineer will call (commands with their arguments and results, Rust signatures).


## oldlib

### What to build

Part: **bringing the older Teststrip's work along**, and letting picks travel. You own engine/src/teststrip_import/ (new), cmd/teststrip_import.rs (new) and the reading and writing of picks in engine/src/sidecar.rs (small, local edits: someone else owns the auto-write queue in that file).
Notes: research/gaps.md 2.4; research/teststrip-algorithms.md sections 9, 13, 14, 16, 18; research/teststrip-product.md section 1. The older app's source is at prime-radiant-inc/teststrip (Apache-2.0, the owner's own): schema in Sources/TeststripCore/Core/Catalog or nearby (CatalogMigrations.swift), sidecars in XMPPacket.swift. The engine already has a read-only SQLite reader with write-ahead-log support (engine/src/lightroom_sqlite.rs) and an importer to follow as the pattern (lightroom_catalog.rs).
Build:
- `library.importTeststrip {path?, preview?}`: reads the older library (default place on macOS when no path is given), matches photos by path, then by content or quick hash plus name, and adds the ones that are not in the library in place (through the same way as an archive ingest); brings flags, stars, colour labels, keywords, captions, rotation, people and which photos show them (confirmed names only), stacks made by hand, saved searches when they translate, import batches; leaves machine guesses behind (aiUnconfirmed*). A dry run reports exactly what would change; decisions already made here win over older ones unless asked otherwise; one undo step; the older library is never written to. 130,000 photos in well under a minute apart from adding files.
- Sidecars: read `ts:Pick` and `ts:Rotation` like `lc:flag`; write picks and rejects in a form other programs understand in addition to our own. The widely used public property for a pick flag is `xmpDM:pick` (1, 0, -1) with `xmpDM:good` as a boolean; verify what you can from the XMP specification you know, keep reading tolerant, document it in docs/ and mark in the report what could not be confirmed on a real file. Round trips keep unknown properties.
- Build test fixtures by writing small SQLite files in the test (there is no sqlite3 program here; check whether a writer exists in the workspace's craft-sqlite, else write the few page types needed by a fixture builder in the test module), including one in write-ahead-log mode and one with damaged pages.

### What the reviewer attacks

You are the second pair of eyes on one part of Teststrip, and you fix what you find. First read plan/BRIEF.md, docs/design.md and reports/wave1.md, in the worktree worktree oldlib (branch wip/oldlib; its target folder is already set up).
The part was just written by someone else. Look at it with `git log --oneline claude/lucid-cray-w0bqot..HEAD` and `git diff claude/lucid-cray-w0bqot...HEAD`. Do not trust its author's claims or comments.
Try to break it: a library from every migration version in the Swift source, paths with other normalisation (macOS decomposed accents), case-only differences, files moved since, the same photo twice, bonded raw+JPEG pairs with a decision on either, a flag of the older app that disagrees with one made here, people with the same name, 130,000 rows, a locked or half-written database, hostile content. Undo must bring back exactly the state before.
Also check: does the public API match docs/design.md (or is the difference better, and is the document updated)? Is anything claimed but not done? Is there needless complexity that a simpler design removes? Are there tests that would pass with the feature deleted?
For each defect: write the failing test first, then fix it. Improve what is mediocre; leave what is good alone. Do not rewrite for taste.
Finish as the brief says. Report: defects found and fixed (one line each), defects left and why, numbers you measured yourself, and the exact API another engineer will call (commands with their arguments and results, Rust signatures).
