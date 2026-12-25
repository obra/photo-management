# Queries, view model, grids and sidebar: how they work today and what breaks at 1M photos

Scope: `obra/photo-management` at HEAD `a85e76c7e` (LightCraft fork). Teststrip reference: `prime-radiant-inc/teststrip`.
Method: source reading only. No cargo, no benches, no tests were run by this agent.

Labels used below
- No label: read in the code at the cited line.
- **[doc]**: a number recorded by upstream in `docs/whats-new.md` or `docs/gaps.md`, on their machines.
- **[est]**: my arithmetic or extrapolation. Not measured. Replace with the main session's `crates/catalog/examples/archive_bench.rs` numbers when they exist.

Paths are relative to `obra/photo-management/crates` unless absolute.

---

## 0. The one-page version

1. Everything is synchronous on the UI thread. The catalog is one in-memory `BTreeMap<PhotoId, Arc<Photo>>`; every view, count, tree and pick list is worked out by walking it.
2. There is a real incremental layer (`Changes.touched`, `Aspects`, `Catalog::follow`, `ListRead::follow`, `AlbumTally::follow`), so a small edit avoids re-filter and re-sort. But every step around it is still O(N) with SipHash sets, so a single flag key costs many O(N) passes.
3. **The incremental layer switches itself off for album and stack ops.** They are "broad": `aspects_since` returns `None`, so all sidebar tallies, the keyword index, the visible list, the grid's list read and the smart-album counts are rebuilt in full. Collapsing one burst does this. For a burst-centred product this is the first thing to fix, and the core of it is small (section 6, fix A).
4. The view does not know which aspects it depends on. A rating under a capture-date sort, or each frame of a slider drag, gives a new visible list with a new generation, and everything keyed on the generation is rebuilt though the list is identical.
5. Drawing is virtualized; layout is not. The grid builds a `Rect` per photo in absolute `f32` coordinates. The filmstrip allocates `ids.len() * 120 pt`. Both lose whole-point precision past about 8.4M points: about 70k photos in the filmstrip, about 200k in the grid **[est]**.
6. Search runs the whole query and sort on every text change, with no debounce, worker or cancellation.
7. Search grammar has AND only. No OR, no general negation, no folder/album/place/date-range/burst/AI terms, and a mistyped field silently becomes plain text.
8. There are two burst concepts that do not know each other: `Analysis.group` (assisted culling) and `Stack` (user stacks).

---

## 1. Data flow

```
command -> Session::commit(label, Op) -> Catalog::apply -> revision += 1, Changes notes (rev, id, aspects)
                                                          -> maybe index.keywords_changed()
next frame:
  grid.rs show_inner -> Session::visible_shared() -> visible() -> visible_unnarrowed()
        key = (revision, format!("{:?}|{:?}|{:?}|{:?}|{:?}", source, filter, sort, browse, library_folder))
        key changed -> follow (<=256 touched, not broad, not clocked, not RecentlyAdded/Missing)
                       else query()/query_keeping() = full scan + sort
        -> base = clone of the list                (8 MB at 1M)
        -> Catalog::arrange_stacks                 (HashMap of stacked + HashSet of all ids)
        -> Arc<[PhotoId]>                          (another copy)
        -> visible_gen = new number, always, even when the list is identical
  -> GridCache.runs / stacks / read / layout / local, all keyed by generation
  -> Session::source_total()
  -> panels/left.rs: counts, folder_tree, date_groups, keyword_tree, album_counts, missing_count
  -> filterbar: filter_values
  -> prep: view_signature (hashes every id once per generation)
```

### 1.1 Change tracking (`catalog/src/lib.rs`)

| Item | Line | Contract |
|---|---|---|
| `Aspects(u16)` | 375-417 | RATING 1, FLAG 2, LABEL 4, DEVELOP 8, META 16, CAPTURED 32, FILE 64, ANALYSIS 128, PRESENCE 256, KEYWORD_LIST 512, KEYWORDS 1024, GEAR 2048, ALL. `with`, `any_of`. |
| `MAX_TOUCHED` | 421 | 8192 notes kept; older ones raise `floor` |
| `aspects_since(rev) -> Option<Aspects>` | 897 | `None` if a broad op happened since `rev` |
| `remembers(rev)` | 906 | `remembers_photos(rev) && changes.broad <= rev` |
| `touched_since(rev) -> Option<Vec<PhotoId>>` | 918 | `None` after a broad op |
| `photos_changed_since(rev, reads: Aspects) -> Option<Vec<PhotoId>>` | 928 | **Ignores broad ops and filters by aspect.** The right API for almost every tally. Used today by `ui-egui/src/missing_count.rs:113`, `engine/src/prep.rs:1424`, geocode, missing, lens_refresh, trash_job |
| `photo_mut` | 875 | `Arc::make_mut`: copies the whole `Photo` while any catalog clone (album recount worker, live count) is alive |
| `apply` | 954 | `keywords_changed()` when `aspects_since(before)` is `None` **or** reads keywords/presence/list |
| `apply_op` | 1057-1120 | op to aspect table |

Broad ops, verified: `AddAlbum RemoveAlbum RenameAlbum MoveAlbum SetAlbumOrder SetAlbumPhotos SetAlbumPhotoOrder SetAlbumCover SetAlbumRules AddStack RemoveStack SetStack SetLabelName SetBrowsed SetFolderRecord`.

`Aspects::ALL` for one photo: `AddPhoto RemovePhoto SetDeleted SetLocal SetContent SetEmbeddedLens SetAsShotWb SetSourceWb Relink{kind: Some}`. So a background white-balance or embedded-lens read invalidates every tally, photo by photo, although none of them reads those fields.

Deleting a stacked photo is broad as well: `cmd/library/selection.rs` `mark_deleted` batches `remove_from_stacks_ops`.

### 1.2 Lazy indexes (`catalog/src/index.rs`, `Indexes`)

`OnceLock` fields, dropped when the catalog is cloned: `stacks` (photo to stack id), `albums` (membership sets), `contents`, `folders`, `names`, `keywords: KeywordIndex`, `search: ByPhoto<PhotoText>` (lower-cased text), `rule_text: ByPhoto<RuleText>` (a second, nearly identical text store).

- `stack_changed(id, old, new)` and `album_changed(id, photos)` already keep the stack and album indexes up to date incrementally. So `stack_of` is O(1) already; the full rebuilds in `arrange_stacks` and the grid ignore this index.
- `photos_in_folder_any_case` (647) exists but only `trash_job` uses it. Folder views scan everything.
- There is no index on capture date, rating, flag, label, camera, lens or burst.

---

## 2. Filter, Sort, search and rules: reference

### 2.1 `catalog/src/query.rs`

| Symbol | Line | Notes |
|---|---|---|
| `Filter` | 21 | serde camelCase; fields listed below |
| `SortKey` | 105 | `CaptureDate`(default) `ImportDate EditDate FileName Rating Flag FileSize Random Custom` |
| `Sort { key, ascending, group: GroupBy, seed: u64 }` | 125 | default: capture date, descending, `GroupBy::Auto` |
| `Sort::order(&Photo,&Photo) -> Ordering` | 136 | compares ISO **strings**; ties by natural `cmp_name(file_name)`, then id; whole order reversed when descending |
| `search_tokens` | 205 | whitespace split, double quotes keep a phrase, unclosed quote runs to the end |
| `contains_lowered` | 244 | byte-window scan for ASCII, no allocation |
| `token_matches` | 253 | the field syntax (2.3) |
| `has_person` | 347 | allocates a lower-cased string per person per photo |
| `depends_on_now` | 514 | clocked views are never followed |
| `matches`, `prepare`, `prepare_one`, `matches_in` | 518, 562, 537, 598 | `matches_in(p, cat, &Prepared)` is the hot predicate |
| `cmp_name` | 759 | natural compare |
| `query(&Filter,&Sort) -> Vec<PhotoId>` | 916 | scan, collect `Vec<&Photo>`, stable `sort_by` |
| `query_keeping(f, sort, keep: &HashSet, within: &Filter)` | 924 | same, plus a held set |
| `follow(was, touched, f, sort, within) -> Vec<PhotoId>` | 964 | see 3.2 |
| `count(&Filter) -> usize` | 992 | full scan, no sort |
| `date_groups() -> Vec<DateGroup{year,count,months,days}>` | 1014 | full scan, two string-keyed `BTreeMap` entries per photo |
| `keywords`, `people`, `people_in` | 1042, 1050, 1058 | full scans |

`Filter` fields: `text, rating, ratingOp(atLeast|exactly|atMost), flag, label, only[], onlyNone, labels[], unlabeled, flags[], kind, jpegOnly, edited, virtualCopy, album, deleted, date(prefix), libraryFolder, keyword, missing, person, camera, lens, filmStock, filmCamera, filmLens, dateFrom, dateTo, imported, importedFrom, merged(hdr|panorama|hdrPanorama|any), folder, subfolders, ruleSet`.

`matches_in` test order: deleted, folder/local, rating, flag, label, kind, jpegOnly, edited, virtualCopy, **ruleSet**, labels, flags, onlyNone, only, merged, album, dateFrom/To, lens/film, date, library folder, imported, importedFrom, missing, keyword, person, camera, text tokens. The rule set (possibly text rules) runs before several byte-sized tests; moving it to just before `keyword` is a free win.

### 2.2 `catalog/src/rules.rs` (smart albums and rule filters)

```rust
pub struct RuleSet { pub mode: Match /* All|Any|None */, pub rules: Vec<Rule> }
pub enum Rule { Group { group: RuleSet }, Field { field: String, op: String, value: serde_json::Value } }
```

- Fields: rating flag label text missing album virtualCopy copyName stacked fileName extension filePath kind format duration sameContent captureDate importDate editDate keywords keywordCount person personCount title caption altText creator copyright copyrightStatus camera lens focalLength aperture shutterSpeed iso flash exposureBias cameraSerial filmStock filmCamera filmLens location city state country hasGps gpsArea gpsRadius longEdge shortEdge aspect megapixels edited cropped treatment sharpness bestOfGroup.
- Ops: Text `contains notContains is isNot startsWith endsWith isEmpty isNotEmpty`; Keywords `contains notContains is startsWith isEmpty isNotEmpty`; Number `is isNot gte lte gt lt between`; Date `is after before between inLast notInLast isEmpty`; Choice/Album `is isNot`; Bool `is`; Area/Circle `inside outside`.
- `RuleSet::by_cost` sorts rules cheapest first, once per pass (`COST_SCALAR 0, SMALL 1, TEXT 2, ALBUM 3`). `reads(field)` maps a field to `Aspects` for text indexing. `check/check_for(cat, owner) -> Vec<Problem>` validates. `describe_with(cat)` gives the English form.
- `Rule::matches(&self, &Photo, &Catalog)` is **interpreted**: per photo it matches on the field name string, lower-cases the wanted value into a new `String` (also for numeric and bool rules), re-parses GPS areas, formats `f32`s to strings and back, and joins four place strings.
- Nested smart albums: `MAX_ALBUM_DEPTH = 32`, thread-local evaluation guards, loops hold nothing.
- Missing for the product goal: stack or burst size, position in burst, undecided or decided run, eyes open, face quality, exposure class, content label, label provenance (machine suggested vs confirmed), last import session.

### 2.3 Search text syntax as shipped

Tokens are ANDed. `field:value` with optional `>= <= > < =` for numbers.

| Accepted | Reads |
|---|---|
| `rating:` `stars:` `flag:` `label:`/`color:` | tags |
| `iso:` `f:`/`aperture:` `focal:` `camera:` `lens:` | exposure and gear |
| `film:`/`filmstock:` `filmcamera:` `filmlens:` | film notes |
| `keyword:`/`kw:` and `-keyword:`/`-kw:` | hierarchy and synonyms; the only negation there is |
| `person:`/`who:` `type:`/`kind:` `edited:` `date:` (prefix) `copy:`/`virtual:` `name:`/`file:` | |

An unknown `field:` is searched as plain text, so `camra:sony` gives an empty grid with no explanation.

### 2.4 Command ids

| Id | Params | Cost note |
|---|---|---|
| `library.source` | `{kind: all\|recentlyAdded\|album\|recentlyDeleted\|picks\|missing\|libraryFolder, id?, path?}` | `libraryFolder` runs a full sorted query to validate, then the view's own |
| `library.filter` | partial `Filter`, merged; unknown fields refused; returns `{count}` | full requery |
| `library.clearFilter`, `library.toggleFilters` | | |
| `library.sort` | `{key?, ascending?, group?, seed?}` | full requery, also when only `group` changes (`group` is in the Debug key) |
| `library.shuffle {seed?}`, `library.refresh`, `library.holdView {on?}` | | |
| `library.dateHistogram {by?}`, `library.groups {by?}`, `library.folders` | | full scan each |
| `library.select` | `{ids, active?, mode: replace\|add\|toggle\|range}` | JSON id list; `add` is O(k x selection) |
| `library.selectAll`, `selectNone`, `selectBy {flag?, rating?, ratingOp?, label?, add?}` | | clones the list |
| `library.next`, `previous`, `up`, `down {rows?}` | | linear position lookups |
| `filter.presets`, `filter.savePreset`, `filter.applyPreset`, `filter.deletePreset {name}` | | |
| `catalog.query` | `{filter?, sort?, offset?, limit? = 200}` | **every page re-filters and re-sorts** |
| `photo.rate`, `flag`, `pick`, `reject`, `unflag`, `label` | `advance?` | section 3.3 |
| `stack.group`, `ungroup`, `remove`, `setTop`, `moveUp`, `moveDown`, `split`, `toggle`, `expandAll`, `collapseAll`, `auto` | | all broad |
| `photo.analyze` | `{ids?, rejectBelow?, pickBest?, stackGroups?, burstGap? (10 s), similarity? (0.93), resetBursts?}` | assisted culling |
| `photo.moveToBurst` | `{ids?, burst?, index?}` | full burst index per call |

---

## 3. What is recomputed when

### 3.1 Per frame, with nothing changed

| Work | Where | Complexity |
|---|---|---|
| Debug-format source, filter, sort, browse and folder on every `visible()` call (several per frame); plus the smart album's rules; plus `narrow` rules | `engine/src/lib.rs:3172`, `3149` | O(size of filter). A `similar` or `only` filter of 10k ids formats 10k ids per call |
| `source_total` key, same style | `lib.rs:3395` | same |
| `filter_chips(&filter, &catalog)` | `engine/src/view.rs`, from `grid.rs` `show_inner` | O(filter) with allocations |
| **Whole menu bar**: `menu_bar(app)` calls `menu_entries` then `session.commands()`, i.e. `CommandSpec::info` (with `enabled`) for ~480 registered commands, new Strings for each row, and a linear `position` per layout slot | `ui-egui/src/menus/menubar.rs:1194`; every frame from `NativeMenu::update` on macOS (`apps/lightcraft/src/native_menu.rs:646`) and from `show_in_window` elsewhere (`menubar.rs:1429`) | O(commands) per frame, **plus O(selection)**: `selection_deleted` (`menubar.rs:488`) walks the whole selection and is asked three times (501-504); two album commands build `selected_with_stacks()` with HashSets for their enablement (`engine/src/cmd.rs` `has_library_selection`) |
| Quick Develop hashes the whole selection "once per draw" | `panels/edit/sliders.rs:~537` | O(selection) |
| Keywording panel caches use `key_of(selection)` | `caches.rs:565-650` | O(selection) per call, several per frame |
| Selected state per cell: `Selection::state_of` is `Vec::contains` | `view.rs:103,115`; grid cell and filmstrip cell | O(visible cells x selection). After Select All at 1M, ~100 cells x up to 1M compares **[est]** 20-60 ms per frame |
| Sidebar `flatten` of open folder, date and keyword rows, with Strings and `register(format!())` for offscreen rows | `panels/left/*.rs` | O(open rows) |

### 3.2 Per mutation (one photo flagged, view = All Photos by capture date)

Every line is O(N) over the view or the library.

1. `cull()` takes `before = visible_shared()`, `before.contains(active)`: linear.
2. `Catalog::apply`: cheap.
3. `visible_unnarrowed` -> `Catalog::follow` (`query.rs:964`):
   - pass 1: `touched.binary_search` for all N ids to build `listed`;
   - pass 2: **SipHash lookup in `listed` for all N ids** (could be the same binary search, or a `retain` in pass 1);
   - then `partition_point` and `Vec::insert` for each touched photo (O(N) memmove each, fine for one).
4. `base = visible.clone()`: 8 MB.
5. `arrange_stacks` (`stacks.rs:195`), only skipped when the library has no stacks at all: rebuilds `stack_index()` (HashMap over all stacked photos), builds `present`: **HashSet of all N ids**, then a map lookup per id.
6. `into()` an `Arc<[PhotoId]>`: another copy. New `visible_gen`.
7. `cull` again: `visible().contains` and, if the photo left the view, `select_after_deletion` hashes the whole list.
8. Next frame, `GridCache::runs` (`grid.rs:215`): `ListRead::follow` with a SipHash `touched.contains` per id; second `stack_index()`; `date_runs_of` with a map lookup per id.
9. `grid::layout` (`grid.rs:720`): a new 16-byte `Rect` per photo (16 MB) and all rows.
10. `caches.counts` (`caches.rs:682`): full scan because it reads FLAG.
11. `source_total`: full `count` if any filter or hold is on.
12. `prep_signature` (`prep.rs:924`): hashes every id for the new generation (only when preparation is wanted).
13. Bursts panel, if open: `HashSet` of everything in view plus `burst_index()` (`panels/bursts.rs:40-60`), and `all_bursts` again.

**[est]** 150-400 ms per keypress at 1M with stacks. The culling contract needs under 16 ms.

Same path for: a rating, a label, a keyword edit, and **every frame of a develop slider drag**: `lib.rs:2502` calls `apply_silent(Op::SetDevelop ...)`, which bumps `revision`, and the filmstrip and look-ahead then ask for `visible()`.

### 3.3 Per mutation, more than 256 photos or any broad op

- `follow` refused (`MAX_FOLLOWED = 256`, `lib.rs:473`): full filter and string sort. The grid's own `MAX_FOLLOWED` is 4096 (`grid.rs:82`).
- Broad op: additionally `ListRead::whole` (allocates and parses a date string per photo), and **every** `still_right` fails (`caches.rs:465`): `counts`, `folder_tree`, `date_groups`, `keyword_tree`, `person_names`, `filter_values`, timeline; `KeywordIndex` dropped; `AlbumTally::update` returns false and all smart albums are recounted on a worker (after an O(N) catalog clone on the UI thread, `caches.rs:1068`).
- **[est]** 1.5-4 s frozen after collapsing one burst at 1M photos with the sidebar shown.

### 3.4 Per import batch

`import::batch_size()` is `2 x workers`, clamped to 8..16 files (`engine/src/import/commit.rs:75`; the UI's `BATCH = 8` in `dialogs/import/task.rs:7` is only the inline runner). Each batch is a commit with PRESENCE, so each frame with arrivals does: follow or full query, all of 3.2, and full rebuilds of counts, folder tree, date tree, keyword tree, keyword index and filter values. Only `ListRead` is incremental. Importing 5,000 frames into a 1M library means 300-600 such rebuilds: **[est]** the import becomes bound by the sidebar, not by the card.

### 3.5 Per selection change

- `library.next/previous`: linear `position` over the view (`selection.rs` `step`).
- `library.up/down`: `row_distance` (`grid.rs:678`) linear in ids, then `vertical_neighbor` linear in rows.
- Shift+arrow: `visible_cloned()` (8 MB copy) and a linear position (`shortcuts.rs:~1475`); Home/End copies the whole list to read one element (`shortcuts.rs:~1453`).
- Shift-click: `extend_to`, two linear positions and a HashSet of the selection.
- Date header click: sends the whole day as a JSON id list.
- `keyword_suggestions` per selection change (index based, fine).

### 3.6 Sidebar and pick-list caches (`ui-egui/src/caches.rs`)

| Cache | Line | Reads | On miss |
|---|---|---|---|
| `folder_tree` | 511 | PRESENCE, FILE (**and folder records**, for `FolderNode.label`) | full scan with a `BTreeMap<&str>` per path, then tree build and collation |
| `keyword_tree` | 522 | PRESENCE, KEYWORDS, KEYWORD_LIST | full scan |
| `people` | 669 | any revision change | full scan |
| `counts` | 682 | PRESENCE, FLAG | full scan |
| `person_names` | 811 | PRESENCE, META, ANALYSIS | full scan |
| `date_groups` | 819 | PRESENCE, CAPTURED | full scan |
| `filter_values` | 826 | PRESENCE, KEYWORDS, KEYWORD_LIST, GEAR | five passes, each cloning a String per photo, then `sort_by_cached_key((to_lowercase, clone))`: about 10M allocations at 1M photos **[est]** 1-2 s |
| `album_counts` | 1012 | follow if <= 256 touched and not broad | worker recount, one at a time |
| `missing_count` | 706 | uses `photos_changed_since`: the model to copy | sweep in 1024-photo steps |

`panels/left.rs` asks for `date_groups`, `folder_tree` and `keyword_tree` for each **shown** section, also when it is collapsed (lines 187-198). Only a hidden section is free. The first frame after opening a library therefore pays for all of them at once.

### 3.7 Source-specific

- **Recently Added**: `to_filter` clones every photo's `imported` String to find the maximum (`view.rs:55`). Never followed. Sorted by the sort key, then sorted again by import.
- **Missing**: never followed.
- **Library folder**: query to validate, `covers_other_disks` allocates per photo, then the view's own query; plus `folder_holds_photos` (`lib.rs:3387`), which sorts a full query to test for emptiness, when the view comes up empty.
- **Smart album or any "in the last N days" rule**: re-evaluated in full each clock minute while shown (`visible_clock_minute`).
- **Custom order album**: `custom_rank` builds a HashMap of the album on each follow.

### 3.8 Grid and filmstrip geometry

- `layout()` returns `cells: Vec<Rect>`, `rows: Vec<GridRow>`, `headers: Vec<Rect>`, `height: f32`; `y` accumulates in `f32`. Cache key: (runs key, width, thumb size, square). So **each step of a window resize, side panel drag or thumbnail slider is a full O(N) layout**.
- f32 spacing: 1 pt at 8.4M, 2 pt at 16.8M, 4 pt at 33.5M, 8 pt at 67M. One million photos at 220 pt rows and ~1600 pt width is about 40M pt **[est]**: rows jitter or overlap by up to 4 pt, scrolling moves in 4 pt steps. egui's `ScrollArea` offset and content rects are `f32` too, so an f64 layout alone does not cure it.
- Filmstrip: `allocate_exact_size(vec2(ids.len() as f32 * cell_w, ..))` (`detail/filmstrip.rs:157`), 120 pt cells: whole-point precision is lost at 70k photos, 8 pt steps at 1M.
- `rows_between` (`grid.rs:306`) is a binary search: good. Drawing covers one screen above and below with full cells.
- Fractional group headers are per date run; Auto grouping folds sparse days (`SPARSE_DAY_MAX = 2`).

### 3.9 Patterns worth copying

- `detail/look_ahead.rs:67` `position(&mut self, ids, generation, id)`: remembers the last hit and searches +-256 around it before a linear scan.
- `filterbar/timeline.rs`: counts 512 photos per frame (`SLICE`, line 21) with a visible "Counting capture dates…" state, and compares lists for equality when only the generation changed.
- `missing_count.rs:113`: `photos_changed_since` with an aspect mask.
- `AlbumTally` (`tally.rs`): per-album membership bitsets, updated from touched ids.
- `LiveCount` (`caches.rs:334`): count on a worker with a catalog clone. The clone itself is O(N): "about a tenth of a second per million photos" by its own comment.

---

## 4. Recorded measurements

**[doc]** (`docs/whats-new.md`, `docs/gaps.md`)
- 1.66M photos: sort by capture date 0.76 s, by file name 0.9 s, the view's own sort 1.6 s.
- 312k photos: word search about 50 ms once the text store exists (about 32 MB, a second 33 MB for text rules); 77 smart albums counted in about 14 s on a loaded machine.
- 180k photos: whole grid read about 0.1 s per batch.
- 67k photos: full view 37 ms, followed under 1 ms; frame after a keyword edit with both side panels 156 ms before and 54 ms after their work; smart album about 25 ms each per full pass.
- `docs/gaps.md:43`: the 100k grid test is still pending upstream.

**[est]**, linear from the above, at 1M: full view 0.5-1 s; word search 0.16 s plus sort; one smart album 0.37 s; 77 smart albums 45 s or more; side panels after a keyword edit about 0.8 s.

Existing harnesses, all `#[ignore]`: `scale_100k` (`catalog/src/tests_scale.rs:67`), `scale_100k_library_queries` (`engine/tests/library.rs:450`), `grid_frame_100k` (`ui-egui/src/tests/masking.rs:2951`). `grid_frame_100k` measures only unchanged frames, with no stacks, no filter and no selection, so it misses every hot spot below. Counters that make good regression assertions already exist: `Session::view_worked_out`, `view_followed`, `visible_copies`; `caches.grid_stats.{photos_read, view_builds, stack_index_builds}`; `caches.album_count_scans`.

---

## 5. Top 15 hot spots, each with a fix

Ranked by (how often it happens in culling and browsing) x (cost at 1M).

| # | Hot spot | Trigger | Fix |
|---|---|---|---|
| 1 | **Broad ops switch off every incremental path.** `apply_op` 1100-1118, `aspects_since` 897, `still_right` caches.rs:465, `apply` 984 | expand/collapse/create a stack, add to album, rename album, delete a stacked photo | Fix A below: tallies ask `photo_aspects_since` (ignores broad); give stack ops a per-photo `STACK` aspect; give albums their own change list |
| 2 | **Irrelevant edits rebuild the view.** `visible_unnarrowed` 3172, always new `visible_gen` | rating/label/keyword under a date sort, each slider-drag frame, background analysis writes | Fix B: `view_reads: Aspects` from filter + sort + rules; if `photos_changed_since(rev, view_reads)` is empty, advance the stored revision and keep list and generation |
| 3 | **Per-flag chain of O(N) passes** (3.2) | every P/X/U key when the view does depend on it | Fix C: positional patch: list as `Arc<ViewList>` with `Patch { removed: [pos], inserted: [(pos, id)] }`; stacks, runs, layout and position index consume the patch |
| 4 | **Full query with string sort on the UI thread** `query.rs:924` | source, filter, sort change; >256 photos edited | Fix D: columns + kept sort permutation + worker with generation token; keep the old list on screen until the new one is ready |
| 5 | **Smart stack bookkeeping hashes everything**: `arrange_stacks` 195, `stack_index` 46 (twice per generation), `date_runs_of` 310 | every new list in a library with one or more stacks | Dense `Vec<u32>` stack slot per photo row, kept by `stack_changed`; `present` becomes a bitset; `date_runs_of` takes `impl Fn(PhotoId) -> Option<StackId>` and calls `stack_id_of` (O(1) already, `index.rs:524`, but `pub(crate)`: expose it) |
| 6 | **Search as you type** `topbar.rs:134` | each character | 80-120 ms debounce, run on worker, cancel on next key; when the new text only narrows the old (same tokens, last one longer, no operator) filter the previous result instead of the library; merge the two text stores and build them in the background after open |
| 7 | **Import batches rebuild all tallies** (3.4) | each arriving batch | Maintain day, folder, keyword and gear counters from ops (`+1/-1` on before/after); until then rebuild tallies at most every 500 ms while an import runs |
| 8 | **`counts` and `source_total` full scans** `caches.rs:682`, `lib.rs:3395` | every flag; every edit while a filter is on | Library-wide counters kept in `apply` by flag, rating, label, deleted; `source_total` cached per source and followed with match-before/match-after of the touched photos |
| 9 | **`Selection` is a `Vec`** `view.rs:80-140` | Select All, large ranges; per cell, per frame, per menu | `Selection { set: RowSet (bitmap or ranges), order: small Vec for hand picks, active, generation: u64 }`; `contains` O(1); every cache keyed on `(selection.generation, revision)`; whole-view selection symbolic; range and day selection by position, not JSON ids |
| 10 | **Absolute f32 layout** grid `layout()`, filmstrip 157 | >70k in filmstrip, >200k in grid; O(N) on each resize or zoom step | Fix E: sectioned layout with f64 offsets, estimated heights, lazily justified sections, own scroll position `(section, offset)`; filmstrip becomes an index window centred on the active photo |
| 11 | **Cull and step do linear searches and hash the whole view** `selection.rs:207-250` | each cull key | Reuse `look_ahead`'s near-hit search in `Session`; compute the successor from the position **before** the edit and walk outward until a photo still shown is found; no HashSet |
| 12 | **Menu bar rebuilt every frame** `menubar.rs:1194` | every frame, with O(selection) enablement | Cache by `(revision, selection.generation, view, keymap, language, undo depth, ...)` or refresh at most when an input event, command or revision change happened; make `selection_deleted` read the source kind plus the first photo |
| 13 | **Smart album recounts**: S x N interpreted rules, catalog cloned on UI thread | broad op, >256 edits, each minute for clocked rules | Compile to typed predicates over columns; evaluate in parallel chunks; keep a bitmap per album; count = popcount; snapshot by `Arc` columns instead of a map clone. With fix A most recounts disappear |
| 14 | **`filter_values`** `caches.rs:826` | first filter bar or info panel show, any keyword, gear or presence change | Interned gear table (`GearId -> name`, count) kept by ops; distinct lists are the table's live entries |
| 15 | **Whole-library passes for small questions**: Recently Added (`view.rs:55`), `folder_holds_photos` 3387, folder click double query, `burst(group)`, `next_burst_id`, Bursts panel (not virtualized), `catalog.query` paging | clicks and burst edits | Import-session index with its date; use `index.folders` for folder sources and existence; burst to members index kept by `SetAnalysis`; cache the last query result for paging by (revision, filter, sort) |

Next in line: the rule set tested before cheaper fields in `matches_in`; Debug strings as view keys (hash a typed key once when the state changes); sidebar sections computed while collapsed; album context menu count per frame (`left/albums.rs:452`); `Arc::make_mut` photo copies while a recount clone lives; `library.select` journaling large id lists (`lib.rs:1280`, up to 10,000 journal entries kept).

---

## 6. Fix designs

### Fix A: stop broad ops from invalidating photo tallies (small, do first)

```rust
// catalog/src/lib.rs
/// Aspects of photos changed since `revision`; ops that touch no photo (album, stack, label name) aside.
pub fn photo_aspects_since(&self, revision: u64) -> Option<Aspects> {
    if !self.remembers_photos(revision) { return None; }
    // same fold as aspects_since, plus KEYWORD_LIST, plus a new FOLDER_RECORD marker
}
```

- Use it in `still_right` (`caches.rs:465`) and in `apply`'s `keywords_changed` test (984).
- **Trap:** `folder_tree` reads `folder_records` for the folder label, so `SetFolderRecord` must still invalidate it. Handle it as `keyword_list` is handled: a `folder_records: u64` marker revision that adds a new `Aspects::FOLDER_RECORD` bit, and add that bit to `READS_FILE`'s user `folder_tree` only.
- `person_names`, `date_groups`, `counts`, `filter_values`, `keyword_tree` and the timeline read no album or stack. I checked their inputs in the code; add a test per tally that compares against a fresh computation after each broad op kind.
- The partial-failure path (lib.rs:978-985, `CatalogError::PartlyApplied`) relies on `broad = made` to say "anything may have changed". A query that ignores `broad` would lose that, so also set `changes.floor = made` there (conservative; `photos_changed_since` ignores `broad` today, so check whether it already has this gap).
- `Aspects` is a `u16` with 12 bits used. `STACK`, `ALBUM`, `FOLDER_RECORD` leave one spare; widen to `u32` now.
- Second step, for the view itself: `AddStack/RemoveStack/SetStack` call `touch(member)` for old and new members with `Aspects::STACK`; `follow` ignores that aspect unless the filter has a `stacked` rule; only `arrange_stacks` output changes.
- Album ops: keep `albums_changed: VecDeque<(u64, AlbumId, AlbumChange)>`. A view depends on an album only if it is the source or `Filter::albums_tested` names it.

### Fix B: know what a view reads

```rust
impl Filter { pub fn reads(&self, cat: &Catalog) -> Aspects }   // every set field + tokens + rules, recursive through albums
impl Sort   { pub fn reads(&self) -> Aspects }                  // CaptureDate -> CAPTURED | FILE (name tie break) ...
```

In `visible_unnarrowed`: key = typed `ViewKey` (source, filter hash, sort, browse, folder) without the revision. When only the revision moved, ask `photos_changed_since(base_rev, reads | PRESENCE)`; if empty, set `base_rev = revision` and return the same `Arc` and generation.
Then split what frontends key on: `list_gen` (which photos, in which order) and `cell_gen` (shape or stack changed). A crop changes only `cell_gen`; a rating changes neither. The slider drag costs nothing in the grid or filmstrip.
Risk: a missed `reads` bit shows a stale view. Guard with a randomized test: random ops, random filters, compare the followed list with `query` (upstream has the `never_follow` test switch at `lib.rs` for exactly this).

### Fix C: positional patches

`follow` returns `Patch` as well as the list. Consumers: stack arrange (only the touched stacks), date runs (adjust counts of the affected runs, split or merge at the edges), layout (re-justify only the affected section), look-ahead position. For lists above ~100k use a chunked list (`Vec<Arc<[PhotoId; 1024]>>`-style) so a patch copies one chunk, not 8 MB. The simpler first step is still flat but one pass: `retain` with binary search on `touched`, no SipHash; a memcpy of 8 MB is under 2 ms **[est]**.

### Fix D: columnar snapshot

A `Columns` table beside the map, dense by row, `PhotoId -> row` by `Vec` or a small hash, updated in `apply`:

```rust
pub struct Columns {
    pub id: Vec<PhotoId>,
    pub captured_ms: Vec<i64>,     // local civil time, i64::MIN = none
    pub captured_offset_min: Vec<i16>,
    pub imported_s: Vec<i64>, pub edited_s: Vec<i64>,
    pub name_rank: Vec<u32>,       // natural-sort rank, rebuilt lazily, gaps for inserts
    pub tags: Vec<u16>,            // rating 3b, flag 2b, label 3b, kind 2b, deleted, local, edited, virtual, gps
    pub folder: Vec<FolderId>, pub camera: Vec<GearId>, pub lens: Vec<GearId>,
    pub iso: Vec<u32>, pub aperture: Vec<f32>, pub shutter: Vec<f32>, pub focal: Vec<f32>,
    pub stack: Vec<u32>, pub burst: Vec<u32>, pub sharp: Vec<f32>,
}
```

About 80-100 bytes per photo, so 80-100 MB at 1M **[est]**. Filters become bitmap passes over one or two columns; sort by `(captured_ms, name_rank, id)` is an integer sort, or a walk of a kept permutation masked by the result bitmap (O(N) without a sort). Copy-on-write in `Arc` chunks so a worker takes a snapshot without the O(N) map clone.
Order must stay identical to `Sort::order`. **Trap:** it compares ISO strings, so `...:05.120` sorts by text and offsets such as `+02:00` are part of the comparison. Converting to integers changes the order in mixed-offset or partial-date (`2016`, `2016-05`) libraries. Decide deliberately (recommended: local civil time, then sub-second, then name), and test against the old order on plain timestamps.

### Fix E: sectioned layout

One section per date run, `Section { start, count, y: f64, height: f32, exact: bool, rows: Option<Arc<Rows>> }`. Estimated height from count and mean aspect; justify sections near the viewport; keep a scroll anchor (photo id plus pixel offset) so refining an estimate above the viewport moves nothing. Draw with coordinates relative to the viewport's top, never absolute. Needs its own scroll handling rather than `ScrollArea` with a 40M pt child; keep the scrollbar as a separate widget and make it the time scrubber (section 8). Cap: a section of more than ~5,000 photos (undated, or grouping off) is split into virtual sub-sections.

### Budgets to assert (1M photos, 200k in bursts, release build)

| Action | Target |
|---|---|
| Cull key to next photo's frame | < 16 ms of UI thread |
| Expand or collapse a burst | < 16 ms |
| Slider drag, grid and filmstrip share | 0 list rebuilds |
| Search keystroke | UI thread < 4 ms; first results < 150 ms |
| Source or sort change | UI thread < 8 ms; result < 200 ms, old list shown meanwhile |
| Resize or thumbnail zoom step | < 8 ms |
| Import batch, per frame | < 8 ms |
| Select All, then scroll | same frame time as without selection |

Assert counters (scans, list rebuilds, photos read) in ordinary tests, and times only in the ignored benches.

---

## 7. Surprises and traps for implementers

- `engine/src/scope.rs`, `smart.rs` and `library.rs` are not about views. They are measuring scopes, smart previews, and open/persist/lock.
- The struct comment on `GridCache` says an unchanged frame neither copies nor hashes ids. True, but *any* catalog change counts as changed.
- `Analysis.group` numbers are assigned by a scan (`next_burst_id`), and stacks are separate objects. `photo.analyze {stackGroups: true}` copies bursts into collapsed stacks; after that they can drift apart.
- Burst timing ignores fractions of a second: `iso_seconds` (`stacks.rs:311`) drops them although `captured` can hold `.SSS` (`craft-metadata` `DateTime::to_iso`). Frames inside one second are ordered by file name, which breaks at the 9999 to 0001 rollover and with two cameras.
- `library.sort {group}` alone is a new view key, so changing the grouping re-sorts the library.
- `hold_view` forces `source_total` to a full count per edit.
- Undo and redo of a batch over 256 photos are full requeries.
- Smart albums exclude deleted photos and loops hold nothing (`smart_album_has`, 704). Keep both rules in compiled predicates.
- `with_collapsed_stacks` widens selections: commands on a collapsed burst hit hidden members. For culling this is a safety matter: the user contract says the stack is committed explicitly.

---

## 8. Search, browse and counts: product gaps and proposals

### 8.1 Gaps versus the goal
- No OR, grouping or general negation in search; no date range, folder, album, place, title, extension, import, burst or AI terms.
- No parse feedback, completions, or removable tokens; no "save this search" from the text (there are filter presets and smart albums, each with its own form).
- No semantic (embedding) search. Similar-photo search exists: `library.findSimilar {id?, similarity?, filter?}`.
- No undecided state and no run or burst navigation: `library.next` is plain +1.
- Counts are photos only. A burst archive needs "1,204 frames in 212 bursts".
- No jump to date and no density scrubber beside the grid; the timeline is a filter bar page.
- No grouping by burst, folder, import session or camera; `GroupBy` is Auto, None, Day, Month, Year.
- Rules cannot see machine-label provenance, so a tentative AI label could drive a smart album and then a bulk action.

### 8.2 One predicate type for everything

Port the idea of Teststrip's `Sources/TeststripCore/Search/SetQuery.swift` (one `Predicate` enum shared by search, saved sets and chips) and `Sources/TeststripApp/LibrarySearchIntent.swift` (parser returns residual text, predicates, chips and name parts for auto-naming). Apache-2.0.

```rust
pub enum Pred {
    And(Vec<Pred>), Or(Vec<Pred>), Not(Box<Pred>),
    Rating(NumOp, u8), Flag(FlagSet), Label(LabelSet), Kind(KindSet),
    Captured(Range<CivilMs>), Imported(ImportRef), Folder(FolderId, Subtree), Album(AlbumId),
    Camera(GearSet), Lens(GearSet), Iso(NumRange), Aperture(NumRange), Shutter(NumRange), Focal(NumRange),
    Keyword(KeywordRef), Person(PersonRef), Place(PlaceRef), GeoBox(Bounds), Text(TextQuery),
    Burst(BurstPred),            // size, position, picked count, undecided
    Quality(QualityPred),        // sharpness, eyes, exposure; carries source model
    Ai { label: LabelId, min_confidence: f32, provenance: Provenance },
    Similar { to: PhotoId, min: f32 }, Ids(Arc<RowSet>),
}
```

`Filter` and `RuleSet` both lower to `Pred`; `Pred` compiles to a column plan (cheapest and most selective first) and reports `reads()`. Keep `Filter` and `RuleSet` as the stored formats so libraries and commands stay compatible.
Destructive commands should refuse, or require an explicit confirmation listing the photos, when the source `Pred` contains an `Ai` term with provenance "suggested".

### 8.3 Grammar proposal (superset of today's)

- `a b` AND; `a OR b`, `a | b`; `( )`; `-term` and `NOT term` for any term; quotes as now.
- Ranges: `iso:800..3200`, `date:2016-05..2016-08`, `date:2016`, `date:last-30d`, `from:` `to:`, `rating:3+`.
- Lists: `camera:sony,canon`.
- New fields: `folder: path: album: in: title: caption: city: country: place: ext: import: session: burst: (size) stack: undecided: decided: sharp: eyes: faces: has:gps|faces|edits|sidecar like:<id> near:<place>`.
- Bare words `picks`, `rejects`, `unrated`, as in Teststrip.
- An unknown field gives an inline message with the closest known field, and a one-click "search as text". It never silently becomes text.
- Completions come from the interned gear, keyword, person, folder and album tables, with counts.
- Free text goes to a ranked group "Looks like ..." when embeddings exist, kept visually apart from exact matches.
- Teststrip's optional natural-language step (`AutopilotQueryTranslator.swift`) only writes this same syntax; the deterministic parser stays the sole executor. Same rule here.

### 8.4 Browsing a million photos
- Time rail at the right edge replacing the scrollbar: year and month labels, density by photo count, tinted by undecided share; hover shows the date, drag scrubs using cached micro-thumbnails. Data: per-day counters from fix for hot spot 7.
- Zoom levels: year, month, day, photo. Year and month show representative tiles instead of 40k-row grids.
- Bursts as one cell with a count badge, decided state and "best guess" mark; hover-scrub through frames; expand in place without a broad op (fix A).
- Header line per day: "212 bursts, 1,204 frames, 37 undecided", with "Cull this day" (starts a run, per the tutorial contract).
- Counter in the cull stage: "47 of 211, stack 12 of 63, frame 3 of 17".

---

## 9. Order of work

1. **Fix A** (tallies and keyword index), reuse `binary_search` in `follow`, reorder `matches_in`, `row_distance`/`step`/`cull` with the near-hit search, `selection_deleted` shortcut, Home/End without copying. Small, local, low risk; each with a counter test.
2. **Fix B** (`reads`), stack aspect, `arrange_stacks` and `date_runs_of` on `stack_id_of`, library counters, followed `source_total`.
3. **Selection** with generation and bitmap; menu bar cache.
4. **Fix E** layout and filmstrip window. Independent of the above; needed before any real 1M use.
5. **Fix D** columns, worker queries with cancellation, search debounce; counters for days, folders, gear.
6. `Pred` with grammar, completions, compiled smart albums, burst and AI fields.
7. Time rail, burst cells, day headers.

Steps 1-4 make culling and scrolling usable at 1M without a storage change. Do 1-3 before building the new cull stage, because the stage issues exactly these ops at key-repeat speed.

---

## 10. Not verified
- All **[est]** times. No timing was run by this agent.
- Real frame cost of the menu bar rebuild (only its complexity was read).
- Whether egui's own `ScrollArea` clamps or misbehaves earlier than the f32 spacing suggests at 40M pt.
- That `photo_aspects_since` is safe for every tally under every broad op: inputs were read, no test was written.
- Behaviour with several windows or the web build.
- Line numbers written with `~` are approximate; the others were read at HEAD `a85e76c7e`.
