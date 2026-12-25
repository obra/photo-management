# Engine commands, undo, jobs, persistence, xtask gates (LightCraft fork)

Repo `obra/photo-management`, HEAD `a85e76c7e`. All paths relative to it. Source was read, never built: no cargo/test/clippy command was run, so
code skeletons below are **uncompiled**. Items marked (unverified) were not opened or not proven.

Contents: 1 TL;DR · 2 Command registry · 3 `execute` pipeline · 4 Undo · 5 View, selection and their costs · 6 Jobs/activity · 7 Events to UI ·
8 Persistence · 9 Catalog ops · 10 MCP / control / CLI · 11 UI registration (menus, keys, i18n) · 12 xtask gates and lints · 13 Tests ·
14 Recipe: new crate · 15 Recipe: `cull.*` commands · 16 Registration checklist · 17 Existing culling vs the goal · 18 Recommendations

---

## 1. TL;DR

- Everything is `Session::execute(id, &json)`. A command is a `CommandSpec` of fn pointers in a static `Vec`. Adding one = one `cmd!` entry in a
  module's `specs()`, and it appears at once in CLI, control channel, MCP (`cmd_<id with . -> _>`) and the shortcuts editor.
- One undo unit for N photos = **one** `s.commit(label, Op::Batch { ops })`. Bookkeeping by the machine = `s.apply_system(op)`: journaled, not undoable, redo kept.
- No event bus. The UI polls generations and `activity.list`; per-frame `*.pump` commands move worker results into the session.
- New crate = root `Cargo.toml` + `Cargo.lock` + `xtask/src/layers.rs` `TABLE` + two crate-root attributes + must compile on wasm32.
- **`cargo xtask ci --quick` as is runs the whole suite on this fork**: base `origin/main` is the bare "Initial commit" (`9bc34f7cf`), so every file counts
  as changed. Use `--base a85e76c7e`. And the wasm step fails here until `rustup target add wasm32-unknown-unknown`.
- Culling exists (`photo.analyze`, `photo.moveToBurst`, Window > Bursts) but is synchronous, whole-view, one-shot, and lets machine scores set
  Reject/Pick. There is no "run", no cursor, no resume, no stack commit.
- Scale traps on the culling path: any stack/album op is "broad" (full re-query + re-arrange of the view); `filter.only` is Debug-formatted into the view
  key on every `visible()`; `burst_index()` walks all photos; XMP auto-write is synchronous per photo; `op_photos` dedupes with `Vec::contains` (quadratic).

---

## 2. Command registry — `crates/engine/src/cmd.rs`

```rust
pub type Run     = fn(&mut Session, &Value) -> Result<Value>;                 // non-capturing closures coerce
pub type Enabled = fn(&Session) -> std::result::Result<(), String>;           // Err = reason shown
pub struct CommandSpec { pub id: &'static str, pub label: &'static str, pub menu: &'static [&'static str], pub shortcut: Option<&'static str>,
    pub params: &'static str, pub enabled: Enabled, pub run: Run, pub journal: bool, pub explicit_targets: bool, pub read_only: bool }
pub fn command_specs() -> &'static [CommandSpec];                // cmd.rs:178.., OnceLock<Vec>, v.extend(module::specs()) at 183-230
pub fn find_command(id: &str) -> Option<&'static CommandSpec>;   // cmd.rs:235, LINEAR scan over ~480 specs on every execute
```

Macro (cmd.rs:166-176), argument order fixed:

```rust
cmd!(      "id", "Label", ["Menu","Sub"], Some("Cmd+G"), "{params doc}", enabled_fn, run_fn)  // journal: true
cmd!(query "id", ...)   // journal: false                    -> MCP still says "destructive"
cmd!(read  "id", ...)   // journal: false, read_only: true   -> MCP readOnlyHint + idempotentHint
CommandSpec { explicit_targets: true, ..cmd!(...) }           // 39 uses: a call naming `ids`/`id` skips `enabled`; the command validates them itself
```

- `journal` here is the in-memory **command** journal (`Session.journal`, scripts/tests), capped at 10,000. The durable log is the **op** journal (section 8).
- `read_only` contract (doc at cmd.rs:86-90): no edit to catalog, settings, files or clipboard, and doesn't start/change a background task. A `*.pump` is `query`, not `read`.
- `params` is English prose, not a schema: `{ids?, rating: 0..5, advance?: bool} → {changed}`. `CommandSpec::info` appends ``(also `interaction?: number` …)``;
  a test requires `interaction?` in every command's params but `develop.beginInteraction` (tests/interaction.rs:78) — automatic, don't write it yourself.
- Predicates: `always, has_active, has_selection, has_library_selection, can_undo, can_redo, has_clipboard` (cmd.rs:131-162). **`enabled` runs for every
  spec, every frame** (`Session::commands()` lib.rs:1323 ← `menu_entries` ui-egui/src/menus.rs:112), so it must be O(1) (no `visible()`, no catalog scan).
- Param helpers (all `pub(crate)`, cmd.rs): `photo_ids(p, cmd) -> Result<Option<Vec<PhotoId>>>` 266, `photo_id(p, cmd) -> Result<Option<PhotoId>>` 281,
  `bad(cmd, msg) -> EngineError` 288, `f64_req` 291, `index_req` 296, `f64_or` 309, `str_param` 312, `bool_or` 315, `ok()` 318 (= `Ok(Value::Null)`),
  `enabled_unless_ids(s, p, id, enabled)` 255. Target rule: `s.targets(p)` (lib.rs:3476) = `ids`, else `id`, else the selection; malformed `ids` is an error,
  never "the selection" (tests/ids_params.rs).
- Command modules: `crates/engine/src/cmd/<x>.rs` with `pub fn specs() -> Vec<CommandSpec>`. Heavy logic sits in `crates/engine/src/<x>.rs`
  (pattern: `focus_scan.rs` + `cmd/focus.rs`).

`EngineError` (lib.rs:127-157): `UnknownCommand(id)`, `Disabled(id, why)`, `BadParams{cmd,msg}`, `Catalog`, `NotSaved(String)`, `LibraryInUse`,
`LightroomCatalog{..}`, `Cancelled`, `ModelMissing`, `Other(String)`.

---

## 3. `execute` pipeline — `crates/engine/src/lib.rs`

`execute` 1102 → `dispatch` 1111 → `run_command` 1214 → `start_waiting` 1189.

1. find spec; run `enabled` unless `explicit_targets && names_photos(id, params)`; `Null` params become `{}`; strip and check `interaction`.
2. `depth += 1`; run under `guard::catch` (a panic becomes `EngineError::Other`, not a crash).
3. Result decorations (`keptOwnProfile`, `autoWbKept`). At depth 0: if the active photo changed → `previous_active`, `auto_version(left)` (1724).
4. Command journal push. `skip_auto_write` consumed. If `xmp.auto_write`: `auto_write_sidecars_since(log_start)` (sidecar.rs:1978) writes **one
   sidecar per touched photo, synchronously, before the command returns**.
5. `reconcile_view()` 3129 (cheap). With a library open: `persist()`; if this command's own records can't be appended → `NotSaved` (change stays applied and queued).

Nested `s.execute(..)` inside a command is normal: journal/sidecar/persist happen once, for the outermost.
`execute_fn(id, f: impl FnOnce(&mut Session) -> Result<Value>)` 1210: same wrapper for a closure, not in the command journal. **This is how a UI task commits a worker's result.**

---

## 4. Undo

| API | Where | Use |
|---|---|---|
| `commit(&mut self, label: &str, op: Op) -> Result<()>` | lib.rs:1336 → `commit_op` 1380 | user edit; pushes `UndoEntry{label, op: inverse, ..}`, `commits += 1`, clears redo |
| `apply_system(&mut self, op: Op) -> Result<()>` | 1707 (`pub(crate)`) | machine bookkeeping: journaled, no undo step, redo kept |
| `commits() -> u64` 1747, `merge_undo(n, label)` 1759 | | fold n just-made steps into one (refuses with folder/trash/sort/preserve_faces/retry steps) |
| `undo_step()` 2036, `redo_step()` 2120 | | `edit.undo` → `{"undone": label}`, `edit.redo` → `{"redone": label}` (cmd/edit.rs) |
| `begin/end/cancel_interaction` 2959/2999/3067 | | live drag = one step |
| `before_step/committed_step/step_kept/take_back` 1870-2001 | | a step that may have to be revoked after a later failure |

Facts:
- `Op::Batch` is all-or-nothing: on error the applied part is rolled back; if rollback itself fails → `CatalogError::PartlyApplied`, handled.
- `UNDO_LIMIT = 1000` steps (162), in memory only, cleared when a library opens (library.rs `open_stores`). `edit.undo` first ends a live interaction.
- An empty batch still makes an undo step: **check `ops.is_empty()` before `commit`** (every existing command does, e.g. `for_targets` selection.rs:157).
- `show_undone` 2228 only re-activates the photo when the step touched **one** photo. Undoing a stack commit leaves the cursor where it is; the culling
  contract wants it back on that stack. Precedent for session state in a step: `UndoEntry.sort: Option<SortSwap>`, set right after commit with
  `if let Some(step) = s.undo.last_mut() { step.sort = Some(..) }` (cmd/library/selection.rs:414-420), swapped by `put_back_sort`. Do the same with
  `cull: Option<CullCursor>`. A new `UndoEntry` field touches 5 literals in lib.rs (1413, 1795, 2065, 2099, 2199) and 7 in tests (tests/persist.rs:1091, 1162; tests/filesystem_history.rs:586, 646, 757, 878, 932);
  adding a constructor first removes that tax.
- Pattern for "apply to many" that also reports: `for_targets(s, p, label, |id| Option<Op>) -> {"changed": n}` (`pub(super)` in cmd/library/selection.rs:157).
- `apply_system` still triggers XMP auto-write if its ops are in `op_photos` (sidecar.rs:1519: SetRating, SetFlag, SetLabel, SetDevelop, SetMeta, SetCaptured). Bookkeeping that uses those must set
  `s.skip_auto_write = true` (focus_scan.rs:298). `SetAnalysis` and stack ops are not in the list, so they never write sidecars.

---

## 5. View, selection, and their cost at 1M

- `visible(&mut self) -> &[PhotoId]` 3149; `visible_shared() -> (u64 gen, Arc<[PhotoId]>)` 3468 (use this; `visible_cloned` copies and is counted).
- `visible_unnarrowed` 3172 builds its key as `(catalog.revision, format!("{:?}|…", source, filter, sort, browse, library_folder))` **on every call**.
  `Filter.only: Vec<PhotoId>` (catalog/src/query.rs:33) is inside that Debug string: a run implemented as `filter.only = [5,000 ids]` formats 5,000 ids on each
  `visible()` call, several times per frame. **Keep run membership in its own `Arc<[PhotoId]>`, not in the filter.**
- On a changed key: if ≤ `MAX_FOLLOWED` 256 photos were touched since (`catalog.touched_since`, lib.rs:918) the list is patched by `catalog.follow`
  (query.rs:964); otherwise full `catalog.query`. Then **always** `arrange_stacks(&whole_list)` (stacks.rs:195; builds a photo→stack HashMap over all
  stacks plus a HashSet of the whole view) and a new `Arc`. So even a one-flag change costs O(view), more once stacks exist.
- **Broad ops** (catalog/src/lib.rs:1100-1116): all album ops, `AddStack/RemoveStack/SetStack`, `SetLabelName`, `SetBrowsed`, `SetFolderRecord` →
  `touched_since` = `None` → full query. A cull commit that also collapses a stack pays the full re-query of the view.
- `step(s, ±1)` (selection.rs:235) finds the cursor by linear scan. `cull(s, p, edit)` (207; the rate/flag/label wrapper) does two `contains` scans,
  and `select_after_deletion` builds a HashSet of the view.
- `Catalog::stack_of(photo)` is indexed (index.rs:524), good. `burst_index()/burst(g)/bursts_among()` (bursts.rs:46-80) are O(all photos) per call; so is numbering a new burst.
- `selection.ids` is a `Vec`; `Selection::contains` is linear.

---

## 6. Jobs and the activity stack — `crates/engine/src/activity.rs`, `docs/background-tasks.md`

```rust
let guard = s.activity.start("cullScan", "Measuring photos", Cancel::Flag(cancel.clone()));  // kind: &'static str, label English sentence case
guard.progress(done, total); guard.detail(file_name); guard.set_automatic(); guard.handle() /* TaskHandle: Clone+Send */;  // drop = row gone
```

- `Cancel::{No, Yes, Flag(Arc<AtomicBool>)}`, `Unit::{Count, Bytes, Percent}`, one `Lane` (`Previews`), `MAX_WAITING = 100`.
- Rule from the docs: no progress UI of your own; every long job has a row. A new background `kind` goes in the `TaskInfo.kind` doc comment (146-147) and, if it is
  housekeeping, in `holds_awake` (475).
- Commands: `activity.list` (query), `activity.cancel {id} | {all: true}`. Opening another library drops waiting tasks; a job must itself compare
  `s.library_identity` (Arc ptr) before committing results.

Two shapes to copy:

**A. Session-owned worker + pump** — `focus_scan.rs` (complete model for burst/quality scanning): `Session.focus_scan: FocusScan` field; `start()` spawns
one named thread with an mpsc channel; per-item `guard::catch`; `Pace::{Pause, Light, Normal}` in an `AtomicU8`; `focus.pump {pace}` (query) drains ≤5,000
results and commits every 200 photos or 3 s through `apply_system(Op::Batch)`; re-checks each photo (same path, still in library) before writing;
auto-starts once per library open; a "looked, found nothing" side file `focus-scanned.bin` beside the library (`faces_index::Scanned`), so nothing is looked at twice
and a new decoder tag restarts it. `photo.readFocusPoints {ids?, wait?}` is the on-demand entry; `wait: true` is for scripts/tests. UI side:
`ui-egui/src/focus_scan.rs` (30 lines), pace from `panels::faces::background_pace(app, ctx, now)` (pauses while the user drags/types/scrolls).

**B. plan / measure / keep / apply** — `cmd/similar.rs`: `plan(&mut Session, &Value)` (no I/O) → `measure(reads, &AtomicBool, &(dyn Fn(usize)+Sync)) -> Vec<_>`
(no Session, scoped threads, cancel, progress) → `keep(s, found)` → `apply(s, &search)`. The command runs all four inline for CLI/MCP; the app runs `measure`
on a worker (`tasks::spawn_tracked`) and finishes with `execute_fn`. Best for "start a run on this batch".

Refuse stale results: compare `s.library_generation()` and `s.commits()` or the target photos' state (see Auto Settings row in docs/background-tasks.md).
Every worker module is `#[cfg(not(target_arch = "wasm32"))]` with a wasm stub in `cmd/x.rs` (see cmd/focus.rs:10-29).

---

## 7. Events to the UI

None; docs/control-protocol.md:569 says "Feedback uses polling". What to poll: `visible_shared().0`, `catalog.revision`, `activity.list`, per-feature
`*.pump`/`*.state` results. A job wakes the frame loop with `Activity::set_wake` / `ctx.request_repaint_after`. `cull.state` should therefore be cheap and carry a
`gen` so the UI can skip rebuilding.

---

## 8. Persistence

- **Ops**: `pending_log: Vec<Op>` → `persist()` library.rs:1521 → `Journal::append` (journal.rs:1404: one JSON line per op, serialized on the calling thread; the file
  write + fsync on the log's own thread natively). Snapshot = whole-catalog JSON on a worker once the log has 2,000 records or 16 MB *and* is a quarter of the snapshot's size, or reaches 256 MB (`SnapshotPolicy`, journal.rs:200-219; each one clones and rewrites everything, so at 1M photos it is rare but heavy). `persist_if_dirty()` 1637 per frame retries.
- **Library files** (in `Library.files: Box<dyn Store>`): `prefs.json` (`PrefsFile` 492), `view.json` (`ViewFile` 433: source, browse, folder, sort, selection — no
  filter), `presets.json`, `locations.json`. Tolerant reads via `SettingsLoad::read` (damaged file set aside as `<name>.corrupt-<time>`, defaults used, never overwritten if unreadable).
- **App-wide**: `config.rs` `config_dir()` (`$LIGHTCRAFT_CONFIG_DIR`), `cache_dir()`; UI settings in the app's `ui.json`.

Add a library preference: (1) field in `PrefsFile` with serde default; (2) read in `open_stores` (1148; already long, so put anything branchy in a helper to stay under the complexity limit);
(3) write in `save_prefs` 1950; (4) `Session` field (593..) + initializer (947..); (5) command calls `s.save_prefs()?` or `save_prefs_or_undo(|s| ..)` 1937.

**Per-library session state must be reset in `open_stores`** next to `self.undo.clear()`, since photo ids are per library.

Resume-a-run state (scope, cursor, lens, panel): no existing home. Options: a field in `view.json` (written by `save_view`, only when changed; natively only on close — a crash loses it) or its own
`cull-runs.json` in `lib.files`, saved like `save_locations` (atomic, `locations_error`-style retry). A new file must also be added to `is_own_file` (library.rs:52) and, for the web build,
`LIBRARY_FILES` (apps/lightcraft-web/src/files.rs:345). Whether the backup command copies unknown files: (unverified).
Decisions themselves are flags in the catalog, so a lost run file loses only the cursor.

---

## 9. Catalog ops used from commands — `crates/catalog/src/lib.rs`

`enum Op` 110-318. For culling: `SetFlag{id,flag}`, `SetRating{id,rating}`, `SetLabel{id,label}`, `SetAnalysis{id, analysis: Option<Analysis>}`, `AddStack{stack}`, `SetStack{id,photos,collapsed}`,
`RemoveStack{id}`, `SetAlbumPhotos{..}`, `Batch{ops}`. Stack builders return ready ops: `group_ops(&mut self, top, members, collapsed) -> Option<Op>`,
`ungroup_ops`, `remove_from_stacks_ops`, `set_top_ops`, `split_stack_ops`, `set_collapsed_ops(&[StackId], bool)`, `auto_stack_groups(ids, gap_secs)`,
`bracket_sets(ids)` (stacks.rs). `Analysis { sharpness: f32, clipped: f32, group: Option<u32>, best: bool, rank: Option<u32> }` (model.rs:486): whole-second capture
times and one `group` number are all the burst model there is; no subsecond, sequence number, provenance or model version.

**A new `Op` variant** (avoid unless needed) means a format bump: `journal::VERSION` 30→31 + table row (journal.rs:67-100, 192) + test in `tests_format_version.rs`; opening
upgrades the library and older builds (upstream LightCraft included) then refuse it. Exhaustive matches to extend: `apply_op` aspects (lib.rs ~1057-1118) and body, `changes_what_albums_test`
(lib.rs ~1763), `Op::photo_ids` (local.rs ~381), engine `changed_photos` (engine/src/lib.rs:357); optionally `single_photo` 335 and `op_photos` (sidecar.rs:1519).
A new serialized *field* on `Photo`/`Analysis` also needs the bump. **Bulky machine data (embeddings, per-face reads, timings) should live in a side store keyed by content hash**, as thumbnails,
faces and focus records do: the catalog is held whole in RAM and rewritten whole at each snapshot.

---

## 10. MCP, control channel, CLI — free for engine commands

- `Headless` calls `session.execute` for `engine.execute`; `engine.commands` lists all specs (mcp/src/headless.rs:149-165). `tools::command_tools` (mcp/src/tools.rs:425) makes one tool per command:
  name `cmd_` + id with `.`→`_`, description from label+params+menu+shortcut, `inputSchema` **parsed out of the params prose** (`command_params.rs::doc_keys/schema`), hints from `read_only`.
- So write params docs in the house grammar: `{key: type, key?: a | b, ids?: [photoIds]} → {result}`; at most 64 keys (`MAX_KEYS`). Text-valued keys not in `TEXT_KEYS` (command_params.rs:22)
  must be described as `text`/`name`, or a client's `"2008"` is turned into a number.
- Tests that see new commands (mcp/src/tests.rs:70-95, 641): no `_` in the id; tool name ≤ 64 chars, alphanumeric. No allow-list, no snapshot of the command list.
- CLI: `lightcraft-cli run`/`commands --json`/`bench-cull FOLDER` (apps/lightcraft-cli/src/bench_cull.rs: browse, thumbs, loupe previews, `photo.rate` latency, import; p50/p95 lines for `xtask bench`).
  It doesn't measure a 1M view, stacks or `photo.analyze`.

---

## 11. UI registration

**UI-only commands**: `(id, label, shortcut, "Menu>Sub")` in `UI_COMMANDS` (ui-egui/src/menus/ui_commands.rs:61); behaviour in `run_ui_command` (menus/run.rs). `LightcraftApp::run`
(app.rs:359) tries UI commands first, then `session.execute`; `after_command` handles toasts. `app/cull_toast.rs::confirms` lists the ids whose success is toasted.

**An engine command with a non-empty `menu`** also needs a place, enforced by tests in `ui-egui/src/menus/menubar/tests.rs`:
- `every_menu_command_has_a_place_in_the_layout` 1091: a slot in `LAYOUT` (menubar.rs:168) for a 1-level path, or an existing `@Submenu` for a 2-level path;
- `no_two_menu_commands_share_a_label` 1232; `no_menu_offers_the_same_command_twice`; `every_menu_fits_a_laptop_screen` 1138 (≤ 40 rows; Photo and View are long, use a `Photo > Cull` submenu);
- `bar_follows_the_registry_and_state` 280: found in the bar unless in `HIDDEN` (451) or `host_supports` says no.
`menu: []` avoids all of this; the command is still reachable from keys, the control channel, CLI and MCP.

**Shortcuts** (`shortcuts.rs`): every declared key must `parse`; two UI commands or two engine commands may not share a key unless paired in `CONTEXTUAL` (100); an alias may not shadow an engine key
(tests.rs:820-860). If a UI command has the same key as an engine one, the engine default is silently dropped (`bindable` 31).
Context switching happens in `context_key_skipped` (1626), by right-panel tool today. Plain keys still free: `Q`, `T`, `;`, `'` (from the declared tables). Taken and relevant to culling: `Enter` = `tool.done`, `Space` = zoom, arrows, `P/X/U`,
`` ` ``, `S` = soft proof (UI) / `stack.toggle` (engine, so unbound by default), `Z` zoom, `N` survey, `C` crop, `F` full screen, `D` detail, `Shift+X/Z/U` flag+advance.
**`Return` = commit must be routed by view context** (a branch for `"tool.done"` that runs `cull.commit` in the cull view); declare `cull.commit` with `shortcut: None`.
Rating/flag keys go through `shortcuts::cull` (1287), which adds Compare targeting and auto-advance.

**i18n**: English literal is the key; engine labels are translated by the UI from the spec table. A missing translation never fails (`translation_gaps_report` prints). New UI text: `tr("…")` / `tr_format!`. No catalog edit needed.

---

## 12. xtask gates and lints

| Step | In `--quick` when | What a new crate/command must satisfy |
|---|---|---|
| fmt | always | rustfmt: `max_width 150`, `use_small_heuristics = "Max"` |
| layers | always | crate listed in `TABLE` (xtask/src/layers.rs:36) with `Class::Layer(n)`; deps on strictly lower layers only, else a chain in `INTRA_LAYER_ORDER` (76); no egui/winit/rfd/craft-ui below L5; `testkit` dev-dep only |
| roots | always | each crate root (lib and bin): `#![forbid(unsafe_code)]` and `#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]`; no crate-level allow of those |
| assets | always | any image/font/raw/binary fixture matched by a row in `assets/ATTRIBUTION.md`; no Adobe profiles, no vendor names in file names |
| clippy | any Rust changed | whole workspace, all targets, `-D warnings` (+ gpu with `denoise,sam`) |
| test | changed packages only; **all** if workspace-wide | see below |
| heif | codecs changed or workspace-wide | |
| parity | engine/develop/ui-egui/cli changed, tracker docs, or a file deleted/renamed | only checks that ids/paths *cited* in docs/parity-checklist.md exist. New commands need no entry; **renaming or removing** a cited one (`photo.analyze`, `photo.moveToBurst`, `dialog.cull`, `panel.bursts`, `crates/pipeline/src/cull.rs`, `crates/ui-egui/src/panels/bursts.rs`) breaks it |
| wasm | changed L0-L5 crates | must pass `cargo check --target wasm32-unknown-unknown`: gate `std::fs`, threads, `Instant` (use `web_time`) |

- **Workspace-wide** = `Cargo.toml, Cargo.lock, clippy.toml, rustfmt.toml, rust-toolchain*, .cargo/` (ci_quick.rs:26-28). A new crate always changes the first two → full test suite.
- `embedded_files_are_mapped`: a crate that `include_str!`s a file outside itself needs a row in `EMBEDDED` (ci_quick.rs:36).
- Lints (`[workspace.lints]` root Cargo.toml, clippy.toml): `cognitive_complexity` deny at **30**, `too_many_arguments` deny (default limit 7), `wildcard_imports` deny (in-module tests do use `use super::*`, so tests are evidently exempt), `dbg_macro`/`todo` warn = error in ci, `egui::ComboBox` disallowed. `unwrap/expect/panic` allowed in tests only. No indexing lint, no file-size limit found in xtask (lib.rs is 3,551 lines).
- No other house checks found for commands. `xtask/shard-map.json` is not required to list new tests (unlisted → last shard).
- One CI/test run per machine (`ci_lock.rs`; `LIGHTCRAFT_CI_LOCK=off`), jobs capped by RAM, test threads ≤ 4.
- Everyday loop: `cargo xtask test -p lightcraft-engine -- cull_run`, `cargo xtask layers`, `cargo xtask roots`, then `cargo xtask ci --quick --base a85e76c7e`.

---

## 13. Tests

- Engine unit tests: `crates/engine/src/tests.rs` declares `mod x;` → `src/tests/x.rs`. Integration tests are one binary per crate (`tests/it/main.rs`).
- Builders: `Session::new()`, `Session::with_demo()` (lib.rs:947, 1095). There is no shared burst fixture; copy `add(...)`/`library()` from `src/tests/bursts.rs:12-46`
  (`s.catalog.alloc_photo_id()`, `Photo::new(id, Source::File{path}, name, "JPEG", w, h, imported)`, `p.captured`, `p.analysis`, `s.catalog.apply(Op::AddPhoto{photo: Box::new(p)})`).
- Fake decoding: `s.media.file_loader = Some(Arc::new(move |path: &str, _, _| Ok((Rgb32f, Default::default()))))` (cmd/similar.rs tests) — bursts and scores without real files.
- Fake disk: `MemStore` + `Session::open_library_in(LibraryStores{dir, catalog, files, on_disk: false}, false)`; failing store `Flaky` in `src/tests/persist.rs`.
- Fixed time: `s.clock: Box<dyn Fn() -> String + Send>`.
- `command_sweep` (tests.rs:1446) runs **every** command with `Null` params in one demo session: unique ids, non-empty label and params, should return quickly, must not download or touch the user's folders.
- `testkit`: only `manifest_dir`, `Need`, `skip!(Need, "why")`. No session helpers.
- Scale: `crates/catalog/src/tests_scale.rs::scale_100k` (`#[ignore]`, release).
- AGENTS.md: tests assert relations, not exact values; a bug fix brings a failing test; crash inputs go in the sweeps in `crates/mcp/tests/it/e2e.rs` and `apps/lightcraft-cli/tests/`.

---

## 14. Recipe: a new crate

**Which layer?** `catalog` is L3, so an L1 crate can't see `PhotoId`/`Photo`, and an L3 crate can't either without a chain entry. Choose:
- `lightcraft-cull`, **L1**, pure: grouping over a plain `Shot { key: u64, time_ms: Option<i64>, camera: u32, seq: Option<u32>, signature }`, score fusion, and the run state machine generic over `u64` ids. The engine converts. Preferred: testable, wasm-clean, no table chain.
- An L3 store (e.g. archive index beside the catalog) that needs `Op`/`Photo`: `Class::Layer(3)` **plus** `&["catalog", "<name>"]` in `INTRA_LAYER_ORDER`.

Steps:
1. `crates/cull/Cargo.toml`
   ```toml
   [package]
   name = "lightcraft-cull"
   version.workspace = true
   edition.workspace = true
   license.workspace = true
   description = "LightCraft culling: burst grouping, score fusion and the cull run's state (L1)"

   [lints]
   workspace = true

   [dependencies]
   serde = { workspace = true }

   [dev-dependencies]
   lightcraft-testkit = { workspace = true }   # only if skip!/manifest_dir is needed
   ```
2. `crates/cull/src/lib.rs`: `//!` docs, then the two inner attributes from section 12 verbatim.
3. Root `Cargo.toml`: `lightcraft-cull = { path = "crates/cull" }` in `[workspace.dependencies]` (~line 58-94; membership is by glob `crates/*`). Pixel loops: also
   `[profile.dev.package.lightcraft-cull] opt-level = 1` and a line under `[profile.web.package]`.
4. `xtask/src/layers.rs` `TABLE`: `("cull", Class::Layer(1)),`.
5. User crates: `lightcraft-cull = { workspace = true }` in `crates/engine/Cargo.toml` (L4).
6. Let cargo update `Cargo.lock`; commit it.
7. Docs, not enforced: AGENTS.md line 69 (Layout), docs/architecture.md layer table + a revision row.
8. External deps: crates.io ones in `[workspace.dependencies]`; new git deps only from `storytold` (AGENTS.md); no hand-written calendar maths (chrono).

---

## 15. Recipe: `cull.start`, `cull.state`, `cull.commit`

*Written before `crates/cull` existed. Use it for how to register, persist and test commands. For the run itself, use `lightcraft_cull` and the command names in `docs/design.md` 7.1.*

No id with prefix `cull.` exists; `mod cull` in cmd.rs is taken by Assisted Culling, so use `cull_run`.

**State** — `crates/engine/src/cull_run.rs` (logic), one field in Session:

```rust
/// A cull run over a fixed batch. Decisions are the photos' flags in the catalog; the run holds only scope and place.
#[derive(Clone, Debug)]
pub struct CullRun {
    pub serial: u64,                       // new per start; UI and agents echo it back
    pub scope: Arc<[PhotoId]>,             // capture order, frozen at start
    pub stops: Arc<[Stop]>,                // Stop { photos: Range<u32> into scope }
    pub at: u32,                           // current stop
    pub frame: u32,                        // frame inside the stop
    index: Arc<HashMap<PhotoId, u32>>,     // photo -> stop: O(1) for undo and outside selection
}
```

**Commands** — `crates/engine/src/cmd/cull_run.rs`:

```rust
use lightcraft_catalog::{Flag, Op, PhotoId};
use serde_json::{Value, json};
use super::{CommandSpec, bad, cmd};
use crate::{Result, Session};

/// O(1): asked for every command on every frame.
fn has_run(s: &Session) -> std::result::Result<(), String> {
    if s.cull_run.is_some() { Ok(()) } else { Err("no cull run is open".into()) }
}

fn commit(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "cull.commit";
    s.end_interaction()?;                                              // a live drag is its own step, first
    let Some(run) = s.cull_run.as_ref() else { return Err(bad(C, "no cull run is open")) };
    // what the caller saw: refuse a Return aimed at a frame that is no longer the one on stage
    if p.get("photo").and_then(Value::as_u64).is_some_and(|seen| Some(PhotoId(seen)) != run.photo()) {
        return Err(bad(C, "the frame on stage has changed"));
    }
    let (keep, frames, back) = (run.photo().ok_or_else(|| bad(C, "nothing to commit"))?, run.frames().to_vec(), run.cursor());
    let mut ops = Vec::new();
    for id in frames {
        let Some(photo) = s.catalog.photo(id) else { continue };       // deleted meanwhile
        let want = if id == keep { Flag::Pick } else if photo.flag == Flag::None { Flag::Reject } else { continue };
        if photo.flag != want { ops.push(Op::SetFlag { id, flag: want }) }
    }
    let changed = ops.len();
    if changed > 0 {
        s.commit("Commit Stack", Op::Batch { ops })?;                  // ONE undo unit, however many frames
        if let Some(step) = s.undo.last_mut() { step.cull = Some(back) }   // undo returns to this stack (new UndoEntry field)
    }
    if let Some(run) = s.cull_run.as_mut() { run.advance_to_undecided(&s.catalog) }
    Ok(json!({"changed": changed, "kept": keep.0}))
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(query "cull.start", "Start Cull Run", [], None,
            "{ids?: [photoIds] (default: the selection when several, else the view), lens?: everything | potentialPicks | likelyIssues} → {run, photos, stops}", super::always, start),
        cmd!(read "cull.state", "Cull Run State", [], None,
            "{} → {active, run?, gen, stop?, stops?, frame?, photo?, frames?: [{id, flag}], decided?, undecided?}", super::always, state),
        cmd!("cull.commit", "Commit Stack", [], None,
            "{photo?: photo id the caller sees on stage (refused when it has changed)} → {changed, kept} — keep this frame, reject its undecided siblings, go to the next stack; one undo step", has_run, commit),
    ]
}
```

Notes:
- `cull.state` is `always` and returns `{"active": false}` with no run, so agents and `command_sweep` need no error path. `cull.start` changes session state only: no commit.
- `s.cull_run.as_ref()` + `s.commit` don't overlap because everything needed is copied out first.
- Never derive a Reject from a score here. Rejects come only from the user's commit; `lens` narrows what is *shown*, and the header says so.
- Machine reads: `apply_system(Op::SetAnalysis)` or a side store; never `commit` (it would sit in the undo stack and clear redo).
- Collapsing the committed burst needs `SetStack` (broad op, section 5). Keep "collapsed" as run state during the run; write stacks once at `cull.finish`.
- Further ids: `cull.go {stop?, frame?, delta?}`, `cull.flag`, `cull.uncommit`, `cull.review` (proof sheet), `cull.finish`, `cull.pump` (query).

**Tests** — `crates/engine/src/tests/cull_run.rs`, `mod cull_run;` in tests.rs:

```rust
#[test]
fn return_keeps_the_frame_rejects_the_undecided_and_one_undo_takes_it_all_back() {
    let (mut s, [a, b, c]) = burst_of_three();                      // copy add() from tests/bursts.rs
    s.catalog.apply(Op::SetFlag { id: b, flag: Flag::Pick }).unwrap();   // already decided by hand: must stay
    s.execute("cull.start", &json!({"ids": [a.0, b.0, c.0]})).unwrap();
    let (commits, before) = (s.commits(), flags(&s));
    s.execute("cull.commit", &json!({"photo": a.0})).unwrap();
    assert_eq!([flag(&s, a), flag(&s, b), flag(&s, c)], [Flag::Pick, Flag::Pick, Flag::Reject]);
    assert_eq!(s.commits(), commits + 1, "one undo unit");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(flags(&s), before);
    assert_eq!(s.execute("cull.state", &json!({})).unwrap()["photo"], a.0, "back on that stack");
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(flag(&s, c), Flag::Reject);
}
```

Also test: stale `photo` refused with nothing changed; a commit that changes nothing adds no undo step; `ids` malformed is an error (add to tests/ids_params.rs); photo deleted mid-run; opening another library clears the run;
`NotSaved` on a `Flaky` store keeps the decision; replay of `drain_log()` equals the live catalog; no-run call → `Disabled`; no `SetFlag` ever results from a scan pump.

---

## 16. Registration checklist

Engine command family (required):
1. `crates/engine/src/cmd/cull_run.rs` with `pub fn specs()`.
2. `crates/engine/src/cmd.rs`: `mod cull_run;` + `v.extend(cull_run::specs());` in `command_specs()`.
3. `crates/engine/src/lib.rs`: `pub mod cull_run;` (logic), `Session` field (593..925) + initializer in `Session::new()` (947..1092).
4. `crates/engine/src/library.rs` `open_stores`: clear the run beside `self.undo.clear()`.
5. Undo cursor: `UndoEntry` field + 5 literals in lib.rs + 7 in tests; restore in `undo_step_with`/`redo_step`.
6. `crates/engine/src/tests.rs`: `mod cull_run;` + `src/tests/cull_run.rs`.

New crate (required): root `Cargo.toml`, `Cargo.lock`, `crates/engine/Cargo.toml`, `xtask/src/layers.rs` TABLE, crate-root attributes, wasm32-clean.

Only if used:
7. Menu path → `LAYOUT`/`SUBMENUS`/`HIDDEN` in `ui-egui/src/menus/menubar.rs`.
8. UI command → `UI_COMMANDS` (menus/ui_commands.rs) + `run_ui_command` (menus/run.rs).
9. Key → `shortcuts.rs` (`CONTEXTUAL`, `context_key_skipped`, `ALIASES`), docs/library-shortcuts.md.
10. Toast → `ui-egui/src/app/cull_toast.rs::confirms/feedback`.
11. Job kind → `activity.rs` doc comment and `holds_awake`; per-frame pump in ui-egui.
12. Preference → `PrefsFile` + `open_stores` + `save_prefs`. New library file → `is_own_file`, web `LIBRARY_FILES`.
13. New `Op`/field → section 9 list. 14. Fixture files → `assets/ATTRIBUTION.md`. 15. Outside `include_str!` → `EMBEDDED`.

**Not** needed: MCP or CLI code, translations, parity-checklist rows, shard-map, control-menu-tree schema (unverified for the last one).

To pass `ci --quick` on this machine: `rustup target add wasm32-unknown-unknown`; pass `--base a85e76c7e`; expect a full test run when Cargo files changed (their own doc says ~23 min cold for the full ci; 4 cores here will take longer, unmeasured).

---

## 17. Existing culling vs the goal

| Goal | Today | Gap |
|---|---|---|
| Runs over any batch, resumable | `photo.analyze` one-shot over selection/view (cmd/cull.rs:80) | no run, cursor, scope, resume |
| Return = commit stack | none; `P/X/U` per photo with auto-advance | command + contextual key |
| One undo unit | `Op::Batch` gives it | cursor not restored for multi-photo steps |
| Honest machine reads, never destructive | `rejectBelow`, `pickBest` set real flags from scores in the same step | remove from the default path; provenance per score |
| 1M photos | synchronous decode of every photo on the calling (UI) thread, no row, no cancel; scores all in one undoable batch | pump-style scanner + side store |
| Bursts | 10 s gap (whole seconds) + 8 × 8 luminance signature (pipeline/src/cull.rs:76), union-find; `Analysis.group: u32` | subsecond/sequence/camera aware, incremental, indexed |
| Eyes/expression | none (parity doc says so); faces crate exists for detection/recognition | new L1 model or measures |

---

## 18. Recommendations (in order)

1. **Set up the gate first**: install the wasm target, use `--base a85e76c7e` (or push the fork commit so `origin/main` contains it).
2. Pure `lightcraft-cull` (L1) for grouping + run machine; engine module `cull_run`; ids `cull.*`. Leave `photo.analyze`/`photo.moveToBurst` in place (cited by the parity doc), but stop the UI from offering score-driven reject.
3. Run scope in `Arc<[PhotoId]>` + index, never `filter.only`. `cull.state` carries a `gen`.
4. Scanner copied from `focus_scan.rs`; commit through `apply_system` or, better, a side store keyed by content hash; burst membership in an in-memory index updated incrementally.
5. Fix the shared hot paths before UI polish: hash or generation instead of Debug-formatting the filter; photo→position index for the view (`step`, `cull`, `contains`); incremental `arrange_stacks`; make stack ops "touch" their members instead of `broad`; `find_command` as a HashMap.
6. Move XMP auto-write off the command path (queue + activity row; `unsaved_sidecars` already models retries); replace `out.contains` in `op_photos` with a set. Otherwise each stack commit waits for one file write per frame of the burst.
7. Avoid new `Op`s until the model settles, then make one format bump (31) with everything, including subsecond capture time and score provenance.
8. Add a `cull` scenario to `bench-cull` and a 1M variant of `scale_100k`: p95 of `cull.commit`, `library.next`, `visible_shared` after one flag change and after one `SetStack`.
