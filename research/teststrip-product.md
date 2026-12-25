# Teststrip product thinking: what to carry into the new app

Source repo: `prime-radiant-inc/teststrip` at `c56f2d30` (2026-09-14, Apache-2.0, the owner's own code).
Target repo: `obra/photo-management` at `a85e76c7e` (LightCraft fork).

Path shorthand (all under the Teststrip repo unless marked LC):

- `D/` = `docs/design-spikes/2026-07-16-culling-redesign/`
- `S/` = `docs/superpowers/specs/`
- `P/` = `docs/superpowers/plans/`
- `App/` = `Sources/TeststripApp/`, `Core/` = `Sources/TeststripCore/`
- `LC:` = path in `obra/photo-management`

Evidence tags:

- **[owner]** a ruling or quote attributed to Jesse by name in the doc or code.
- **[spec]** in a spec the owner approved, but the wording is the agent's.
- **[sim]** from the simulated persona panel (`D/user-panel.md`, `S/2026-07-08-teststrip-ux-persona-synthesis.md`). LLM personas, not real users.
- **[code]** I opened the source and confirmed it.
- **[unverified]** stated in a doc, not confirmed in code.

A rendered screenshot of the validated mockup (1440x900) is at
`research/mockup-e/mockup-e.png`.

---

## 1. The owner and the owner's library

- One photographer, decades of photos. The owner's real Teststrip library is "130k-photo library that's mostly RAW", originals over SMB (`S/2026-08-20-adaptive-preview-system-design.md:8`). Design mock shows 486k originals / 412k geotagged; the first design doc targets 500k baseline, 1M stress. The current request says a million plus.
- Local corpus: 194 files = 79 JPG, 79 RAF, 36 DNG; family and travel heavy (`P/2026-07-06-calibration-study.md`). Preview tests used 10 to 102 MP Canon / Fuji / DNG, 2007 to 2025.
- The owner has old Sigma/Foveon X3F files (`docs/architecture/raw-decode-capability.md:22`). Teststrip could never decode them and says so honestly. CRW is also in the owner's world.
- The owner already has Adobe-style sidecars: 79 with `photoshop:SidecarForExtension` (`docs/dogfooding.md`). Existing `IMG_1234.xmp` must be adopted when unambiguous; new ones are `IMG_1234.CR2.xmp`. LC already uses the `IMG_0001.CR3.xmp` form (`LC:crates/engine/src/sidecar.rs:55`).
- **The owner's own library is not burst-heavy.** "much closer to [the one-shot archive]" than a wedding (`D/narrative-research.md:535`), and "Culling a 90s shoebox archive is a first-class use of this mode, not a fallback" (`D/tutorial.md:29`). The new request says "many of them in bursts". Both shapes must feel native in the same mode.
- Daily output need: resized JPEGs, optional EXIF/IPTC carry (`S/2026-07-06-jesse-shippable-alpha-design.md`, Decisions) **[owner]**.
- The owner folders by `YYYY/YYYY-MM-DD` and confirmed no month level is wanted (`S/2026-07-12-default-card-import-destination-design.md:24`) **[owner]**.

---

## 2. Explicit owner decisions

### 2.1 Shell and navigation

| Decision | Ref |
|---|---|
| "filters should ALWAYS be persistent when switching to any view or mode. if i've filtered in the library and go to cull... I still want those filters." | `S/2026-07-14-global-filter-persistence-design.md:9` |
| One sidebar of **sources** (nouns) and six **lenses** (Cull, Grid, Loupe, Timeline, Map, People = Cmd+1..6). Lens switch never changes source or selection; source switch never changes lens, except a source the lens is disabled on falls back to Grid | `S/2026-08-07-unified-shell-design.md:25-85` |
| Any import is cullable, "or really any search" | same `:33` |
| "People respects the source": People over an import is "who's in this shoot" | same `:40` |
| Compare, A/B, cull grid are transient sub-modes of Cull, not lenses | same `:49`, `:210` |
| Live query = smart collection; frozen membership = set. Two different words, two sections | same `:114`, `P/2026-08-07-unified-shell.md` table at 6696 |
| Post-import = thin toast + Start culling, fades after about 10 s into the Activity bell as a receipt. The old banner (about 280 pt, nine buttons, "problems read as tasks") was deleted | same `:18`, `:30`, `:156` |
| Sidebar sources mean "sets of photos", not progress meters. No in-flight counts there | same `:151` |
| An import that imported nothing gets no sidebar row; the bell receipt is its only record | same `:99`, `App/UnifiedSidebarPresentation.swift:22` [code] |
| Folders and Recent Work stay as sidebar sections | same `:54` |
| Map must scope to the source too, including hand-picked sets and the selection (showing the whole catalog silently was a bug) | same `:239` |
| Work sessions are not a container: "photos that are part of a job work session" is a kind of search | git log, commit adding `SetQuery.workSession` |
| "No back-compat, anywhere" while nobody else uses the tool | same `:8`, `:46` |

### 2.2 Culling

| Decision | Ref |
|---|---|
| Mockup E is the validated layout: "this feels reasonable" | `D/tutorial.md:215` |
| "when I'm working through a group of photos, I should be all-in on those photos" (killed the all-bursts left rail) | `D/tutorial.md:219` |
| "you work in a burst at a time, then the next" | `D/tutorial.md:223` |
| Up/Down inside the stack, Left/Right between stacks; axes match the layout | `S/2026-07-13-cull-stack-rail-design.md` |
| Return keeps the staged frame, rejects undecided siblings, **never** touches a sibling already picked; toast discloses the protected picks | `App/AppModel.swift:7298` [code] (ruling 2026-07-11) |
| Return on a frame already rejected = force-pick, toast says `(was X)` | `S/2026-07-16-culling-flow-implementation-design.md:44` |
| Undo is offered inside the toast; the whole stack commit is one undo unit; no timed auto-revert | same, item 2 |
| Return before the frame is rendered **arms** the commit: render jumps the queue, commit fires on landing, any other input disarms | `S/2026-07-30-blaze-through-correctness-design.md:21` |
| Prefetch = whole current burst + landing frames of next 3 stacks + previous stack's landing frame | same |
| Hover-revealed P / X / star targets on the loupe for mouse users | `App/CullLoupeHoverControlsPresentation.swift:4` [code] |
| Ghosts: "Derive, don't store". "Gone is gone" (U after an override never resurrects the AI suggestion) | `S/2026-08-06-autopilot-ghost-derivation-design.md:21-60` |
| Keyword proposals are ambient, "no big deal", never drive a count or a nag | same, item 2 |
| Completion shows no AI ink: it is "purely about the user's decisions" | same, item 3 |
| Per-stop suggestion chip on the run strip was removed because it disagreed with the completion count | `test/scenarios/cull-025-run-strip-completion.md:553` |
| Hiding pick/reject tallies mid-cull was rejected; remaining count is load-bearing for pacing | `S/2026-07-09-focused-workspaces-design.md`, section 10 |
| Set-wide totals stay visible (the "KEEP-set-totals-as-is" HUD ruling), but in a scoped pass the cluster shows the scope's own numbers | `App/CullHUDPresentation.swift` [code], commit `0f5a3631` |

### 2.3 Machine reads

| Decision | Ref |
|---|---|
| The reads card is a "fast triage cue", not a justification. One line of tiny donuts plus one verdict word. "No-call stays pure silence" | `S/2026-07-29-reads-card-glyph-line-design.md:13-24` |
| Face tile = crop + corner dot + always four donut chips: eyes, sharpness, facing, light. Smile goes to hover: "a non-smiling face is not a defect" | `S/2026-07-31-per-face-report-cards-design.md:18-35` |
| Roll-up is prominence-weighted. The rail dot answers "is anyone I care about ruined", not "is any face imperfect" | same, item 1 |
| No single magic score; typed signals ("not one magic verdict") | `S/2026-07-01-teststrip-design.md:157` |
| AI labels are applied automatically with provenance and shown as unconfirmed; only confirmed values reach XMP, export, or file operations | `S/2026-07-14-machine-label-provenance.md` |
| Name the action "Find Best Shots"; "Copilot" became "Review" | `S/2026-07-08-teststrip-ux-simplification-proposal.md:110` |
| Local-first models; local HTTP server (LM Studio, Ollama) supported; cloud only by opt-in | `P/2026-07-03-teststrip-usable-alpha.md:254-265` |

### 2.4 Files, metadata, export

| Decision | Ref |
|---|---|
| Originals are never modified. The only relocation is the explicit, confirmed reject sweep | `S/2026-07-01-teststrip-design.md`, `S/2026-07-06-...:17` |
| **File renaming on import stays OUT** | `S/2026-07-06-jesse-shippable-alpha-design.md:17` |
| Catalog is truth, XMP is an automatic mirror; no "latest mtime wins" | `S/2026-07-01-teststrip-design.md:139` |
| Keywords, caption, creator, copyright flow to the sidecar like ratings do (ruling 2026-07-10) | `test/scenarios/inspect-005-describe-editing.md:8` |
| Out-of-band sidecar edits are re-scanned at catalog open and on demand (ruling 2026-07-11) | `Core/Metadata/SidecarRescanService.swift:22` [code] |
| Export collisions: one prompt per batch before anything is written (Replace All / Keep Both / Cancel) | `Core/Export/ExportService.swift:96` [code] |
| Naming a face with a name that already exists attaches to that person, no duplicate (ruling 2026-07-10) | people scenario cards |
| RAW + JPEG is one photo. RAW is primary. No unbond UI, no RAW/JPEG toggle | `S/2026-07-15-raw-jpeg-bonding-design.md` |
| Auto-rotation is corrective only, applied without provenance chrome, overridable with Cmd+[ and Cmd+] | `S/2026-08-17-auto-rotation-design.md` |

### 2.5 Scope exclusions the owner set for Teststrip

Lightroom catalog migration, photo editing, watched folders, iOS, Lytro, production packaging, cloud (`P/2026-07-03-...:254-265`, `P/2026-07-06-teststrip-feature-wave-backlog.md:5`).
The LightCraft base already ships editing, Lightroom import and auto-import. That is a scope change the owner chose by picking the base. Do not remove them; do not spend effort extending them either.

---

## 3. Tastes and pet peeves

**Peeves, with the incident that revealed each:**

1. **Looks stuck.** Import "felt janky and looked broken until it eventually imported" (several commit bodies). Gate: finish the whole loop "without once wondering whether the app is stuck" (`S/2026-07-06-...:51`). Targets: first feedback within 1.5 s, first thumbnail within 10 s. The cause was catalog queries inside the render path, not the backend (600 images: 32 s of silence to 0.75 s after caching, `P/2026-07-06-teststrip-import-experience.md`).
2. **Losing filters on a mode change** (section 2.1).
3. **Cropped thumbnails.** The owner called it out: grid cells were forced to 3:2. True aspect ratio in the grid is required (git log; `P/2026-07-03-...:513`). The mockup's own stage crops, which is an artefact of its synthetic art. Fit the photo, never crop it.
4. **Click feels weird.** The grid recentred on every selection so the thumbnail moved from under the pointer. Rule: pointer selection never scrolls; only keyboard selection does.
5. **App talks to its author.** "speaks to its author, not to a photographer" (`S/2026-07-08-...proposal.md:8`). Banned: "signals", "scope", "provider", raw floats, pipeline names. Use "photos" (not photographs or frames), "Not analyzed yet", "What Teststrip sees".
6. **Status dressed as navigation or as chores.** "Status is not navigation" (`S/2026-07-09-...:47`). One quiet Activity item; badge only when the owner must act.
7. **Same fact in two places.** "One home per fact", "every count in exactly one place".
8. **Curated-looking stack names** ("First kiss"). Machine facts only: filename range, count, time (`D/mockup-shared-spec.md`).
9. **Overconfident AI.** One-click "Apply People 759 photos at 90%" was judged unsafe (`S/2026-07-14-machine-label-provenance.md:17`). A recommendation that cannot be defended is not shown (`D/tutorial.md:163`).
10. **Silent hiding.** Hidden counts must be shown wherever anything narrows the view.
11. **"96 more queued" pile-ups.** One progress row per kind of work.
12. **Retyping** the import destination, the byline.
13. **Focus stealing** by automation while the owner works.
14. **Naming a face group without seeing it.** Review shows every face large, prune, then name.
15. **Dead controls.** Omit zero-count rows; do not disable them. A no-op key must explain itself (three silent Returns "read as the app hanging", `App/AppModel.swift:7275` [code]).

**Tastes:** dense, dark, calm; monospaced counts; machine labels in mono; one accent; keyboard first with bare keys; pointer as a peer for clicks but never required; verbs on buttons ("Move 71 to Trash", never OK); progressive disclosure, "important when you need it, not when you don't" (`S/2026-07-11-...:7`); one glyph per concept; ship working things and "finish what you touch, don't defer" (`AGENTS.md:17`); "The bar is 'Jesse can dogfood it,' not synthetic budgets" (`AGENTS.md:11`).

---

## 4. Invariants

1. Original bytes are never written.
2. An AI-origin unconfirmed value never counts as a decision, never reaches a sidecar, never drives export, move or trash. Every destructive path uses the *confirmed projection* (`metadata.confirmedProjection`, used in `App/CullCompletionPresentation.swift` [code]).
3. Any user action replaces the AI value. A removed or dismissed AI value is remembered (`removed_ai_labels`, `rejected_face_people`) so a re-run cannot bring it back.
4. One home per derivation. The keep/toss word, the donut line, the star and the auto-cull planner all call one scorer so they cannot disagree (`Core/Evaluation/CullingQualityScore.swift` [code]).
5. Navigation never waits on rendering. Decisions made on a frame require that frame to have been seen at decision quality.
6. Browsing never reads originals from slow volumes: "Pulling originals from NAS during ordinary browsing is a product bug" (`S/2026-07-01-...:88`).
7. No "no data" state may look like "good". No dot means nothing known.
8. Every feature gets an end-to-end check that asserts catalog truth, including negatives (nothing written before confirm).

---

## 5. The cull UX contract

### 5.1 Vocabulary

- **Run**: a pass over a source. **Stop**: a burst or a standalone photo, in capture order. **Stack**: frames shot within seconds, or near-duplicates. **Staged frame**: what is on stage. **Star (gold)**: recommended frame. **Sparkle (purple)**: unconfirmed AI suggestion.

### 5.2 Start card (Cmd+R in Teststrip, or "Cull these" on any source)

`211 photos · 63 stacks (batch is 34% bursts)`; lens choice (Everything / Potential Picks / Likely Issues) with permanent `Showing 96 of 211 - 115 hidden by lens`; toggles Auto-advance (on), Land on recommended frame (on); Return starts.

Bug to avoid: shipped code computes the burst percentage as `stackCount / photoCount` (`App/CullStartCardPresentation.swift:15` [code]). It should be photos that are in multi-frame stacks over all photos.

### 5.3 Keys (Teststrip contract and shipped map, `App/AppModel.swift:245-300` [code])

| Key | Action |
|---|---|
| Right, L / Left, H | next / previous stop; lands on the star, else frame 1 |
| Down, J / Up, K | next / previous frame in stack, clamped; on a standalone photo walks photos |
| Space | skip: always decision-free, records "skipped" if undecided |
| P / X / U | pick / reject / clear flag |
| Return | commit stack. Standalone: pick and advance (contract). Shipped Swift instead shows "No stack to promote - P picks this frame" |
| Cmd+Z (Backspace also in mockup) | undo; commit is one unit; cursor returns to the frame |
| 1-5, 0 | stars, clear |
| 6 7 8 9 V, - | red yellow green blue purple, clear colour |
| Z / Shift+Z | 100% toggle, locked position and level across the stack / jump to nearest face, cycles |
| I | EXIF overlay: off, exposure, full |
| / | faces panel |
| F | expand background faces |
| A / S | auto-advance / scope cycle (all, undecided, picks, rejects) |
| G / C / B | grid / compare / A-B of the current stack; Esc returns |
| , and . | keep A reject B / keep B reject A |
| ? | key map overlay |
| Cmd+[ , Cmd+] | rotate |
| Cmd+1..6 | lenses |

All bare keys remappable. Keys work regardless of which pane has focus, never inside a text field.

**Conflicts with LightCraft's defaults** (`LC:crates/ui-egui/src/menus/ui_commands.rs:64-260`, `shortcuts.rs:299-335` [code]): Space is zoom toggle; `C` crop, `B` brush, `S` soft proof, `H` Remove, `J` clipping, `L` linear gradient, `K` keywords, `A` visualise spots, `F` full-screen preview, `/` filmstrip, `I` Info panel; Cmd+1..6 are Edit sections; Cmd+R is Show in Finder. P, X, U, Z, 0-9 and G agree.
Recommendation: a cull-context key layer that remaps while the cull lens is active. The Map view already does this (`shortcuts.rs:644-659`), so there is a pattern to copy. Keep the develop keys outside the cull lens.

### 5.4 Semantics (from the mockup's CORE block, lines 545-720 [code])

- `landing(stop)` = recommended frame if one is awarded, else first frame. In a filtered scope: the landing frame if in scope, else first in-scope frame.
- `decide(P|X)`: undo entry only on a real change. With auto-advance: next undecided frame forward in the stack, then wrap to earlier undecided, else next stop. `U` never advances.
- `commit()`: staged frame becomes P (forced); siblings keep an existing decision, else X; ghosts count for nothing; toast; next stop.
- Walking past the last stop opens the completion card. So does deciding everything. Skipped frames do not block completion in shipped code (`App/CullCompletionPresentation.swift` [code]).
- Counts: mockup buckets are disjoint, precedence picked, rejected, never viewed, skipped, undecided. Shipped `neverViewed` overlaps `undecided`. Use the disjoint version so the numbers add up to the total.
- Zoom resets on stop change, holds within a stop.
- Shipped toast copy, observed live: `Kept smoke-7.jpg · rejected 1 · kept your pick of smoke-9.jpg · Cmd+Z undoes`; plural `kept your picks of 2 siblings`. Known defect: `rejected N` counted siblings already rejected. Count only new rejects.
- Armed commit copy: `Rendering full preview... will keep when ready`; if it can never render: `Preview unavailable - not committed`.

### 5.5 Prefetch (pure function, portable as is)

`App/CullPrefetchPlanner.swift` [code]:

```
warmAssetIDs(stops, stagedAssetID, nextStackCount = 3, landingAssetID) -> [AssetID]
order: staged; later frames in burst; earlier frames nearest first;
       landing of next 3 stops; landing of previous stop; de-duplicated
```

All at 3200 px level. Stale undispatched requests are cancelled on every selection change.
LC has `LookAhead` in `LC:crates/ui-egui/src/panels/detail/look_ahead.rs` (direction-aware, `BEHIND = 1`, memory-budgeted via `prep::MAX_AHEAD`). It follows the flat visible list. Feed it stop order instead.

### 5.6 Accounting line

`854 photos · 326 stacks · ✓ 15 · ✕ 5 · ⊘ 12 skipped · ◌ 3 unviewed · ✨ 96 awaiting · hidden 11 · 834 left`
Zero segments are omitted; the stack segment is omitted when there are none (`App/ScopeLinePresentation.swift` [code]). Counter form in the run: `47 of 211 · stack 12 of 63 · frame 3 of 17 · filename`.

### 5.7 Completion

Counts, then mini-runs on stable number keys that never renumber: 1 undecided, 2 skipped, 3 never-viewed, 4 review sparkles, 5 export, 6 move rejects. Ceremonies: Export picks, Move rejects to folder, Move rejects to Trash, Review picks, Save picks as a set. Relocation writes a manifest and has Move Back. Footnote says nothing was moved or deleted during the run.

### 5.8 Resume

`Resume run - 62% decided`, to the exact frame. Decisions made elsewhere are respected. Shipped gap: resume works only through the start card; choosing the Cull lens alone does not resume (cull-032). In the new app make entering a source with an open run resume it.
Teststrip kept viewed/skipped sets in a JSON file beside the catalog, never in it (`App/CullRunTracker.swift` [code]).

---

## 6. Validated layout: `D/mockup-e-workstation-v3.html`, rebuild spec

Line numbers refer to that file. Verified against the CSS (lines 38-275) and by rendering it.

### 6.1 Frame

```
columns: 168px | 1fr (min 0) | 318px
rows:    34px top | 1fr (min 0) | 48px strip | 30px status | auto hint
+--------------------------------------------------------------+
| TOP 34: TESTSTRIP · CULL   batch title          lens · hidden |
+--------+-----------------------------------------+-----------+
| RAIL   |                 STAGE                   |  FACES    |
| 168    |        photograph, nothing else         |  (flex)   |
| current|                                         +-----------+
| burst  |            toast (bottom 26)            | WHOLE     |
| only   |                                         | FRAME     |
+--------+-----------------------------------------+-----------+
| RUN STRIP 48: pills for bursts, thumbs for single photos      |
+--------------------------------------------------------------+
| STATUS 30: counter | progress | spacer | zoom, S, A, ? chips   |
+--------------------------------------------------------------+
| HINT auto: key legend, dismissed for good by ?                |
+--------------------------------------------------------------+
```

At 1440x900 the stage box is about 920 x 736 and the photo box fills it.
Type: base 11px/1.45 system sans; all machine facts in a mono face. Micro label: 9px mono, uppercase, tracking .14em, faint.

### 6.2 Colours

| Role | Value |
|---|---|
| app background / stage | `#0b0c0f` / `#08090c` |
| panel / raised panel | `#12141a` / `#181b22` |
| line / stronger line | `#252a34` / `#2e3442` |
| text / bright text / dim / faint | `#cfd4dd` / `#e8ebf0` / `#828a99` / `#5a6272` |
| accent: navigation and current | `#57d0b8` |
| recommendation, stars | `#e6b354` |
| pick, green | `#4cd08a` |
| reject, red | `#ef6461` |
| unconfirmed AI | `#b78df2` |
| amber, too close | `#d9a13c` |
| toast / hint / bar track / name chip / chip | `#1a1e27` / `#0e1013` / `#1d212b` / `#232838` / `#161a22` |

Rank colour, best to worst (0 to 1): `rgb(62,207,142)` to `rgb(217,161,60)` at .5 to `rgb(224,82,82)`.

`faint` on `panel` computes to 3.0:1, below LC's 4.5:1 text rule (`dim` is 5.3:1, red 5.8:1, purple 7.1:1), and the mockup uses 8 to 9px text. Express these as theme tokens and raise size and contrast. Provide a mark besides colour for each state (the mockup already has letters and glyphs for most).

### 6.3 Left rail, 168px

- Header, padding 8/10/7: micro label `current burst` or `standalone`; machine label 600 10px mono, e.g. `RR14_0412-0417 · 6 · 14:02` (it wraps at 168px; give it two lines or widen); then `best [38x4 gradient] worst`, or italic `standalone - J K walk photos`, or `unranked - no read yet`; `✓ decided` in green when done.
- Too-close banner: 9px mono amber on 8% amber: `≈ too close to call - 5·6·7 · no ✦ awarded`.
- Cells: column, padding 8, gap 8, full width (152px), aspect 3:2, radius 5, 1px border. Current: accent border + 2px accent ring. Hover: accent border. Out of scope: opacity .25. In a tie: amber border.
- Cell overlays: number top-left 600 11px; star top-right 13px gold, or `≈` amber; ghost `✨X` / `✨P` bottom-right 10px purple, only while undecided; `› skipped` bottom-left 9px; stars bottom-left, 20px up; decision = full-cell tint (P 32% green, X 34% red) with a centred 22px bold letter; 4px rank bar on the bottom edge, hatched when unscored.
- Added later by owner decision: face roll-up dot top-leading.
- Current cell is scrolled into view (nearest edge). Click goes to the frame.
- Whole rail hides when the source has no multi-frame stacks (`S/2026-07-11-...`, 2a).

### 6.4 Stage

- Padding 14/18; photo box radius 6, 1px line ring, shadow `0 12px 40px rgba(0,0,0,.5)`. Only the photograph, shimmer and toast live here.
- Zoom animates transform .16s ease-out. Shift+arrows pan 9%, or drag.
- Not rendered: 72% dark veil, `RENDERING...` 11px mono tracked .2em, light sweep .7s loop; reduced motion removes the sweep.
- Toast: centred, 26px from bottom, 11px mono, radius 5, padding 6/14, fade .18s, stays 1.8 s.

### 6.5 Right panel, 318px

- Faces section takes the flexible height and scrolls. Header `Faces` + `8 faces`.
- Face card in the mockup: gap 8, padding 6, radius 6, gap below 6; 46x46 crop; 9px dot; name pill; tier word; chips. **Superseded** by the later tile (section 2.3): crop + 9pt corner dot + four 17pt donut chips.
- Background faces collapse to a dashed row of 12px dots; F or hover for detail.
- Empty states: `No faces in this frame`; `Faces too small to read - the panel won't invent chips`; `close-ups hidden · / to show`. Space stays reserved so nothing reflows between frames.
- Whole-frame section below, fixed height slots: verdict pill (keep, toss, mixed, too close, none dashed), signal rows, rationale box min 50px, ghost note min 36px dashed purple. **Signal rows superseded** by the one-line donut row with words Focus, Motion, Framing, Looks, Eyes, Face, Eye sharp.

### 6.6 Run strip, 48px

- Gap 8, padding 0 12, horizontal scroll, current kept in view.
- Burst = pill: height 34, radius 17, 9x18 swatch, 9px mono label, then `✓` when fully decided or `✨N`. (The `✨N` chip was later removed by the owner.)
- Single photo = 54x36 thumb, radius 4, mark top-right. Out of scope: opacity .3.
- Shipped code windows to 12 stops (`App/CullRunStripPresentation.swift:9` [code]). For a run over 100k photos the strip must be virtualised.

### 6.7 Status and overlays

- Counter 10px mono with bold numerals; progress bar max 320px wide, 5px high, `N/35 decided`, counting only user decisions; chips: zoom (only when zoomed), `S scope everything`, `A auto-advance ON`, `? keys`.
- Overlay backdrop 78% black; card max 640px, 92% width, 86vh, radius 10, padding 22/26.
- Key map: two-column grid, sections Move, Decide, Grade, Look closer, Run control.
- Completion card in the mockup: keys 1-6 = picked, rejected, undecided, skipped, never viewed, awaiting. Shipped numbering differs (section 5.7). Pick one; I would use the shipped one, since picks and rejects are ceremonies already.
- Review suggestions: grouped by stack, "awaiting your review" and "replaced by your pick/reject", `Confirm N awaiting`, `Dismiss all`.

Not covered by the mockup: Shift+Z, I, G/C/B views, colour labels, start card, resume, mouse targets, key remapping. Compare: mockup C (burst board) was left as the candidate for `C` (`D/tutorial.md`, outcome).

---

## 7. Numbers worth keeping [code unless noted]

| Thing | Value | Where |
|---|---|---|
| Burst gap | 2 s default, setting 1-30 s; same folder; adjacent-pair chain | `Core/Search/AssetStackBuilder.swift:14`, `App/PreferencesView.swift:62` |
| Visual similarity | vector distance at most 0.05, adjacent pairs only | same `:15` |
| Quality weights | focus 100, eyesOpen 90, faceQuality 80, eyeSharpness 70, motionBlur 60 (inverted), aesthetics 50, framing 45; each times confidence | `Core/Evaluation/CullingQualityScore.swift` |
| Too close to call | within 0.03 of top normalised read; two or more leaders means no star | `App/LibraryGridView.swift:7115` |
| Verdict | Keep at 0.7 and up, Toss at 0.5 and below, silence between; needs 2+ signal kinds; exactly 1 kind: "early read - 1 signal" | `App/CullingAssistPresentation.swift:14`, `App/CullReadsCardPresentation.swift` |
| "% sharper" claim | only if the runner-up focus is at least 0.1, else just "sharper" | `App/LibraryGridView.swift:7192` |
| Likely issue | focus <= 0.4, exposure <= .12 or >= .88, both eyes shut, face quality <= 0.1 | `Core/Catalog/CatalogRepository.swift:3507` |
| Likely pick | unflagged, no issue, and focus >= .8 or aesthetics >= .65 or face quality >= .45 | same `:3557` |
| Face grade | red below .33, green from .42, worst measured signal governs; red only if face area >= 2.1% of frame | `Core/Evaluation/FaceReport.swift` |
| Face crop | measured at 16x16; under 8 px is "not measured" | `Core/Evaluation/FaceReportAnalyzer.swift:12` |
| Face identity | AuraFace-v1, 512-d, match distance 1.23, nearest different people 1.284 | `Core/People/FaceSuggestionBuilder.swift:46` |
| Preview levels | 160, 512, 1600, 3200, full | `Core/Preview/PreviewLevel.swift` |
| Grid thumbs | 96 min, 140 default, 220 large, 260 max | `App/LibraryGridLayout.swift:5` |
| Compare set | 8 photos | `App/AppModel.swift:2927` |
| Preview attempts | 3 | same `:2925` |

The focus thresholds are calibrated to Teststrip's own metric (neighbour luminance delta, raw / 0.15). They do **not** transfer to LC's `cull::sharpness` 0-100 scale. Recalibrate. Lesson from the study: uncalibrated thresholds rated 100% of the owner's photos "Toss"; eyes-open flips between near-identical frames about 7% of the time (4 of 56 pairs); motion blur was just 1 minus focus.

---

## 8. Feature inventory

Status from the scenario ledger (`test/scenarios/LEDGER.md`) and code. "Built" means present in source; live verification was mostly September 2026.

**Culling, built:** start card; stack rail; run strip; triple counter; full key grammar; stack commit with pick protection and disclosure; one-unit undo; armed commit; burst prefetch; auto-advance; land-on-star toggle (menu only); scope cycle; zoom lock; pinch zoom to 1200%; face zoom; EXIF overlay; key map; per-face report cards; donut reads line; too-close banner; hover controls; compare of 8 with reject-and-refill; A/B with synced zoom; cull grid; completion and mini-runs; persisted run tracker; Find Best Shots; autopilot flag suggestions; review queue; batch confirm/dismiss.

**Library, built:** true-aspect grid; density presets and zoom; multi-select; grid keys; badges (RAW, RAW+JPEG, availability, preview state); token search with greedy multi-word values, plain-text over names, keywords, captions; `read as:` interpretation line; suggested refinements; add-filter menu; removable chips; six sort orders; Save as live search, frozen snapshot, or manual set; ten smart collections; folder tree; recent work; back/forward history; session restore; Timeline with year ribbon; Map with clusters, place names, top locations; batch metadata (Opt+Cmd+M); default byline; "Saved to sidecar" confirmation; undo stack with labelled groups.

Token fields (`App/LibrarySearchIntent.swift` [code]): `camera lens keyword|tag person folder|path color|label iso rating|stars from|after|since before|until date|day source signal|kind xmp session import|batch`, plus bare words pick/reject, `N stars`. `person:` repeats as AND. `rating` and `iso` are always "at least". Separators `:` `>=` `=`.

**Import, built:** folder in place; card copy to `YYYY/YYYY-MM-DD`, optional second copy; review-and-select window with thumbs before ingest, duplicates hidden by default; content-hash dedupe narrowed by hash and confirmed by bytes; import queue; default destination; sidecar adoption; toast and receipts; sidebar history with Stacks, Skipped, Preview failed, Likely issues, Faces found children; optional analysis on import.

**People, built:** scan; embedding clusters; group review with prune; naming; confirm / not this person; proposed section; key photo; merge; similarity-ranked name completion; contacts seeding; per-photo face boxes and list in the inspector. Not built: split person, manual face box drawing.

**Files, built:** availability states online/offline/missing/moved/stale; reconnect by root; export JPEG and PNG with presets, size cap, metadata carry, collision prompt; reject move/Trash/Move Back; XMP pending and conflict states with three resolutions; diagnostics copy.

**Workers, built:** separate process, one lane per kind, pause/resume/cancel per kind, crash recovery, 3-attempt cap, geocode throttling.

**Known weak spots in the shipped version:** 21 cards with status `Tested-Fail`, most of them stale card text rather than product bugs; no fixture has more than one face per photo, so multi-face cycling was never proven live; per-kind lane concurrency not fully proven; `cull-032` resume gap; full-catalog lists in memory.

---

## 9. Planned or wanted, never built

| Idea | Source | Note |
|---|---|---|
| Context-aware closed eyes (kiss, laugh) | `D/narrative-research.md` section 11 calls it a hard requirement; out of scope in `S/2026-07-16-...` | "never fake it": needs a context model |
| Fallback panel for photos without faces (subject crop, centre crop) | signals inventory, backlog #14 | matters most for the owner's archive |
| Looking down / blink model | backlog item I | |
| Similarity threshold tuning UI | backlog; only the time gap got a setting | LC has both already |
| Strictness knob (conservative to aggressive) | handoff item 3 | |
| Manual merge and split of stacks | noted as new ground | LC has `photo.moveToBurst` |
| People coverage across a shoot, "last photo of this person" warning before trashing rejects | `D/user-panel.md:577` [sim] | cheap once people exist; strong safety feature |
| Reject a whole burst with one key | [sim] Kenji | |
| Shortlist for print, separate from pick | [sim] Ruth | |
| Plain view that hides all AI marks | [sim] Dev | |
| Audit view: machine flagged / I confirmed / I overrode | [sim] Saul | |
| Grouping of re-scanned prints, photos of the same print | `D/tutorial.md` section 1 | visual similarity must work without time |
| Burst board as compare surface | mockup C | |
| Lossless XMP round trip of unconfirmed state | not planned; explicitly excluded | |
| Decision: write `xmp:Rating=-1` for rejects | `docs/architecture/catalog-xmp-sync.md:13` reads it only | open |
| Star concept cleanup (starred photo / set / job) | `docs/product/focused-workspaces-followups.md` | copy only |
| Timeline jump to any moment; work-history search | design concept 1c, backlog | |
| Watermark, sharpening, colour space, filename templates in export | design concept 5f | LC has most |
| Ask in plain language, agents panel | design concept 1b; "full autopilot" in July, then folded into Review | token search is the durable part |
| Video files | backlog item H | LC lists videos |
| Foveon / CRW decoding | raw capability doc | |

---

## 10. Contradictions and which one wins

1. **AI line at completion.** Tutorial section 7 and mockup show it; owner removed it 2026-08-06; the later lifecycle plan and code brought back mini-run 4. Use: no count in the summary, keep the sidebar "AI Suggestions" source. If 4 is kept, label it as an optional pass, not a leftover.
2. **Return on a standalone photo.** Contract: pick and advance. Shipped: explanation only. Use the contract. It makes a shoebox archive and a burst shoot feel the same, which is the stated aim.
3. **Return before render.** Mockup: inert. Owner later: armed. Armed wins.
4. **Reads panel.** Percentages lost to donuts and a word.
5. **Five face chips vs four.** Four, always all four.
6. **Roll-up.** Worst-chip (mockup) lost to prominence-weighted.
7. **Confirm before write vs auto-apply.** Early docs and README lose to auto-apply with provenance.
8. **Scope words.** Use All, Undecided, Picks, Rejects (Teststrip shipped "Unrated", which wrongly suggests stars).
9. **Undecided counting.** Disjoint buckets win.
10. **HEIC previews.** An Apple codec choice. The principle to keep: read the original once, render all levels, few files, small. Pick a format the pure-Rust stack can encode.
11. **"Not focus too much on perf"** (July) was about one prototype stage. The current request is a million images; treat scale as a feature.

---

## 11. LightCraft against this contract (quick check, not a full audit)

Useful and present: `photo.pick`, `photo.reject`, `photo.flag {flag, advance}`, `photo.rate`, `photo.label`, `photo.analyze {ids?, rejectBelow?, pickBest?, stackGroups?, burstGap? = 10, similarity? = 0.93, resetBursts?}`, `photo.moveToBurst {ids?, burst?, index?}`, `stack.*`, `panel.bursts`, `view.compare`, `view.survey`, `view.people`, `faces.*`, `library.source {kind, id?, path?}`, `library.filter` (partial filter), `library.findSimilar`, `view.autoAdvance` (off by default, `LC:crates/ui-egui/src/state.rs:1245`). Filters survive `library.source` changes except album and folder [code, `LC:crates/engine/src/cmd/library/specs.rs:188-235`].

Gaps:

- No run concept: no stops, commit, skip, viewed, resume, completion, or accounting that I found.
- `photo.analyze` **breaks the provenance rule**: `rejectBelow` and `pickBest` write real flags, and `rejectBelow` even turns a photo the user already **picked** into a reject (`LC:crates/engine/src/cmd/cull.rs:144-150`). It also **always marks a best frame**, however small the difference (`:138`), by sharpness alone.
- `Analysis` holds only `sharpness, clipped, group, best, rank` (`LC:crates/catalog/src/model.rs:486`). No per-face signals, no reason text, no origin.
- It runs synchronously over the given ids inside the command (`s.source_now` loop, `:100`), so it cannot be the import-time pass for large sets.
- Bursts need a capture time within `burstGap`; look-alikes without time are not grouped, so scan reshoots are missed.
- RAW + JPEG as one photo: I found no such model by text search. [unverified; confirm in the catalog and import code]
- People: the parity list says no separated clusters, no manual tagging, no writing regions back.
- LC flags have no user/AI origin.

---

## 12. What to carry over, in order

### P0: the product does not feel like the owner's without these

1. **Persistent source + filter + lens shell.** Sources in one sidebar; lenses over them; filters never dropped; scope line always says what is shown and hidden.
2. **The run as an engine object.** Commands such as `cull.start`, `cull.next`, `cull.commit`, `cull.skip`, `cull.undo`, `cull.status`, `cull.resume` (names are my suggestion). Port the CORE state machine from the mockup (lines 545-720) as a pure Rust module with tests, because it is already UI-free. Works for any source, headless too.
3. **Mockup E layout** with the later amendments of sections 2.3 and 10, using theme tokens.
4. **Return, one key per stop,** with pick protection, disclosure, one-unit undo, armed commit, and pick-and-advance on standalone photos.
5. **Burst-aware prefetch** from the pure planner. Test: 20-frame burst at 5 keys a second, no unseen commit.
6. **AI origin on flags and labels** plus a confirmed projection used by sidecar, export, delete, counts. Change `photo.analyze` so it proposes instead of writes. Do this first; retrofitting provenance was one of Teststrip's costliest changes.
7. **Honest recommendation:** noise floor, "too close to call", silence for no-call, hatched for unscored.
8. **Loud accounting, exact resume, completion with mini-runs.**
9. **RAW + JPEG as one photo**, RAW primary, both files moved together, ratings on the RAW.
10. **Nothing slow in the frame path.** No catalog scans, stat calls or counts while drawing. Teststrip's hangs were all of this kind (lstat per row, folder-name stat over SMB, N+1 queries, counts in render).
11. **Offline-safe browsing:** cached previews are the display surface; originals only on 1:1 or explicit request.

### P1: makes it deep

12. Per-face tiles, prominence-weighted dot, face zoom; donut line.
13. Stack building that combines time and look, works without timestamps, has a visible reason ("within 2 s", "looks alike"), and can be merged or split by hand.
14. People: group review with prune, proposed section, "not this person" memory, similarity-ranked name field, coverage per source.
15. Import: review window, dedupe with byte check, saved destination, second copy, queue, toast, receipts, imports as sources.
16. Reject sweep with manifest, Move Back, Trash, and a warning when a reject is the only photo of a person.
17. Token search with interpretation line, chips, and three kinds of save.
18. Activity: one row per kind, pause and cancel, badge only for problems.
19. Smart collections: Picks, Potential Picks, Likely Issues, Not analyzed yet, Rejects, 5 Stars, Needs Keywords, Faces, Text found, Analysis failures.
20. Auto-rotation, default byline, batch metadata, sidecar re-scan.

### P2: beyond Teststrip

21. Burst board compare with refill and face compare; synced zoom A/B.
22. Subject and centre crops for photos without faces.
23. Strictness control calibrated on the owner's own library.
24. Whole-burst reject; print shortlist; plain view; audit view.
25. Kiss and laugh context; looking away.
26. Timeline jump; local HTTP model hook; X3F.

### Leave behind

HEIC decision, macOS security bookmarks, contacts and Apple Vision specifics, the separate worker process (LC has threads and an activity stack), "Autopilot" and "Copilot" naming, the import banner, the all-bursts rail, per-frame percentages, Teststrip's raw thresholds.

### Rules that apply to the port

- `D/narrative-research.md` and `docs/product/narrative-select-reference.md` describe a commercial product. Under LC `AGENTS.md` rules 22 and 23, take behaviour only, describe it in our own words, and do not reuse its feature names or copy. The Teststrip code itself is the owner's and Apache-2.0.
- Every cull action must be an engine command so it works headless; strings go through translation; text needs 4.5:1; colour cannot be the only signal.

---

## 13. Not verified

- I did not build or run either app. Teststrip behaviour claims come from code reading and the ledger's recorded runs.
- `test/scenarios/LEDGER.md` was sampled (status rows and failures), not read end to end. About 120 cards were read by title only; cull-030 to 033 in full.
- LC gaps in section 11 come from targeted searches, not an audit.
- Persona material is simulated. Weigh it as brainstorming.
