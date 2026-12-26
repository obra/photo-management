# Culling UX redesign

Goal: make Teststrip a photo-first application people want to use for a lifetime of culling, rather than an exposed collection of debug controls. The existing behavior and safety contracts in `docs/design.md` remain authoritative.

## Reference and approach

The archived Teststrip culling prototype (`paused/notes:progress-page/page.html` and `research/mockup-e.png`) is the design reference. Its strong hierarchy, photographic stage, generous stack thumbnails, stop filmstrip, clear read cards, and compact key chips are a better starting point than the first implemented screenshots. The prototype's placeholder imagery and measurements are not product data.

We considered a whole-app visual rewrite, a narrowly cosmetic color/font tweak, and a focused culling workflow redesign. The first introduces avoidable regressions in the inherited editor; the second leaves the present information hierarchy broken. Choose the focused redesign with coordinated shell, culling, board/backlog, measurement and activity treatments, then carry the shared visual language into the grid. Use the existing Rust/egui widgets and theme tokens; retain dark and light theme accessibility. The owner granted autonomy and asked that the UX be improved.

## Design

- Photo-first stage: a quiet neutral surround, no duplicate gray button bar dominating the image. Primary keep/skip and secondary actions must have actual accessible pointer targets; keyboard shortcuts remain the fastest path.
- Compact source header and segmented lenses: show source identity, shown and hidden counts permanently, deliberate active state; content-measured, responsive, no clipping at 1025/1100/1440 logical pixels.
- Stack rail: larger aspect-respecting thumbnail cards, ordinal, meaningful human decision marks and verified recommendation/standing only; consistent focus ring and readable empty/pending states. Preserve capture order.
- Run strip: one stop card per stop with representative actual thumbnail, frame count and selected state, bounded window. A single status row owns decision progress; grouped key hints readable without becoming a wall of text.
- Start/end cards: centered, compact, clear counts, one primary action, explicit scope and options; completed card differentiates picks/rejects/left/skipped/never seen rather than implying machine progress.
- Side readings: legible cards with truthful measured cues, informative unknown/unavailable explanations, reserved width. No inferred verdict, raw numeric model output, or face claims without actual readings.
- Board: reviewable photo contact-sheet rows, measured content and clear selected/pick/hidden/seen state, no empty void. Backlog: clear calendar and next-sitting summary. Only a completely displayed qualifying row counts as seen.
- Activity: background work has one unobtrusive persistent status home, does not cover controls; errors and explicit confirmations stay conspicuous. Import controls reflect actual live command state.

## Unchanged constraints

Original bytes are never implicitly written/moved/deleted. No new photo scans, statistics or decodes in frame path. Presentation stamps, source scope, hidden siblings, bracket protection, existing picks, undo, stale generation checks and pair behavior are unchanged. Never claim machine decisions or fabricated recommendations. All commands remain callable, real focus/accessible names and states preserved, color is never the only signal, and no new dependencies or global color overrides. Use verified theme tokens with readable contrast. Scope is visual hierarchy and interaction polish, not new AI models or a rewrite of the editor.

## Acceptance

Build the real application and inspect actual rendered screens against the reference, not mockups alone. Capture cull stage, strip, board, start/end, backlog and grid at 1440×900 and 1100×700, plus narrow 1025 layout. Verify existing 47-assertion proof and targeted engine/UI regressions; report actual result, render dimensions, and measured first-frame/walk latency, not estimated. Check no covered controls, clipped lens, missing accessibility target, unexpectedly hidden count, stale decision, invented read, order changes, or expensive per-frame full scan. Keep the earlier native acceptance build intact for comparison; merge only reviewed/tested changes.
