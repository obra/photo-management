# Culling already in the LightCraft fork, rated against the Teststrip cull-run contract

Scope: read-only code survey. Repo `obra/photo-management` at `a85e76c7e`. No build, test or run was done:
every claim comes from reading code or docs. Paths are relative to `obra/photo-management/crates` unless they
start with `docs/` or `/`. Items I did not open are marked **[unverified]**.
Contract: `prime-radiant-inc/teststrip/docs/design-spikes/2026-07-16-culling-redesign/tutorial.md`
(validated mockup: `mockup-e-workstation-v3.html` in the same folder).

## 0. Verdict

- LightCraft has the *Lightroom* culling model: walk a flat list, press a key per photo. It is polished (instant stand-ins,
  look-ahead, 100 % windowed renders, undo, toasts, remappable keys, headless tests).
- It has **no cull-run concept**: no stops, start card, lens, run strip, counter, skipped/never-viewed, resume, stack
  commit or completion summary. Bursts and stacks are data plus a side panel, not a walk.
- "Assisted Culling" is a one-shot, foreground, serial batch at 512 px that writes **real** pick/reject flags. It is not
  a usable base for reads. Replace the analysis; keep the Compare/loupe/look-ahead/undo plumbing.
- At 1M photos the present analysis path cannot be used: it decodes every file one after another on the UI thread.

## 1. Assisted Culling

### 1.1 Measurements: `pipeline/src/cull.rs` (138 lines, "no learned models")

| Function | Algorithm | Limits |
|---|---|---|
| `const EDGE: usize = 512` (l.8), `fn luma(&Rgb32f) -> (Vec<f32>, usize, usize)` (l.11) | box-resample to 512 px long edge, Rec.2020-weighted luminance, sRGB encoded | 8256 px frame is reduced ~16x, so blur narrower than ~16 sensor px (missed eye focus, slight shake) is averaged away before measuring |
| `pub fn sharpness(&Rgb32f) -> f32` (l.36) | 4-neighbour Laplacian energy, mean per 16x16 block, **90th-percentile block**, `100*(1-exp(-v/0.012))` | finds the sharpest area *anywhere*: a sharp fence behind a soft face scores high. No AF point, face or subject. Responds to noise, texture and exposure/contrast |
| `pub fn clipped(&Rgb32f) -> f32` (l.69) | share of pixels with any channel >= 0.985 or all <= 0.002 | on the decoded source, not the developed look |
| `pub fn signature(&Rgb32f) -> [f32; 64]` (l.76) | 8x8 mean luminance, zero mean, unit norm | no colour; moves with panning, zoom or reframing |
| `pub fn similarity(&[f32;64], &[f32;64]) -> f32` (l.99) | dot product | |

The only quality test is "a blurred demo scene scores 10 points lower" (l.120). There is no evaluation on real bursts.

### 1.2 Command `photo.analyze` "Assisted Culling": `engine/src/cmd/cull.rs:79`

Params `{ids?, rejectBelow?, pickBest?, stackGroups?, burstGap? (10 s, 0..86400), similarity? (0.93), resetBursts?}` ->
`{photos:[{id,sharpness,clipped,group,best,byHand}], groups, kept, stacks, rejected, picked, failed}`.

1. Targets: `ids`, else the selection if > 1 photo, **else everything in view** (l.80).
2. `for id in ids { s.source_now(id, SourceLevel::Thumb) }` (l.98): serial, on the session (UI) thread, holding the
   session. `source_now` (`engine/src/media/session.rs:1048`) loads the *raw/JPEG source* at 512 px via `SourceRef::load_source`
   (`media/source.rs:378`), i.e. the file decoder; it does not go through the preview cache of rendered thumbs. Whether the decoder has a
   reduced path for 512 px per raw format is **[unverified]**. `Session::sources_with` (session.rs:1066) already decodes in parallel but is not used.
3. Every run re-measures every target; nothing is skipped because it is already scored.
4. Grouping `group_bursts(rows, auto, shot, next, gap, same) -> Vec<Option<u32>>` (l.31): sort by *(capture whole second, PhotoId)*;
   link each photo to its next neighbour of another shot when the gap <= `gap` and similarity >= `same`. Union-find; virtual
   copies count as the same shot. It is a single-link chain: no maximum length, no camera/serial check, no drive-mode or
   sequence-number evidence. Photos without a capture time never group.
5. Best = argmax sharpness (l.121). No margin, so two frames 0.01 apart still get a "best".
6. `rejectBelow` writes real `Flag::Reject`, **including over an existing Pick** (l.146: only skips `flag == Reject`). It
   can also reject every frame of a burst. `pickBest` writes real `Flag::Pick` on unflagged bests.
7. `stackGroups` makes collapsed stacks, best on top; photos already stacked are left alone.
8. One `Op::Batch` commit "Assisted Culling" = one undo step. No progress row, no cancel.

`captured` can hold fractions (EXIF SubSec round-trips, `meta/src/exif.rs:39`), but `secs()` (cull.rs:24) and
`stacks::iso_seconds` (`catalog/src/stacks.rs:311`) drop them. A 20-30 fps burst is therefore ordered by PhotoId (import order) inside a second.

Dialog `dialog.cull` (Photo > Assisted Culling…, `ui-egui/src/dialogs/cull.rs`, opened in `menus/run.rs:2318`): **"pick best" is on by default**;
confirm (`dialogs/confirm.rs:251`) runs the command synchronously. Dialog values are `serde(skip)`, so they last for one session (`state.rs:620`).
Not run at import (`docs/parity-checklist.md:99`, partial).

### 1.3 What is persisted: `catalog/src/model.rs:486`

```rust
pub struct Analysis { pub sharpness: f32, pub clipped: f32, pub group: Option<u32>, pub best: bool, pub rank: Option<u32> }
```
`Photo.analysis: Option<Analysis>` (l.464), written by `Op::SetAnalysis` (`catalog/src/lib.rs:224`, applied l.1373, `Aspects::ANALYSIS` l.1095),
in the catalog JSON and journal. `rank` = arranged by hand (`by_hand()`).

Not stored: signature, analyser version, content hash, time, confidence, per-face rows, tentative flag. So results
cannot be invalidated when the algorithm or file changes, and ambiguity cannot be expressed.

### 1.4 Catalog side: `catalog/src/bursts.rs`

- `burst_index() -> HashMap<u32, Vec<PhotoId>>` (l.45), `burst(group)` (l.61, **rebuilds the whole index for one burst**),
  `bursts_among(&[PhotoId], Option<&HashSet<PhotoId>>)` (l.68), `next_burst_id()` (l.86). Each scans all photos.
- Order inside a burst: rank, best, sharpness, time, id. **Not capture order.**
- Queries: rule fields `sharpness` and `bestOfGroup` (`catalog/src/rules.rs:182`; `bestOfGroup` is also true for photos in no burst, l.1401). Smart
  albums/rule sets only: no quick filter, no sort key (`query.rs:105` SortKey).

### 1.5 `photo.moveToBurst` and Window > Bursts

- `photo.moveToBurst {ids?, burst?: number|"new"|null, index?}` (engine/src/cmd/cull.rs): one undo step; first place becomes
  best, takes the Pick flag and the stack top. Refused for a photo never analysed.
- `panel.bursts` (`ui-egui/src/panels/bursts.rs`, 371 lines): rows of 68 px thumbs for *every* burst in view, pick first, drag and drop only.
  Not virtualised; no keys, tint, capture order or decision badges beyond "Pick". Hover shows "Focus N". Index cached per
  visible generation, so any catalog change (each P/X) rebuilds it.
- Info panel line "Focus NN · N% clipped · best of its burst" (`panels/right/info.rs:305`).

### 1.6 Neighbouring machinery worth reusing

| Piece | Where | Use |
|---|---|---|
| Background, resumable, cancellable header scan with `pace`, 200-photo commits through `apply_system` (no undo, no sidecar), "seen" record beside the library headed by a decoder tag | `engine/src/focus_scan.rs`, `cmd/focus.rs`, `docs/focus-points.md` | **Template for the analysis job** |
| Worker plan/measure/apply with progress and cancel | `engine/src/cmd/similar.rs`, `ui-egui/src/find_similar.rs` | Same; its signature cache is memory only |
| YuNet detector: box, score, 5 landmarks (`crates/faces/src/yunet.rs:52`); embedding index file beside library (`engine/src/faces_index.rs`) | `crates/faces` | Per-face crops, identity chip. Landmarks are dropped: `meta::Region {rect, kind, name, description}` (`meta/src/lib.rs:99`). Models are an opt-in download |
| Camera AF point `Photo.meta.focus: Option<FocusPoint{rect,mode,area,tracking}>` | `meta/src/focus.rs` | Where to measure sharpness. **Only Sony ILCE-1 and ILCE-7SM3** |
| `ModePrep.eye_ahead` (default 8) | `engine/src/prep.rs:303` | **A setting with no consumer**: its comment says "the desktop app doesn't yet" show an eye focus strip |

Nothing detects eyes open/shut, expression, face sharpness, face light or head pose.

## 2. Stacks

- `Stack {id, photos, collapsed}`; `catalog/src/stacks.rs`: `stack_of` l.23, `with_collapsed_stacks` l.30, `stack_index` l.46, `group_ops` l.72,
  `split_stack_ops` l.133, `set_top_ops` l.172, `arrange_stacks` l.195, `auto_stack_groups(ids, gap_secs)` l.229, `bracket_sets` l.260.
- Commands (`engine/src/cmd/organize.rs:180-315`): `stack.group` Cmd+G, `stack.ungroup` Cmd+Shift+G, `stack.toggle` S (grids), `stack.setTop` Shift+S, `stack.remove`,
  `stack.moveUp/moveDown`, `stack.split`, `stack.expandAll/collapseAll`, `stack.auto {gap=60, ids?, preview?}`; dialog `dialog.autoStack` "Auto-Stack by Capture Time".
- Auto-stack uses **time only** (whole seconds, gap 60 s). No similarity, camera or exposure check. `bracket_sets` is a sound exposure-span
  detector (>= 1/2 EV), used only by HDR merge.
- Grid and filmstrip show a badge `i/n` that expands/collapses on click (`thumb.rs`, `panels/grid.rs:1572`). Collapse state is a journaled, undoable op.
- **Bursts (`Analysis.group`) and stacks are separate, unsynchronised groupings** unless `stackGroups` was used.
- Rating a collapsed stack changes the top photo only. **[unverified for every command]**
- Scale: `stack_index()` is rebuilt for each arranged query and per grid generation; `group_ops` uses `order.contains` (O(n^2) in stack size).
- RAW+JPEG pairs: the code knows pairs only for sidecar ownership (`engine/src/sidecar.rs:55,1663`, `import_move.rs:42`). I found no catalog-level pairing:
  a pair is two photos, so you cull the exposure twice.

## 3. Flags, ratings, labels, auto advance

- `Flag = None|Pick|Reject`. No provenance: a machine flag cannot be told from a human one.
- Commands: `photo.pick` P, `photo.reject` X, `photo.unflag` U, `photo.cycleFlag` `` ` ``, `photo.increaseFlag/decreaseFlag` Cmd+Up/Down, `photo.flag {flag, ids?, advance?}`,
  `photo.rate0..5` keys 0-5, `[` `]`, `photo.labelRed/Yellow/Green/Blue` 6-9 (second press removes). Purple and `photo.clearLabel` have no key.
  Specs `engine/src/cmd/library/specs.rs:640-900`.
- Shift+key = act and advance (Shift+Z/X/U, Shift+0-9; Shift+P in grids). Fixed aliases, not remappable. Others: `app.setShortcut {id, shortcut?, reset?}`.
- UI path: `fn cull(app, id, params, advance)` (`ui-egui/src/shortcuts.rs:1286`) -> `compare::target_active` -> run -> `compare::advance` (`panels/compare.rs:207`).
  Engine path: `cull()` (`engine/src/cmd/library/selection.rs:208`) keeps the place when a filter drops the photo.
- **Auto Advance**: `view.autoAdvance` (Photo menu, bottom bar toggle `panels/bottombar.rs:305`, Settings > General). `UiState.auto_advance` default **false** (`state.rs:1245`), persisted.
  Goes to the next photo *in view*: not the next undecided, not stack-aware; also fires on U, ratings and labels.
- `step()` (selection.rs:235) does a linear `position` over the visible list per keypress, plus `contains` scans in `cull()`. O(view) per key.
- Flags are written to the log by a separate thread, so a key does not wait for disk (`docs/gaps.md:43`: 0.2 ms per flag at a 300 ms sync; their figure, not re-measured).
- Key collisions with the contract: H Remove, J clipping, K keywords, L linear gradient, A visualize spots, S stack/soft proof, C crop, B brush, V black-and-white toggle (`engine/src/cmd/develop.rs:1216`), F full screen, `/` filmstrip,
  I info panel, Space zoom, Return detail/`tool.done`, Shift+Z pick+advance. The run needs **its own key context**, not new global bindings.

## 4. Compare, Survey, Reference

- `view.compare` Shift+C, `compare.swap`, `compare.makeSelect`, `compare.topBottom`, `compare.set {id, side?, keepSelection?}`. Select vs Candidate; arrows step the candidate through
  the *view*; one shared zoom/pan; sharp 1:1-8:1 windows in both panes; "Rendering…" per pane. Culling keys act on the active pane.
  No keep-A/keep-B key, no tournament, no burst scope, no per-pane focus/face centring (`docs/focus-points.md` lists it as a follow-up).
- `view.survey` N: up to 48 selected photos tiled at **Fit only**, x or Cmd-click removes a tile (`panels/compare/survey.rs`). No synced zoom, so it cannot check focus across a burst.
- `view.reference` Shift+R. Second window (`view.secondWindow`) shares the selection.

## 5. Loupe

- Zoom state is global: `UiState.zoom: Zoom{Fit,Fill,Percent}` and `pan: (f32,f32)`. It is not reset on photo change, so **level and position are already locked between photos**, by omission rather than by a rule:
  it also carries across stacks and shapes.
- `view.zoomToggle` (Z; Space in Detail) (`menus/run.rs:1361`): Fit <-> `click_zoom`; on zoom-in centres on the AF point when `view.zoomToFocus` is on (default) and the photo has one (`focus_pan`, `panels/detail/geometry.rs:304`).
  Stepping to the next photo does **not** recentre. No subject-following lock.
- No zoom-to-face command. `view.faceBoxes` draws boxes only.
- Render ladder: thumb -> camera JPEG ("Camera preview" label) -> render; when zoomed, camera JPEG at full size, then the window render. "Rendering…" pill after 0.5 s (3 s when messages are off) (`panels/detail/info.rs:302`).
- **No decision-quality gate**: P/X act on whatever is shown, including a stand-in. `ui-egui/src/loupe_timing.rs` already records which source was drawn and when (`anyMs/fullMs/sharpMs`), the data a gate needs.
- Look-ahead (`panels/detail/look_ahead.rs`; `render.rs:792 AHEAD_SLOTS = 6` = 5 forward + 1 behind; `engine/src/prep.rs:63 MAX_AHEAD = 20`, default 5): linear in view order and direction of travel, memory budgeted. Not stack-aware.
  With a commit key, the next target is another stack's landing frame, usually outside the window.
- Background preview build starts after 3 loupe steps (`STEPS_BEFORE_BUILD`, prep.rs:438), nearest first.

## 6. Toasts and undo

- `app/cull_toast.rs`: "Flagged as Pick/Reject", "Rated …", "… · N photos". One slot, 1.4 s (`lib.rs:122`), has a close button but **no action (Undo) button**. `photo.analyze` is not in `confirms()` (l.15), so its counts get no cull toast.
- `edit.undo` Cmd+Z / `edit.redo`; `UNDO_LIMIT` 1000, session only. An `Op::Batch` is one undo step, so **stack commit as one unit is free**.
- `show_undone` (`engine/src/lib.rs:2228`) reselects a photo only when all ops touch one photo (`single_photo` l.335). Undoing a stack commit restores flags but **not the position**: the run must return to the stack itself.

## 7. Contract, row by row

Rating: Yes / Partial / No.

| # | Contract item | Exists? | Where | Gap |
|---|---|---|---|---|
| **1. Run** | | | | |
| 1.1 | Run over any batch (search, import, album, folder) | Partial | view + filters; Local folder source before import (`LibrarySource::Folder`) | No run object; the batch is whatever view is open and changes under filters |
| 1.2 | Non-destructive flags | Yes | `Op::SetFlag`; trash is a separate command | `rejectBelow` overwrites picks |
| 1.3 | Automatic grouping before start | Partial | `photo.analyze`, `stack.auto` | Manual, foreground, two unrelated groupings, whole seconds, no camera check |
| 1.4 | Near-duplicates, reshoots, brackets grouped | Partial | similarity >= 0.93 within `burstGap`; `bracket_sets` (HDR only) | Reshoots later than the gap missed; brackets not grouped for culling |
| 1.5 | RAW+JPEG is one photo | No | none found | Needs a pairing model |
| 1.6 | No-burst batches first class | Yes | the flat walk is the only mode | Keep as the degenerate case of the run |
| **2. Start** | | | | |
| 2.1 | Cmd+R / "Cull this batch" | No | `dialog.cull` is analysis settings | Cmd+R is taken: `app.showInFinder` (`menus/ui_commands.rs:359`) |
| 2.2 | Card counts `211 photos · 63 stacks (34% bursts)` | No | | Needs a cheap stop list per batch |
| 2.3 | Lens with permanent hidden count | No | filters hide without accounting | |
| 2.4 | Auto-advance default on | Partial | `view.autoAdvance` | Default off, global |
| 2.5 | Land on recommended default on | No | `Analysis.best` exists | No navigation uses it |
| 2.6 | Capture order always | Partial | sort CaptureDate | Any sort allowed; sub-second dropped; Bursts panel is best-first |
| **3. Screen** | | | | |
| 3.1 | Burst rail: current stack, tint, recommended mark, P/X, tentative marks | No | `panel.bursts` lists all bursts | New panel |
| 3.2 | Machine-fact labels | No | `Burst N` numbering | |
| 3.3 | Stage only at decision quality, explicit shimmer | Partial | "Rendering…", "Camera preview" pills | Informs after 0.5 s; blocks nothing |
| 3.4 | Per-face report cards | No | YuNet boxes, names, embeddings | No eyes, expression, focus, facing, light |
| 3.5 | Context-aware eyes | No | | New model surface |
| 3.6 | Background faces as dot row | No | | |
| 3.7 | Whole-frame read ("Keep read 82% · …") | Partial | Info line "Focus NN · N% clipped" | Raw number, no reasons |
| 3.8 | "No read yet" | Partial | no Info line when `analysis` is None | Silent, not stated |
| 3.9 | "Too close to call", no mark | No | argmax always names a best | Needs noise floor |
| 3.10 | "No faces" / "too small to read" | No | | |
| 3.11 | Run strip | No | filmstrip shows photos, stack badges | Reuse filmstrip painter |
| 3.12 | Triple counter, filename, user-only progress | No | photo counts elsewhere | |
| **4. Keys** | | | | |
| 4.1 | Right/L, Left/H stacks | No | arrows = photo | H, L taken |
| 4.2 | Down/J, Up/K frames | No | arrows = grid row | J, K taken |
| 4.3 | Space skips without deciding | No | Space = zoom | Nothing tracks skipped |
| 4.4 | P / X / U | Yes | `photo.pick/reject/unflag` | |
| 4.5 | Return commits the stack | No | Return = Detail / `tool.done` | One `Op::Batch` |
| 4.6 | Return inert until rendered | No | `loupe_timing.rs` has data | |
| 4.7 | Commit undoes as one unit | Partial | `Op::Batch` semantics | Position not restored |
| 4.8 | Advance to next *undecided*, then next stack | No | `compare::advance` -> `library.next` | |
| 4.9 | 1-5, 0 | Yes | `photo.rate0..5` | |
| 4.10 | 6/7/8/9/V, `-` clears | Partial | 6-9 | Purple and clear have no key |
| 4.11 | Z 100 %, locked in stack | Yes | global zoom/pan | Lock is global; add per-subject alignment |
| 4.12 | Shift+Z nearest face, cycle | No | Shift+Z = pick+advance | Boxes exist |
| 4.13 | I cycles EXIF overlay | Partial | `view.infoOverlay` Cmd+I | I = Info panel |
| 4.14 | `/` faces panel, F expand | No | | |
| 4.15 | A toggles auto-advance | Partial | command exists | No key |
| 4.16 | S cycles scope | No | filter bar flag filters | |
| 4.17 | G/C/B grid, compare, A/B for the stack; Esc back | Partial | G, Shift+C, N on the view/selection | Not stack-scoped; no A/B |
| 4.18 | `,` / `.` keep A/B | No | `compare.makeSelect` | |
| 4.19 | `?` key map | Partial | Help > Keyboard Shortcuts | Not contextual |
| 4.20 | Remappable bare keys | Yes | `app.setShortcut` | Shift aliases fixed; needs a run context |
| **5. Commit** | | | | |
| 5.1 | Toast `Kept 1 · rejected 16` | No | `cull_toast.rs` pattern | |
| 5.2 | Undo in toast (open question) | No | no toast actions | |
| 5.3 | "Sharpest" only when separated | No | | Same as 3.9 |
| **6. AI** | | | | |
| 6.1 | Reads never reorder or hide | Partial | grid not reordered | `stackGroups` collapses, i.e. hides |
| 6.2 | Tentative flags, inert | **No, contradicts** | `pickBest`/`rejectBelow` write real flags | Provenance type needed |
| 6.3 | Review AI suggestions | No | | |
| **7. Finish** | | | | |
| 7.1 | Completion summary | No | | |
| 7.2 | Skipped / never viewed | No | nothing records views | |
| 7.3 | 1-6 jumps to mini-runs | No | | |
| 7.4 | Export picks… | Partial | export of the selection | Not run-scoped |
| 7.5 | Move rejects… (folder/Trash, manifest, undo) | Partial | `photo.trashFiles`, `photo.moveToFolder` | No reject-scoped ceremony or manifest |
| 7.6 | Save picks as set | Partial | albums | Not one step |
| **8. Resume** | | | | |
| 8.1 | Persist run, "Resume 62 % decided", exact frame | No | view state only | |
| 8.2 | Outside decisions respected | Yes, by design | flags live in the catalog | Run must derive progress from flags |
| **Appendix** | | | | |
| A.1 | Whole-stack prefetch + next landing frame | Partial | `look_ahead.rs` | Linear, 5+1 |

Totals over 59 rows: 7 Yes (1.2, 1.6, 4.4, 4.9, 4.11, 4.20, 8.2), 19 Partial, 33 No.

## 8. Problems that matter at 1M photos

1. `photo.analyze` with nothing selected targets the whole view, serially, on the UI thread. At an *assumed* 0.2 s per file, 1M photos is about 55 hours of frozen window.
2. It also keeps a ~280-byte row per photo, builds one op per photo in a single batch and returns a JSON entry per photo.
3. `burst_index`, `next_burst_id`, `stack_index` are full rebuilds on each catalog change that shows them.
4. Per-keypress linear scans of the view (section 3).
5. Growing `Analysis` with per-face rows inside `Photo` would inflate the in-memory catalog and journal.

## 9. Recommendations

1. **Signals store beside the library**, not in `Analysis`: rows keyed by content key + analyser version (whole frame, per face with landmarks, AF region). `Analysis` stays as a compatibility summary.
2. **Background analysis job** copied from `focus_scan.rs`: activity row, cancel, pace, resume, `apply_system` commits. Read embedded previews; measure region crops at native resolution at faces, then AF point, then best tile. Current photo's stack first, then the run, then the rest.
3. **Rank within a burst only, with a noise floor.** Store margin; below it, "too close to call" and no recommendation. Evaluate on real bursts before showing a percentage.
4. **One stack model**: sub-second time + camera serial + drive/sequence data + similarity to the stack, brackets via `bracket_sets`; maintained incrementally; hand edits kept as `rank` does now. Retire the Bursts/Stacks split. Capture order inside.
5. **Tentative flags as a separate field/op** that no filter, export, trash or count reads. Until then set the `pick_best` dialog default to off and stop `rejectBelow` replacing a Pick.
6. **`CullRun` in the engine**: batch ids, stops, position, viewed, skipped, lens; persisted beside the library; decisions stay as ordinary flags. Commands such as `cull.start/next/prev/nextFrame/skip/commitStack/scope/finish/resume`, so the UI, MCP and headless tests share one path.
   `cull.commitStack` = one `Op::Batch`, with the stop recorded so undo returns there.
7. **`ViewMode::Cull` with its own key context**; do not touch global bindings.
8. **Reuse**: loupe and zoom lock, windowed 1:1 renders, `loupe_timing` as the gate, filmstrip painter for rail and strip, Compare panes for C and B, `cull_toast` plus an action button.
9. **Look-ahead by stop**: rest of the current stack, then the next stop's landing frame, then its siblings.
10. **RAW+JPEG pairing** at catalog level before the run ships, or the counts and commits are wrong for pair shooters.

Suggested order: 6+7 on existing groups (usable walk), 4, 2+1, 3, 5 with the review surface, face cards, completion ceremonies.

## 10. Not verified

- Nothing was executed; no timing here is mine. The 55-hour figure is arithmetic on an assumed 0.2 s per file.
- Raw decoder behaviour at 512 px; every command's treatment of collapsed stacks.
- Existing tests, by count only: engine `tests/bursts.rs` 8, ui `tests/bursts.rs` 8, `tests/compare.rs` 36, `shortcuts/tests_culling_keys.rs` 24, `tests_cull_feedback.rs` 17.
