# Wave 3: Interface

The task given to each builder, and what its reviewer was told to attack. Made from `scripts/wave3.js`. Section numbers are those of `docs/design.md`; `research/` is beside this folder.


## cullview

### What to build

Part: **the Cull view**, the heart of the product: docs/design.md 8.2 and 8.3. You own crates/ui-egui/src/panels/cull/ (new, several files), its scoped key layer, and the hooks in app/shell.rs, shortcuts.rs, state/view.rs, menus.
Read research/teststrip-product.md sections 2.2, 2.3, 5 and 6 (the owner's contract; look at research/mockup-e.png with the Read tool: it is the layout the owner approved; later decisions in section 2 supersede its chips and percentages) and research/ui-architecture.md completely (sections 3.2, 6.4, 7, 11.1 are recipes for exactly this).
Build:
- The workstation: top line (run name, what is shown and how much is hidden), left rail with only the current stack (header facts, too-close banner, frames in capture order with number, standing tint, recommendation, decision letter and tint, stars, skipped, face roll-up dot), the stage with nothing but the photograph (and the darkened "rendering" state until the frame is at decision quality), right panel (face tiles: crop, corner dot, four tiny donuts for eyes, sharpness, facing, light; prominent faces first, background faces folded to dots; then the whole-frame reads as one line of donuts and one word, the reason in one sentence, honest gaps), run strip (pills for stacks, thumbnails for single photos, only what is visible is built, works for 300,000 stops), status line (47 of 211, stack 12 of 63, frame 3 of 17, name; progress of the person's own decisions; chips for zoom, what is shown, auto-advance, keys), key hints that go away for good with ?.
- The keys of design 8.3 as a scoped, remappable layer that wins over the library's shortcuts only in this view, with pointer equivalents (hover P / X / stars on the stage, click in rail and strip, wheel and pinch zoom, drag to pan).
- Return arms when the frame is not yet at decision quality and says so on the stage; it fires when the frame lands; any other key or movement disarms it.
- Zoom: Z to 100 % where the detail that matters is (the main face's eyes, else the sharpest region, else the pointer), locked at the same place across the stack using the measured shift between frames; Shift+Z steps through faces; panning while locked carries over.
- G the stack as a grid, C compare up to eight frames with synchronised zoom, B side by side with a champion that stays (`,` keeps left, `.` keeps right): inside the Cull view, Esc goes back, decisions work in all of them.
- Toasts that say what happened in words ("Kept 1, rejected 5. 1 already picked stays.") with Undo in them; feedback without colour alone; the live region for screen readers announces the staged photo and decisions.
- The start card (what is in the batch: photos, stacks, single photos, already decided; what to show; land on the recommended frame; auto-advance; Return starts) and the end card (disjoint buckets, each a number key away, what to do with picks and with rejects, "Next: 38 stacks from March 2016"). Starting on a source with an open run resumes with one quiet line that says so and offers to start over.
- Entry points: "Cull these" for any source, selection or search; Ctrl/Cmd+R; from the import's toast; from the backlog.
- Portrait and small windows: rail and panel can be narrow or hidden (/), 900 px wide must work.
Test the walk by keys through the harness: every key of 8.3, focus never lost, typing in a text field never culls, holding an arrow key down keeps up, undo in the grid afterwards. A scenario test culls the whole test shoot by keys and compares the result with truth.csv where the reads claim a winner.

### Second stage

You are building one surface of Teststrip. First read plan/BRIEF.md completely and follow it. Then read docs/design.md in your worktree, and reports/wave1.md and reports/wave2.md (what exists under you, with the exact APIs).
Your worktree is worktree cullview (branch wip/cullview, already checked out). Before your first cargo command run `cd worktree cullview && tools/seedwt`. Commit as you go.
Put new behaviour in new files; touch upstream's large files with the smallest hooks. Others are changing the interface at the same time in their own files; stay in yours.
How to see your work: a realistic shoot to cull is in $WORK/shoot/DCIM/100TEST (98 JPEGs in 24 stops; $WORK/shoot/truth.csv says which frame is the good one; never write into it, copy it). The UI tests' headless harness and `lightcraft-cli snapshot --script` render the real interface to PNG (research/ui-architecture.md sections 10 and 11.5). Render often, at 1440x900 and 1100x700, scale 1 and 2, dark theme first, then LOOK at the PNG with the Read tool and criticise it as a demanding photographer and a picky designer would: alignment, spacing, contrast, clipped text, empty states, what the eye goes to first. Fix, render again. Keep the final set in $WORK/shots/<your-name>/.
Look and feel: quiet, dense, dark; the photograph is the only bright thing; machine facts in the mono face; one accent for where you are, green for picks, red for rejects, gold for the recommendation, purple for machine suggestions; colours are theme tokens with 4.5:1 text contrast; nothing jumps when the frame changes; motion at most 160 ms and none with reduced motion. No emoji. No dialogs in the walk. Every control has a tooltip with its key, a pointer target of at least 24 px, a role and a name for assistive technology.
Never block a frame: no I/O, no scan of the run or the library in the frame path.

The Cull view was just built on this branch by someone else; read its code first. Part: **the review board and the backlog**: docs/design.md 8.4 and 8.5. You own panels/cull/board*.rs (or panels/board/) and panels/backlog/ (new).
Notes: research/landscape.md sections 1, 6, 7, 8, 10; research/teststrip-product.md section 2.
Review board (R in the Cull view): many stacks on a page, one row each, frames in capture order at their true shapes, large enough to judge (adjustable row height, remembered), the proposed keep outlined in gold where the reads name a clear winner, no proposal where it is too close to call (the row says so and needs a choice), arrow keys move, Space or click toggles a keep, a digit keeps that frame, X rejects the whole stack explicitly, Enter opens the stack in the Cull view and comes back to the same place, hold a key (say `.`) to look at the frame under the cursor full size, Return commits the page: only rows fully seen with every picture drawn, only rows with a keep; the rest stays in the backlog and the board says how many. One undo step. The next page is ready before it is asked for. A progress line shows stacks per minute honestly after the first page. Rows that fit two to a line when stacks are small.
Backlog view (a source in the sidebar, "Not culled yet"): a calendar of the whole library, one cell per day, years as rows of weeks, colour by how much is undecided, size of the shoot visible, hover tells ("14 June 2016: 412 photos, 61 stacks, none decided"), click selects the day as the source, Return culls it; keyboard moves through days that have photos; beside it the next sitting ("10 minutes: 38 stacks from March 2016" with why it was chosen), orders to choose from, hours left at the person's own pace once there is a pace, gigabytes held by rejects with the way to the cleanup. No guilt: no streaks, no badges. A library of 25 years must fit and scroll smoothly; colours need a legend and a non-colour cue.
Both work with synthetic libraries of 1,000,000 photos (time a frame).

### What the reviewer attacks

You are the second pair of eyes on one surface of Teststrip, and you fix what you find. First read plan/BRIEF.md, docs/design.md, reports/wave1.md and reports/wave2.md, in the worktree worktree cullview (branch wip/cullview; its target folder is already set up).
Put new behaviour in new files; touch upstream's large files with the smallest hooks. Others are changing the interface at the same time in their own files; stay in yours.
How to see your work: a realistic shoot to cull is in $WORK/shoot/DCIM/100TEST (98 JPEGs in 24 stops; $WORK/shoot/truth.csv says which frame is the good one; never write into it, copy it). The UI tests' headless harness and `lightcraft-cli snapshot --script` render the real interface to PNG (research/ui-architecture.md sections 10 and 11.5). Render often, at 1440x900 and 1100x700, scale 1 and 2, dark theme first, then LOOK at the PNG with the Read tool and criticise it as a demanding photographer and a picky designer would: alignment, spacing, contrast, clipped text, empty states, what the eye goes to first. Fix, render again. Keep the final set in $WORK/shots/<your-name>/.
Look and feel: quiet, dense, dark; the photograph is the only bright thing; machine facts in the mono face; one accent for where you are, green for picks, red for rejects, gold for the recommendation, purple for machine suggestions; colours are theme tokens with 4.5:1 text contrast; nothing jumps when the frame changes; motion at most 160 ms and none with reduced motion. No emoji. No dialogs in the walk. Every control has a tooltip with its key, a pointer target of at least 24 px, a role and a name for assistive technology.
Never block a frame: no I/O, no scan of the run or the library in the frame path.

The surface was just built by someone else: `git log --oneline claude/lucid-cray-w0bqot..HEAD`, `git diff --stat claude/lucid-cray-w0bqot...HEAD`. Do not trust its author's claims. Use it: drive it with scripts of real keys and clicks through the headless harness, render every state, and read every PNG.
Check line by line against research/teststrip-product.md sections 2.2, 2.3 and 5 and docs/design.md 8.2 to 8.5. Hold keys down, mash keys, press Return before pictures arrive, undo across everything, zoom then step then compare then Esc, delete the staged photo elsewhere, unplug the folder during the run, cull a run of one, of none left, and of 100,000 stops, 200 faces in one picture, names 200 characters long, a stack of 400 frames, German text lengths, no reads yet, faces model absent. Look for anything that moves, flickers, lies, scolds or needs a second look. Cull the whole test shoot yourself by keys and note every moment where you hesitated; fix those.
For each defect write the failing test first where a test can hold it, then fix it. Improve what is mediocre; leave what is good alone.
Finish as the brief says, with the whole ui-egui suite run once at the end (split it into parts that run side by side if it is slow). Report: defects found and fixed (one line each), defects left and why, and the paths of the final screenshots.


## grid

### What to build

Part: **the grid and filmstrip at a million photos**. You own panels/grid* and panels/detail/filmstrip.rs, their layout code, and the menu bar's per-frame cost (menus/menubar.rs, minimal).
Notes: research/queries-and-grid.md sections 3.8, 5, 6 (fix E), 7, 8.4; research/previews-and-speed.md section 7; research/ui-architecture.md sections 11 and 12; research/teststrip-product.md sections 2 and 3 (true shapes, never cropped; a click never scrolls the grid).
Build:
- Sectioned layout with f64 offsets, estimated heights refined near the view, an anchor so that nothing visible moves when an estimate is corrected, own scroll handling (wheel, trackpad momentum, keyboard, drag), exact at the bottom of a million photos; patched when the list is patched; window resize and thumbnail size change keep the photo you were looking at in place.
- The time rail at the right edge in place of a scrollbar: years and months, density of photos, tint for undecided, hover shows the date and a small picture, drag scrubs, keys jump by month and year. Falls back to plain position for other sorts.
- Stack cells: one cell, a subtle deck edge, frame count, decided state ("1 kept of 12", "none decided"), the recommended frame's mark; hover scrubs through frames; S or a click on the count expands in place with a bracket around the frames; "Cull this stack". Day headings: "14 June 2016 · 1,204 photos · 212 stacks · 37 to go" with "Cull this day" and select.
- Cells: decision by letter and tint, stars, label, raw+JPEG mark, offline mark, edited mark, at three densities; blank cells never flash white: neutral ground, then picture.
- Filmstrip as a window over the list: same cost at a hundred and at a million.
- Selection by marquee, shift and keyboard over a million photos, count and total size in the status line.
- Thumbnails: ask in scroll direction, drop requests that scrolled away, never more than a screen or two waiting; use the pack store through the engine.
- Per-frame costs: menus and toolbars must not walk the selection or the library; cache by generation.
Measure: an ignored test or example that opens a synthetic library of 1,000,000 photos in the headless harness and reports CPU per frame while scrolling, at rest, on resize, on select all, on flag. Budget: under 8 ms for any frame in release, no frame over 16 ms.

### What the reviewer attacks

You are the second pair of eyes on one surface of Teststrip, and you fix what you find. First read plan/BRIEF.md, docs/design.md, reports/wave1.md and reports/wave2.md, in the worktree worktree grid (branch wip/grid; its target folder is already set up).
Put new behaviour in new files; touch upstream's large files with the smallest hooks. Others are changing the interface at the same time in their own files; stay in yours.
How to see your work: a realistic shoot to cull is in $WORK/shoot/DCIM/100TEST (98 JPEGs in 24 stops; $WORK/shoot/truth.csv says which frame is the good one; never write into it, copy it). The UI tests' headless harness and `lightcraft-cli snapshot --script` render the real interface to PNG (research/ui-architecture.md sections 10 and 11.5). Render often, at 1440x900 and 1100x700, scale 1 and 2, dark theme first, then LOOK at the PNG with the Read tool and criticise it as a demanding photographer and a picky designer would: alignment, spacing, contrast, clipped text, empty states, what the eye goes to first. Fix, render again. Keep the final set in $WORK/shots/<your-name>/.
Look and feel: quiet, dense, dark; the photograph is the only bright thing; machine facts in the mono face; one accent for where you are, green for picks, red for rejects, gold for the recommendation, purple for machine suggestions; colours are theme tokens with 4.5:1 text contrast; nothing jumps when the frame changes; motion at most 160 ms and none with reduced motion. No emoji. No dialogs in the walk. Every control has a tooltip with its key, a pointer target of at least 24 px, a role and a name for assistive technology.
Never block a frame: no I/O, no scan of the run or the library in the frame path.

The surface was just built by someone else: `git log --oneline claude/lucid-cray-w0bqot..HEAD`, `git diff --stat claude/lucid-cray-w0bqot...HEAD`. Do not trust its author's claims. Use it: drive it with scripts of real keys and clicks through the headless harness, render every state, and read every PNG.
Scroll to the bottom of a million photos and move by one point; resize there; change thumbnail size there; expand a stack above the view; import while scrolling; delete the photo under the pointer; switch sort and source quickly back and forth; panoramas 10:1 and tall phone screenshots next to each other; undated photos; one day with 80,000 photos; group by none; 3x and 0.75x scale; right-to-left names; keyboard only. Compare frame costs with your own timer at 1,000 and 1,000,000 photos: they should be the same.
For each defect write the failing test first where a test can hold it, then fix it. Improve what is mediocre; leave what is good alone.
Finish as the brief says, with the whole ui-egui suite run once at the end (split it into parts that run side by side if it is slow). Report: defects found and fixed (one line each), defects left and why, and the paths of the final screenshots.


## shell

### What to build

Part: **the shell: sources and lenses**: docs/design.md 8.1. You own panels/topbar*, panels/left* (the sidebar), the search field, toasts and the activity popover, the home and first-run screens, the loading view at start (apps/lightcraft session start plus a panel), and settings pages for what is new.
Notes: research/teststrip-product.md sections 2.1, 2.4, 3, 8, 9; research/ui-architecture.md sections 2 to 6, 8; research/queries-and-grid.md section 8; research/gaps.md 2.1.
Build:
- Lenses as a segmented control at the top, Ctrl/Cmd+1..6: Cull, Grid, Loupe, Compare, Map, People (map the existing view modes; editing stays one key away from Loupe). Changing the source never changes the lens; changing the lens never changes the source, the filters or the selection. A lens that cannot show a source says why and falls back to the grid. The switcher works before others' views are finished: route to what exists.
- The sidebar as sources only: All Photos, Not culled yet, Picks, Rejects, then Imports, Folders by drive (online dot, free space), Albums and saved searches, Dates, People, Drives and health. No progress meters among them. Sections fold and remember; keyboard and type-to-find; a million photos in 20,000 folders stays instant.
- The account line under the search field: always the truth about the current source, each part clickable ("12 hidden by filters" shows them; "834 to go" culls them).
- Search: tokens as removable chips, completions with counts as you type, an inline message for an unknown field with the nearest one, what the search means in words, recent and saved searches, "Cull these results", never blocks typing.
- Toasts that fade into the activity list; the import's end is a small toast with "Cull these", never a panel of problems. The activity popover: what is running, honest time left, pause, results, receipts.
- Start: a window within a second whatever the library's size, with a quiet loading view that shows progress; first run asks one thing: where are your photos (add folders in place, import from a card, open a LightCraft library found on this machine, bring the older Teststrip's library).
- Loading, empty, offline, error and nothing-found states written in plain words with the next step in them.

### Second stage

You are building one surface of Teststrip. First read plan/BRIEF.md completely and follow it. Then read docs/design.md in your worktree, and reports/wave1.md and reports/wave2.md (what exists under you, with the exact APIs).
Your worktree is worktree shell (branch wip/shell, already checked out). Before your first cargo command run `cd worktree shell && tools/seedwt`. Commit as you go.
Put new behaviour in new files; touch upstream's large files with the smallest hooks. Others are changing the interface at the same time in their own files; stay in yours.
How to see your work: a realistic shoot to cull is in $WORK/shoot/DCIM/100TEST (98 JPEGs in 24 stops; $WORK/shoot/truth.csv says which frame is the good one; never write into it, copy it). The UI tests' headless harness and `lightcraft-cli snapshot --script` render the real interface to PNG (research/ui-architecture.md sections 10 and 11.5). Render often, at 1440x900 and 1100x700, scale 1 and 2, dark theme first, then LOOK at the PNG with the Read tool and criticise it as a demanding photographer and a picky designer would: alignment, spacing, contrast, clipped text, empty states, what the eye goes to first. Fix, render again. Keep the final set in $WORK/shots/<your-name>/.
Look and feel: quiet, dense, dark; the photograph is the only bright thing; machine facts in the mono face; one accent for where you are, green for picks, red for rejects, gold for the recommendation, purple for machine suggestions; colours are theme tokens with 4.5:1 text contrast; nothing jumps when the frame changes; motion at most 160 ms and none with reduced motion. No emoji. No dialogs in the walk. Every control has a tooltip with its key, a pointer target of at least 24 px, a role and a name for assistive technology.
Never block a frame: no I/O, no scan of the run or the library in the frame path.

The shell was just built on this branch by someone else; read its code first. Part: **the archive views**: docs/design.md 7.3. You own panels/archive/ (new) and its dialogs.
Notes: research/import-archive.md section 6.5; research/landscape.md sections 5 and 8; research/teststrip-product.md sections 2.4, 3.
Build, on the engine's ingest.*, archive.*, library.* commands:
- Adding an archive: choose folders, see what is found per drive as it is found (files a second, time left, what is slow or stuck, skip), photos usable at once, pause and quit safely, an end line that adds up (found = added + already here + refused) with the refused listed with reasons and a retry. Import from a card keeps its dialog; it may say "All 1,204 files are copied and checked in 2 places".
- Drives: name, online state, last seen, space, how much of the library is on it, reconnect.
- Health: when each file was last checked, damaged and changed files with what can be done, check now, export a checksum list.
- Storage: where the bytes are, by drive, year, camera, format and state, as a treemap or bars that lead to the photos behind each part.
- Duplicates: groups side by side with what differs, the suggested keeper and why, accept per group or for all exact copies, which marks rejects as the person's own decision, undoable; look-alikes are for looking, never for accepting in bulk.
- Cleanup, the ceremony: contact sheet of exactly what will move, totals per drive, warnings first (last copy, rated, edited, in an album, the only photo of its stack), exclude any of them, "Move 1,204 files (38 GB) to the Trash", progress, a receipt with Put Back that stays available later under Receipts.
- Backups of the library: how many, when, where; back up now; restore with what would change.
- Import of the older Teststrip's library: choose, preview what will come over, run, report.
Every number links to the photos behind it. Nothing here is modal for longer than a question.

### What the reviewer attacks

You are the second pair of eyes on one surface of Teststrip, and you fix what you find. First read plan/BRIEF.md, docs/design.md, reports/wave1.md and reports/wave2.md, in the worktree worktree shell (branch wip/shell; its target folder is already set up).
Put new behaviour in new files; touch upstream's large files with the smallest hooks. Others are changing the interface at the same time in their own files; stay in yours.
How to see your work: a realistic shoot to cull is in $WORK/shoot/DCIM/100TEST (98 JPEGs in 24 stops; $WORK/shoot/truth.csv says which frame is the good one; never write into it, copy it). The UI tests' headless harness and `lightcraft-cli snapshot --script` render the real interface to PNG (research/ui-architecture.md sections 10 and 11.5). Render often, at 1440x900 and 1100x700, scale 1 and 2, dark theme first, then LOOK at the PNG with the Read tool and criticise it as a demanding photographer and a picky designer would: alignment, spacing, contrast, clipped text, empty states, what the eye goes to first. Fix, render again. Keep the final set in $WORK/shots/<your-name>/.
Look and feel: quiet, dense, dark; the photograph is the only bright thing; machine facts in the mono face; one accent for where you are, green for picks, red for rejects, gold for the recommendation, purple for machine suggestions; colours are theme tokens with 4.5:1 text contrast; nothing jumps when the frame changes; motion at most 160 ms and none with reduced motion. No emoji. No dialogs in the walk. Every control has a tooltip with its key, a pointer target of at least 24 px, a role and a name for assistive technology.
Never block a frame: no I/O, no scan of the run or the library in the frame path.

The surface was just built by someone else: `git log --oneline claude/lucid-cray-w0bqot..HEAD`, `git diff --stat claude/lucid-cray-w0bqot...HEAD`. Do not trust its author's claims. Use it: drive it with scripts of real keys and clicks through the headless harness, render every state, and read every PNG.
Walk through the first day with a new library, the thousandth day with a huge one, and a bad day (drive unplugged, disk full, damaged file, search with a typo), by keyboard only and then by pointer only. Check every sentence on screen: plain, short, true, no jargon (design section 2), no scolding, no exclamation marks. Check every count against the engine's answer. Try to delete something by accident. German-length labels, 900 px and 2,560 px wide windows, 400 % zoom, light theme, high contrast.
For each defect write the failing test first where a test can hold it, then fix it. Improve what is mediocre; leave what is good alone.
Finish as the brief says, with the whole ui-egui suite run once at the end (split it into parts that run side by side if it is slow). Report: defects found and fixed (one line each), defects left and why, and the paths of the final screenshots.
