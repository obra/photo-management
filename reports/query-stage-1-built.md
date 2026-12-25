# query: stage 1 built

**Catalog queries, stage 1: done on `wip/query` (6 commits, tree clean).** The catalog meets every target, except that the first query after opening also builds the columns. The engine does not use `Listing` yet, so the app doesn't have the fast key press.

**Measured at 1M photos** (release, `archive_bench <dir> 1000000 queries`, machine load about 13; ms, baseline → now)

| Operation | Baseline | Now |
|---|---|---|
| Build columns, once | – | 432 |
| All by date, first / again | 1017 | 33 / 4.4 |
| By file name, first | 2527 | 95 |
| By rating, first | 3605 | 32 (about 120 if the name order isn't kept; estimate) |
| Picks / year | 148 / 307 | 5 / 7 |
| Text, cold | 735 | 27 |
| Date groups / date runs / folder tree | 361 / 365 / 352 | 8 / 10 / 33 |
| Key press: list, stacks, tallies | 319 | 0.7; 2.3 if the photo leaves the list; 3.0 if it moves |
| Open or close a stack | – | 0.7 |

Columns add about 80 MB. The first query after opening pays the 432 ms unless a worker calls `Catalog::warm()`.

**API**
- **`Listing::of(cat, filter, sort, stacked)`:** `.refresh(cat, within)` returns `Refreshed::{Same, Patched(ListPatch), Anew}`. `ListPatch.removed` holds old places, `.inserted` new ones. Don't hold a clone of `photos()` across a refresh, or it copies the list.
- **Reads:** `Filter::reads(cat)`, `Sort::reads()`, `Filter::depends_on_clock(cat)`.
- **Changes:** use `Catalog::photos_to_ask_since(rev, reads)` to follow lists. `photos_changed_since` does not report smart-album rule or synonym changes. `follow_patch` is new; `follow` keeps its signature.
- **Counts:** `library_counts()`, `gear_counts()`.
- **Sort order:** photos of one capture time go by name, import, id; undated photos sort by name.

**Left for later**
- **Engine:** it still uses `follow` + `arrange_stacks`, about 24 ms per key press with stacks. Adopting `Listing` gives the numbers above.
- **Not incremental:** date runs, date groups, folder tree and keyword index are recounted whole (8–33 ms) when what they read changes. `Refreshed::Same` doesn't mean date headers are unchanged: a date edit can leave the order as it was.
- **String interning:** skipped. `Meta`'s public `String` fields have about 130 assignments outside the catalog.
- **Commits:** steps 2 and 4 share one commit.

**Checks**
- **Catalog:** all tests pass (602 unit), clippy clean, wasm32 check passes. Random tests compare queries, counts and lists with asking every photo, over random edits.
- **Engine:** whole suite passes (3982 unit), clippy clean.
- **ui-egui:** only tests matching `cache missing_count grid sidebar` ran (296 pass). Library clippy is clean. `--all-targets` clippy fails with 20 `drop_non_drop` errors in five test files I didn't touch.

**Files outside my list:** `catalog/src/rules.rs` (two date helpers), `ui-egui/src/caches.rs` (uses `photo_aspects_since`), `engine/src/tests/view_follow.rs`.

**Upstream tests changed on purpose**
- **`tests.rs`, stack and album ops now name their photos:**
  - `photos_changed_since_names_the_photos_whose_read_aspects_changed`
  - `photo_ops_record_touched_ids_and_changed_aspects`
  - `history_handles_loaded_revisions_failed_batches_and_retention`
- **`tests.rs`, new sort order or key:**
  - `undated_photos_group_under_unknown_date_and_sort_together`
  - `cmp_name_is_a_total_order` (its `NameKey` comparison moved to the column tests)
- **`tests_search_text.rs`:** adapted because columns replaced the per-photo text cache; `a_clone_builds_its_own` became `a_clone_keeps_its_own`.
- **`view_follow.rs`:** two tests now expect album additions to be followed, and rule changes to ask every photo.
