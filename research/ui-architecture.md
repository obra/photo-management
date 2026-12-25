# ui-egui architecture, for building the full-screen "Cull" view

Read-only study of `obra/photo-management` at HEAD a85e76c7e. Unless a path starts with `crates/`, `docs/`, `apps/`
or `xtask/`, it is relative to `crates/ui-egui/src/`. Line numbers were read from that commit.
Nothing was built or run. **All code snippets marked "sketch" are uncompiled**; the signatures they call were read from source.
Items marked UNVERIFIED were not confirmed by reading the code that decides them.

## 0. Ten things to know first

1. A main view is one variant of `ViewMode` (`state/view.rs:5`) and one match arm in `docking.rs:1703-1713`. About fifteen other sites switch on it (section 3.2).
2. Everything a panel does goes through `app.run("command.id", json!({...}))` (`app.rs:359`). The menu, keys, buttons, MCP and scripts share it. Never mutate the catalog from a panel.
3. The existing loupe (`panels::detail::show`) already has what a cull stage needs: stand-ins, look-ahead, 100 % windows, camera JPEG, zoom that holds across photos, and a truth value for "what is on screen" (`app.loupe_shown`).
4. `app.loupe_shown == Some((id, "render" | "cached"))` is the signal for "Return is inert until rendered at decision quality".
5. Nearly every bare key the Cull contract wants is already taken, and shortcuts are globally unique (a test enforces it). A scoped key layer is needed (section 6.4).
6. A clicked control keeps focus and then owns Enter, Space, Tab and arrows (`shortcuts.rs:695` `keyboard_owned`). In Cull, clicking one rail tile would silently kill the main keys unless tiles are pointer-only.
7. The catalog has no per-face reads. `Analysis` is frame-level sharpness and clipping only. The faces panel needs new engine data.
8. Bursts exist only after `photo.analyze` ran, and that command decodes and scores synchronously on the calling thread.
9. Per-frame code must use `session.visible_shared()` and never `visible_cloned()` (`crates/engine/src/lib.rs:3437` says so). Several stepping functions still copy the list.
10. The View menu has room for exactly one more row (my count of `LAYOUT`: 39.0 of 40.0). `menus/menubar/tests.rs:1138` fails above 40.

## 1. Layers, frame, and file map

Engine crates have no egui. `ui-egui` holds all UI. Apps: `apps/lightcraft` (desktop), `apps/lightcraft-cli` (headless), `apps/lightcraft-web`. `xtask/src/layers.rs` checks layering.

| File | What it holds |
|---|---|
| `lib.rs:163-545` | `struct LightcraftApp` (session, ui, renderer, caches, tasks, registries, canvas/image rects, loupe state) |
| `lib.rs:747-867` | `struct Caches` (per-generation derived data) |
| `app.rs` | `new` :83, `run` :359, `run_command` :523, `after_command` :672, toasts :1009-1279, `logic` :1313, `ui` :1461 |
| `app/frame.rs` | `logic_background` :142 (all polls/pumps), `ui_pass` :400, `draw_window` :678 |
| `app/shell.rs:100` | craft `AppShell`: title bar, tool strip, body |
| `docking.rs:1596` | side docks and the central canvas; view dispatch |
| `state.rs:376`, `state/view.rs` | `UiState` (persisted as `ui.json`), view enums, size limits |
| `menus/ui_commands.rs:61`, `menus/run.rs:604`, `menus/menubar.rs:168` | UI command table, dispatcher, menu layout |
| `shortcuts.rs` | keymap, per-view key remaps, key dispatch |
| `render.rs` | renderer: slots, textures, priorities, worker pool |
| `panels/*` | one module per panel or view |
| `control.rs`, `app/control.rs` | JSON control protocol |
| `headless.rs`, `softpaint.rs` | windowless host and CPU rasterizer |

Frame order (`app/frame.rs`): `logic(ctx)` (polls, pumps; also runs when hidden, so it must not read `i.time` or events) then `ui_pass` (first pass only: input, `shortcuts::handle` at :445) then `draw_window`: notices, dialogs, drags, then either the fullscreen branch :741-776 (black `CentralPanel`, no chrome) or `super::shell::show` :780, then second window, dialogs, notices, `panels::toast`, `widgets::take_registries`, `end_frame`.

Rules that bite:
- `#![forbid(unsafe_code)]` and `#![deny(clippy::unwrap_used, expect_used, panic, ...)]` (`lib.rs:6-7`): no unwrap/expect/panic in non-test code.
- **Measuring passes**: the craft framework may lay a body out just to measure it. Guard with `craft::ui::runtime::measure::active(ui.ctx())` or `panels::detail::host::live(ui)` (:245). Do not register, sense, or run commands in such a pass.
- `app.drawing_offscreen` is true while a control-channel screenshot draws the UI. Do not consume one-shot state then.
- Timers use `app.tick_now()` (`app.rs:299`), so the headless simulated clock works.
- `crate::theme::Tokens` for every colour and size; `i18n::tr` for every string.

## 2. State

- `UiState` derives serde with `default` and camelCase. A new persisted field needs the struct field plus a value in `impl Default` (starts `state.rs:1094`). Session-only fields take `#[serde(skip)]`.
- **`ui.set` trap** (`control.rs:645-757`): it serializes `UiState`, merges, and deserializes. Every `#[serde(skip)]` field is lost unless it is copied back by hand in that block. Put Cull run state in the engine session, or on `LightcraftApp`, or add it to that copy list.
- A new `LightcraftApp` field also goes in the initializer, `app.rs:83-258`.
- Useful existing fields: `view` :429, `last_grid` :432, `left_panel` :433, `right` :434, `hidden_panels` :441, `filmstrip` :470, `zoom` :475, `pan` :477, `auto_advance` :799, `fullscreen` :800, `info_overlay` :858, `compare: Option<(u64,u64)>` :873, `toast` :881, `dialog` :933.
- `pan: (f32,f32)` is a normalized image point at the view centre and is shared by all photos. "Zoom position locked across frames" therefore already holds.
- `ViewMode` = `PhotoGrid`(default) `SquareGrid Detail Compare Survey Reference People Map`. `Zoom` = `Fit, Fill, Percent(f32)`. `InfoOverlay` = `Off, Basic, Exposure` with `next()`.
- Limits: `LEFT_WIDTH {200,268,480}`, `RIGHT_WIDTH {250,270,520}`, `MIN_PHOTO_WIDTH 360`, `FILM_HEIGHT_MIN 142`, `FILM_HEIGHT_MAX 360`, `film_height(want, full_h)`.

## 3. Views

### 3.1 How a view is drawn today

`docking::show` (`docking.rs:1596`) lays out side docks with craft's `DockArea`, gets a canvas `Ui`, then (:1686-1714):

```rust
crate::panels::bottombar::show(app, ui);          // unconditional
let bg = if matches!(app.ui.view, Detail | Compare | Survey | Reference) { t.canvas } else { t.grid_bg };
crate::panels::compare::prepare(app);             // per-frame media/slot housekeeping
egui::CentralPanel::default().frame(egui::Frame::NONE.fill(bg)).show(ui, |ui| match app.ui.view { ... });
```

Switching is only `app.ui.view = ViewMode::X` inside a `view.*` command. `view.back` (Escape) is `view_back_command`, `menus/run.rs:2658`.

### 3.2 Every site to visit when adding `ViewMode::Cull`

| Site | Why |
|---|---|
| `state/view.rs:5-21` | the variant |
| `docking.rs:1696-1713` | exhaustive match (compile error guides you), background |
| `app/frame.rs:347-356` | `reclaim_cold_caches_when_hidden`: photos to keep |
| `app/frame.rs:460` | `lights_out` hole: image rect for Detail only |
| `app.rs:417-424` | `forget_person_from_outside_loupe` |
| `app.rs:1166` | `background_prep`: `loupe` is Detail or fullscreen only. Without Cull here the background preview build does not follow the culled photo |
| `menus/run.rs:840+` | `view.cull` arm; `menus/run.rs:2658` back logic |
| `menus/menubar.rs:236` LAYOUT, `:576` `checked` | menu slot and tick |
| `panels/bottombar.rs:20-33` `VIEW_MODES`, `:299-327` right side, `:585/:642/:687` tests, `:61` minimum width (`291.0 + 12.0 + PILL_W`) | view button (32 pt), autoAdvance button |
| `panels/compare.rs:29` `culling`, `:578` `prepare` | keys act on the active photo; on-screen photo and Region slots |
| `panels/detail.rs:202, :218` | suppress filmstrip and edit tools in the stage |
| `shortcuts.rs:1506` `tool_panel`, `:1688` `library_grid`, `:695` `keyboard_owned` | key ownership |
| `space_hand.rs:35`, `panels/second/views.rs:51`, `panels/scopes.rs:666` | Detail-only behaviours; decide per case |

`menus/run.rs:37` (`panel()`): opening any edit tool forces `view = Detail`. That is a correct "leave Cull to edit" path, but `E`/`M`/`C`/`H` must not reach it by accident.

### 3.3 Side docks

`app.ui.left_panel`, `right`, `presets` and the scopes are the visibility truth; `sync` (`docking.rs:1091`) applies them to the workspace each frame and `publish_visibility` (:1115) writes them back, even turning `right == None` into `Edit` when the Tools dock is present. Do not hide panels in Cull by writing these fields. Two safe ways:

- **A (recommended): bypass docking.** In `app/shell.rs` body, call `cull::show` in place of `docking::show`. Docking state is untouched and returns exactly.
- **B:** `app.run("view.allPanels", json!({"hide": true}))` on entry and `{"hide": false}` on exit (`menus/run.rs:1263`). It fails when the workspace is locked, and it also hides a filmstrip.

With A, `cull::show` must do what `docking::show` otherwise does each frame:

```rust
app.mini_map = None;
if !app.drawing_offscreen { app.scope_strip = None; }
crate::panels::map::sync_location_filter(app);        // clears the Map's location filter (session.narrow) outside Map
crate::panels::map::tracks::poll(app, ui.ctx());
app.map_drawn = Default::default();
crate::panels::compare::prepare(app);
crate::panels::map::tiles::end_frame(&app.session, ui.ctx());   // as the fullscreen branch does, frame.rs:773
```

The shell's tool strip (48 pt, `.end(Slot::new("lightcraft.tools"), ...)`) would still show. `AppShell::end` returns `Self` (craft `ui-shell/src/shell/app_shell.rs:837`), so `let shell = AppShell::new(..)...; let shell = if cull { shell } else { shell.end(..) };` should type-check (UNVERIFIED).

### 3.4 Canvas rects

Any main view must set `app.canvas_rect = Some(rect)`; toasts (`panels.rs:152`) and lights-out use it. Set `app.image_rect` to the photo's rect for `ui.pointer` in image coordinates.

### 3.5 Nearest existing models

- `panels/people.rs:71` `show`: smallest full view (header, virtualized scroll, cards, face crops).
- `panels/compare.rs:658` `show`, `photo_tile` (:317): several photos at once, with shared zoom and per-pane 100 % windows.
- `panels/detail.rs:198` `show`: the loupe.
- `panels/bursts.rs`: burst rows, drag to rearrange (`photo.moveToBurst`).
- `panels/detail/filmstrip.rs`: horizontal virtualized strip.

## 4. Commands

### 4.1 Two registries

| | Engine command | UI command |
|---|---|---|
| Table | `crates/engine/src/cmd/<x>.rs` `specs()` -> `cmd.rs:183-230` | `menus/ui_commands.rs:61` `UI_COMMANDS: (id, label, Option<shortcut>, "Menu>Submenu")` |
| Run | `fn(&mut Session, &Value) -> Result<Value>` | arm in one of `ui_commands_1..12`, `menus/run.rs:668+`, `fn(&mut LightcraftApp, &egui::Context, &str, &Value) -> Option<Result<Value,String>>` |
| Enabled | `Enabled` predicate | `ui_enabled(app,id)` `menus.rs:30` |
| Reach | CLI, MCP, window | window and headless UI only |

`run_command` tries `run_ui_command` first, so a UI command of the same id can wrap an engine one (as `library.findSimilar` and `photo.reload` do, to run in the background).

Decide by this rule: run state, stack order, commit, scoring and summary counts are engine commands. View, zoom, panel toggles and stage focus are UI commands.

### 4.2 Engine helpers (`crates/engine/src/cmd.rs`)

`cmd!(id, label, [menu], shortcut, params, enabled, run)`; `cmd!(query ...)` = not journaled; `cmd!(read ...)` = not journaled and read-only. `CommandSpec { explicit_targets: true, ..cmd!(...) }` lets `ids` bypass the selection check. Predicates `always, has_active, has_selection, has_library_selection, can_undo, can_redo`. Params `photo_ids(p, cmd)`, `photo_id(p, cmd)`, `f64_req`, `index_req`, `str_param`, `bool_or`, `bad(cmd, msg)`.

The `params` string is parsed by MCP to build schemas (`crates/mcp/src/command_params.rs`). Start it with `{key: type, key?: type}` and then ` — prose`.

- `s.commit("Label", op)` (`lib.rs:1336`) = one undo step. `Op::Batch { ops }` (`crates/catalog/src/lib.rs:327`) undoes as a unit.
- `s.apply_system(op)` (`lib.rs:1707`, `pub(crate)`) = journaled but no undo step. This is the right path for background face reads.
- `photo.flag` **without** `ids` scans the visible list twice to decide whether to move the selection (`cmd/library/selection.rs:207-226`). Pass `ids` in Cull.
- With auto-write XMP on, `run_command` writes one sidecar per changed photo, synchronously, in the same call (`lib.rs:1290`, `sidecar.rs:1978-2018`). Committing a 17-frame stack writes 17 files on the UI thread. On a network share this will stall. This is a real risk for "commit the stack must feel instant".

### 4.3 Feedback

Rating/flag/label toasts come from `app/cull_toast.rs` (`confirms(id)` whitelist :15). A new `cull.commitStack` shows nothing unless added there or toasted by its caller. `edit.undo` returns `{"undone": label}` and restores flags, not the cursor: Cull must notice the undo itself and move back to that stack.

### 4.4 Existing culling commands

`photo.pick/reject/unflag/cycleFlag`, `photo.rate0..5`, `photo.labelRed/Yellow/Green/Blue`, `photo.analyze`, `photo.moveToBurst`, `library.findSimilar`, `dialog.cull` ("Assisted Culling…"), `panel.bursts`, `view.autoAdvance`, `view.compare`, `view.survey`, `compare.swap/makeSelect/set/topBottom`, `view.zoomToggle`, `view.navigate {zoom?, pan?}`, `view.infoOverlay`, `view.faceBoxes`, `stack.group/toggle`.

## 5. Toolbars, panels, widgets

- `panels::resizable_side(ui, SidePanel { left, id, frame, width, limits, reserve }, |ui| ...) -> Option<f32>` (`panels.rs:80`): returns the new width while dragged; store it in `UiState`. Registers `panel:<id>`.
- `panels::empty_state(ui, rect, title, body, &[EmptyAction], hint) -> Option<&'static str>` (:355); `empty_message` (:327).
- Clickable hand-painted areas: `panels::detail::host::target(ui, key, rect, Target::new(label).tooltip(..).selected(b).list_item().pointer_only().drag())` (`host.rs:217`) -> `HostOutput { response, clicked(), double_clicked(), drag_ended() }`. It supplies role, name, focus ring and keyboard activation.
- `widgets::icon_button(ui, id, Icon, size, active, enabled, "Name (Key)")` (:786) registers `icon:<id>`; `text_button` :636; `segmented` :682; `visible_rows` :969.
- craft buttons: `craft::ui::buttons::Button::new(label).id_salt(..).variant(craft::theme::Variant::GHOST).tooltip(..).show_at(ui, rect)`; menus: `craft::ui::menu::Menu`.
- Icons: `icons::paint(painter, rect, Icon::Stack, color)`. `Stack, Survey, Compare, FlagPick, FlagPickFilled, FlagReject, Star, StarFilled, Eye, Sliders, Info` exist. There is no burst or face-read icon.
- Rating pill: `crate::rating::Rating::new("bottom", rating).show`; stars: `crate::rating::paint_star`.
- Grid helpers worth reusing (`panels/grid.rs`): `thumb_px(pts, ppp)` :34 (256/384/512), `request_thumb(app, id, size, priority)` :843, `selection_ring` :790, `photo_spoken` :999, `follow_active` :580, `wheel_step` :613, `context_menu(app, ui, id)` :1686, `paint_loading_cue` :1066. Thumbnail overlays (stars, flag, label, stack badge): `thumb::overlay(app, ui, &Thumb{..})`.
- Virtualize with `ScrollArea::show_viewport`, allocate `n * cell`, draw only what is visible.

### Theme

`let t = Tokens::get(ui.ctx())`. Surfaces: `chrome canvas grid_bg cell cell_selected skeleton inset divider`. Text: `text text_label text_dim text_disabled`. States: `accent focus hover pressed star pick reject caution error ring_active ring_selected`. On photos: `photo_mark photo_shade photo_text photo_text_dim photo_plate photo_accent photo_caution photo_reject photo_error`, `t.shade(alpha)`, `t.mark(alpha)`. Sizes: `top_bar_h 42 bottom_bar_h 48 panel_w 270 strip_w 48 section_h 57`. Type: `Tokens::role(ui, TypeRole::{Caption, Label, Body, BodyStrong, Title, Heading, Mono, ...})`. There is no best-to-worst tint scale. A new token needs a value in all four `ThemeKind`s (`Charcoal, Midnight, Silver, Paper`, `Tokens::for_kind`).

### i18n

`i18n::tr("English")`; `i18n::tr_format!("{n} photo{}", if n == 1 { "" } else { "s" }, n = n)`; `command_label(id, label)`. English is the key; there is no English file. Feature PRs add English only. Locale files: `locales/<code>.json`, `<code>-formats.json`. `source_strings_use_paintable_symbols` checks glyphs, so paint icons instead of using symbols such as sparkles in strings. Menu paths use an arrow, not a triangle.

### Accessibility and automation

- `widgets::register_response(id, rect, &response)` (:263, preferred), `register(ui, id, rect)` (:224), `register_geometry` (:344, not clickable). Registered ids are what `ui.clickWidget` uses. `cull:{id}` and `cull:{id}:label` are already taken by Compare and Survey tiles; use another prefix, for example `cullStage`, `cullRail:{id}`, `cullRun:{id}`, `cullFace:{n}`.
- `announce_region(ui, accesskit::Role::Region, name)` (:1150), `announce` :1161, `announce_cell(resp, name, selected)` :1211, `announce_live` :1201 for off-focus changes (stack advance, commit result).
- The shell body is already the `Main` landmark, "Photos".

### Toasts

`app.toast(ctx, text)` (1.4 s), `toast_for(ctx, text, secs)`, `toast_error(ctx, text)` (6 s). One toast at a time.

## 6. Keyboard

### 6.1 Pipeline (`shortcuts.rs`)

`handle` (:877) yields when a dialog, prompt, library problem, text field, name edit or recorder owns input. Then `pressed_commands` -> `pressed_in` (:1152) builds a `Vec<String>` of ids by scanning `bindable()` (every UI and engine command), then `ALIASES` (:305), then `fixed_photo_keys` (:1245). Each id goes to `fire_command` (:1348), which routes ratings, grid keys, flags, delete, brush and context keys before `app.run(id, {})`.

### 6.2 Remapping

`ui.settings.keymap: BTreeMap<id, shortcut>`; `""` means none. `app.setShortcut {id, shortcut?, reset?}`; editor in `dialogs/keymap.rs`. `assign` (:141) takes the key from every other command (`conflicts` :129). `RESERVED = Cmd+,` and `Cmd+Q`. `CONTEXTUAL` (:100) is a list of two pairs allowed to share a key. Test `no_press_runs_two_commands_where_control_is_cmd` (`shortcuts/tests.rs:733`) fails if two defaults share a key and are not a pair.

### 6.3 Per-view remaps today

`grid_key_command(keymap, grid, map, fullscreen, id, key) -> Option<&'static str>` (:642) replaces the command a default key fires, for grids and the Map. `map_view_takes` (:686) hides the key in menus. macOS: `native_menu_delivers` (`menus/menubar.rs:76`) says only Cmd, Ctrl and F-key chords go to AppKit; plain letters always reach egui, so a contextual layer over bare keys works on macOS.

### 6.4 Conflicts with the Cull contract, and the recommended layer

Taken by default: `L` tool.linear, `H` panel.remove, `J` view.clipping, `K` panel.keywords, `A` view.visualizeSpots, `S` view.softProof, `F` view.fullScreenPreview, `C` panel.crop, `B` tool.brush, `G` view.gridToggle, `I` panel.info, `/` view.filmstrip, `V` (treatment, `cmd/develop.rs:1216`), `-` view.thumbSizeDown, `,` and `.` focus edit slider, `Space` alias of view.zoomToggle, `Shift+Z` alias "pick and advance", `Cmd+R` app.showInFinder. `P X U 1-5 0 6-9 Z` already mean the right thing.

Recommended: add a scope to bindings.

1. `Bindable { id, label, default, scope: Scope }` with `enum Scope { Global, Cull }`. Keep `None` as the shortcut in `UI_COMMANDS` for `cull.*`, and give scoped defaults in one table:

```rust
// sketch
pub const CULL_KEYS: &[(&str, &str)] = &[
    ("cull.nextStack", "Right"), ("cull.previousStack", "Left"), ("cull.nextFrame", "Down"), ("cull.previousFrame", "Up"),
    ("cull.commitStack", "Enter"), ("cull.skip", "Space"), ("cull.nextFace", "Shift+Z"), ("cull.toggleReads", "/"),
    ("cull.scope", "S"), ("cull.autoAdvance", "A"), ("cull.compare", "C"), ("cull.abCompare", "B"), ("cull.grid", "G"), ("cull.keyMap", "?"),
];
// second keys (vi style): L H J K, as an alias table of the same shape
```

2. In `pressed_in`, when `app.ui.view == ViewMode::Cull && !app.ui.fullscreen && !popup_open`, match this table first, push the hits, and skip any global binding, alias or fixed key with the same chord.
3. Make `binding`, `assigned_elsewhere`, `saved_keys` (:88), `conflicts`, `bound` (:623) and `claimed` (:569) compare within a scope only, so remapping a Cull key does not strip a global one.
4. Teach the shortcuts dialog and Help to list the Cull scope. Extend `map_view_takes` so menus do not advertise a key Cull uses.
5. Refusals need `says_refusal` (:1299) to include Cull ids if Return must explain why it did nothing.

A one-line-per-key extension of `grid_key_command` would work sooner, but it cannot be remapped by the user and its keys vanish if the user rebinds the global command.

**Focus trap.** `keyboard_owned` (:695-745) returns true when any craft control has focus and Enter, Space, Tab or an arrow is pressed. A click gives focus (`panels/scroll_focus.rs:98` comment). So use `.pointer_only()` targets for stage, rail and strip tiles with an explicit roving selection announced by `announce_cell`; or, in Cull, let these keys through unless `panels::scroll_focus::focus_by_keys(ctx)` (:88) says the keyboard put focus there. The second option keeps Tab access and matches AGENTS.md rule 21.

`Enter` in a grid opens Detail (`pressed_in`, `grid` branch); it does not apply to Cull because `library_grid` is false there.

## 7. Images

### 7.1 Requesting

All in `render.rs`. `app.renderer.request(slot, job, priority)` :1346 dedupes on the job key and replaces a queued job of the same slot. `request_quick(slot, QuickJob, priority)` :1424 for stand-ins. Draw with `app.renderer.textures.get(&slot)` or `renderer.thumb(id)` :2008, and `tex.id()` (never `tex.tex.id()`: the view may be a GPU-native texture).

Jobs come from the session (`crates/engine/src/media/session.rs`):

| Need | Call |
|---|---|
| grid/rail/strip thumbnail | `panels::grid::request_thumb(app, id, thumb_px(pts, ppp), prio)`; draw `renderer.thumb(id)` |
| photo at display size | `session.loupe_job(id, w, h, crop)` :533 -> `Slot::Main`; `render_job(id, w, h, before, crop)` :87 for tiles |
| instant stand-in | `session.quick_view_job(id, max_edge, crop)` :651 (cached view render, else embedded JPEG, else thumbnail) -> `Slot::Preview` |
| 100 % camera JPEG | `embedded_full_job` :703 -> `Slot::QuickFull` |
| 100 % window | `region_job` :553 -> `Slot::Region` (drive it through `panels/detail/window.rs`, `region.rs`) |
| face close-up | `session.face_job(photo, session.face_view(photo, face_rect), edge)` :396, then `renderer.want_variants(n)` and `renderer.variant(job) -> Option<&Tex>` :2268. Cut from the camera JPEG when sharp enough; cached in memory and on disk; edge rounds to 16, up to 512 |

Priorities in use: hover 105, stand-in 110, Main 100, QuickFull 98, Before 90, look-ahead 86, Compare tiles 60, windows 58, compare thumbs 30, bursts panel 12, on-screen grid 10, filmstrip 8, off-screen 5, prefetch 4, background 3. Suggested for Cull: stage as the loupe; current-stack rail thumbs 30; run strip 8; face crops are fixed at `VARIANT_PRIORITY` 6 (`render.rs:545`), below on-screen thumbnails, so either raise it or call `request(Slot::Variant(job.key), job, 40)` before `variant`; next stacks' thumbs 5.

End each main view with `app.renderer.evict_thumbs(&Default::default())` (:3196); it keeps what was asked for this frame.

A new `Slot` variant must be handled in `texture_options` (:821), `renders_for_display` (:1214) and `is_view` (:844). Prefer the existing slots.

### 7.2 Decision quality

`app.loupe_shown: Option<(PhotoId, &'static str)>` is set at the end of every loupe draw. Values: `"render"`, `"cached"` = our rendering; `"embedded"` = camera JPEG (up to 2560 px); `"small"`, `"thumb"`, `"none"` = not enough; `"hover"`. `ui.inspect` exposes it as `loupe.source/pending/failed`. Decide whether an "embedded" preview that covers the view counts as decision quality. For most cameras it is sharp enough to judge focus at fit size, and accepting it makes Return usable much sooner. A failed render (`renderer.failure_of(Slot::Main, id)` :2108) must also unlock Return, or a corrupt raw blocks the run.

### 7.3 Look-ahead

`panels/detail/look_ahead.rs`: `update` prepares up to `prep::MAX_AHEAD` (20) photos in the direction of travel plus one behind, in `visible_shared()` order, into `Slot::QuickAhead(0..AHEAD_SLOTS = 6)`. It does not know stacks. Down arrow wants the next frame of the stack and Right wants the recommended frame of the next stack. Change `targets_at` (:105) to accept an explicit list, for example `app.cull.ahead: Vec<PhotoId>` = [next frame, previous frame, next stack's landing frame, the one after it].

`loupe_timing.rs`: steps closer than `FAST_STEP_SECS` 0.25 s skip the full render until the photo stays `SETTLE_SECS` 0.12 s. The "Rendering…" pill appears after `RENDERING_AFTER_SECS` 0.5 s.

### 7.4 Per-frame housekeeping

`panels::compare::prepare` (`compare.rs:578`) runs before the view. When `view != Detail` it calls `media.set_on_screen(None)` and **releases `Slot::Region`, `region_view` and `region_tiles`**. If Cull uses the loupe and this is not changed, zooming to 100 % re-renders the window every frame. Both tests of `ViewMode::Detail` there must include Cull.

## 8. Background work

- `tasks::spawn(app, label, kind, work, done)` (`tasks.rs:52`), `spawn_tracked(app, label, kind, cancel, work, done)` (:66). `done` runs on the UI thread with `&mut LightcraftApp`. One OS thread per task (`lc-task-<label>`), no pool, so batch large jobs. Tests: `tasks::wait(app, ctx, timeout)`.
- Long engine jobs follow the pump pattern: a worker owned by `Session`, plus a cheap `x.pump` query command called each frame. Read `crates/engine/src/cmd/focus.rs` with `focus_scan.rs` (paced, resumes per library, commits in batches) as the model for face reads, and add the call in `app/frame.rs:191-196`.
- Rows in the activity stack: `session.activity.start(kind, title, Cancel::{Yes, No, Flag(arc)})`.
- `session.prep` builds previews for the view in the background, following `background_prep` (`app.rs:1151`).

## 9. Engine data the Cull view can and cannot use

- `photo.analysis: Option<Analysis>` = `{ sharpness: 0..100, clipped, group: Option<u32>, best, rank }` (`crates/catalog/src/model.rs:486`).
- Bursts: `catalog.burst_index()`, `burst(n)`, `bursts_among(ids, ..)` (`crates/catalog/src/bursts.rs:45-68`). `panels::bursts::bursts(app)` caches rows per visible generation; it is rebuilt O(n) after each catalog change.
- Stacks (user-visible, collapsible): `Op::SetStack`, `catalog.stack_of(id)`.
- Faces: `photo.meta.regions: Vec<Region { rect, kind, name, .. }>` (`crates/meta/src/lib.rs:99`), rect normalized to the upright photo. `lightcraft_faces::yunet::Face` has `score` and five `landmarks` (:52), but **landmarks are not stored**; `face.detect` returns them and the scan uses them for alignment only.
- Missing: eyes open/closed, expression, facing, per-face focus and light, confidence, "too close to call", keep score. Facing can be derived from the landmarks; per-face focus and light from a face crop. Eyes and expression need a model. Its licence must pass AGENTS.md rule 26.

## 10. Control protocol and CLI

`lightcraft --control 7980` serves JSON lines on loopback. Handler: `control.rs:588` `handle`. The same handler answers headless requests. Main methods:

| Method | Params |
|---|---|
| `engine.execute` | `{command, params}`: any engine **or UI** command |
| `engine.commands`, `ui.menu.list`, `ui.menu.tree` | catalogues |
| `ui.inspect` | UI state, rects, `loupe {photo, source, pending, failed, region}`, tasks, memory, perf |
| `ui.widgets` | `{filter?}` -> `[{id, rect}]` |
| `ui.clickWidget`, `ui.hoverWidget`, `ui.dragWidget` | `{id, count?}`, `{id, toX?, toY?, dx?, dy?}` |
| `ui.key` | `{key, shift?, alt?, cmd?, ctrl?, action?: press/down/up}` |
| `ui.text`, `ui.scroll`, `ui.move/click/drag`, `ui.pointer {events, space: "image"}`, `ui.zoom` | raw input |
| `ui.set` | partial `UiState`, e.g. `{"view": "cull"}` |
| `ui.screenshot` | `{path?, headless?}` |
| `ui.resize`, `ui.render`, `ui.dialog.confirm/cancel`, `app.quit` | |

`ui.set {"view": "cull"}` bypasses `view.cull`, so `cull::show` must cope with no run (show the start card).

Headless from the shell, no window or GPU:

```text
lightcraft-cli snapshot --demo -o cull.png --size 1600x1000 --script cull.jsonl
# cull.jsonl
{"method": "engine.execute", "params": {"command": "photo.analyze", "params": {}}}
{"method": "ui.set", "params": {"view": "cull"}}
{"method": "ui.settle"}
{"method": "ui.key", "params": {"key": "ArrowDown"}}
{"method": "ui.screenshot"}
```

`ui.settle` exists only in the CLI script runner (`apps/lightcraft-cli/src/main.rs:1056`). A failed request does not stop the script but makes the exit status non-zero. Key names for `ui.key`: egui's `Key::from_name`, or `enter esc delete left right up down space tab backslash slash [ ]` (`control.rs:267`). `apps/lightcraft-cli/src/bench_cull.rs` (585 lines) already benchmarks culling.

## 11. Recipes

### 11.1 The Cull main view

1. `state/view.rs`: add the variant.

```rust
/// Culling a batch stack by stack: burst rail, stage, reads, run strip.
Cull,
```

2. `app/shell.rs` body (keeps the title bar, bypasses docking):

```rust
// sketch
egui::CentralPanel::default().frame(egui::Frame::NONE.fill(chrome)).show(ui, |ui| {
    if app.ui.view == crate::state::ViewMode::Cull { crate::panels::cull::show(app, ui) } else { crate::docking::show(app, ui) }
});
```

Keep a `ViewMode::Cull => {}` arm in `docking.rs` for exhaustiveness.

3. `panels.rs`: `pub mod cull;`. `state.rs`: `cull_rail_width`, `cull_reads_width`, `cull_reads: bool` with defaults.

4. `panels/cull.rs`:

```rust
// sketch
use egui::{Rect, pos2};
use super::{SidePanel, resizable_side};
use crate::{LightcraftApp, theme::Tokens};

const STRIP_H: f32 = 96.0;
const HEADER_H: f32 = 40.0;

pub fn show(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    if !super::detail::host::live(ui) { return; }
    per_frame(app, ui);                       // the list in 3.3
    let t = Tokens::get(ui.ctx());
    let fill = egui::Frame::NONE.fill(t.chrome);
    egui::Panel::top("cull_header").exact_size(HEADER_H).frame(fill).show(ui, |ui| header(app, ui));
    egui::Panel::bottom("cull_strip").exact_size(STRIP_H).frame(fill).show(ui, |ui| run_strip(app, ui));
    let rail = SidePanel { left: true, id: "cull_rail", frame: fill, width: app.ui.cull_rail_width,
        limits: crate::state::LEFT_WIDTH, reserve: if app.ui.cull_reads { app.ui.cull_reads_width } else { 0.0 } };
    if let Some(w) = resizable_side(ui, rail, |ui| burst_rail(app, ui)) { app.ui.cull_rail_width = w; }
    if app.ui.cull_reads {
        let reads = SidePanel { left: false, id: "cull_reads", frame: fill, width: app.ui.cull_reads_width,
            limits: crate::state::RIGHT_WIDTH, reserve: 0.0 };
        if let Some(w) = resizable_side(ui, reads, |ui| face_reads(app, ui)) { app.ui.cull_reads_width = w; }
    }
    egui::CentralPanel::default().frame(egui::Frame::NONE.fill(t.canvas)).show(ui, |ui| {
        super::detail::show(app, ui);         // sets canvas_rect, image_rect, loupe_shown
        stage_overlays(app, ui);
    });
    app.renderer.evict_thumbs(&Default::default());
}
```

(`SidePanel.width` is read before the closure borrows `app`, so the borrow should pass; the closures borrow `app` mutably one at a time.)

5. `panels/detail.rs`: suppress what the stage must not show.

```rust
let cull = app.ui.view == crate::state::ViewMode::Cull;
let show_film = app.ui.filmstrip && !fullscreen && !cull;                                              // :202
let right = if fullscreen || cull || app.mask_effects_hidden() { RightPanel::None } else { app.ui.right };  // :218
```

`photo_overlays`, `navigator`, `filter_pill_shown`, `before_after` and `loupe_context_menu` also run; check each in a screenshot. If Before/After is set the stage will split: treat it as Off in Cull.

6. `panels/compare.rs:578-581`: replace both `ViewMode::Detail` tests by Detail or Cull. `compare.rs:29` `culling`: include Cull so keys act on the active photo alone (`target_active` :217); then `fire_grid_key` (`shortcuts.rs`, arrows in `culling` views) and `advance` (:207) need a Cull arm.
7. `app.rs:1166`, `app/frame.rs:347`, `:460`, `app.rs:420`: include Cull.
8. `menus`: section 11.4. `view_back_command`: add before the `Detail` arm

```rust
} else if app.ui.view == ViewMode::Cull {
    app.ui.view = app.ui.grid();
```

9. Tests: extend the view lists in `bottombar.rs:585/:642` and `apps_in_every_view` (`menus/menubar/tests.rs:1075`); add `tests/cull.rs` (11.5) and a scene in `tests/port_screenshots.rs` (`all.push(view("view-cull", json!({"view": "cull"}), 1))`).

### 11.2 A sidebar section ("Culling runs")

1. `sidebar.rs`: variant `Runs`; `ALL: [SidebarSection; 6]` with its place; arms in `id()` ("runs"), `title()`, `empty_hint()`, `header_hint()`. `SidebarLayout` appends unknown-to-old-settings sections last, so existing users see it at the bottom. Update the order tests in the same file.
2. `panels/left.rs:178-203`:

```rust
SidebarSection::Runs => {
    let rows = app.session.cull_runs().len();          // new engine accessor
    section(app, ui, s, rows, runs_rows)
}
```

3. New `panels/left/runs.rs`, declared in `left.rs`:

```rust
// sketch
use super::rows::{SideEvent, SideRow, SideSpec, side_list};
pub(super) fn runs_rows(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    let runs = app.session.cull_runs().to_vec();
    let rows = runs.iter().map(|r| SideRow::new(format!("run:{}", r.id), "flag", r.name.clone()).count(Some(r.left))).collect();
    let selected = app.session.cull_run().map(|r| format!("run:{}", r.id));
    let out = side_list(ui, SideSpec::new("runs", crate::i18n::tr("Culling Runs"), app.ui.show_counts).selected(selected.as_deref()).flat(), rows);
    for event in out.events {
        if let SideEvent::Activate(key) = event { let _ = app.run("cull.resume", json!({"id": key.trim_start_matches("run:")})); }
    }
}
```

4. `panels/left/sections.rs:344` `header_button`: add the arm (a `+` that runs `view.cull`, or `None`).
5. `panels/left/rows.rs:1172`: `"runs" => Some(SidebarSection::Runs)`.
6. Widgets appear as `sidebarSection:runs`, `source:run:<id>`, `sidebarEmpty:runs`. Commands `view.sidebarSection`, `view.sidebarMoveSection` and `ui.set {sidebar}` pick the section up from `ALL`.

### 11.3 An engine command (`cull.commitStack`)

New file `crates/engine/src/cmd/cull_run.rs`; in `cmd.rs` add `mod cull_run;` and `v.extend(cull_run::specs());`.

```rust
// sketch
//! A culling run: commit a stack as one undo step.
use lightcraft_catalog::{Flag, Op, PhotoId};
use serde_json::{Value, json};
use super::{CommandSpec, always, bad, cmd};
use crate::{Result, Session};

fn ids(p: &Value, key: &str, cmd: &str) -> Result<Vec<PhotoId>> {
    p.get(key).and_then(Value::as_array).ok_or_else(|| bad(cmd, format!("missing list `{key}`")))?
        .iter().map(|v| v.as_u64().map(PhotoId).ok_or_else(|| bad(cmd, format!("`{key}` must be photo ids")))).collect()
}

fn commit_stack(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "cull.commitStack";
    let (stack, keep) = (ids(p, "stack", C)?, ids(p, "keep", C)?);
    if let Some(stray) = keep.iter().find(|k| !stack.contains(k)) { return Err(bad(C, format!("photo {} is not in the stack", stray.0))); }
    let mut ops = Vec::new();
    let (mut picked, mut rejected) = (0, 0);
    for id in &stack {
        let photo = s.catalog.photo(*id).filter(|p| !p.deleted).ok_or_else(|| bad(C, format!("no photo {}", id.0)))?;
        if keep.contains(id) {
            if photo.flag != Flag::Pick { ops.push(Op::SetFlag { id: *id, flag: Flag::Pick }); picked += 1; }
        } else if photo.flag == Flag::None { ops.push(Op::SetFlag { id: *id, flag: Flag::Reject }); rejected += 1; }
    }
    if !ops.is_empty() { s.commit("Commit Stack", Op::Batch { ops })?; }
    Ok(json!({"picked": picked, "rejected": rejected, "stack": stack.len()}))
}

pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!("cull.commitStack", "Commit Stack", [], None,
        "{stack: photo ids, keep: photo ids} — keep those photos and reject the others of the stack that have no flag yet; earlier picks and rejects stay; one undo step → {picked, rejected, stack}",
        always, commit_stack)]
}
```

Test it in `crates/engine/src/tests/` (module list in `crates/engine/src/tests.rs`), modelled on `tests/bursts.rs`: build photos with `Photo::new` and `Op::AddPhoto`, `s.execute(..)`, assert flags, `s.execute("edit.undo", ..)`, assert restored in one step. The command appears in CLI, MCP and `engine.commands` with no more work. Cite it as `cmd:cull.commitStack` in `docs/parity-checklist.md` only if a row covers it: `cargo xtask parity` checks that cited ids exist, not that every command is cited.

### 11.4 A UI command with a key (`view.cull`)

1. `menus/ui_commands.rs`, after `view.survey`: `("view.cull", "Cull", Some("Shift+N"), "View"),`. `Shift+N`, `Shift+B`, `T` and `Q` did not appear as defaults in my search of `ui_commands.rs` and `engine/src/cmd`. `Cmd+R` needs `app.showInFinder` moved first (owner decision).
2. `menus/menubar.rs` LAYOUT "View": insert `"view.cull"` after `"view.survey"`. By my count this reaches exactly 40.0. Put the other `cull.*` entries under a `"Photo"` submenu (`"@Culling"`) or give them no menu.
3. `menus/menubar.rs:576` `checked`: `"view.cull" => Some(u.view == ViewMode::Cull),`.
4. `menus/run.rs` `ui_commands_2`:

```rust
"view.cull" => crate::panels::cull::enter(app),   // Result<Value, String>, like compare::enter_compare
```

5. Optional: `ui_enabled` in `menus.rs:30`; `panels/bottombar.rs:20` `("cull", Icon::Stack, ViewMode::Cull, "Cull (Shift+N)")` runs `view.cull`.
6. Keys that act only inside Cull: section 6.4. Tests in `shortcuts/tests*.rs` use `h.request("ui.key", ..)`.

Failures you will meet: `every_menu_command_has_a_place_in_the_layout`, `every_menu_fits_a_laptop_screen`, `no_press_runs_two_commands_where_control_is_cmd`, `source_strings_use_paintable_symbols`, the bottom-bar overlap tests.

### 11.5 A headless test and screenshot

Add `mod cull;` to `tests.rs`, then `tests/cull.rs`. Unit tests here see crate-private state; public-API accessibility tests go in `crates/ui-egui/tests/it/` (`landmarks.rs` is the model, using `egui_kittest`).

```rust
// sketch, from tests/bursts.rs and tests/port_screenshots.rs
use std::time::Duration;
use lightcraft_catalog::{Analysis, Flag, Op, PhotoId};
use serde_json::json;
use crate::headless::Headless;
use crate::tests_fixtures::SyntheticLibrary;

const T: Duration = Duration::from_secs(20);
const SETTLE: Duration = Duration::from_secs(120);

/// Two bursts of real 64x48 PNGs: a b c, d e.
fn cull() -> (SyntheticLibrary, Headless, Vec<PhotoId>) {
    let library = SyntheticLibrary::with_photos("cull", 5);
    let mut app = library.app();
    let mut ids = app.session.visible_cloned();
    ids.reverse();                                  // the view is newest first; capture order here
    for (i, id) in ids.iter().enumerate() {
        let analysis = Analysis { sharpness: 80.0 - i as f32, group: Some(if i < 3 { 1 } else { 2 }), best: i == 0 || i == 3, ..Default::default() };
        app.session.catalog.apply(Op::SetAnalysis { id: *id, analysis: Some(analysis) }).unwrap();
    }
    let mut h = Headless::new(app, [1600.0, 1000.0], 1.0);
    let r = h.request("engine.execute", json!({"command": "view.cull"}), T);
    assert_eq!(r["ok"], true, "{r}");
    assert!(h.settle(SETTLE));
    (library, h, ids)
}

#[test]
fn return_keeps_the_frame_rejects_its_siblings_and_undoes_as_one() {
    let (_library, mut h, ids) = cull();
    let flags = |h: &Headless| ids[..3].iter().map(|id| h.app.session.catalog.photo(*id).unwrap().flag).collect::<Vec<_>>();
    h.request("ui.key", json!({"key": "Enter"}), T);
    assert_eq!(flags(&h), [Flag::Pick, Flag::Reject, Flag::Reject]);
    h.request("engine.execute", json!({"command": "edit.undo"}), T);
    assert_eq!(flags(&h), [Flag::None; 3]);
}
```

- Keep the fixture alive longer than the `Headless`; renders read its files.
- `h.app.widgets` finds rects by id; `ui.clickWidget` clicks; `h.painted_text()` returns the text drawn.
- Return inert while loading: `h.app.renderer.set_offload(Box::new(RenderGate::holding(open.clone(), |s| s == Slot::Main)))` (`headless.rs`, test-only) holds the render until `open.set(true)`. `fails` and `holds` are plain `fn` pointers, so they cannot capture. Note `settle` waits for in-flight work, so use `step()` while the gate is shut.
- Pixels: `let img = h.paint();` gives an egui `ColorImage`; encode with `lightcraft_codecs::encode_png` as `save` does in `tests/port_screenshots.rs`. There is no golden-image comparison in this path; tests assert relations between rects and pixels.
- `tests/render_fixtures.rs` `RenderFixture::new(tag, n).session()` gives real 24 MP PNGs, up to 4 tests at once. Use it only for zoom and quality tests.
- Demo screenshots: `Session::with_demo()`; or `LC_SHOTS_DIR=<dir> LC_SHOTS_ONLY=cull cargo test -p lightcraft-ui-egui --lib -- port_screenshots --ignored --test-threads=1`.
- `Headless::busy` (`headless.rs`) lists what `settle` waits for. A new pump or worker outside `tasks` must be added there or tests will race it.

## 12. Scale risks at 1,000,000 photos (UI side)

| Where | Cost |
|---|---|
| `compare_step`, `make_select`, `set`, Home/End, `extend_selection` | `visible_cloned()` or a filtered copy per key press |
| `panels::bursts::bursts` / `all_bursts` | rebuilt over the whole view after each catalog change, so after each flag |
| `photo.flag` without ids | two linear scans |
| `LookAhead::position` | near-first search, whole list on a miss |
| visible list | small edits are followed incrementally (`view_followed`), but the shared list is still re-made as a new generation |
| disk cache budget | 1.5 MiB per photo (`DISK_CACHE_PER_PHOTO`), about 1.5 TB at 1M photos by that formula |

A Cull run should hold its own immutable `Arc<[Stack]>` (stack -> frame ids, plus a `HashMap<PhotoId, (stack, frame)>`), built once in a task when the run starts. Then stepping, counters and look-ahead are O(1) and independent of the visible list. None of these costs was measured here.

## 13. Not checked

- No build, test or run. Snippets may need small fixes.
- Whether a non-exhaustive ViewMode match exists in `apps/lightcraft-web`; apps use `ViewMode` in tests only as far as grep showed.
- Where the egui key for `?` lands: `parse` relies on `Key::from_name("?")`, and `key_matches` compares Shift exactly, so the default may have to be `Shift+?` (as `Shift+{` is for the brush, `shortcuts.rs:330`).
- Second-window behaviour in Cull (the contract does not mention it); `SecondView::Loupe` follows the active photo and probably works unchanged.
- Whether craft's `AppShell` keeps focus state sane when the end slot disappears for one view.
