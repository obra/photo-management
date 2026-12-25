# Importing earlier Teststrip libraries

The older macOS app stores a SQLite database in `~/Library/Application Support/Teststrip/catalog.sqlite`. `library.importTeststrip` accepts an explicit absolute `path`, or uses this default on macOS (respecting the old application's application-support override). The command reads the main file and verified committed WAL prefix using the read-only catalog reader; it never opens the SQLite database for writing.

## Command

- Preview: `{"path":"/absolute/copy/catalog.sqlite"}`. This is the default; no catalog records or IDs are allocated, and neither source nor original files are written.
- Apply: `{"path":"/absolute/copy/catalog.sqlite","preview":false}`. Replans against the current library, then applies one undoable catalog batch. It leaves sidecars alone, including on undo/redo.
- `updateExisting:false` (default) preserves nonzero stars, non-neutral flags, existing labels/text and edited rotations. Unset values can be filled. `updateExisting:true` allows older confirmed values to replace those decisions; names and keywords are still merged.
- Results report matched, added, changed, preserved, missing, failed, albums and importBatches counts. Per-record changes and refusals are paginated by `detailsOffset` (default 0) and `detailsLimit` (default 200); `detailsCount` is the full count. Warnings explain unsupported or ambiguous records. A preview is a report, not a frozen transaction; apply calculates it again.

Path matches use Unicode NFC. A case-only match requires the same filesystem entry. A unique old quick hash plus basename is an explicitly labelled *candidate match*, not proof of byte equality; conflicting recorded quick identities and ambiguous candidates are refused. New originals are probed in place by header. Ratings and flags tagged AI-unconfirmed, unconfirmed captions and keywords, machine face detections and unconfirmed suggestions are not brought in. Confirmed person IDs and names are retained without inventing face geometry (catalog format 1002). The People view groups names case-insensitively, including imported labels, and gives a thumbnail only when a real named face is available.

Older raw/JPEG bonds fill only missing decisions, keeping explicit conflicts separate. Static and snapshot sets become ordered albums, and saved queries require exact predicate translation (currently rating-at-least, flag, label). Old ingest sessions with explicit static output memberships become separate albums; individual creation timestamps are retained. No arbitrary hand-made-stack table was found in the examined Swift schema. The importer does not invent a new archive-ingest ledger for old batches, nor translate unsupported queries. Source files are never copied, moved, or removed.

## XMP interoperability

The prior app's `https://teststrip.app/xmp/1.0/` namespace defines `ts:Pick` (pick/reject) and `ts:Rotation` (clockwise quarter-turn degrees). Teststrip reads these with lower precedence than its own settings/flag and the established negative-rating rejection sentinel; it writes equivalent RDF element values when representable. The old Swift parser reads attribute form only, so round-tripping through that old executable is not asserted. It also reads/writes the requested `xmpDM:pick` integer convention (1/0/-1) and writes `xmpDM:good=True` for positive picks. The latter is a documented Dynamic Media property; the pick convention is a compatibility experiment, not a claim of universal Adobe support. False good alone is not proof of a rejection. Clearing a flag or rotation removes stale managed legacy values; unrelated XMP properties survive merges, including equivalent namespace aliases.

Actual legacy production catalogs and external application round-trip behavior still require owner-supplied disposable copies. Synthetic database, WAL, and packet tests never use the owner's library.
