# query: where it stopped

An audit of the branch `paused/query`, made on 25 December 2026 without changing it.

This part makes the photo catalog (Rust crate lightcraft-catalog) answer lists, searches and counts quickly for a million photos. It keeps the often-read facts of every photo in compact in-memory columns.
Stage 1 is finished and committed: the columns, change tracking, and lists that follow an edit as a small patch.
Stage 2 is written, wired into the catalog crate and tested, but it was stopped before it was formatted, linted, committed, measured or reviewed. It covers stops (bursts and stacks) kept up to date, a raw and its camera JPEG as one photo, a search language, and counts for the source line and calendar. It is uncommitted in the worktree and stored as one "Paused" commit on the pushed branch paused/query; I checked that the two are identical.
All of stage 2 compiles, the engine compiles, and the engine's whole unit suite passes with it. Clippy (one error) and formatting fail, and one random test fails now and then because of a mistake in the test itself.
Nothing outside the catalog uses the new work yet: there are no commands, no interface, no user documentation, and the engine does not know about raw+JPEG pairs. Pairing is on by default, so merging this alone changes what the app shows without handling the hidden JPEGs.
It merges into the current main line without conflicts and compiles there with the newer cull crate. It conflicts in three files with the paused storage branch (paused/store).

## Done

- STAGE 1 (committed on wip/query, tree was clean, author's report in the journal):
- Ops on stacks, albums and label names no longer invalidate photo tallies; Aspects has STACK, ALBUM and FOLDER_RECORD; photo_aspects_since; stack and album ops name their members - crates/catalog/src/lib.rs, tested in tests_changes.rs
- Columns of the hot facts, used by filters, sorts and counts, checked against asking every photo over random libraries, filters and ops - crates/catalog/src/columns.rs, columns/{count,order,sift,tests}.rs
- Sort order changed on purpose: capture time, natural file name, imported, id - crates/catalog/src/columns/order.rs, tests.rs
- Filter::reads, Sort::reads, photos_changed_since, photos_to_ask_since, ListPatch and Listing::refresh - crates/catalog/src/listing.rs, tests_listing.rs
- Stack arranging, date runs, date groups, folder tree and gear counts from columns - stacks.rs, dates.rs, folders.rs, columns/count.rs. Date runs, groups, folder tree and keyword index are recounted whole (8 to 33 ms at 1M), not incrementally
- Stage 1 targets were met at 1M photos, as measured by its author, not by me (logs/query-bench.log): all by date 33 ms first and 4.4 ms again, picks 5 ms, year 7 ms, text 27 ms, key press 0.7 to 3.0 ms, open or close a stack 0.7 ms. The column build of 432 ms is extra on the first query
- STAGE 2 (uncommitted in the worktree, identical to paused/query). Every piece below compiles, is declared in crates/catalog/src/lib.rs, is called by the catalog's own queries and counts, and has tests:
- Stops: Catalog::stops, stops_generation, stop_of, set_look_hashes, add_look_hashes, kept up incrementally with Stops::replace - crates/catalog/src/stops.rs. tests_stops.rs compares with a fresh split over random ops and changing hashes
- Library settings: pairs on or off, and stack_gap_ms (at most 60 s), changed by Op::SetLibrarySettings with undo, saved in the catalog, format 1001 - crates/catalog/src/settings.rs, lib.rs, tests_format_version.rs
- Raw+JPEG/HEIF pairs: companion_of, companions, shown_for, shown_photos, pairs_that_differ, kept up incrementally on add, remove, move, rename and settings change. Same folder and stem in any case; capture time, camera and frame shape must agree when known; several raws of one stem pair nothing; TIFFs never pair - crates/catalog/src/pairs.rs, columns/facts.rs, tests_pairs.rs
- Companions are left out of queries, album counts, library, gear and keyword counts, keyword suggestions, burst index and automatic stacking; file questions (JPEG, extension, name, format) also look at the companion - columns/sift.rs, columns/count.rs, query.rs, rules.rs, keywords.rs, bursts.rs, stacks.rs
- Search language: AND, OR and |, NOT and -, parentheses (at most 32 deep), quotes, lists, ranges, 3+, comparisons, dates and last:30d, and every field named in the task - crates/catalog/src/search/{mod,parse,terms,values}.rs, lowered to columns in columns/sift.rs. Tests in search/tests.rs include 'a search from before finds the same' and hostile texts
- Unknown field is an error with the closest known field as data (What::UnknownField), also BadValue and NoValue; a search with a problem finds nothing - search/mod.rs, search/terms.rs
- Parse result for an interface: tokens with byte spans and meanings, problems, an English description of the whole - search/describe.rs (Catalog::read_search)
- Completions with counts for a partial word - search/complete.rs (Catalog::complete_search)
- Tallies for a source line (photos, stacks, picked, rejected, undecided, hidden) and a per-day calendar with undecided - crates/catalog/src/tallies.rs, checked against recounts in tests_stops.rs
- Lists and album counts notice what changes outside a photo (stop sizes, last import, album names) - listing.rs (Outside), tally.rs
- archive_bench extended with stops, pairs, compound searches, completions, tallies and calendar - crates/catalog/examples/archive_bench.rs. It compiles, but has never been run
- Works with the changed cull crate (Rules::max_at_once, Row::hidden, Commit::exposures, bracket rules): in a scratch merge with claude/lucid-cray-w0bqot at 33de51829 the merge was clean, catalog (all targets) and engine lib compiled, and the stops tests passed. The catalog code only uses Rules with ..Default, Shot, Hint, split, replace and looks_alike

## Not done

- Stage 2 has no commits of its own on wip/query. The author's 'Know stops and raw+JPEG pairs' commit command hung in the formatter's build queue and never ran; the only copy in git is the snapshot commit 07e7d95b5 on paused/query
- No stage 2 numbers exist. The targets (stop index for 1M photos under 700 ms, one edit under 1 ms, compound search, calendar, extra memory) are unproven. I queued the benchmark but cancelled it after about 40 minutes without a build slot
- 'One predicate type' is only partly done: search text has one (search::Node and Term), but Filter and RuleSet are still separate evaluators beside it in columns/sift.rs. They are not lowered to a common predicate as section 8.2 of the notes proposes
- The review step planned for this part (independent oracles, ops batches over 8192, 9999 to 0001 rollover, 300 photos with one timestamp, undo of every op, profiling at 1M) never started
- Engine half of design 4.2 is absent (no companion call exists outside crates/catalog): flags, ratings and labels set on the raw are not set on its JPEG, moves, renames, deletes and cleanup do not carry both, and pairs_that_differ is shown nowhere
- No commands and no interface for any of it: stops, tallies, calendar, read_search, complete_search, SetLibrarySettings (the pairs switch and stack gap), Listing. The engine still uses Catalog::follow plus arrange_stacks (about 24 ms per key press at 1M by the stage 1 author's figure), and nothing calls Catalog::warm() in the background
- Descriptions and problem messages are built as English strings inside the catalog crate and do not go through the translation system. Only the Problem data is structured
- Documentation not updated: docs/design.md (search language, LibrarySettings, Listing, tallies, look-hash calls), the `text` help of library.filter in crates/engine/src/cmd/library/specs.rs, docs/user/guides/cull-photos.md, and the format 1001 row in crates/catalog/src/journal.rs (SetLibrarySettings and Catalog.settings are not listed)
- Stage 1 string interning was skipped on purpose (about 130 public String assignments outside the catalog)

## Open defects and doubts

- Clippy fails with -D warnings: crates/catalog/src/columns.rs:1068, question_mark lint (`let Some(columns) = self.columns.get_mut() else { return None };`). It was the only error, but it stopped the run before the test and example targets were fully linted
- cargo fmt --check fails in several catalog files (columns.rs, columns/sift.rs, columns/tests.rs, tests_stops.rs and others)
- Random test failure, a mistake in the test and not in the pairing: columns::tests::a_query_is_what_every_photo_asked_gives fails when a raw or JPEG has the capture time "0000". time_parts in crates/catalog/src/tests_pairs.rs reads it as the year 0, while the columns (time_key) treat it as no time, so the test expects no pair. Reproduced with Dice seed 7079831807524214774. It showed in my run on the merged tree, but the pairing code and tests are the same on the branch, so CI would go red now and then
- Pairing is on by default while the engine does not know about it. If merged alone: rejecting or deleting a raw leaves its JPEG undecided or makes it appear as a photo of its own, renaming the raw brings the JPEG back into view, and about 60 places in the engine that walk catalog.photos() (missing files, faces, similar, focus scan, sidecars) still count companions. Read from the code, not tried in the app; no engine test covers pairs
- A misspelt field (camra:d850) now silently shows an empty grid in the app. The topbar runs library.filter and nobody shows the problem, which breaks the rule against silent failure until read_search is wired up
- Some old searches change meaning: a word starting with '-' negates, picks/rejects/undecided/edited/unedited/unrated are marks and not text, capital OR/AND/NOT join, and an unknown word before a colon (keywords:birds) is an error where it used to be text. The author documents most of this in search/mod.rs and changed one query in tests_search_text.rs (title:trip to a quoted form) for it
- Conflicts with paused/store in crates/catalog/src/lib.rs, tests_format_version.rs and examples/archive_bench.rs. Beyond the text, both add ops under format 1001 (ChangeAlbumPhotos there, SetLibrarySettings here), so exhaustive matches on both sides need new arms, and the segment manifest in store's segments.rs copies Catalog fields one by one, so it must also save `settings` or the library's choice is lost
- Doubt: Filter::matches now calls companion_of, which builds all columns if they do not exist yet (432 ms at 1M in stage 1, more now with extra columns and the pairing). Anyone who asks one photo first on the interface thread pays that
- Doubt: complete_search goes through the library several times per keystroke for names and counts; its cost at 1M is unknown
- Doubt: AlbumTally::update gives up and recounts every album whenever the stops change, if any smart album asks for burst:
- Broken documentation link in crates/catalog/src/search/terms.rs:450 to Term::reads_the_library, which was deleted
- Left by stage 1's author: ui-egui clippy with --all-targets fails with 20 drop_non_drop errors in five test files this part did not touch (author's claim, not rechecked)

## What to do next

1. Start from paused/query (or the worktree wt/query, which is identical). Fix clippy at crates/catalog/src/columns.rs:1068 with `self.columns.get_mut()?`, run cargo fmt on the catalog, and fix the doc link at search/terms.rs:450
2. Fix the test: make time_parts in crates/catalog/src/tests_pairs.rs treat a year 0 with nothing after it as no time, as time_key does, and confirm with Dice seed 7079831807524214774. Then run the catalog suite several times and clippy with --all-targets again
3. Commit stage 2 in reviewable pieces: columns/facts and settings, pairs, stops, search, tallies, bench. Then merge the current main line (clean today) and rerun the catalog and engine tests
4. Decide how pairing lands. Either make LibrarySettings::pairs default to false until the engine handles companions, or do the engine work in the same change: copy flag, rating and label to companions in one undo step, carry them in delete, restore, rename, move and cleanup, and go through the engine's catalog.photos() loops, using shown_photos where people see a count
5. Run archive_bench at 1,000,000 photos on a quiet machine and compare with the targets: stops_first under 700 ms, stops_after_* under 1 ms, query_compound, tallies, calendar, complete_search_*, and memory. Record the numbers and fix what misses
6. Wire search into the engine and interface: a command that returns Reading and Completion, the topbar showing the problem and description, then help for library.filter text. Do this together with the merge, because an unknown field now finds nothing without saying so
7. Add a command for SetLibrarySettings (pairs switch, stack gap), and commands for tallies, calendar and stops, which the Cull view, source line and backlog need
8. Move the engine and interface from follow plus arrange_stacks to Listing, and call Catalog::warm() from a worker after opening a library
9. Merge with paused/store by hand: keep both ops under format 1001, add ChangeAlbumPhotos to this branch's exhaustive matches and SetLibrarySettings to store's (segments.rs, about line 553), save Catalog.settings in the segment manifest (segments.rs, about line 667), and test that settings survive close and reopen
10. Do the review the plan asked for: the 'review' text of the query entry in wave1.js, with oracles written by someone other than the author
11. Update docs/design.md, the format table in journal.rs and the user guide, and decide how the English descriptions are translated

## Checks

- passed: `cq check --locked -p lightcraft-catalog --all-targets (worktree as it stands)`: Compiles in 19 s, no warnings, including tests and the archive_bench example
- passed: `cq test --locked -p lightcraft-catalog (worktree as it stands)`: 618 unit tests passed, 0 failed, 3 ignored; path_fold_heap 1 passed. One random test can fail on other seeds, see the defects
- **NOT PASSED**: `cq clippy --locked -p lightcraft-catalog --all-targets -- -D warnings`: Fails: 1 error, question_mark at crates/catalog/src/columns.rs:1068
- **NOT PASSED**: `cq fmt -p lightcraft-catalog -p lightcraft-engine -- --check`: Fails: formatting differences in several catalog files
- passed: `cq check --locked -p lightcraft-engine --all-targets (worktree as it stands)`: Compiles in 1 min 25 s. One warning, about CJK fonts not being embedded, which has nothing to do with this part
- passed: `cq test --locked -p lightcraft-engine --lib (worktree as it stands)`: 3982 passed, 0 failed, 11 ignored in 287 s. First engine run with stage 2; no engine test exercises pairs
- passed: `cq check --locked -p lightcraft-catalog --target wasm32-unknown-unknown`: Compiles
- passed: `git merge-tree of paused/query with claude/lucid-cray-w0bqot, and with paused/ingest, paused/brand and paused/reads`: No conflicts with any of the four
- **NOT PASSED**: `git merge-tree of paused/query with paused/store`: 3 files conflict: crates/catalog/examples/archive_bench.rs, crates/catalog/src/lib.rs, crates/catalog/src/tests_format_version.rs
- passed: `Scratch merge with the main line's current cull crate: cq check -p lightcraft-catalog --all-targets, and cq check -p lightcraft-engine (lib only)`: Both compile without changes
- **NOT PASSED**: `Same scratch merge: cq test --locked -p lightcraft-catalog --lib`: 617 passed, 1 failed, 3 ignored: a_query_is_what_every_photo_asked_gives, in the pairs comparison with capture time "0000". A mistake in the test, not caused by the cull changes; all stops tests passed
- **NOT PASSED**: `archive_bench 1000000 queries (release) with the stage 2 measurements`: Not run: no build slot in about 40 minutes, so I cancelled it. The author never ran it either
- **NOT PASSED**: `Any check of lightcraft-ui-egui, lightcraft-mcp or the apps against stage 2`: Not run, by me or by the author

## API

```
Crate lightcraft_catalog.

Stage 1 (committed):
Listing::of(&Catalog, Filter, Sort, stacked: bool) -> Listing
Listing::{photos, found}(&self) -> &Arc<Vec<PhotoId>>; revision(&self) -> u64
Listing::refresh(&mut self, &Catalog, within: Option<&Filter>) -> Refreshed::{Same, Patched(ListPatch), Anew}
ListPatch { removed, inserted }; apply(&self, &mut Vec<PhotoId>)
Filter::reads(&self, &Catalog) -> Aspects; Sort::reads(&self) -> Aspects; Filter::depends_on_clock(&self, &Catalog) -> bool
Catalog::photos_to_ask_since(rev, Aspects) -> Option<Vec<PhotoId>>; photos_changed_since(rev, Aspects) -> Option<Vec<PhotoId>>; photo_aspects_since(rev)
Catalog::{follow, follow_patch}(was, touched, &Filter, &Sort, within)
Catalog::library_counts() -> LibraryCounts; gear_counts() -> GearCounts; warm()

Stage 2 (uncommitted / paused/query):
Catalog::stops() -> Arc<lightcraft_cull::stops::Stops>; stops_generation() -> u64; stop_of(PhotoId) -> Option<usize>
Catalog::set_look_hashes(&self, Arc<HashMap<PhotoId, u64>>); add_look_hashes(&self, &[(PhotoId, u64)])
Catalog::companion_of(PhotoId) -> Option<PhotoId> (JPEG to its raw); companions(PhotoId) -> &[PhotoId]; shown_for(PhotoId) -> PhotoId; shown_photos() -> iterator; pairs_that_differ() -> Vec<(raw, companion)>
Catalog::settings() -> &LibrarySettings { pairs: bool, stack_gap_ms: u32 }; Op::SetLibrarySettings { settings }
Catalog::read_search(&str) -> search::Reading { tokens: Vec<Token>, problems: Vec<Problem>, description: String }
search::Token { start, end, kind: TokenKind, negated, means }; search::Problem { start, end, what: What::{UnknownField { name, closest }, BadValue { field, value, expected }, NoValue { field, expected }} }
Catalog::complete_search(&str, cursor: usize, most: usize) -> Vec<search::Completion { start, end, insert, label, field, count }>
Catalog::tallies(source: &Filter, shown: &Filter) -> tallies::Tallies { photos, stacks, picked, rejected, undecided, hidden }
Catalog::calendar(&Filter) -> Vec<tallies::DayTally { day: Option<NaiveDate>, photos, undecided }>
Filter::text takes the search language, for example: (picks OR rating:4+) date:2009..2016 camera:nikon,canon iso:400..1600 -keyword:places burst:10+ has:gps last:30d

Bench: cargo run --release -p lightcraft-catalog --example archive_bench -- <empty folder> 1000000 queries
```

## Files

- worktree query - worktree of wip/query with stage 2 uncommitted; identical to paused/query (07e7d95b5)
- crates/catalog/src/columns.rs - the columns, their upkeep per op, what is kept from them (stage 1, extended by stage 2)
- crates/catalog/src/columns/sift.rs - filters, rules and searches as steps over columns
- crates/catalog/src/columns/order.rs - sort orders and how they are patched
- crates/catalog/src/columns/count.rs - library, gear and last-import counts
- crates/catalog/src/columns/facts.rs - numeric facts and camera identity (new, stage 2)
- crates/catalog/src/columns/tests.rs - random libraries, filters and ops, the main comparison with asking every photo
- crates/catalog/src/listing.rs - Listing, ListPatch, what a filter reads
- crates/catalog/src/pairs.rs - raw+JPEG pairs (new, stage 2)
- crates/catalog/src/stops.rs - the stop index (new, stage 2)
- crates/catalog/src/settings.rs - library settings (new, stage 2)
- crates/catalog/src/tallies.rs - source line counts and calendar (new, stage 2)
- crates/catalog/src/search/ - mod.rs (public types, syntax notes), parse.rs, terms.rs, values.rs, describe.rs, complete.rs, tests.rs (new, stage 2)
- crates/catalog/src/tests_pairs.rs - pair tests; time_parts holds the "0000" mistake
- crates/catalog/src/tests_stops.rs - stops, tallies and calendar tests
- crates/catalog/src/lib.rs - hooks, Op::SetLibrarySettings, change tracking; the main conflict with paused/store
- crates/catalog/src/query.rs - Filter::matches and the old search code kept for tests
- crates/catalog/examples/archive_bench.rs - the 1M benchmark
- crates/engine/src/lib.rs - the only stage 2 edit in the engine, one match arm
- $WORK/wf/wave1.js - the task text for this part (entry 'query': build, deepen, review)
- research/queries-and-grid.md - designs and the grammar proposal (sections 6 to 8)
- $WORK/tmp/audit-query/ - logs of the checks in this report
