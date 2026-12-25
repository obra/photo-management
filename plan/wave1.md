# Wave 1: Foundations

The task given to each builder, and what its reviewer was told to attack. Made from `scripts/wave1.js`. Section numbers are those of `docs/design.md`; `research/` is beside this folder.


## cull

### What to build

Part: **crates/cull** (pure logic, L1). You own the whole crate. Design: docs/design.md sections 4.3, 5, 7.1, 8.2 to 8.5.
Notes to read: research/gaps.md sections 3 and 4, research/teststrip-product.md sections 1, 2.2, 4, 5, 7, 10 (the owner's own decisions; they are the contract), research/teststrip-algorithms.md sections 1, 8, 19, research/landscape.md section 6 (backlog arithmetic) and 7. The approved mockup's state machine is in prime-radiant-inc/teststrip/docs/design-spikes/2026-07-16-culling-redesign/mockup-e-workstation-v3.html lines 545 to 720 (between CORE markers).
Build every module in section 5 to production depth:
- `stops`: split, restrict, Stops with O(1)-ish key to stop lookup, totals; `looks_alike(a: u64, b: u64) -> bool` for 64-bit look-alike hashes; sub-second times; file-number rollover (9999 to 0001) when times tie or are missing; interleaved bodies (two cameras shooting at once must give two separate stacks, and the walk stays in capture order by each stack's first frame); brackets; hand-made stacks; Break/Join hints; the length cap. 1,000,000 shots must split in well under a second in release. A cheap way to update the partition when a few shots change (`Stops::replace(changed, ...)` or similar), because the catalog calls it after imports and edits.
- `run`: exactly the behaviour written in section 5, including counts kept up to date in O(1), scopes, skipped/seen sets, undo from outside through `sync` with the place restored by the caller, save/restore that survives photos having been added, removed or restacked since (resume lands on the same photo, or the nearest that still exists), and the look-ahead order. Starting a run over 1,000,000 photos must take well under a second and a key press microseconds. Also `Arm`: the small state machine for Return pressed before the frame is on screen at decision quality (press -> armed for that photo; the frame landing fires it; any other key, or moving, disarms it).
- `board`: pages of stacks for the review board: which stops go on a page for a given row count, the proposed keep per row (from a caller-given recommendation, None when too close to call), toggling keeps, what committing the page would do (only rows with a keep; decided photos never silently flipped), and page undo data.
- `backlog`: shoots (split by day and by long pauses), their facts, an honest ordering (newest, oldest, most stacks undecided, most space to win back, most likely to matter with the reasons as data), a sitting of N minutes, and `Pace` (robust seconds per stop from the person's own recent stops, ignoring breaks) giving time left.
- `taste`: learns only from committed stacks which measured differences this person's keeps favour (small pairwise logistic model, online, serialisable, bounded), measures its own agreement on stacks it had not yet learned from, and is allowed to break ties only when that agreement clearly beats the plain rule. It must be explainable (`why` as data) and resettable.
Use proptest for the laws: every photo is in exactly one stop; counts always add up and match a recount; next then previous returns; a commit never touches another stop; no scope can trap the walk; save then restore is the identity. Add criterion-free timing as an `examples/cull_bench.rs` printing numbers for 1M.

### What the reviewer attacks

You are the second pair of eyes on one part of Teststrip, and you fix what you find. First read plan/BRIEF.md and docs/design.md in the worktree worktree cull (branch wip/cull; its target folder is already set up).
The part was just written by someone else. Look at it with `git log --oneline claude/lucid-cray-w0bqot..HEAD` and `git diff claude/lucid-cray-w0bqot...HEAD`. Do not trust its author's claims or comments.
Try to break it: random operation sequences against a slow, obviously correct model of the run; bursts from two bodies interleaved by milliseconds; no capture times at all; every photo with the same time; 50,000 frames of time-lapse; hints at the edges; runs of zero, one and 1,000,000 photos; scope changes while standing on a photo that leaves the scope; restore after half the photos went; sync during an armed Return; a page commit where a photo was decided elsewhere meanwhile. Compare every behaviour with docs/design.md section 5 and research/teststrip-product.md section 5, line by line.
Also check: does the public API match docs/design.md (or is the difference better, and is the document updated)? Is anything claimed but not done? Is there needless complexity that a simpler design removes? Are there tests that would pass with the feature deleted?
For each defect: write the failing test first, then fix it. Improve what is mediocre; leave what is good alone. Do not rewrite for taste.
Finish as the brief says (fmt, clippy -D warnings, tests, committed, clean status). Report: defects found and fixed (one line each), defects left and why, final numbers you measured yourself, and the exact public API another engineer will call (signatures).


## reads

### What to build

Part: **crates/reads** (pure measuring, L1). You own the whole crate. Design: docs/design.md section 6 and rules 2, 3 of section 1.
Notes to read: research/faces-ml.md sections 4 to 9 (the measuring design with simulations; its scratch code, if any, is described in section 9), research/teststrip-algorithms.md sections 2 to 5 and 7 (what the earlier app learned, including which measures failed on real photos), research/teststrip-product.md section 2.3 and 6.5 (how the owner wants reads shown: tiny cues and one word, no percentages, honest gaps).
Build: `measure`, `align`, `compare`, `verdict`, `Summary`, the look-alike hash (64 bits, robust to exposure, small shifts and re-encoding, compatible with `lightcraft_cull::stops::looks_alike`'s idea of a Hamming threshold; export your measured threshold as a constant), and `words`: the single place that turns verdicts, issues and gaps into short English templates plus arguments, so the interface can translate them and the command line can print them. Include motion versus defocus with direction, blown and crushed areas judged on the subject first, face reads (sharpness at the eyes, light on the face, facing from five landmarks, relative "eyes may be closed" and "bigger smile" within one person's track across the stack, always tentative), and matching of faces between frames of a stack after alignment.
A face card needs: which face it is across frames, whether this frame has the best version of that face, four levels (eyes, sharpness, facing, light) as Option<Level>, and the reason when a level is missing.
No Exif trust issues: anything you need from metadata comes in through Input.
Speed: measuring a 2048 px picture with 5 faces under 60 ms on one core in release; comparing two frames of a stack under 5 ms. No heavy allocation per tile. wasm-safe, single-threaded API that callers may run on many threads.
Verify with synthetic pictures you generate in tests (textures from summed noise at several scales, rendered edges and faces-like patches, known blur, known motion direction, known noise, exposure and white-balance changes, JPEG-like quantisation, shifts and small rotations): the ordering must be right when the difference is real and must say "too close to call" when it is not, across at least a few hundred random cases, with the error rates printed by `examples/reads_bench.rs` together with the timings. State the false-winner rate you achieve; it must be under 2 % for frames that differ only by noise and a shift.
`Summary` is what gets stored for a million photos: keep it compact, versioned, with a hand-written or serde binary-friendly form, and make `verdict` able to work from Summaries alone (weaker, honest) when the frames are not in memory.

### What the reviewer attacks

You are the second pair of eyes on one part of Teststrip, and you fix what you find. First read plan/BRIEF.md and docs/design.md in the worktree worktree reads (branch wip/reads; its target folder is already set up).
The part was just written by someone else. Look at it with `git log --oneline claude/lucid-cray-w0bqot..HEAD` and `git diff claude/lucid-cray-w0bqot...HEAD`. Do not trust its author's claims or comments.
Try to break it: flat grey and pure black pictures, tiny and extremely wide pictures, faces at the border or with nonsense landmarks, a stack where every frame is blurred, one where the subject moves but the background is sharp, exposure brackets, black-and-white pictures, heavy noise at high ISO, frames of different size in one stack, panning shots, text and foliage backgrounds behind a soft subject. Attack the honesty rules: find any input where it names a winner without evidence, or words a tentative thing as fact. Re-measure speed and the false-winner rate with your own generator.
Also check: does the public API match docs/design.md (or is the difference better, and is the document updated)? Is anything claimed but not done? Is there needless complexity that a simpler design removes? Are there tests that would pass with the feature deleted?
For each defect: write the failing test first, then fix it. Improve what is mediocre; leave what is good alone. Do not rewrite for taste.
Finish as the brief says (fmt, clippy -D warnings, tests, committed, clean status). Report: defects found and fixed (one line each), defects left and why, final numbers you measured yourself, and the exact public API another engineer will call (signatures).


## store

### What to build

Part: **catalog storage at a million photos** (crates/catalog: journal.rs, store.rs, shared.rs, a new segments.rs, serialisation attributes in model.rs, the smallest possible edits in lib.rs, plus what engine/src/library.rs needs to know about the new files). Someone else is changing queries, indexes and change tracking in the same crate at the same time (query.rs, index.rs, rules.rs, stacks.rs, dates.rs, tally.rs, folders.rs, most of lib.rs): keep your lib.rs edits tiny and local.
Read research/gaps.md sections 0, 2.1, 2.2, 4 and research/catalog-core.md completely; section 8 is the design to build (settings table + immutable compressed segments of 4096 ids + a small manifest as the commit point, dirty stamps, parallel load, hard-linked kept copies, crash-safe order, unfinished-upgrade recovery). Improve on it where you see better.
Also:
- Format numbers: your base already numbers our formats from 1001 (see journal.rs, *Format versions*) and reads LightCraft's up to 30. Nothing at 1001 has shipped, so everything you add is part of 1001: no second bump. A LightCraft library is upgraded in place keeping the old files as today; LightCraft refuses ours politely as newer.
- Opening must be possible off the calling thread with progress (photos loaded so far, of how many): the interface will show a loading view instead of a dead window. See research/gaps.md section 2.1; provide the hook in the catalog and in engine's open path, the view itself is built later.
- The log: do not write the same settings twice for one edit; adding photos to a large album logs the delta (see section 8.8).
- Point-in-time restore: because segments are immutable, keep the last manifests cheaply (newest 5, then one per day for a week, then one per week for a month) with their segments protected from collection, and give `Journal` functions to list them (time, photo count, sequence) and to open one read-only or restore it (the current state is kept first). The engine will offer this as "Library backups on this drive".
- Export-quality safety: a missing, short or damaged segment is reported naming the file and the photo range, nothing is written over it, and the point-in-time list is offered as the way out.
Targets, measured with crates/catalog/examples/archive_bench.rs at 1,000,000 photos (see its usage note; baseline output in $WORK/baseline-1m.txt; run it with --release and at most once or twice at 1M, use 100k while developing): open under 4 s, a snapshot after a 300-photo cull under 0.5 s and off the calling thread except for a few milliseconds, under 500 bytes per photo on disk, peak memory while opening no more than the opened catalog plus 300 MB. Extend the bench where it does not measure one of these.
Test crash safety for real: the crate has fault-injection hooks; crash after every single write, rename, sync and delete during snapshot, upgrade and restore, reopen, and compare with the expected catalog.

### What the reviewer attacks

You are the second pair of eyes on one part of Teststrip, and you fix what you find. First read plan/BRIEF.md and docs/design.md in the worktree worktree store (branch wip/store; its target folder is already set up).
The part was just written by someone else. Look at it with `git log --oneline claude/lucid-cray-w0bqot..HEAD` and `git diff claude/lucid-cray-w0bqot...HEAD`. Do not trust its author's claims or comments.
Try to break it: this is where a user's life work is kept, so be merciless. Crash at every step (write your own fault store independent of the author's); two processes; a full disk mid-write; a read-only folder; a segment truncated by one byte, one flipped bit, a segment from another library; a manifest naming a missing file; upgrade from every fixture version in the tests, interrupted at every step, then opened by a pre-31 reader (the old reader must refuse, never misread); -0.0 and NaN-like floats, settings equal but not identical; ids sparse up to u32/u64 extremes; a million-photo edit of every photo (does it still perform?); garbage collection racing a background snapshot; kept points whose segments are shared; restore, then undo of the restore. Check that the web build (a store without folders) still works and that nothing in the log can be replayed twice.
Also check: does the public API match docs/design.md (or is the difference better, and is the document updated)? Is anything claimed but not done? Is there needless complexity that a simpler design removes? Are there tests that would pass with the feature deleted?
For each defect: write the failing test first, then fix it. Improve what is mediocre; leave what is good alone. Do not rewrite for taste.
Finish as the brief says (fmt, clippy -D warnings, tests, committed, clean status). Report: defects found and fixed (one line each), defects left and why, final numbers you measured yourself, and the exact public API another engineer will call (signatures).


## query

### What to build

Part: **catalog queries at a million photos, stage 1** (crates/catalog: lib.rs change tracking, query.rs, index.rs, tally.rs, stacks.rs, dates.rs, folders.rs, a new columns.rs). Someone else is changing storage in the same crate at the same time (journal.rs, store.rs, shared.rs, segments.rs, serde attributes in model.rs): do not touch those.
Read research/gaps.md sections 1, 2.6, 2.8 and research/queries-and-grid.md completely (section 6 has the designs, 7 the traps) and research/catalog-core.md sections 1, 3, 7, 9. Baseline numbers: $WORK/baseline-1m.txt.
Build, in this order, each committed on its own:
1. Fix A: ops that touch no photo's facts (stacks, albums, label names) stop invalidating tallies and the keyword index; `Aspects` becomes u32 with STACK, ALBUM and FOLDER_RECORD; `photo_aspects_since`; stack and album ops touch their members.
2. `Columns`: a struct-of-arrays of the hot facts kept up to date by the catalog as ops apply (cheap to clone for a worker, for example Arc'd chunks), used by filters, sorts and counts. Same results as today's code on every filter and sort; prove it with randomised comparison against the old path kept as a test oracle. Sorting by capture date: local time, then fractions, then natural file name, then id; keep partial dates ("2016-05") working.
   Tie order inside one capture time changes on purpose: `captured, natural file name, imported, id` (research/gaps.md 2.6); update that sort's tests.
3. `Filter::reads` / `Sort::reads` / `Catalog::photos_changed_since(rev, reads)`, and following a list through edits without a new query: `ListPatch` (positions removed and inserted) so the engine and the interface can patch instead of rebuild.
4. Stack arranging, date runs, folder tree, date groups, camera/lens/keyword counts from columns and existing indexes, incremental where a single edit is concerned.
5. Memory: intern the repeated metadata strings (camera, lens, make, serial...) as shared strings if it can be done without changing the JSON or the public field types in a way that ripples through the engine; skip if it ripples, and say so.
Targets at 1,000,000 photos, release, measured with crates/catalog/examples/archive_bench.rs (extend it): all photos by date under 60 ms from cold columns and under 5 ms when only asked again; by rating or file name under 150 ms; a selective filter (picks, a year) under 20 ms; text search under 250 ms cold; the key-press path (flag one photo + refresh the list + arrange stacks + tallies) under 5 ms; collapse or expand a stack under 10 ms.
The engine crate must still compile and pass its tests against your changes: check with `cq check -p lightcraft-engine --tests` (allowed to be slow), keep public signatures or fix the callers minimally.

### Second stage

Part: **catalog queries at a million photos, stage 2**: stops, raw+JPEG pairs and the search language. Stage 1 (columns, change tracking) was just committed on this branch by someone else; read their log and code first (`git log -p --stat claude/lucid-cray-w0bqot..HEAD` in pieces). You own new files stops.rs, pairs.rs, pred.rs (or search/…) in crates/catalog and the small hooks they need. Do not touch journal.rs, store.rs, shared.rs, segments.rs.
Bring in the finished cull crate: `git merge --no-edit wip/cull` (it is a sibling branch with crates/cull; if it is not finished yet, use what is there and re-merge at the end).
Read docs/design.md 4.2, 4.3, 8.1; research/queries-and-grid.md section 8; research/teststrip-algorithms.md sections 9 and 15; research/teststrip-product.md sections 2.4 and 10.
Build:
1. `Catalog::stops(&self) -> Arc<Stops>` for the whole library from columns (camera body by serial number else make and model, capture time with fractions, file number, exposure bias, stacks made by hand, stop hints), kept up to date as photos change without splitting the whole library again, with `stop_of(id)`, `set_look_hashes(Arc<HashMap<PhotoId, u64>>)` for look-alikes, and stop rules as a library setting (gap).
2. Pairs: `companion_of(id) -> Option<PhotoId>` (JPEG to its raw), `companions(id) -> &[PhotoId]`, on/off switch, companions left out of queries and counts while on; exact rules in design 4.2, plus: several raws with one stem are never hidden; case-insensitive stems; HEIF counts like JPEG; incremental on add, remove, move, rename.
3. One predicate type and the search language of section 8.3 of the notes, lowered to columns: AND, OR, parentheses, NOT and minus, ranges, lists, dates (`2016`, `2016-05..2016-08`, `last:30d`), fields for folder, album, camera, lens, iso, aperture, shutter, focal, rating, flag, label, keyword, person, city, country, title, caption, extension, kind, import, burst size (`burst:10+`), `undecided`, `picks`, `rejects`, `edited`, `has:gps|faces|jpeg|raw`. It is a superset of today's syntax: every search that works today returns the same photos. An unknown field is an error with the closest known field as data, never silently text. Give a parse result the interface can use: tokens with spans, an English description of the whole search ("Picks from 2016 taken with a Nikon D850"), and completions for a partial word with counts.
4. `Tallies` for a source line in one pass: photos, stacks, picked, rejected, undecided, hidden by filters; per-day counts of photos and undecided for a calendar.
Same targets and the same rule as stage 1: prove equality with a slow oracle on random libraries, and keep the engine compiling. Extend archive_bench with stops, pairs, a compound search and the calendar; building the stop index for 1,000,000 photos should take under 700 ms and a single edit's update under 1 ms.

### What the reviewer attacks

You are the second pair of eyes on one part of Teststrip, and you fix what you find. First read plan/BRIEF.md and docs/design.md in the worktree worktree query (branch wip/query; its target folder is already set up).
The part was just written by someone else. Look at it with `git log --oneline claude/lucid-cray-w0bqot..HEAD` and `git diff claude/lucid-cray-w0bqot...HEAD`. Do not trust its author's claims or comments.
Try to break it: random libraries and random ops against slow oracles that you write yourself (do not reuse the author's): every filter, every sort, patches applied to an old list must equal a fresh query, tallies and calendars must equal recounts, stops after incremental updates must equal a fresh split, pairs after renames and moves. Partial dates, mixed time offsets, dates before 1970, 9999 to 0001 rollover, 300 photos with one timestamp, empty strings, names in other scripts, deleted and local photos, virtual copies, smart albums that refer to albums, batches over 8192 ops, undo of every op. Parser: hostile input, deep nesting (no stack overflow), quotes, a file name that looks like a field. Then profile archive_bench at 1M and remove the largest remaining cost on the key-press path.
Also check: does the public API match docs/design.md (or is the difference better, and is the document updated)? Is anything claimed but not done? Is there needless complexity that a simpler design removes? Are there tests that would pass with the feature deleted?
For each defect: write the failing test first, then fix it. Improve what is mediocre; leave what is good alone. Do not rewrite for taste.
Finish as the brief says (fmt, clippy -D warnings, tests, committed, clean status). Report: defects found and fixed (one line each), defects left and why, final numbers you measured yourself, and the exact public API another engineer will call (signatures).


## packs

### What to build

Part: **preview packs** (crates/preview, L3): storage for millions of small pictures. You own new files in crates/preview (for example pack.rs, pack/…) and the smallest edits to its lib.rs. The engine will use it next; do not touch the engine.
Read research/previews-and-speed.md sections 3, 5, 8.2, 8.4 and 8.7, research/teststrip-algorithms.md section 10, docs/design.md 7.2.
Build `PackStore`: append-only pack files with an index, for two kinds of product: 256 px grid thumbnails (about 12 KB each, a million of them) and cull previews (2048 px, about 400 KB each, under a size budget). A million separate files is what kills network drives, backups and folder listings, so: few files, sequential writes, one seek per read, an index that loads for a million entries in well under 200 ms and costs under 40 bytes per entry in memory.
Needs: put, get (bytes and dimensions, checksum verified), contains (no disk access), batched get in disk order, remove, per-entry priority class (Run in progress, Keep, Recent, Rest) for eviction, a byte budget with eviction that never blocks a reader, compaction of packs with much garbage done in small steps by the caller's worker, safe with several reader threads and one writer, safe with two processes opening the same folder (the second opens read-only or refuses cleanly), crash-safe (a torn append is detected and dropped at open; the index can always be rebuilt by scanning the packs), a version per product kind so changed encoders invalidate only their own kind, and a clear answer when the disk is full (the store turns read-only and says so; nothing panics).
Keys: 128-bit content key + kind. No serde_json in the hot path. No new dependencies. wasm: compile to nothing or to a memory-only store.
Use positioned reads (read_at) so readers do not share a file cursor; on Windows seek_read. Test with fault injection at every write, with random operation sequences against a HashMap model, and with concurrent readers during eviction and compaction. Add `examples/pack_bench.rs`: a million 12 KB entries is 12 GB, so bench the index at a million entries with tiny payloads and the throughput with 50,000 real-sized ones, and remove what it wrote.

### What the reviewer attacks

You are the second pair of eyes on one part of Teststrip, and you fix what you find. First read plan/BRIEF.md and docs/design.md in the worktree worktree packs (branch wip/packs; its target folder is already set up).
The part was just written by someone else. Look at it with `git log --oneline claude/lucid-cray-w0bqot..HEAD` and `git diff claude/lucid-cray-w0bqot...HEAD`. Do not trust its author's claims or comments.
Try to break it: kill the writer mid-append at every byte offset; flip bits; truncate; delete a pack under a running reader; fill the disk (use a small tmpfs or an injected error); open twice; run eviction, compaction and reads at once under many threads for a minute; entries of zero bytes and of 60 MB; clock going backwards; an index newer or older than its packs. Look for any path where a reader can get another photo's picture: that must be impossible.
Also check: does the public API match docs/design.md (or is the difference better, and is the document updated)? Is anything claimed but not done? Is there needless complexity that a simpler design removes? Are there tests that would pass with the feature deleted?
For each defect: write the failing test first, then fix it. Improve what is mediocre; leave what is good alone. Do not rewrite for taste.
Finish as the brief says (fmt, clippy -D warnings, tests, committed, clean status). Report: defects found and fixed (one line each), defects left and why, final numbers you measured yourself, and the exact public API another engineer will call (signatures).


## ingest

### What to build

Part: **adding an archive in place** (crates/engine): turning drives with a million files into a library without copying, for hours, on slow and flaky storage, without ever losing count.
You own engine/src/walk.rs, engine/src/files/probe.rs and import code, a new engine/src/ingest/ module and engine/src/cmd/ingest.rs. Base facts already in the catalog: Photo.modified, Photo.quick_hash, Photo.ingest, Op::SetFileFacts.
Read research/gaps.md sections 2.2 (its follow-up about `content_key`), 2.6, 2.7, 4 and research/import-archive.md completely (sections 2, 3.1, 4, 5, 6 are your specification), research/engine-commands-tests.md sections 2 to 9 and 13, research/teststrip-algorithms.md sections 9, 11, 12, docs/design.md 7.3, research/teststrip-product.md 2.4.
Build:
- Streaming walk: no entry cap for folders the person chose, cancellable, live counts, default exclusions (@eaDir, #recycle, #snapshot, $RECYCLE.BIN, System Volume Information, .Trashes, .Spotlight-V100, *.lrdata, *.lrlibrary, *.photoslibrary, other catalogs' own folders), follows no loops, reports unreadable folders instead of failing.
- Header-only probe: use the existing unused planner in lightcraft_raw::sparse so a 60 MB raw on a NAS costs a few small reads, falling back to a bounded prefix, then to the whole file only when the format needs it. JPEG/HEIF likewise. Same facts as the full probe (extend the corpus test).
- Quick hash (size + first and last 64 KB); path + size + modified time short-circuits a re-run to one stat per file; full content hash later, in the background, through a function another part will call (`hash_pending`-style, resumable, throttled), never blocking ingest. A photo's derived files keep the key they were made under.
- One reader pool per volume with sensible widths (SSD, spinning disk, network share), a hung read never stalls the others and is reported as stuck.
- Commits in bulk every ~2,000 files or ~200 ms; one undo entry per ingest ("remove what this import added"), not a million inverse ops; no per-photo rescans of the library; views refresh at most about twice a second while it runs.
- Persisted sessions (beside the library, append-only ledger): found = added + already here + refused, with a reason per refused file; interrupted runs resume where they were; retry the refused ones. Commands: `ingest.start {paths, exclude?, keywords?, album?}`, `ingest.state`, `ingest.pause`, `ingest.resume {id?}`, `ingest.cancel`, `ingest.sessions`, `ingest.report {id, format?}`, `ingest.retry {id}`. The run shows in the activity stack like other long work.
- One `imported` stamp per ingest, so photos of one burst never sort by who was read first.
- `content_key` (engine/src/media/quick.rs): a photo that was given a quick hash keeps it as its key for ever; when its full hash arrives nothing derived is orphaned.
- iPhone photos must work: HEIC/HEIF decoding is behind a non-default `heif` feature; turn it on in the desktop app and the command line if it builds here without system libraries, else report it as a clear reason per file. Videos and other files are counted as "not photos", never silently dropped.
- Raw plus JPEG are separate photo records (the pairing is derived elsewhere). XMP sidecars are read as today's import does.
- Raise nothing to the person for a corrupt file beyond its line in the report.
Existing import commands keep working and keep their full verification for copies and moves.
Prove it: a test that ingests a synthetic tree of 200,000 tiny files with an injected probe at a constant rate from start to end (commits per second must not fall), a kill at random points followed by resume giving the same library as an uninterrupted run, a volume whose reads never return. Add an `examples/ingest_bench.rs` and report files per second for real small JPEGs and for header-only raw probes (synthesise files with the crate's own writers).

### What the reviewer attacks

You are the second pair of eyes on one part of Teststrip, and you fix what you find. First read plan/BRIEF.md and docs/design.md in the worktree worktree ingest (branch wip/ingest; its target folder is already set up).
The part was just written by someone else. Look at it with `git log --oneline claude/lucid-cray-w0bqot..HEAD` and `git diff claude/lucid-cray-w0bqot...HEAD`. Do not trust its author's claims or comments.
Try to break it: symlink loops, a folder that changes while it is walked, the same tree given twice and nested roots, a path that is a file, names that are not UTF-8, zero-byte and truncated raws, a file replaced between probe and commit, clock skew in modified times, cancel at every stage, quit during a bulk commit, two ingests at once, a drive that disappears halfway and comes back under another mount point, 100,000 files in one folder, undo of an ingest after some of its photos were rated or edited (their work must not silently vanish), and an ingest into a library that already holds the same photos through the old import. Count everything twice: found must equal added + already here + refused in every scenario.
Also check: does the public API match docs/design.md (or is the difference better, and is the document updated)? Is anything claimed but not done? Is there needless complexity that a simpler design removes? Are there tests that would pass with the feature deleted?
For each defect: write the failing test first, then fix it. Improve what is mediocre; leave what is good alone. Do not rewrite for taste.
Finish as the brief says (fmt, clippy -D warnings, tests, committed, clean status). Report: defects found and fixed (one line each), defects left and why, final numbers you measured yourself, and the exact public API another engineer will call (signatures).


## brand

### What to build

Part: **the product's own identity**, and making upstream's version of culling harmless. You own the naming spots, the updater, the links, the config and cache folder names and the packaging metadata; and engine/src/cmd/cull.rs's flag-writing defaults.
Read docs/design.md sections 1, 2 and 9 and AGENTS.md ("This repository"), research/ui-architecture.md sections 1 to 5, research/culling-existing.md sections 1 and 8, research/teststrip-product.md sections 3 and 6.2.
1. `lightcraft_engine::product`: NAME "Teststrip", ID (reverse-DNS app id: "org.teststrip.Teststrip" style; pick one, used everywhere), FOLDER names for settings and cache, WEBSITE = https://github.com/obra/photo-management, and one line of credit ("Based on LightCraft by the ArtCraft team"). Everything a person sees says Teststrip: window titles, menus, About, Settings, dialogs, error texts, the lock owner note, MCP server name, CLI help and version, exported files' software tag and XMP toolkit (still recognising files written by LightCraft exactly as before: see files/probe.rs and raw/src/dngwrite.rs). Do not edit the thousands of translation keys: keys keep "LightCraft" and the name is replaced when text is looked up and formatted (one place, cheap: no allocation when the text does not contain it), in every language. Tests that assert visible names follow the constant.
   See also research/gaps.md 2.3 for spots still open (map user agent, NOTICE, docs that name deleted workflows, xtask).
2. Settings, cache and default library folders are this app's own, so an installed LightCraft is never touched; TESTSTRIP_CONFIG_DIR works and LIGHTCRAFT_CONFIG_DIR still does (tests use it). On first start, if this app has no library yet and a LightCraft library exists in its default place, the engine can say so (`product::other_library() -> Option<PathBuf>`) so the interface can offer to open it; opening it is the person's choice. The bundle and program names: the desktop binary is `teststrip`, the command line `teststrip-cli` (keep package names; keep whatever the tests need to find the binaries).
3. The updater must never offer upstream's builds: remove the update check, its menu entries, dialogs, settings and dependency use cleanly (or make it inert behind the product module if removal ripples too far; say which). Remove links to upstream's website, Discord and feedback; Help goes to this repository's docs, "About" credits upstream in plain text. Remove the ArtCraft marks wherever they are drawn. The app icon is LightCraft's lynx, MIT/Apache licensed: replace it with a new original icon in assets/app-icon (an SVG drawn by you in code or by hand: a darkroom test strip, five vertical bands of the same small scene in rising exposure, on a near-black rounded square; must read at 16 px), rendered to the sizes the build uses (packaging/icons.sh or ImageMagick), and recorded in assets/ATTRIBUTION.md. Keep file names the build needs, or rename them everywhere.
4. `photo.analyze`: never overwrites a flag a person set; picking and rejecting are off unless asked for explicitly; its dialog defaults follow. Update the tests that asserted the opposite.
5. Default theme: dark first. Do not redesign; the Cull view is built by someone else.
Take screenshots before and after (`lightcraft-cli snapshot --demo`, or the UI tests' screenshot path) of the main window, About and Settings; look at them yourself with the Read tool and fix what looks wrong. Save the final ones in $WORK/shots/brand/.
Run the ui-egui and engine test suites at the end and report any failure you did not cause, with evidence that the base has it too.

### What the reviewer attacks

*Written after the pause, from the audit; no review of this part has been done.*

- Folders (`crates/engine/src/config.rs`, `library.rs`): with LightCraft installed, can any start, setting, environment variable or crash make Teststrip write into LightCraft's folders, or open its library without being asked? Try a first start, a second start, a portable copy, `LIGHTCRAFT_CONFIG_DIR`, `LIGHTCRAFT_LIBRARY`, and a library from an older and a newer LightCraft.
- Flags (`crates/engine/src/cmd/cull.rs`): can any way of running the automatic culling change a flag, star or label that a person set? Dialog, command line, MCP, undo, redo.
- Text (`crates/ui-egui/src/i18n.rs`): the name is replaced as text is shown. Look for credits, file formats, links and other languages where the replacement is wrong, and for places that bypass it.
- What was removed: does anything still contact LightCraft's servers, or lead to a dead menu entry, setting or link?
- Packages: build one for each system you can. None was ever built with the new names.
