# Jump to a date without filtering the Library

## Intent
A lifetime archive needs direct movement through time. A date destination is navigation, not a search or a decision. Keep the Timeline's existing filtering semantics and the large grid's approximate scrub rail; offer an exact destination in the current collection header without adding a permanent row.

## Approach
A date picker could select/filter the date, synthesize an active-photo change, or scroll to an exact visible card. The first two change the collection or current decision target. Choose the last: a year/month/Undated menu in the existing 44-point header, available only when the source actually uses a capture/import/edit date order. Show present dates in visible order, with the first shown exposure of each date as the destination. A bounded index is built only while the picker is open; do not assume date order is monotonic through hand-made stacks. No all-catalog query or physical companion duplication.

Reuse the existing contact-sheet exact viewport anchor mechanism for both normal and virtual grids. A deliberate destination has a stricter current layout generation requirement than a Review return, and restores only an actual visible exposure, never a hidden file or a changed collection. Real wheel/page/rail input, route/source/filter/sort changes, or a stale pointer release win over the destination. The following Review excursion preserves the newly presented place. Neither action edits selection, the frozen Review run, marks, original files or catalog data.

## Acceptance
- The real button and popup are accessible and do not reduce the Library viewport height at compact/desktop widths. Non-date order does not expose an enabled date action.
- Actual dated filtered fixtures in Photo/Square Grid land on the first shown month exposure near the viewport top; selected exposures remain selected and may stay offscreen. Return from Review preserves the exact new viewport within one point.
- The large path measures only bounded virtual sections; the picker scans at most 1024 metadata records in a live pass, never on a closed frame. A stale month press after a source change does nothing.
- No user library, extra dependency, durable format change or new file action is required.
