# catalog-core: how `crates/catalog` stores a library, and what happens at 1,000,000 photos

Scope: `obra/photo-management/crates/catalog` (paths below are relative to `obra/photo-management`
unless absolute; "c/" = `crates/catalog/src/`). Read at commit a85e76c7e.

Evidence labels
- **[code]** read in the source at the line given.
- **[repo]** a number written down in the repo's docs/commits (Apple M1 Max or users' machines). Not re-measured.
- **[synth]** measured by me with a Python script on synthetic records shaped like v30 photos, settings JSON taken from
  the v6 fixture (`$WORK/work/seg.py`). Good for sizes, optimistic for compression
  (synthetic text repeats more than real metadata). Not a Rust timing.
- **[est]** my arithmetic or linear extrapolation. Replace with `crates/catalog/examples/archive_bench.rs` results
  (untracked file added by the coordinator while I was reading; it already covers open/query/flag/append/compaction at 1M).
No Rust was built or run by me. Nothing in either repo was changed.

--------------------------------------------------------------------------------------------------------------------
## 0. The short version

1. The whole library is one `BTreeMap<PhotoId, Arc<Photo>>` in RAM and one JSON file on disk. There is no paging, no
   partial load, no partial save. Everything O(1)/O(log n) about it is in `apply`; almost everything *derived* is O(n).
2. 71 % of an unedited raw's 3.7 KB record is the same 2.6 KB default `DevelopSettings` spelled out again **[synth]**.
   A per-file settings table takes a record from 3761 to 1088 bytes *before* compression, and a photo with 20 history
   steps from 57.8 KB to 3.2 KB. This is the biggest and cheapest win; compression comes second.
3. At 1M: snapshot ≈ 3.7 GB, open ≈ 20-55 s single-threaded, ≈ 6 GB peak RAM, quit after a >2000-keystroke cull
   rewrites all 3.7 GB synchronously **[est from repo]**.
4. Hard wall: `MAX_READ = 8 << 30` (c/store.rs:391) applies to reads *and* snapshot writes. ≈ 150k photos with 20
   history steps each, or ≈ 2.3M unedited raws, and the catalog can no longer be compacted or opened.
5. "Broad" ops (every stack and album op) discard all incremental state: a stack collapse at 1M re-queries, re-sorts and
   re-tallies the library and drops the keyword index. Bursts/stacks are the owner's core workflow, so this matters.
6. Even a followed one-photo rating is O(n) on the UI thread: `follow` copies the list, and `arrange_stacks` builds a
   HashMap of all stacked photos plus a HashSet of every visible id per revision.
7. `segments/` exists here only as a *refusal guard* for upstream's unmerged PR #2871. There is no design doc or code.
   Section 8 is a concrete design that fits the existing safety rules.

--------------------------------------------------------------------------------------------------------------------
## 1. In memory

### 1.1 `Catalog` (c/lib.rs:333-376) [code]
```rust
pub struct Catalog {
    photos: BTreeMap<PhotoId, Arc<Photo>>, albums: BTreeMap<AlbumId, Album>,
    next_photo: u64, next_album: u64,
    stacks: BTreeMap<StackId, Stack>, next_stack: u64,
    label_names: BTreeMap<ColorLabel, String>, browsed: BTreeMap<String, String>,
    keyword_list: BTreeMap<String, ListedKeyword>, folder_records: BTreeMap<String, FolderRecord>,
    grids: Vec<Arc<str>>,              // snapshot-only, always empty in a live catalog
    #[serde(skip)] pub revision: u64, #[serde(skip)] changes: Changes,
    #[serde(skip)] index: Indexes,    #[serde(skip)] plans: PlansMemo,
}
```
- Ids: `PhotoId(pub u64)`, `AlbumId`, `StackId` (c/model.rs:10-18), monotonic (`alloc_photo_id` c/lib.rs:568). Never reused.
- `Stack { id, photos: Vec<PhotoId>, collapsed: bool }` (model.rs:22). First photo is the top.
- `Album` (model.rs:805): `photos: Vec<PhotoId>`, `photo_order`, `cover`, `smart: Option<Box<Filter>>`, `folder`, `parent`.
- Accessors: `photo(id) -> Option<&Arc<Photo>>` :586, `photos()` :589 (id order), `photos_after(Option<PhotoId>)` :594, `len` :599.
- `revision` is `pub` and is **set from outside**: the engine gives each loaded library its own range,
  `LOADS.fetch_add(1)+1 << 32` (crates/engine/src/library.rs:1203). Never persist or compare it across loads.

### 1.2 `Photo` (c/model.rs:370-481), `Meta` (:172), `Analysis` (:486) [code]
- `source: Source::{File{path:String}, Demo{scene:u32}}` (internally tagged JSON `"type"`), `file_name`, `kind: MediaKind`,
  `format: String`, `width/height: u32`, `file_size: u64`, `captured: Option<String>` (ISO text, no zone type),
  `imported: String`, `meta: Meta` inline, `rating: u8`, `flag: Flag`, `label: Option<ColorLabel>`,
  `develop: Arc<DevelopSettings>`, `edited`, `versions: Vec<Version>`, `history: Vec<HistoryStep>` (max
  `HISTORY_LIMIT = 200`, lib.rs:90), `history_cursor`, `deleted`, `local`, `duration`, `as_shot_wb`, `source_relative_wb`,
  `content_hash: Option<String>`, `dng_origin: Option<Box<_>>`, `embedded_lens: Option<Box<EmbeddedLens>>`, `lens_checked`,
  `proraw_local_tone`, `copy_of`, `copy_name`, `import_look: Option<Arc<DevelopSettings>>`, `sidecar_read_profile`,
  `analysis: Option<Analysis>`, `preview_only`, `preview_checked`, `local_baseline: Option<u64>`.
- `Meta` has 21 inline `String`s plus numbers, `gps`, `keywords: Vec<String>`, `regions`, `focus: Option<FocusPoint>`
  (3 more optional strings), `fuji_recipe`.
- `Analysis { sharpness: f32, clipped: f32, group: Option<u32>, best: bool, rank: Option<u32> }`. **A burst is only
  `analysis.group`**, a number on each photo. It is unrelated to `Stack`. There is no burst object, no index, no timeline.

Size **[est, field arithmetic on 64-bit; the exact number is `size_of::<Photo>()`, which the engine already uses at
crates/engine/src/memory.rs:435]**

| Part | Bytes |
|---|---|
| `Meta` inline | ≈ 760 |
| `Photo` without `Meta` | ≈ 520 |
| **`Photo` inline** | **≈ 1.3 KB** |
| ≈ 15 non-empty heap strings (path, name, camera, hash, dates...) with allocator overhead | ≈ 500-600 |
| Arc counts, BTreeMap slot | ≈ 40 |
| **Unedited photo, settings shared** | **≈ 1.9-2.0 KB → ≈ 2 GB at 1M** |
| `DevelopSettings` inline (almost all f64) | ≈ 2.2 KB per *distinct* value |
| Edited photo with 20 history steps | ≈ 47 KB (each step normally a distinct value) |

`crates/engine/src/memory.rs:434 catalog_usage` reports only `size_of::<Photo>() + 16` per photo, i.e. it under-reports by a third
or more and ignores history entirely.

### 1.3 Sharing
- Photos: `Arc<Photo>`; `Catalog::clone()` copies pointers (touches every Arc header, so ≈ 0.1 s per million, stated in
  crates/ui-egui/src/caches.rs:332). `photo_mut` (lib.rs:875) = `touch` + `Arc::make_mut` + `index.text_moved`: while any
  clone is alive (background snapshot, tally thread, import scan) the first edit of each photo deep-copies ≈ 2 KB.
- Settings: `c/shared.rs`. `pub fn settings(Arc<DevelopSettings>) -> Arc<_>` :245, `photo(&mut Photo)` :344,
  `deserialize`/`deserialize_current`/`deserialize_optional` :352-363, `Anchor` :309. Compares by value against one
  static default (:213) and a **thread-local** memory of the current photo's settings + `RECENT = 4` `Weak`s (:33, :226).
  Values holding `-0.0` are never shared.
  - Not a global interner. More than 4 interleaved looks (e.g. cameras × ISO-adaptive defaults × import presets) stop sharing,
    each miss costing 2.2 KB. A parallel loader gets one memory per thread, so sharing must be re-established afterwards.
- Segmentation grids: `SegMask.data: Arc<str>`; pooled into `Catalog.grids` only while a snapshot is written
  (`write_snapshot_owned`, `lightcraft_develop::with_grid_interner`, crates/develop/src/segmask.rs:79, thread-local),
  resolved in `Catalog::repair` (lib.rs:1599).

### 1.4 `Indexes` (c/index.rs:28-55) [code]
All `OnceLock`, built lazily by a full pass, never saved, and **a cloned `Catalog` starts with none** (index.rs:58).

| Index | Content | Kept current by |
|---|---|---|
| `stacks` | photo → `StackId` | `stack_changed` |
| `albums` | album → `HashSet<PhotoId>` | `album_changed` (rebuilds that album's set: O(album)) |
| `contents`, `contents_asked` | content hash → ids | `content_changed` |
| `folders`, `names` | `HashMap<String, HashSet<PhotoId>>` | `file_changed` |
| `keywords: KeywordIndex` | entries, counts, keyword → ids | **dropped**, not updated (`keywords_changed` :184) |
| `synonym_depth`, `looping` | small | forgotten on list/rule changes |
| `search: ByPhoto<PhotoText>` | lower-cased joined text (name, title, caption, camera, lens, location, format, film, keywords, people) | `text_changed` |
| `rule_text` | text for smart-album Text rules | same |

Missing for this product: capture time (sorted or numeric), rating/flag/label bitmaps, camera/lens, burst group → ids, year/day → ids, copy_of → ids.

### 1.5 Change tracking (lib.rs:380-560, 875-945) [code]
- `Aspects(u16)`: RATING FLAG LABEL DEVELOP META CAPTURED FILE ANALYSIS PRESENCE KEYWORD_LIST KEYWORDS GEAR (bits 0-11; 4 free).
- `Changes { touched: VecDeque<(u64 rev, PhotoId, Aspects)>, now, broad, keyword_list, floor, seen, leftover }`, capped at `MAX_TOUCHED = 8192` (:421).
- `touched_since(rev) -> Option<Vec<PhotoId>>` :918, `aspects_since(rev) -> Option<Aspects>` :897,
  `photos_changed_since(rev, reads) -> Option<Vec<PhotoId>>` :928 (ignores broad ops; correct for facet counts).
  `None` = "anything may have changed".
- **Broad ops** (arm ending lib.rs:1116): every album op, `AddStack`, `RemoveStack`, `SetStack`, `SetLabelName`, `SetBrowsed`,
  `SetFolderRecord`. They make `touched_since`/`aspects_since` return `None`.
- Side effect, `Catalog::apply` (:954, tail): `if self.aspects_since(before).is_none_or(..) { self.index.keywords_changed() }`
  so every broad op also throws away the keyword index. Collapsing a stack cannot change a keyword; this is a plain bug-sized fix
  (test `changes.broad`/`floor` separately from aspects).

--------------------------------------------------------------------------------------------------------------------
## 2. `Op`, apply, undo

`pub enum Op` c/lib.rs:110-328, `#[serde(tag = "op", rename_all = "camelCase")]`. Variants:
`AddPhoto{photo:Box<Photo>} RemovePhoto SetRating SetFlag SetLabel SetDevelop{id,settings,label,edited} SetMeta{id,meta:Box<Meta>}
SetDeleted SetLocal SetVersions SetHistory PushHistory{id,step} SetHistoryCursor AddAlbum RemoveAlbum RenameAlbum MoveAlbum
SetAlbumOrder SetAlbumPhotos{id,photos} SetAlbumPhotoOrder SetAlbumCover SetAlbumRules AddStack RemoveStack
SetStack{id,photos,collapsed} SetCaptured SetAnalysis{id,analysis} SetFile Relink SetContent SetDngOrigin SetEmbeddedLens
SetLensChecked SetSidecarReadProfile SetAsShotWb SetSourceWb SetLabelName SetBrowsed SetKeyword SetFolderRecord Batch{ops}`

- `pub fn apply(&mut self, op: Op) -> Result<Op>` :954 returns the **inverse**. `apply_new` :1004 adds the smart-album loop check;
  the engine uses it for new edits, `apply` for undo/redo/replay. `apply_inner` :1034 → `apply_op` :1057.
- `Batch` is atomic: on failure the applied part is rolled back; a rollback that itself fails gives `CatalogError::PartlyApplied`
  and is journaled as is. A batch is **one** log record and one undo step.
- Ops are absolute ("set to"), so replay is idempotent per record; there is no merge/CRDT meaning.
- Engine: `Session::commit(label, op)` crates/engine/src/lib.rs:1308 → `commit_op`; `undo: Vec<UndoEntry>` :652, `UNDO_LIMIT = 1000` :162.
  Undo is session-only (not persisted). Entries own full inverse ops, so 1000 undo steps of "select 5000, set metadata" hold 5M `Meta`s
  (≈ 1.2 KB each); there is no byte cap **[code, consequence est]**.

Cost of each op kind **[code]**; k = photos in the op, n = library, A = album size, S = stacks

| Op | Apply | Log bytes | Knock-on |
|---|---|---|---|
| `SetRating/SetFlag/SetLabel` | O(log n), +≈2 KB copy if a clone is alive | ≈ 70 (68 in the v6 fixture) | followed |
| `SetAnalysis`, `SetCaptured` | O(log n) | ≈ 120 [est] | followed |
| `SetDevelop` + `PushHistory` (one slider commit) | O(log n) + **clones the whole history Vec for the inverse** (`old = p.history.clone()`, lib.rs:1195 arm) | **≈ 2.7 KB each, ≈ 5.4 KB per edit** (2740 + 2719 in the v6 fixture) | followed |
| `SetMeta` | O(log n), whole `Meta` replaced | ≈ 0.3-1.5 KB | drops keyword index if keywords changed |
| `AddPhoto` | O(log n) | ≈ 3.7 KB (raw) | followed; `ALL` aspects; keyword index dropped |
| `SetAlbumPhotos` | O(A): two HashSets + rebuilt index set | **whole list**, ≈ 8 B/photo: add 1 photo to a 100k album = ≈ 0.8 MB | broad |
| `SetStack/AddStack/RemoveStack` | O(stack) via `validate_stack` | whole member list | broad |
| `delete_photos_permanently_ops` :1565 | O(all album entries + all stacks) + full lists logged | large | broad |
| `Batch` > 8192 photos | O(k log n) | sum | overflows `touched` → same as broad |

`stacks.rs`: `group_ops` :72 is O(k²) (`order.contains`), `ungroup_ops` :153 and `remove_from_stacks_ops` :159 scan every stack,
`stack_index()` :46 rebuilds a HashMap of all stacked photos on every call, `auto_stack_groups(ids, gap_secs)` :229 parses whole
seconds only (`iso_seconds` :311 drops the fraction), so a 30 fps burst and two frames 0.9 s apart look alike.

--------------------------------------------------------------------------------------------------------------------
## 3. O(n) or worse, per question [code]

| Function | Work | Called |
|---|---|---|
| `Catalog::query` query.rs:916 | full scan through Arc pointers, one thread, then `sort_by` comparing strings (`Sort::order` :136) | first view, and after every broad op / >256 touched photos / clock-dependent filter |
| FileName sort | builds a `NameKey(Vec<NamePart>)` per photo (:842) | same |
| `follow` :964 | O(n) filter + O(k·n) memmove (cheap: 8 MB) | **every** committed change to a view, if ≤ `MAX_FOLLOWED = 256` (crates/engine/src/lib.rs:473) |
| `visible_unnarrowed` crates/engine/src/lib.rs:3172 | key is `catalog.revision`; clones the list (8 MB), then `arrange_stacks` | every revision |
| `arrange_stacks` stacks.rs:195 | `stack_index()` HashMap + `HashSet` of all visible ids + new Vec, unless there are no stacks | **every keystroke** via the line above |
| grid caches crates/ui-egui/src/panels/grid.rs:259 `stacks` | another `stack_index()` and a pass counting `local` over all ids | per view generation |
| `burst_index` bursts.rs:45, `burst(g)` :61, `bursts_among` :68, `next_burst_id` :86 | full library scan each; `burst(g)` builds the entire index to return one burst | Bursts panel rebuilds two of them per view generation (crates/ui-egui/src/panels/bursts.rs:54, :70) = per rating; `cmd/cull.rs:262,280` |
| `AlbumTally::of` tally.rs:124 | smart albums × n | worker thread over a clone (`caches.rs:1068`); `update` follows ≤ 256 |
| `count`, `date_groups` :1014, `people_in` :1058, `folder_tree` folders.rs:252, `keyword_index` | full scans | `ui-egui/src/caches.rs:514, 814, 821`; some reuse via `photos_changed_since` |
| `local_records_of` local.rs:209, `forget_local_plan` :234 | full scans; the latter runs at every open (`library.rs`, `forget_local(false, None)`) | open, browse |
| `repair` lib.rs:1599 | several O(n) passes, `Arc::make_mut` on each photo | every open |
| `Catalog::clone` | O(n) atomic increments ≈ 100-250 ms at 1M | background snapshot (UI thread), tallies, rule counts (`caches.rs:334`), import (`import/scan.rs:112`, `import/job.rs:968`) |

Clone users that then *query* pay again: the clone has no indexes, so a rule count with a text rule builds its own ≈ 200 MB `PhotoText` table.

--------------------------------------------------------------------------------------------------------------------
## 4. On disk

`<library>/catalog.snap`, `catalog.log`, `catalog.lock`, `catalog.lock.owner`; kept copies `catalog.snap.v<fmt>-<seq>[-n]`,
`catalog.log.v<fmt>-<seq>[-n]`, `catalog.log.damaged-<seq>[-n]`. Module docs c/journal.rs:1-160, docs/catalog-persistence.md.

- Snapshot: `{"format":"lightcraft-catalog","version":30,"seq":N,"catalog":{...}}\n`. No checksum, no compression.
- Log line: `{"seq":N,"crc":C,"op":{...}}\n`; CRC-32 of the op's JSON (`encode_record` :427, `decode_record` :504).
- `pub const VERSION: u32 = 30` (:192). Rule: a new field older builds would lose needs a bump + a row in the module-doc table + a
  `*_FORMAT_VERSION` const; `tests_format_table` (same file, ≈ :1784-1856) enforces it by reading the source.
- `SnapshotPolicy` (:200): `max_records 2000, max_bytes 16 MiB, snapshot_share 4, log_cap_bytes 256 MiB, close_bytes 64 MiB`.
  `due` (:233) = `bytes ≥ 256 MiB || (long && bytes ≥ snapshot/4)`; `long` (:245) = `≥ 2000 records || ≥ 16 MiB`.

Bytes per photo (JSON)

| Library | One file today | + settings table | + deflate level 1 |
|---|---|---|---|
| unedited raws | 3761 B **[synth]**, 3.7 kB **[repo]** | 1088 B | 111 B (232 B without the table) |
| 5 % edited, 6 steps | 4572 B | 1449 B | 125 B |
| all edited, 20 steps | 57.8 KB | 3152 B | 232 B (2115 B without the table) |

All **[synth]**, 4096-photo blocks, zlib. Expect real metadata to compress 2-3x worse: plan for 200-350 B/photo. Python's JSON parser
was 4.6x / 5.9x / 20.6x faster on the table form, so parse time falls with raw bytes, not with compressed bytes.

### 4.1 Threads and durability [code]
- `LogWriter` (c/log_writer.rs), thread "catalog-log", one per `FsStore` that appended. `append` hands bytes over and returns before
  fsync; batches are `sync_data`ed; failures are held and retried every `RETRY` 500 ms; `Truncate/Replace/Read/Flush` block the caller up to `WAIT` 60 s.
- Snapshot worker thread "catalog-snapshot" (`Journal::snapshot_in_background` :1519): `catalog.clone()` on the caller, then
  `write_snapshot_owned` :636 (one thread, `serde_json::to_writer` through a 1 MiB buffer), using `Store::background_writer` (a second
  `FsStore`, no log). Meanwhile appends also go to `Pending.tail`. `poll` :1548 → `finish` :1574 joins and replaces the log with the tail, on the UI thread, waiting for the log thread.
- `FsStore::write_atomic_with` (store.rs:471): `<name>.tmp` → fsync → rename → fsync dir.
- Engine: `persist` library.rs:1521 after each top-level command; `persist_changes` :1528 appends, polls, starts a background compaction when `wants_snapshot()` and no drag is open; `persist_if_dirty` :1637 per frame.
- Lock: `LibraryLock::acquire(dir, program)` (c/lock.rs), OS lock on `catalog.lock`; opens unlocked with a warning where the FS has no locks. One process per library, no read-only second opener.

--------------------------------------------------------------------------------------------------------------------
## 5. What happens at 1,000,000 photos [est unless marked]

Basis **[repo]**: 85k photos = 310 MB snapshot, open 1.7-4.7 s (docs/gaps.md:43, docs/target-app-parity.md:55), compaction 1.5 s per 100k on
the worker, caller blocked 10-25 ms, append median 4.5-5 ms with fsync (docs/catalog-persistence.md:35-55).

- **Open** (`Journal::open_with_legacy_denoise` :911): reads `catalog.snap` whole into a `Vec<u8>`, keeps it alive to the end (an upgrade
  needs the bytes), one serde pass on one thread, `repair()`, then replays the log line by line. ≈ 20-55 s, peak ≈ 3.7 GB bytes + 2 GB
  catalog + log ≈ 6 GB. Runs before the first frame has anything to show.
  A log of up to 256 MB adds a few seconds more. Stale records (after a crash between snapshot and trim) are fully decoded too.
- **First query**: full scan + string sort. First text search: ≈ 1M small boxes, ≈ 150-250 MB. Not measured; `archive_bench` prints both.
- **Rating/flag**: `apply` µs, append returns at once; then per revision `follow` + 8 MB clones + `arrange_stacks`. Expect ≈ 50-200 ms on the UI
  thread with stacks present, more with the Bursts panel open. This, not the journal, is what will make culling feel slow.
- **Stack collapse, album add, folder browse (`SetBrowsed`)**: full re-query, re-sort, full tallies, keyword index rebuilt.
- **Compaction while working**: threshold is min(256 MB, snapshot/4) = 256 MB of log. Worker ≈ 15 s writing 3.7 GB; UI blocked for the clone ≈ 0.1-0.25 s
  plus the log replace. Photos edited meanwhile are copied.
- **Importing 1M**: ≈ 3.7 GB of log, ≈ 15 capped compactions, ≈ 30 GB of snapshot writes.
- **Quit** (`closing_snapshot` library.rs:1724 → `wants_snapshot_on_close` :1673): snapshot > 64 MB, so it compacts iff the log is `long`, i.e.
  **≥ 2000 single records**. Any real cull does that. Then `snapshot_with_unlogged` :1472 runs on the UI thread: clone + 3.7 GB + fsync ≈ 15-30 s.
- **Crash**: at most the un-fsynced tail is lost. Good. Reopen replays up to 256 MB.
- **Format bump**: `upgrade` :1112 synchronously writes a byte copy of the 3.7 GB snapshot (`keep_replaced` :1198 → `write_atomic(&name, bytes)`,
  not a link), then a new 3.7 GB. Copies are never cleaned up; 30 format versions in ≈ 3 months **[repo dates]** means this will happen often.
  `on_disk_version` :1181 re-reads the entire snapshot to learn one integer (failure paths only).
- **8 GiB wall**: `Counter` (store.rs:665) fails a snapshot write past `MAX_READ`; the log then grows without bound. `read_capped` refuses to read one.
  Reached at ≈ 2.3M unedited raws, ≈ 1.9M at 5 % edited, ≈ 150k with 20 history steps each (8.59e9 / bytes per photo, section 4).

--------------------------------------------------------------------------------------------------------------------
## 6. Everything about `segments/`

- Source: upstream PR **#2871**, not merged, not in this repo's history. Commit f61a1994c (2026-12-11) says the create-if-absent method has the
  contract that PR's segments use: `Store::write_new_with(&mut self, name, fill: &mut dyn FnMut(&mut dyn Write) -> io::Result<()>) -> io::Result<u64>`
  (store.rs:52; implementation safe_file.rs:306: temp file, fsync, **read-back checksum**, no-replace rename, falling back to link/copy)
  and `Store::sync()` (:57). Both are available to us today.
- Guard (commit e284c5a6c, issue #3962; one-pass read in 50d245e8e): `SNAP_KEYS = ["format","version","seq","catalog"]` journal.rs:752, `SEGMENTS = "segments"` :755,
  `refuse_unknown_layout` :766, `refuse_segments_folder` :780, called from `read_snapshot` :851 and, with no snapshot, from `open`.
  `Store::has_folder` contract store.rs:120-137 ("can't tell" must be an error).
- Tests: c/tests_format_version.rs:154-380; they show upstream's expected shape: a top-level `"segments":["0001.seg","0002.seg"]` key and files `segments/0001.seg`.
- Web: `apps/lightcraft-web/src/web.rs:454-471` probes the folder, `files.rs:345 LIBRARY_FILES`, `files.rs:167 has_folder`; the web store only sees preloaded names.
- ROADMAP.md:117 and :208 record the guard. docs/catalog-persistence.md:53 names the remaining limit. No design document exists.
- Consequence: every build ≥ the guard refuses a segmented library untouched. **Older-build safety is already paid for.** Conversely, our own builds must not trip the guard half-way through an upgrade (8.5).

--------------------------------------------------------------------------------------------------------------------
## 7. Traps for whoever changes this

1. `Photo::fingerprint()` / `set_local_baseline` (local.rs:86-108) hash the photo's **JSON**. A new field on `Photo`/`Meta`/`DevelopSettings` that is
   serialized at its default makes every Local record look touched (never forgotten again), and changes settings `hash64`, i.e. preview-cache keys. Always `skip_serializing_if` default.
   Do not "slim" `DevelopSettings`' own Serialize; slim at the container (settings table) instead.
2. Serde shape rules out bincode/postcard for these types: internally tagged enums, `untagged` (`VignettePolynomial`, `ProcessVersion`), `skip_serializing_if`,
   `default`, `other`. Keep self-describing JSON inside segments.
3. Photos are also mutated outside `apply`: `repair` :1599 and `pin_legacy_denoise` :855. Any dirty tracking must cover them.
4. `revision` jumps by 2^32 per load and `Changes` is capped at 8192: neither can serve as the persistence dirty record.
5. `with_grid_interner` is thread-local and refuses nesting: one per worker/segment is fine, shared across threads is not.
6. Snapshots during a drag are forbidden (`self.interaction`), except `snapshot_for_upgrade` (library.rs:618), which clones and substitutes the committed settings.
7. `needs_snapshot_for*` and `ProtectedOp` exist for libraries left on an older format (`behind`). A new format needs the same thought for ops it adds.
8. Tests in crates/engine/src/tests/persist.rs, tests_grids.rs, tests_background.rs, tests_torn_append.rs read or craft `catalog.snap` bytes directly.
9. `crates/engine/src/library.rs:67 DATA_FOLDERS` (folders a walk skips) and `is_own_file` :50 do not know a segments folder.
10. `keep_replaced` never overwrites an existing name; keep that property.

--------------------------------------------------------------------------------------------------------------------
## 8. Proposal: segmented, compressed, incrementally rewritten, loaded in parallel (format v31)

### 8.1 Files
```
catalog.snap                     manifest, small, atomically replaced: THE commit point
segments/<index:06>-<seq>.seg    immutable; index = photo_id / 4096; never overwritten
segments/format.txt              "lightcraft-catalog segments 31" (ownership marker, see 8.5)
catalog.log                      unchanged
```
Manifest:
```json
{"format":"lightcraft-catalog","version":31,"seq":123456,
 "segments":[{"i":0,"file":"000000-120011.seg","photos":4096,"bytes":812345,"raw":4456448,"crc":305419896}, ...],
 "catalog":{ everything except "photos" and "grids" }}
```
- `format` and `version` stay first, so every old build's `SnapHeader` refuses it as newer; the unknown key and folder guards back that up.
- `segments` absent ⇒ photos are inline in `catalog`, exactly today's shape. Use inline for stores without subfolder support (web) and for libraries
  under one segment (≤ 4096 photos). That keeps the web build, the tiny-library path, the v≤30 reader and most existing tests on one code path.
- Albums (`photos` lists) stay in the manifest at first: 1M album memberships ≈ 8 MB. Give albums+stacks their own segment file later if that shows up in profiles.

Segment: fixed 32-byte header (`b"LCSEG\0"`, u16 container version, u8 codec, u32 raw_len, u32 crc of the compressed bytes, u32 photo count, u64 seq) then
```json
{"settings":[{...},...], "grids":["...",...], "photos":[{... "develop":3, "history":[{"label":"Exposure","settings":4}] ...}]}
```
- Settings table: distinct `DevelopSettings` of the segment, referenced by index. Implement like the grid interner: a thread-local "settings interner" consulted by
  `serialize_with` on the four holders (`Photo.develop`, `import_look`, `Version.settings`, `HistoryStep.settings`; `settings_holders` model.rs:658 lists them), and
  accept `number | object` in `shared::deserialize*`. With no interner active the JSON is byte-identical to today, so fingerprints, `hash64`, logs, XMP and presets do not change (trap 1).
  Dedupe by `Arc::ptr_eq` first, then by serialized bytes (never by `==`, which equates 0.0 and -0.0).
- Codec: `miniz_oxide` is already a workspace dependency (Cargo.toml:127, used by crates/develop) at level 1; no new licence or C code. `ruzstd` 0.9.1 is only in
  Cargo.lock transitively; its encoder's speed/ratio is unverified. The codec byte allows a later switch without a new format.
- 4096 ids: ≈ 4.5 MB raw JSON with the table, ≈ 0.5-1.3 MB compressed, 245 files at 1M. A cull of one shoot dirties 1-3 segments. Deleted/forgotten ids leave
  thin segments; drop a segment when empty, no renumbering ever.

### 8.2 Dirty tracking
Add to `Catalog` (serde-skipped, equality-neutral like `Changes`, **kept by `Clone`**):
`dirty: SegmentStamps { tick: u64, at: Vec<u64> }`; `at[id / 4096] = tick += 1` in `touch()` (lib.rs:884), and in `repair` / `pin_legacy_denoise` for photos they change.
`touch` already covers `AddPhoto`/`RemovePhoto` and everything through `photo_mut`.
`Journal` keeps `written: Vec<SegmentRef { file, bytes, raw, crc, photos, stamp }>`. A segment is due when `at[i] > written[i].stamp`. Take the stamps from the *clone* handed to the
worker, so edits made while it writes stay dirty. After load all stamps are 0 and clean, except segments `repair` changed.

### 8.3 Write (replaces the body of `write_snapshot_owned`)
1. `keep_before_upgrade` as now. 2. List dirty segments. 3. On ≤ 4 scoped threads: build JSON (settings + grid interner per segment), compress, CRC,
`Store::write_new_with("segments/<i>-<seq>.seg")`. 4. fsync the folder. 5. `write_atomic_with(SNAPSHOT, manifest)`: commit. 6. Trim the log (unchanged `finish`).
7. Collect garbage: remove segment files referenced by neither the current manifest nor any kept `catalog.snap.v*` manifest nor a snapshot in flight.
A crash before 5 leaves the old manifest, the old segments and the whole log: nothing is lost, only orphans to collect at the next open.
Clone only dirty ranges: `Catalog::clone_for_save(&self) -> SaveSet { small: CatalogSmall, dirty: Vec<(u32, Vec<Arc<Photo>>)> }` takes the UI-thread cost from ≈ 0.1-0.25 s to microseconds
per dirty segment, and stops the copy-on-write tax on every other photo.

Policy: replace "a quarter of the snapshot" by cost: `due(records, bytes, dirty_bytes)` with `dirty_bytes = Σ written[i].bytes` over dirty segments. Compact when
`long && bytes ≥ dirty_bytes / 2`, or at a 64 MB cap. On close: compact when `dirty_bytes ≤ close_bytes`; that is nearly always true, so quit is ≈ < 1 s **[est]** and the log is empty at the next open.

### 8.4 Load (`open`)
Manifest → check stamp, keys, that every named file exists with the right length → `std::thread::scope` with `available_parallelism().min(8)` workers pulling segment indexes:
read, CRC, inflate, parse, resolve settings/grids, free the bytes. Join in index order; `BTreeMap::from_iter` over already sorted pairs bulk-builds in O(n).
Then one interning pass over the per-segment settings tables (≈ 245 × a few distinct values, not 1M photos): `shared::intern_all(tables)` with a `HashMap<Vec<u8> json, Arc<_>>`,
done **before** photos are resolved, so resolution is `table[i].clone()`.
Then `repair` (its per-photo pass moves into the workers), then log replay as today, but skip `seq ≤ snapshot_seq` records with a cheap header parse.
Estimate: 1.1 GB raw JSON instead of 3.7 GB, on 8 threads: ≈ 1.5-3 s instead of 20-55 s; peak RAM ≈ catalog + a few segments **[est; needs the bench]**.
`Store` is `&mut self` and `Send` only: add `fn reader(&self) -> Option<Box<dyn Store>>` or reuse `background_writer()` once per worker.
Next step after this: show the grid from a small columnar sidecar (9.2) before the segments finish.

### 8.5 Safety rules
- Missing, short, wrong-CRC or unparsable segment ⇒ `CatalogError::Corrupt` naming file and id range, nothing written. Never open partially, never save over it.
  Offer recovery explicitly (previous manifest, §9.6) rather than automatically.
- v≤30 → v31: `upgrade` path unchanged in shape: keep the old files, write segments, then the manifest. Make `keep_replaced` try a **hard link** (or reflink) of `catalog.snap` under the
  kept name and copy only when that fails. Safe because `catalog.snap` is always replaced by rename, never modified in place. Never link `catalog.log`: it is appended to and truncated in place.
- Crash in the middle of an upgrade: a v30 `catalog.snap` next to our `segments/`. Today that is refused by every build, ours included. Write into `segments.new/` first (it does not trip the guard),
  with `format.txt`, rename to `segments/` immediately before the manifest replace, and teach `refuse_segments_folder`: *snapshot ≤ v30 + `segments/format.txt` ours* ⇒ unfinished upgrade: rename the folder aside,
  open the v30 files, retry. A folder without our marker (upstream #2871, a fork) or a `segments/` folder with no `catalog.snap` stays refused. A failed upgrade removes the folder so v30 builds still open the library.
- v31 → v32 and later: segments are immutable, so keeping the old state costs only the old manifest (`catalog.snap.v31-<seq>`) plus the segments it names; GC honours kept manifests. A bump whose new
  fields default cleanly rewrites **no** segments: put `"v":31` in each manifest entry so mixed-version segments are legal, and upgrade lazily as they get dirty. That ends the "every bump rewrites everything" cost.
  Migrations that must touch all photos (like `pin_legacy_denoise`) mark what they change dirty.
- Order of durability: segment data fsync → `segments/` dir fsync → manifest fsync+rename → library dir fsync → log trim → GC. `FsStore::sync` (:463) and `sync_dir` (:309) only sync the library folder today.
- Give `MAX_READ` per file meaning again: it now bounds one segment; use ≈ 1 GiB for segments and refuse `raw_len` above that before inflating.

### 8.6 Functions to change
| File | What |
|---|---|
| c/journal.rs | `VERSION` 31 + `SEGMENTS_FORMAT_VERSION` + doc-table row; `SNAP_KEYS` :752; `refuse_unknown_layout` :766; `refuse_segments_folder` :780; `SnapFile` :789; `OnePassVisitor::visit_map` :821; `read_snapshot` :851 (return manifest, then load); `open_with_legacy_denoise` :911 (parallel load, don't hold `snap` bytes); `write_snapshot` :628; `write_snapshot_owned` :636; `upgrade` :1112; `on_disk_version` :1181 (header only); `keep_replaced` :1198 (link); `forget_kept` :1241; `keep_before_upgrade` :1260; `snapshot_with_unlogged` :1472; `snapshot_in_background` :1519; `finish` :1574 (adopt new `written`, GC); `SnapshotPolicy::{due,long}` :233/:245; `wants_snapshot` :1659; `wants_snapshot_on_close` :1673; `SnapshotTiming` :338 (+ segments written, bytes reused); the "created" branch that formats an empty snapshot by hand |
| new c/segments.rs | `SegmentRef`, header codec, `write_segment`, `read_segment`, settings interner glue, GC |
| c/store.rs | `Store`: `list(folder) -> io::Result<Vec<String>>`, `create_folder`, `sync_folder`, `rename_folder`, `keep_as(from, to)` (link else copy), `supports_folders() -> bool`; `FsStore` + `MemStore` impls; `MAX_READ` :391; `Counter` :665 |
| c/lib.rs | `Catalog` serde split (`CatalogSmall` for the manifest), `touch` :884, `repair` :1599, `pin_legacy_denoise` :855, dirty stamps in `Clone`/`Default` |
| c/shared.rs | accept index-or-object; table interner; thread-local memory stays for log replay |
| c/model.rs | `serialize_with` on the four settings holders |
| engine | `library.rs:67 DATA_FOLDERS`, :50 `is_own_file`, module doc :6, :1396-1450 open notices; anything reporting `snapshot_bytes` |
| web | none if `supports_folders()` is false (stays inline) |
| tests | tests_format_version.rs:154-380 (guard still refuses foreign folders; ours-unfinished recovers), tests_grids.rs, tests_background.rs, tests_policy.rs; new: crash after every single write/rename (`fault.rs` hooks and `safe_file` `FAIL_AFTER` exist), GC never removes a referenced file, v30 fixture → v31 → equality, table form ⇔ inline equality incl. -0.0 |

### 8.7 Order of work (each step ships alone)
1. No format change: fix broad-op keyword drop; stop re-decoding stale records; hard-link kept copies; drop `snap` bytes early when no upgrade is due; raise the quit threshold for large snapshots.
2. Settings table inside today's single file (v31, inline shape): 3.7 GB → 1.1 GB, open and compaction ≈ 3-4x faster **[est]**, and the 8 GiB wall moves from ≈ 150k to ≈ 2.7M heavily edited photos. Small, low-risk change.
3. Segments + parallel load + dirty stamps (v32). Compression comes with it.
4. Log: settings by reference (8.8), delta ops.
Steps 2 and 3 can be one bump if done together; the point is that 2 alone already makes 1M usable.

### 8.8 Log size
`SetDevelop` + `PushHistory` write the same settings twice. Add `Op::Edit{id, settings, label, edited, step:true}` (one copy, ≈ half), or a "same as the previous record" marker.
Add `Op::AddToAlbum{id, photos, at}` / `RemoveFromAlbum{id, photos}` so album edits log the delta. New op tags are refused by older builds as `Newer` (decode_line :521), so they need the version bump first.

--------------------------------------------------------------------------------------------------------------------
## 9. Other recommendations (query side), in order of value for culling at 1M

1. **Make stack ops follow.** In `apply_op`, `AddStack/RemoveStack/SetStack` should `touch()` old ∪ new members with a new `Aspects::STACK` bit instead of setting `broad`; same for album photo ops with
   `Aspects::ALBUMS` when the changed set is ≤ 8192. Check consumers that rely on "None means stacks changed": `AlbumTally::update` (tally.rs:178; regular-album counts are *not* followed today and must be), engine `follow` (:3233; Custom Order relies on not being followed), `grid.rs:264` stack cache.
2. **Hot columns.** A struct-of-arrays kept by `Catalog`, updated in `photo_mut`'s callers: dense row per photo with `id, captured_ms: i64, rating, flag, label, kind, flags(deleted/local/edited), burst: u32, stack: u32, camera: u16, lens: u16, folder: u32, name_rank`.
   ≈ 40-48 B/photo = 48 MB at 1M. Filters and sorts on it are a linear pass over contiguous memory, easily parallel; expect a few ms instead of a pointer chase over 2 GB **[est]**. Persist it as a segment-like sidecar to paint the grid before the full load finishes.
3. **`arrange_stacks`/`stack_index`**: use the existing `index.stacks` (index.rs:524 `stack_id_of`) and skip photos in no stack; `present` is only needed for members of met stacks.
4. **Burst index** in `Indexes`: `HashMap<u32, Vec<PhotoId>>` + max id, updated by `SetAnalysis/AddPhoto/RemovePhoto/SetDeleted`. Turns `burst(g)`, `bursts_among`, `next_burst_id` into O(burst). Note `Analysis` exists only after culling ran: bursts need detection at import from capture time with sub-seconds, camera serial and file number, stored separately from quality scores.
5. **Keyword index incremental**: update for the touched photo instead of `keywords_changed()`.
6. **Previous-manifest safety net**: with immutable segments, keeping the last N manifests is a nearly free point-in-time catalog backup. Nothing like it exists today (the only copies are format upgrades and damaged logs).
7. **Memory**: intern `camera, lens, make, lens_make, serial_number, shutter, format, copyright, creator, country, state, city` as `Arc<str>`; box the ≈ 14 rarely filled `Meta` strings; store `captured`/`imported` parsed. ≈ 1.9 KB → ≈ 0.9-1.0 KB per photo **[est]**. JSON output must stay identical (trap 1).
8. **Tallies without clones**: share indexes via `Arc` inside `Indexes`, or run counts from the hot columns.
9. **Undo**: cap by bytes as well as 1000 entries; make `PushHistory`'s inverse "pop" instead of the whole old Vec.

--------------------------------------------------------------------------------------------------------------------
## 10. Not verified
- All 1M timings (see labels). `size_of::<Photo>()` / `DevelopSettings` are field arithmetic, not compiler output.
- Contents of upstream PR #2871 (only its mentions in this repo). I did not look at it online.
- `ruzstd` encoder quality; `miniz_oxide` throughput here (usually ≈ 100+ MB/s per core at level 1).
- Reflink/hard-link behaviour of kept files on SMB/exFAT (hence the copy fallback).
- Which UI caches assume a broad op after stack changes beyond the three named in 9.1.
