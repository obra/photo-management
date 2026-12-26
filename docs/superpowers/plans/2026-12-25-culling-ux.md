# Culling UX Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Deliver a cohesive photo-first Teststrip culling UI grounded in the existing approved visual prototype.

**Architecture:** Keep commands, session state, view generation and presentation safety intact. Replace only presentation hierarchy/layout via existing egui/theme/widget machinery in individually reviewable worktrees; integrate after the current baseline runtime gate. No new dependencies.

**Tech Stack:** Rust, egui, existing Craft UI/theme tokens, real CLI snapshots and native linked tests.

**Spec:** `docs/superpowers/specs/2026-12-25-culling-ux-design.md`

## Global Constraints

- Follow `docs/design.md` unbending rules: real seen guards, capture order, loud hidden counts, human-only decisions, original safety and bounded frame cost.
- Real command targets, focus and accessibility states; no fake IDs, values or data. No untested original-file operations.
- Work/test on Dot cloud using the existing private GitHub build workflow when native compilation is needed; no Mac testing, no new dependencies, no user originals.
- Separate worktree per task from product candidate `1f9d93417`; root integrates and runs real screenshot/behavior proof. Do not change frozen validation branches or publish before review.

## Review Focus

- Narrow width and pending/sizing frames: actual controls must remain accessible and not overlap the image or activity status.
- Long or hidden stack: bounded stop/stack rendering; hidden count persists, no unshown frame receives a decision.
- Failed/unknown reads: informative actual empty state, no recommendation or face metrics hallucinated.
- Real keyboard/pointer action and undo: same commands and presentation context, no stale or dropped event.
- Large grid and background tasks: responsiveness and stable stage geometry, no new unbounded query or overlay.

## Tasks

1. **Cull stage, stack rail, run strip and run cards** (`panels/cull/{mod,pictures,keys}.rs`, existing cull tests). Owner base. Provide compact header, large photo stage, actual thumbnail stop cards, progress and key hints, coherent primary action, start/end cards. Keep actual presentation/context. Test narrow width and selected/hidden/protected context with real controls. Root will capture real screenshots and compare to archived model.
2. **Review board and backlog** (`panels/cull/{board,calendar}.rs`). Owner store. Photo contact-sheet rows, true seen/hidden/selected states, intentional empty state, calm commit action and actionable calendar/next-sitting. Test fully displayed row and partial/hidden row behavior remains exact and keyboard focus intact.
3. **Reads side panel** (`panels/cull/reads.rs`). Owner reads. Actual measurement cards, explanatory empty/unavailable states, clear verdict and reserved footprint, no unmeasured claims. Review all real screenshot states; provide visual QA checklist.
4. **Shell, lenses, grid and filmstrip** (`app/shell.rs`, `shell_nav.rs`, `panels/{topbar,grid,detail/filmstrip}.rs` and their tests). Owner brand. Coherent compact chrome, segmented real lenses, responsive source counts, purposeful grid/filmstrip; preserve virtual bounded geometry. Test exact selection/filter, keys, responsive real rectangles and accessibility.
5. **Activity and import controls** (existing background activity widgets, `import_shell.rs` and tests). Owner ingest. Remove obstructive floating progress during cull without hiding meaningful problems; display real progress/status/controls in one calm place. Test actual pause/resume/cancel and narrow unobstructed layout.

## Verification and integration

- [ ] Source-level independent review against spec and no behavior regressions; merge worktree commits in deliberate order on a presentation-only branch.
- [ ] Locked all-target native source check and private linked tests. Keep existing baseline runtime verdicts separate from new candidate.
- [ ] Run real `proof/proof_teststrip.py` and narrow cold experiment on copied fixtures on Dot cloud. Recheck actual linked source/selection/undo/board/paired decisions and UI accessibility.
- [ ] Visually inspect real stage, board, progress, grid, backlog/start/end screenshots at target sizes; reject clipped widgets or misleading states, and iterate on any actual issue before product merge.
- [ ] Deliver representative actual screenshots, precise test outcome, and outstanding limitations to Jesse. No release or real catalog operations.
