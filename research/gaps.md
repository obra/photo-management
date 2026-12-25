# Gaps, contradictions and the build plan (completeness critic; read at a85e76c7e, last look at the tree at 7d64b0c55 plus uncommitted changes)

Read: all 11 notes in this folder, `docs/design.md` (as of 20:12), the source. No cargo, no tests, no builds were run by me.
Tags: **[code]** read in source; **[meas]** the coordinator's `archive_bench` at 1M (`../bench-1m.txt`; machine may have been compiling);
**[calc]** arithmetic; **[unv]** unverified. Paths are relative to `obra/photo-management`.
`craft` = `/root/.cargo/git/checkouts/craft-libs-d830b991a08c6c3d/ef61dfc/crates`.

## 0. Act on these first

1. **`bin/mkwt` seeds `target` with `cp -al` (hard links). Do not hard-link it whole.** `flock` works per inode: I tested that a lock on a file blocks
   its hard link. `target/debug/.cargo-lock`, `.cargo-build-lock`, `.cargo-artifact-lock` would be one lock for every worktree, so builds run one at
   a time whatever `cq`'s two slots say. Worse **[unv, from knowledge of cargo; cheap to avoid]**: cargo rewrites `.fingerprint/**` files in place, so a
   build in worktree A changes B's fingerprint and dep-info times, and B can take an edited crate for fresh and test OLD code.
   Fix: after `cp -al`, delete the lock files and replace `.fingerprint/`, `incremental/` and `deps/*.d` with real copies (small), keep only
   `deps/*.rlib|rmeta|so` and `build/` linked. Prove it: in B, edit a crate that A has just built, run its test, see the edit take effect.
2. **Catalog version 31 is being taken right now and will collide with upstream.** The uncommitted diff in the main checkout sets `VERSION = STOP_HINT_FORMAT_VERSION = 31`
   (`catalog/src/journal.rs` ~:191-195, `Op::SetStopHint`, `Op::SetFileFacts`, `Photo.{modified,quick_hash,ingest,stop_hint}`). Upstream's next bump is 31 too. See 2.2: number it 1001. Cheap today, a data
   migration after the owner's library exists.
3. **`photo.analyze` still overwrites the person's own Pick with Reject** (`crates/engine/src/cmd/cull.rs:143-150`: `sharp < t && flag != Flag::Reject`), and the
   dialog sends it (`crates/ui-egui/src/dialogs/cull.rs:223-225`). It breaks design rule 1.2 today.
4. **Auto-write XMP makes each key press walk the whole library** (new, 2.5).
5. **The owner's old decisions are importable** from sidecars and from the owner's old app's library file (new, 2.4). No stream owns it.

## 1. Contradictions between reports, resolved

| # | Claim A / claim B | Resolution |
|---|---|---|
| 1 | AF points only ILCE-1 and 7SM3 (landscape, culling-existing, `docs/focus-points.md`) / 44 Sony bodies (faces-ml) | faces-ml. `SONY_MODELS` `craft/metadata/src/focus.rs:100-141`, `camera_supported` :143. The doc is stale. Still Sony only |
| 2 | Commands on a collapsed stack hit hidden members (queries-and-grid) / top only (culling-existing) | Top only for flag, rating, delete, trash (`targets()`/`selected()`). `with_collapsed_stacks` is used only by albums (`engine/src/cmd/library/specs.rs:1185,1611,1656`, `cmd.rs:151`, `menubar.rs:1083`, `grid.rs:1776`, `left/albums.rs:399,811`). The real danger is the opposite: rejecting a collapsed burst rejects one frame |
| 3 | Return before the frame is drawn is inert / armed | Armed (owner decision 2026-07-30, `teststrip/docs/superpowers/specs/2026-07-30-blaze-through-correctness-design.md`). design.md rule 7 agrees |
| 4 | A new optional field needs no bump / needs one | Old data reads either way, but the repo rule needs bump + `*_FORMAT_VERSION` + doc row (`catalog/src/journal.rs` module docs; tests ~:1784-1860) or an older build silently drops the field |
| 5 | Embedded JPEG stand-in for all / raws only | Raws only: `embedded_of` (`engine/src/media/session.rs:612`) needs `MediaKind::Raw` + `has_import_look`. Unedited camera JPEGs get a render or a 512 px stand-in |
| 6 | Key cost 50-200 ms / 150-400 ms | **[meas]** 319 ms catalog part, 310 of it `arrange_stacks` with 36,483 collapsed stacks; follow 18 ms; the flag ~0 |
| 7 | Reads as percentages / as marks and one word | Marks and one word (later owner decision). No percentages |
| 8 | 1.9-2.0 KB per photo / other | **[meas]** about 2.2-2.4 KB resident; 3,494 B on disk |
| 9 | Sub-second time needs a format change (engine-commands 18.7) / already kept (culling-existing) | Already kept: `craft/metadata/src/exif.rs:140-147` reads SubSec, `to_iso` writes `.mmm` (`datetime.rs:208-216`). Only the readers drop it: `secs()` (`cmd/cull.rs:19`), `iso_seconds` (`catalog/src/stacks.rs` ~:309). **No format change needed for stops** |
| 10 | "Grid is in capture order" / fallback details | `Sort::order` (`catalog/src/query.rs:136-155`) breaks capture ties by **`imported` first**, then file name, then id, and the default sort is newest first. See 2.6 |

## 2. Questions nobody answered

### 2.1 What the person sees for 20 s at start
`apps/lightcraft/src/main.rs` ~:728 `eframe::run_native(.., |cc| open_session(..))` -> `apps/lightcraft/src/session.rs:279-345` -> `Session::open_library` ->
`open_stores` (`engine/src/library.rs` ~:1148): the journal loads on the UI thread inside the window's creation callback. **[meas]** 20.4 s of dead window at 1M; peak
about 5.7 GB (2.2 GB catalog + 3.5 GB snapshot bytes) **[calc]**. `open_stores` loads the journal first and swaps session state after, so the load can go to a worker
behind a loading view (the web app already opens from a store: `open_library_in`). A 4 s budget still needs that view.

### 2.2 Format numbers
`journal.rs:166` `FORMAT = "lightcraft-catalog"`, `VERSION = 30`. `read_snapshot` (~:851): wrong name -> "Corrupt: not a LightCraft catalog"; higher number -> the polite
"newer" refusal. Upstream reached 30 in about three months; its 31 and ours would mean different things, both on `git merge upstream` and when either app opens the
other's library. **Keep the name, number ours from 1001, read `<= 30` or `>= 1001`, refuse 31..=1000 as "made by a newer LightCraft".** Real LightCraft then refuses
ours politely, and an upstream merge can never alias. Touches `OnePassVisitor` (`version <= VERSION`), `read_snapshot`, `decode_line`, the format table and its tests.
When an upstream bump is merged, extend the readable range deliberately.
One bump for everything known: the four fields and two ops of the current diff, plus album delta ops, settings table and segments (W4).
Follow-up to that diff: `content_key` (`engine/src/media/quick.rs:221`) still prefers `content_hash` and otherwise uses `file:<path>:<size>`, never `quick_hash`. When `SetFileFacts` later fills
`content_hash`, every preview, read and edited thumbnail of the photo is orphaned. Make it `quick_hash`, else `content_hash`, else the path form, **only** for photos that got a quick hash at ingest.

### 2.3 Fork hygiene
Done in 79875a8f4: upstream workflows and brand files removed, plain Linux CI, AGENTS.md section rewritten. **Still open at 7d64b0c55:**
- Settings folder shared with a real LightCraft install: `engine/src/config.rs:98-100` and the cache folder :142-145 (override `LIGHTCRAFT_CONFIG_DIR`). App id `ai.storyteller.lightcraft`.
- Start-up update check (`main.rs` `set_startup_update_check`, `ui-egui/src/dialogs/updates_ui.rs`) points at upstream releases: it could offer to replace the fork.
- Links `ui-egui/src/links.rs:12,16,28`; map user agent `ui-egui/src/map/source.rs:49`.
- `NOTICE:6-8` still points to the deleted `docs/brand/LICENSE-brand.txt`; `docs/releasing.md:3`, `docs/nightly-signing-policy.example.json` and `xtask/src/ci_prebuilt.rs:6` name deleted workflows.
- `origin/main` is `9bc34f7cf Initial commit`, so `cargo xtask ci --quick` compares with an empty tree: use `--base a85e76c7e`.
- Before branching, run the test suites once and save the list of tests that already fail here: no note records a baseline, so later failures cannot be attributed.

### 2.4 The owner's existing decisions
- Sidecars: the old app writes `ts:Pick` ("pick"/"reject") and `ts:Rotation` (namespace `https://teststrip.app/xmp/1.0/`, `Core/Metadata/XMPPacket.swift:11,76-78`), plus `xmp:Rating`,
  `xmp:Label`. `parse_sidecar_with` (`engine/src/sidecar.rs` ~:233-300) reads flags only from `lc:flag` and a negative rating, so all the owner's picks are lost. The parser **does**
  keep the key: `canonical_name` (`craft/metadata/src/xmp.rs:362-398`) returns unknown prefixes unchanged, so `d.properties["ts:Pick"]` works. About five lines plus tests.
- The owner's library file (130k photos): SQLite, `assets(id, original_path, metadata_json{rating,colorLabel,flag,keywords,caption,...}, content_hash, bonded_to_asset_id, ...)`, `people`, `person_assets`,
  `relocation_manifest_entries` (`Core/Catalog/CatalogMigrations.swift:3-215`), WAL mode. `engine/src/lightroom_sqlite.rs` is already a read-only SQLite reader with a WAL
  overlay (`open_file_with_wal` :169), and `lightroom_catalog.rs` is the pattern. A `library.importTeststrip {path}` command is a small, high-value addition.
  Skip `aiUnconfirmedKeywords`/`aiUnconfirmedFields`: they are machine guesses.
- Picks do not travel to other programs: no `xmpDM` anywhere in crates or craft metadata. Exact property to confirm on a real file **[unv]**.

### 2.5 The hidden cost of auto-write XMP
`auto_write_sidecar_ids` (`engine/src/sidecar.rs:1994`) runs inside `execute` for every changed photo and first calls `StemOwners::among` (:1586-1614), which walks **every** photo of
the library and builds a case-folded path key for each. Then it writes each file synchronously. Off by default (`XmpPrefs: Default`), but the owner uses sidecars. At 1M that is some
hundreds of ms per key **[calc]**, plus one network write per frame of a committed stack. Fix: look up owners through the existing folder index, and queue
the writes to a worker with an activity row (`unsaved_sidecars` is already the retry list).

### 2.6 Capture order inside one second
With whole-second cameras a burst ties on `captured`; `Sort::order` then compares `imported`. A parallel ingest that commits "whatever is ready" gives frames of one burst different
import times, so the grid shows them out of shutter order while the run (time, file number, path) does not. Fix both ends: one `imported` stamp per ingest session,
and a `captured, file name, imported, id` tie order (changes results: update that sort's tests on purpose). The default sort is descending: stops must list their
frames in capture order even when the stops run newest first.

### 2.7 Formats
HEIC/HEIF decoding is the non-default `heif` feature (apps and codecs `Cargo.toml`): without it iPhone photos fail to import. CRW decodes by default. X3F is preview-only.
Video extensions are not in `EXTENSIONS` (`engine/src/import/files.rs:15`): count them as "not photos", never silently. NEF, NRW, PEF, ORF, ERF, MEF and Sony ARW6 have no partial header plan
(`craft/raw/src/sparse.rs:292-346` returns `Whole`), so headers-only ingest reads those files whole. `MAX_ENTRIES` = 1,000,000 directory entries (`engine/src/walk.rs:33`)
truncates the owner's archive (sidecars and folders count).

### 2.8 The view on every edit
`visible_unnarrowed` (`engine/src/lib.rs:3171-3300`): the key is `(revision, format!("{:?}|..."))` on every call; any revision change re-follows, clones the list, runs `arrange_stacks`, builds a new `Arc`
and takes a **new `visible_gen` even when the list is identical**, so every UI cache keyed on it rebuilds. Stack and album ops set `changes.broad` (`catalog/src/lib.rs` ~:1101-1115): full re-query.

## 3. Holes in docs/design.md

1. **Stops move while the scan runs.** `stops::split` needs `alike`, but look-alike hashes live in an engine store (L4) and arrive for days; the stop index is in the catalog (L3).
   Say: the engine injects hashes; the catalog publishes a stop generation; a run **freezes** its `Stops`; collapse state and links use a stable stop key (first frame's id), never the index.
2. **What Return may reject.** A run can be narrowed (`Scope::Picks`, a filter, an offline drive). Say: Return never rejects a frame the current scope hides, and the summary counts frames left out.
   Property test: every key in `Commit::reject` was in the shown stop.
3. **Rule 7 against the board.** Board thumbnails are not "decision quality", yet a page commit writes flags for whole rows. Define seen-on-board as its own state
   and let the end card count it. This is a product decision; the owner confirmed the board idea only, not this rule.
4. **Companions.** Hidden JPEGs make the JPEG-only filter empty; existing libraries can hold different flags on the two files. Rule needed: the lead wins, differences are reported; kind filters look at companions.
   A flag on a pair is two ops, one undo step, and one shared stem sidecar (`StemOwners`: the raw owns it).
5. **No loading view, importer for the owner's old library, auto-write queue, or format numbering** (2.1-2.5).
6. **Calibration.** No labelled bursts exist here. Every threshold is from simulation. Ship them as tentative, log agreement, and ask for a few hundred of the owner's bursts with the owner's keeps.
7. **One pass or two.** Section 7.2 decodes once for previews, thumbnails and reads; faces are not named there. YuNet needs the same pixels (58 ms per photo in the notes): include
   detection with landmarks in that pass, or the archive is read twice.
8. **Preview space.** 2048 px for everything is about 560 GB, 256 px about 15 GB (previews note). 256 px always; 2048 px for runs, recent and undecided work, under a visible budget.

## 4. Decisions to hold to

- D1 Stops are derived; only hand stacks and `Break`/`Join` hints are stored. Never a million `SetStack` ops. Collapse is view state.
- D2 Machine output is derived when shown; only "not this" is stored. Only a person's key writes a flag.
- D3 Read each original once: header, embedded JPEG, 256 and 2048 px previews, hash, reads, faces. Camera-pixel products have their own version constant, not `RENDER_CACHE_VERSION`.
- D4 One pack-file primitive (append-only, checksummed, rebuildable, key -> segment/offset/length) for previews, reads, ingest ledger and fixity, or four streams write four.
- D5 One coordinated format bump, numbered from 1001. Nothing bulky inline on `Photo`.
- D6 A photo's derived-data key is fixed at first sight (quick hash) and stays when the full hash arrives. `content_key` (`engine/src/media/quick.rs:221`) prefers `content_hash`, so it would change under us.
- D7 No craft-libs changes: AGENTS rule 10 requires a merged upstream rev.
- D8 Disposal acts on an explicit id list saved before anything moves, never on "the current view".
- D9 New behaviour goes in new files; upstream's hot files get one-line hooks, so upstream merges stay possible.

## 5. Workstreams

**W0 Hygiene and seams** (serial, coordinator). Section 2.3; W0 also adds every shared-file hook the others need: empty modules `engine/src/{cull_run,reads_worker,survey,archive,ingest,teststrip_import}.rs` and `cmd/{cull_run,reads,archive}.rs`
registered in `cmd.rs`; `Session` fields behind one struct each; `UndoEntry.cull: Option<..>` (`engine/src/lib.rs:282`); `ViewMode::{Cull,Board}` (`ui-egui/src/state/view.rs:5`) routed in `app/shell.rs`; a scoped key table;
crate `packs`; `rustup target add wasm32-unknown-unknown`; `photo.analyze` never overwrites a flag, dialog stops sending `rejectBelow`/`pickBest`; test baseline saved.
Test: baseline unchanged; `cargo xtask layers`, `roots`, `wasm` pass.

| WS | Scope and files | Needs | Shares files with | Main risk | Acceptance (headless Linux) |
|---|---|---|---|---|---|
| **W1 Cull core** | `crates/cull`: stops, run, board, backlog, taste | - | nobody | wrong contract | proptest: counts add up; walking right then left returns; a commit rejects only shown undecided frames; 1M `split` < 1 s; split is the same for any input order |
| **W2 Pixel reads** | `crates/reads`: focus, motion, exposure, hash, alignment, verdict | - | nobody | uncalibrated | synthetic scenes: more blur ranks lower; exposure change ties; equal frames are "too close"; NaN, empty, 1x1 do not panic; ms per 2048 px frame printed |
| **W3 Catalog hot path** | `Aspects` to u32 with STACK/ALBUM; stack and album ops touch members; `arrange_stacks`, `date_runs_of` on `stack_id_of` (`index.rs:524`); `follow` by binary search; same list keeps its generation; tie order 2.6. catalog `lib,stacks,query,index,tally,bursts`; engine `lib.rs` `visible_unnarrowed`; ui `caches.rs` | - | W4 (catalog `lib.rs`), W5 (all) | consumers that read "None" as "stacks changed" (`AlbumTally::update` `tally.rs:178`, `grid.rs:264`) | key press < 5 ms at 1M with 36k stacks; random ops: followed list == fresh query |
| **W4 Storage and opening** | Settings table, segments, dirty stamps, parallel load, hard-linked kept copies, numbering 2.2, loading view, rolling library backups. catalog `journal,store,shared,model`, new `segments.rs`; `apps/lightcraft/src/{main,session}.rs`; engine `library.rs` | W0 | W3 (catalog `lib.rs`: only `touch` :884, `repair` :1599, serde) | data loss | crash after every write and rename (`fault.rs`); v30 fixture equal after upgrade; 31..1000 refused untouched; open < 4 s; save after 3,000 flags < 0.5 s |
| **W5 Columns, stop index, pairs, search** | Column store, stop index with generation, companions, worker queries with cancel, one query grammar. catalog `query,rules,index`, new `columns.rs`, `stops.rs`, `pairs.rs`; engine `view.rs` | W1, W3 | W3 (same owner) | order drifting from `Sort::order` | order equals `Sort::order` on random data; any filter or sort < 200 ms, capture order < 60 ms at 1M; pair counts right |
| **W6 Survey, packs, previews** | `packs`; one-decode worker (template `focus_scan.rs`); 256/2048 px products; faces with landmarks and no embedder; reads store; stop-aware look-ahead. preview `disk.rs`; engine `media/{session,quick}.rs`, `prep.rs`, `faces_worker.rs`, new `survey.rs`, `reads_worker.rs`; ui `panels/detail/look_ahead.rs` | W2 | W8 (`render.rs`: `AHEAD_SLOTS`, hand it to W8) | memory; disk | 20-frame burst at 10 steps/s: 0 misses at >= 1600 px, measured on pixel edge not source name; kill and resume decodes nothing twice; 1M-record pack open < 1 s |
| **W7 Run commands** | `cull.*`: run files beside the library, commit as one undo step that restores the place, decisions made elsewhere, auto-write queue 2.5. engine `cull_run.rs`, `cmd/cull_run.rs`, `sidecar.rs` | W1, W3 | W10 (`sidecar.rs`: different functions) | undo and place drifting | CLI script: start, commit, undo, quit, resume gives the same place and flags; commit of 20 < 5 ms with auto-write on and a hung sidecar folder |
| **W8 Cull workstation** | Cull view, stack rail, reads panel, run strip, armed Return, start and end cards. new `ui-egui/src/panels/cull/*`; `shell.rs`, `shortcuts.rs`, `panels/compare.rs`, `panels/detail.rs`, `render.rs` | W6, W7 | W9 (`shortcuts.rs`, `shell.rs`), W12 | huge upstream files | headless key scripts over the control channel; snapshots; accessibility tree names every control; early Return arms, any other key disarms |
| **W9 Grid and shell at 1M** | f64 layout, windowed filmstrip, bitmap selection, stop cells, menu bar without per-frame scans, time rail, sources and lenses, the accounting line. `panels/{grid,topbar,left}`, `panels/detail/filmstrip.rs`, `menus/menubar.rs`, engine `view.rs` | W5 | W8, W12 | f32 scroll in egui | frame CPU < 8 ms at 1M while scrolling; a 1 pt scroll at the bottom moves 1 pt; select all + flag responds |
| **W10 Ingest and the owner's old library** | Streaming walk with no cap and system-folder skips, header-only stage, per-drive pools, bulk commit, one undo and one `imported` stamp per ingest, ledger and resume, later full hash, `ts:` sidecars, library importer, `heif` in the app. engine `import/*`, `walk.rs`, `files/probe.rs`, `sidecar.rs`, new `ingest.rs`, `teststrip_import.rs` | W3, W4 | W7 (`sidecar.rs`), W11 | weakening copy verification | 1M synthetic entries at a steady rate; kill at random points and resume equals one clean run; found = added + here + refused; one hung drive does not stop the others |
| **W11 Archive safety** | Volumes, offline is not missing, fixity, duplicates, cleanup with manifest and put-back, storage view. engine `trash.rs`, `trash_job.rs`, `availability.rs`, new `archive.rs`, `cmd/archive.rs` | W4, W6 (`packs`), W10 | W10 | deletes | property test: exactly the listed ids move under every view, filter, stack and pair state; crash mid-way then put-back restores every byte; a flipped bit is damage, an edited file is not |
| **W12 Review board and backlog** | Board pages, day calendar, sittings, time left, A/B and grid of a stack. new `panels/{board,backlog}/*`, `cmd/backlog.rs` | W1, W2, W7, W8 shell | W8 (`shortcuts.rs`) | needs decision 3.3 | a page commit touches only on-screen rows with a keep, in one undo; shoots at 1M < 200 ms |

Held back on purpose: eyes open/closed without a model or labels; people at 1.5M faces (8-bit embeddings, incremental `pending()`), after W6; video; replicas across drives; rewriting photo paths as drive-relative.

## 6. Build order

Four implementers, each owning a chain of files, so most conflicts happen inside one head:

| | Wave 1 | Wave 2 | Wave 3 | Owns |
|---|---|---|---|---|
| **A** | W3 | W5 | W9 | catalog `lib/query/index/stacks/tally`, `visible_unnarrowed`, grid, filmstrip, menu bar |
| **B** | W1 | W7 | W8 | `crates/cull`, `cull_run`, `shortcuts.rs`, `shell.rs`, `render.rs`, `detail.rs` |
| **C** | W2 | W6 | W12 | `crates/reads`, `packs`, `preview`, `prep.rs`, `media/*`, board, backlog |
| **D** | W4 | W10 | W11 | `journal/store/segments`, start-up, `import/*`, `trash*`, `archive` |

- **Order inside wave 1:** W3's first merge is only the `Aspects` change (small, touches `apply_op`); D rebases on it, then owns `touch` and `repair`.
- **Weight:** wave 1 has two tiny crates (seconds to build) beside two catalog streams, so four people fit on four cores. In waves 2 and 3 everything links engine or ui-egui: at most two heavy builds at once.
  One rustc used 1.8 GB while I watched and the machine has 16 GB.
- **Tests:** implementers run `-p` tests of their crate with a filter; one integrator runs clippy, wasm and the ui-egui suite on the merged branch, one run at a time.
- **Merging:** small merges at least daily into one integration branch; `Cargo.toml`, `Cargo.lock`, `layers.rs` and `cmd.rs` change only through the integrator.
- **First usable build:** the end of B's W8 with A's W3 and C's W6: open a folder, press Cull, walk bursts, commit, undo, resume. If time runs short, cut in this order: W12 taste, W11 storage view, W9 time rail, W5 grammar. Never cut W0, W3, W4's crash tests or W11's property test.
- **Biggest single risks:** W4 (the owner's data), W11 (the owner's files), W8 (the largest upstream files). Give those an independent review before merging.

## 7. Not verified
Adobe's pick property name; cargo's in-place fingerprint writes; disk per seeded worktree; whether the test baseline is green; the bench on an idle machine; real decode times on the owner's cameras;
free letters Q, T, `;`, `'` (from the notes); GPU-less snapshot rendering here; X3F preview on a real file; every budget in section 5 that has no **[meas]** number behind it.
