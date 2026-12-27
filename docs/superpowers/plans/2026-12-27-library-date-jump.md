# Library Date Jump Implementation Plan

> **For agentic workers:** Use test-first implementation and independent review. Steps use checkbox syntax for tracking.

**Goal:** Provide exact viewport travel to a year/month without changing the Library's scope or selection.

**Architecture:** An ephemeral, bounded date index is keyed by the current visible layout and typed Library scope. A real popup action creates a one-shot explicit destination ticket using the existing contact-sheet anchor restoration and virtual section measurement contracts.

**Tech Stack:** Rust, egui, existing catalog date grouping and Headless native interaction tests.

**Spec:** `docs/superpowers/specs/2026-12-27-library-date-jump-design.md`

## Tasks
- [ ] Run `panels::grid::date_jump_flow_tests` against the unmodified product; record the missing real control. Add bounded virtual far-month and stale-pointer regression.
- [ ] Implement lazy index and real 44-point header popup in `panels/grid/date_jump.rs` and `panels/grid.rs`. Key by current layout generation/Arc, effective date sort and exact source/selection scope. Scan at most 1024 records per live open pass; no closed-state list scan. Use actual month/year/Undated first rank and register actual widget IDs.
- [ ] Implement explicit `contact_sheet::queue_destination` using existing anchor path (exact current view/revision/generation, no selection or engine command); cancel on stale scope or human scroll. Consume only after a real visible destination, with bounded retry if an overlay covers the first pass.
- [ ] Run small Photo/Square, virtual distant month, stale pointer and prior warm-return tests. Assert no viewport-height change, no count/scope/mark mutation, exact new Review anchor. Run targeted strict Clippy with CI cognitive-complexity and full public CI before merge.
- [ ] Exact candidate actual CPU-headless screenshot and 5k virtual gate; document limitations and ship only after earlier stacked main native/CI gates.
