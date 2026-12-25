# store: built

Catalog storage is finished on `wip/store`: 6 commits on 5a0d6435a, tree clean. All targets are met, except that opening passes 4 s when the machine is saturated.

**1M photos** (`archive_bench <dir> 1000000 own-wb`; `own-wb` is a new, harder option that the baseline lacks)

| | before | now |
|---|---|---|
| open | 20.4 s | 3.5–4.3 s at load 6–9; 4.8–6.9 s at load 19 (4 cores) |
| snapshot after a 300-photo cull | not measured | 5–7 ms blocking, 96–130 ms total |
| background snapshot | 101 ms blocking, 9.7 s total | 6–7 ms, 160–194 ms |
| disk per photo | 3,494 B | 73 B (76 with earlier states) |
| peak above the opened catalog | not measured | 6–15 MB |
| first full snapshot | 9.5 s | 8.4 s (13.0 s at load 16–19) |

The final format's full run was OOM-killed at its last step (`open_point`). It was at 4.8 GB in memory shared with other agents. The only `open_point` time, 3.2 s, is from the earlier layout.

**Checks**
- **Catalog:** suite 603 passed. `tests_crash` stops at every write, rename, sync and delete during snapshot, upgrade and restore.
- **Engine:** `--lib` 3,984 passed, `--test it` 6 passed.
- **Compile and lint:** clippy `-D warnings` is clean on both crates. Both compile for wasm32. ui-egui, mcp and the apps compile with tests.
- **Not run:** ui-egui, mcp, CLI and web tests; `cargo xtask`.

**API**
- **Engine:** `Session::start_opening(dir, seed_demo) -> LibraryOpening` (`progress()`, `is_ready()`), then `Session::finish_opening(opening)`. `LoadProgress` has `loaded()`, `total()` (`None` while reading an old one-file library) and `upgrading()`.
- **Points:** `Journal::points`, `open_point`, `restore`, and `open_at_point` for a library that won't open.
- **Damage:** `CatalogError::Damaged(Box<Damaged{file, photos, why, points}>)`; nothing is written.
- **Albums:** `Op::ChangeAlbumPhotos`, built with `Album::add_op` / `remove_op`. The engine's add/remove, quick/target album, duplicate and Lightroom reimport code uses them.
- **`Store`:** new methods, all with defaults. `SnapshotPolicy` gains `inline_settings`; `log_cap_bytes` is now 64 MB (was 256).

**Format** (all 1001; described in `docs/catalog-persistence.md`)
- `catalog.snap` is the manifest. `catalog.segments/` holds `000012-<seq>.seg`, `tables-`, `point-` and `kept-` files.
- The folder isn't `segments/` because LightCraft reserves that name, and an interrupted upgrade must stay openable there.
- Libraries with up to 2,000 settings, and stores without folders, stay one file.
- A log record holds each settings value once.

**Unfinished or worth knowing**
- No engine command lists or restores points yet. The simplest route is `Journal::restore`, then reopen the library.
- `finish_opening` still runs `adopt` (view queries) on the calling thread. I haven't timed that at 1M.
- A new `Catalog` field must be listed in `segments::tables_of`; the compiler reminds you.

**For the merge**
- **`catalog/src/lib.rs`:** about 40 lines changed; expect small conflicts with the query work.
- **Other files outside my part:**
  - Catalog: `Cargo.toml` (adds flate2 with zlib-rs, drops unused miniz_oxide), `Cargo.lock`, `fault.rs`, `safe_file.rs`, `local.rs`, new `album_photos.rs`
  - Engine: `lib.rs`, new `opening.rs`, `cmd/convert.rs`, `cmd/library/{selection,specs}.rs`, `lightroom_catalog.rs`
  - Docs: `design.md` (4.4)
- **Upstream tests changed on purpose:**
  - `log_records_keep_their_grids_inline` is now `a_log_record_holds_each_of_its_grids_once`.
  - `op_variants_are_versioned` lists the new op.
  - One policy literal in engine `tests/persist.rs` gained `..Default::default()`.
