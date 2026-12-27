# Archive at one and five million photos: safety and scale

**Status:** proposed next-stage architecture, not an implementation or a passed benchmark. The existing scoped pilot must complete its native runtime qualification before its capabilities are considered shippable. This roadmap complements [the archive follow-through](archive-next.md) and [the design, §7.3](design.md).

## Current boundary

The catalog-only archive inventory, explicit bounded verification, duplicate candidates, earlier states, and pinned incremental catalog backup already exist. The isolated managed-original quarantine and durable synchronous XMP pilot are intentionally narrow:

- Linux only for quarantine execution; canonical managed `Originals/` paths, same filesystem, descriptor-relative exclusive no-replace rename. No Trash, cross-volume removal, or permanent deletion. Catalog records keep their old paths; recovery is through explicit durable receipts and `putBack`, not generic catalog undo.
- At most 128 selected distinct paths, and at most 4096 other resolvable catalog paths for alias preflight. Inaccessible or ambiguous references, unselected companions, shared paths, hardlinks, symlinks, existing sidecars, unknown identities, changed recorded facts, and pending automatic XMP refuse the plan. Sibling enumeration is capped at 4096 entries per directory.
- Receipt/automatic-XMP guards are bounded to 4096 shelf entries/receipt paths, 128 receipt records, and 16 MiB aggregate receipt evidence. Exact receipt identity is required. Unknown or over-budget evidence refuses movement or automatic mirroring. The pilot's XMP writes remain synchronous and default-off; no unfenced background writer is enabled.
- Explicit verification uses bounded batches (default 64, maximum 256 catalog records per pump, default 64 MiB, maximum requested 8 GiB; optional wait capped at two seconds). It does not run automatically on library open. Duplicate listing is historical candidates, not physical equality or authorization to remove anything.
- Catalog-only backups include independently copied catalog segments and earlier points, not originals, sidecars, quarantine receipts, ingest ledgers, culling state, survey products, preferences, or previews. Source-point pins, native locks, destination ownership, and opt-in scheduling protect the current catalog-only workflow.

**These limits are not a million-photo cleanup implementation.** Keep them until the corresponding staged qualification below succeeds. Do not start an implicit scan, backup, original movement, relink, or removal. No new cryptographic hashing or content-unchanged checks; no automatic original-content rereads. An explicitly requested duplicate pair may use exact byte comparison as described below. Tests use simulated disks, disposable synthetic files, and generated catalogs only, never a person's existing library or originals.

## Stage 1 — catalog-owned archive roots

Extend `crates/engine/src/ingest/disk.rs`, `ingest/volume.rs`, `archive/inventory.rs` and the versioned catalog with a compact root ID on enrolled original records. Root records should carry:

- Managed, referenced in place, or explicitly approved movable in-place ownership.
- Durable filesystem identity **and** root-directory identity where the platform supplies them, plus the confidence and provenance of enrollment.
- Original path relative to the enrolled root, last-known mount location and original native spelling. Never authorize movement from a lossy path conversion or case-folded spelling.
- A distinct catalog lineage and physical library-instance identity; a restored or copied catalog must not accidentally become authority for the original physical library. The existing backup source/owner marker and native lock are useful starting points.

The current ingest `volume:` mark identifies a filesystem, not a directory or individual original. Names, drive letters, mount locations and UUIDs alone cannot prove that the root has returned (clones, nested mounts and same-volume directories exist). Preserve unknown legacy affiliations as unknown; do not backfill by guess. Enrollment or relinking is explicit, and a movable in-place root is not inferred merely from an in-place import. Credentials for NAS roots are not catalog metadata.

On macOS the current root-mark helper invokes `df` and `diskutil`, while Linux probes `/dev/disk/by-uuid`; verification may repeatedly call the helper per original. Resolve durable identity once per live mount epoch/root descriptor, then use cheap descriptor metadata and mount/device identity for individual entries. Invalidate on root or mount replacement; retain separate scheduling lanes per observed volume. A missing birth time or unreliable filesystem identity is not invented. Unqualified NAS/removable roots remain read-only for archive safety operations.

`archive.volumes` should distinguish unknown enrollment, connected expected root, wrong filesystem at the recorded location, unavailable root, timeout, and explicitly presented remount candidate. Only an expected, proved root may report a missing file. A remount suggestion is not a relink. A root-relative candidate still requires individual file/reference evidence and explicit confirmation before updating records.

**Gate:** old and new catalog format replay, segmented snapshots, catalog-only backup/restore, nested mounts, mountpoint rename, wrong disk substituted at the same path, cloned UUID, same-volume wrong directory, case/Unicode spelling, missing birth time, read-only and weak NAS identity. Never issue a volume-identity subprocess per photo. Confirm that unmanaged roots remain ineligible for movement.

## Stage 2 — one bounded, cancellable archive inventory

Reuse the existing block-COW catalog, `Catalog::photos_after`, `archive::inventory`, `archive::verify`, and ingest reader-lane pattern. Capture a current immutable catalog generation and stream bounded reference batches. Include Local, recently deleted, virtual-copy, and RAW/JPEG companion references when evaluating alias or cleanup safety, even where they are omitted from ordinary photo counts.

Produce distinct metrics rather than a misleading space figure:

- Catalog references and logical recorded bytes.
- Distinct exact stored paths and their recorded bytes, including unknown sizes.
- Observed physical file identities and unique-inode file lengths.
- Filesystem-reported allocated blocks, explicitly not exclusive extents or reclaimable bytes.
- Offline, unavailable, unreadable, ambiguous, stale or unqualified references, accounted for separately.

For cleanup preflight, retain a bounded selected-identity set and stream all relevant catalog references against it. For full-library physical inventory, sort compact bounded temporary runs and merge them; do not hold a million-path `BTreeMap` or a second complete catalog in memory. A per-volume bounded metadata cache can avoid repeat calls on adjacent virtual copies. Keep original path strings in the catalog and spool compact identifiers where possible. No unapproved external walks.

The current `archive.verify` checkpoint includes a growing vector of chunk names and rewrites the manifest every batch. At scale use immutable observation segments with bounded per-lane cursor/range manifests. Publish and sync completed observation segments before advancing a cursor. A crash must cause at most a bounded retry, never skip a refusal. Catalog changes or library switch reject late publication; previously completed records carry their explicit identity/scope and invalid observations are not promoted to current facts. No new checksum algorithm or implicit integrity rescan is required for this metadata inventory. The existing explicit verification facility is a separate user-directed operation.

Reuse ingest stall handling for read-only metadata and selected explicit byte reads, with global caps on active and stranded readers as well as per-volume width. A hung drive does not block others; cancellation reports outstanding system calls instead of pretending to interrupt them. **Do not rotate or retry a timed-out destructive worker:** a rename or publication may still complete. Retain its lease and lock, mark uncertainty, and prohibit further conflicting work until it returns or explicit recovery establishes state.

### Proposed measurement gates (not yet achieved)

Measure synthetic catalog traversal separately from actual filesystem metadata on disposable fixtures. Report wall time, peak RSS delta, calls/bytes read, active/stranded threads, and frame latency while concurrent flag edits and searches operate. Test 1M and 5M references, both dense and sparse IDs, shared paths, companions, and a varied volume mix.

| Gate | Proposed target |
| --- | --- |
| Metadata-only inventory | Zero original-content bytes read |
| Worker memory | At most 128 MiB additional working RAM at either scale (disk spooling measured separately) |
| Queue | At most 4096 references in flight; bounded global active/stranded reader count |
| UI | No filesystem calls on the frame thread; p95 frame time ≤33 ms during scan |
| Cancellation | Acknowledged within 100 ms of request; outstanding syscalls shown honestly |
| Checkpoint | Resume repeats at most one unpublished batch per lane; no silently lost outcome |
| Identity overhead | Probes scale with roots/mount epochs, not photo count |
| Throughput | Report generated/fake-disk traversal and separately measured disposable SSD/removable/NAS rates; no hard throughput claim for slow networks |

Return measured impact on the catalog open, flag mutation, listing and snapshot targets in `design.md` §4.1, including first edits while a worker holds a catalog snapshot. A dense-catalog result does not establish sparse-ID performance.

## Stage 3 — scalable cleanup preparation and ownership

Do not turn the pilot's 4096-reference guard into a synchronous five-million-reference loop. Establish an immutable preflight plan under the current native library identity, catalog generation/revision and journal sequence, including precise selected records, physical file and parent identities, companion/reference membership, flags, sidecar ownership, pending XMP, destination, and evidence/warnings. Every candidate/omission must be explainable. Any relevant intervening change invalidates the plan; never silently regenerate after confirmation.

Complete the relevant alias investigation in the bounded worker before offering execution. Initially, an unresolved potentially aliased reference blocks the plan. To make large archives usable with unrelated offline drives, introduce a **root-confined, no-follow source resolver** for enrolled original paths and require it for destructive eligibility. Only roots whose access semantics are proven separate may be excluded from the live alias pass. A volume UUID alone cannot establish separation: a symlink under a previously observed path could refer elsewhere. Legacy arbitrary references remain blockers until explicitly qualified.

For in-place originals, preserve the distinction between references and user-approved movable roots. No catalog can discover all external applications or other libraries that might hold references to these originals; state that ownership boundary instead of promising universal exclusivity. Refuse known shared/ambiguous roots. Never infer movement authorization from a reject flag or an import.

Begin with qualified Linux same-filesystem managed quarantine, then separately qualify macOS directory identity, exclusive no-replace rename and directory sync. NAS and filesystem types lacking the needed guarantees remain non-executable. Sidecar-bearing or incomplete companion groups stay refused until proven ownership and transactional recovery are implemented. No permanent deletion, automatic Trash fallback, or implicit cross-volume removal.

**Gate:** explicit selection, preview, second confirmation, stale flag/companion/reference/intent refusal, alias accounting, no-clobber destinations, bounded plan memory, disconnected roots, and real native fixture qualification. Keep current pilot limits until the replacement passes all gates, including the 1M/5M synthetic preflight tests.

## Stage 4 — durable receipts, explicit quarantine state, and recovery

Extend the existing immutable receipt into a small durable operation state machine. Every physical entry has separately recorded, synced transitions:

1. Intent with exact source/target/identity and destination reservation.
2. Rename observed at its actual destination, with uncertain cases retained for review.
3. Directory durability observed.
4. Catalog quarantine status linked to that receipt.
5. Put-back observed and synchronized, with any conflicts reported.
6. Settled receipt retained as history.

Use a durable active-receipt index by root and original path. This replaces scanning every historical receipt on each automatic XMP attempt. Only remove an active index entry after a durable settled marker proves the restored or never-moved state. A crash between marker and index update leaves an active refusal, not a guessed release. Historical receipts stay available; do not remove evidence to make a budget pass. A malformed/unknown active receipt refuses conflicting work.

Catalog originals retain their original locations and a specific quarantine status linked to the receipt, distinguishable from offline or unexpectedly missing. Use versioned segmented fields or a compact receipt association rather than duplicating path strings. The physical receipt remains the authority across point restoration: restoring an older catalog must not imply physical restoration, erase active recovery state, or reactivate retired XMP generations. Reconcile explicit catalog/receipt discrepancies under the native lock without automatically moving original data.

Immediate cleanup undo should invoke the same guarded put-back ceremony. If the target is occupied, the drive is offline, or the receipt's identity is uncertain, refuse without undoing catalog state. Explicit `archive.putBack {receipt,confirm:true}` remains available across restarts. Partial companion moves preserve all files and report exact locations; a successfully restored subset does not imply the remainder was restored.

The current durable synchronous XMP mode remains until a separately qualified shared file-operation lease and exact source fencing permit a worker. Pending intent, repair, relink or quarantine operations must not race each other; an acknowledgement matches only its exact generation. Unknown or absent physical originals do not receive an automatic sidecar. Legacy settled receipts and active intents must be handled explicitly rather than silently retired.

## Stage 5 — duplicate confirmation and complete archive backups

**Duplicates.** Use existing recorded sizes/keys and historical observations for candidate grouping. A quick key, path spelling, volume UUID, or hash match is not a confirmed duplicate. Only explicit selected-pair comparison reads both independent originals in bounded chunks and compares their bytes directly. Same-inode aliases are not separate copies. Missing/unqualified roots, impossible byte budgets or invalid identity observations refuse confirmation. Report byte equality as an observation, not a cleanup recommendation or removal permission. Do not add a checksum algorithm or automatic revalidation scan. Picture similarity is a separately labeled non-destructive candidate feature, requiring its own calibrated validation. A known candidate or same-device clone is not evidence of a separately retained backup; show last-copy uncertainty honestly.

**Catalog backups.** Extend existing `archive::backup`, `archive::schedule`, `Journal::backup_to` and durable source pins. Preserve earlier states and target ownership, use nonblocking lock acquisition, keep the source pin through destination publication, and measure the actual segment/table copy and reuse behavior after small catalog edits. Catalog-owned roots survive a catalog-only backup. Do not conflate recovered catalog metadata with recovered original bytes.

**Complete archive backups** are a separately named, explicitly authorized operation. Capture a pinned catalog point and its exact source scope, receipt/recovery evidence, necessary ingest/root metadata, selected originals and sidecars. Coordinate the auxiliary manifest with the catalog revision and file-operation leases; preview caches and regenerable survey products are optional separately. Copy into a dedicated, nonoverlapping, owner-qualified destination with durable exclusive publication. Record partial/unavailable items and progress. Do not claim a single point-in-time snapshot of externally mutable originals absent a qualified filesystem snapshot. Describe a copy as observed during the backup. No new cryptographic manifest or content-unchanged check; do not infer original-copy reuse merely from equal path, date or length.

Plan restoration separately: copy to a new managed root or an explicitly chosen alternative destination without overwriting any original. Publish new catalog mapping only after the requested copies land, or explicitly account for unavailable originals in the recovery plan. Catalog-only replacement retains the current catalog first and does not restore original files or auxiliary state. Retain source/target lineage and physical instance identities so a recovered library cannot silently take authority over another.

Cross-volume cleanup stays copy-only, retaining the source. A backup destination existing is never sufficient authority to unlink an original. Separate, explicit authorization and real transfer/removal qualification would be required for any future broader action; this roadmap does not activate it.

## Qualification matrix

Run these deterministically using injected disk behavior first, then small disposable native fixtures, then generated scale catalogs. For each gate record the actual outcome, explicit refusal or surviving durable state. Test all supported filesystems/platforms before enabling movement there; a Linux fixture pass is not macOS or NAS qualification.

| Fault | Required result |
| --- | --- |
| Wrong drive, unplug, nested mount replaced, cloned UUID | No original access through unverified root; no false missing report |
| Symlink, hardlink, case/Unicode alias or known shared root | Shared-reference accounting or explicit refusal; no reclaim claim |
| Native lock busy/replaced or source directory replaced | No conflicting original movement; named lock and pinned root checked |
| Flag, companion, path, root, XMP intent changes after preparation | Stale plan refused; no silent recomputation |
| Hung read, NAS permission failure or read-only media | Other drives progress; bounded stalled readers; no false completion |
| Cancel, library switch, late worker completion | No stale publication; incomplete items remain pending |
| Failure before intent publication | No file movement |
| Receipt durable, failure before rename | Exact original retained, explicit pending receipt |
| Rename may have happened, crash/error before observation | Exact recovery locations retained, needs-review; no second guessed move |
| Destination collision or replacement | Existing destination untouched |
| Full disk, fsync failure, lost publication acknowledgement | No false success or destructive rollback; durable prior points/receipt survive |
| Partial multi-file/companion movement | Per-entry receipt reports exact observed locations and unresolved groups |
| Put-back collision, offline root or altered quarantine object | No overwrite; outstanding receipt remains visible |
| Catalog point restore with active quarantine/outbox | Physical recovery evidence persists; old XMP intent not revived |
| Selected-pair byte comparison mismatch, truncated read or same inode | Not a confirmed independent duplicate |
| Backup interrupted during compaction or source pin release | Prior verified catalog points usable; active source files protected |

**Recommended implementation order:** versioned roots → bounded metadata inventory/alias worker → active receipt index and quarantine state → qualified managed cleanup/undo → explicitly owned in-place cleanup → complete archive backup/restore. Keep each stage independently testable and reviewable. No user originals or external services are needed to qualify the core safety and scale contracts.

## Measured incremental-import/replay follow-up (26 Dec 2026)

A pre-presentation integration catalog benchmark executable ran on the Dot's Linux computer with one million **synthetic JPEG metadata** records (no originals), `PERSIST_BENCH_MIX=library`, `RAYON_NUM_THREADS=2`. This is not the exact final alpha binary, real import throughput, complete backup, or SSD hardware endurance test. Two bounded runs succeeded in 44.76/46.78 s; incremental import took 35.9/36.4 s; final logical snapshot 47.7 MB; peak process RSS 4.87/5.09 GiB. Clean reopen measured 743/1019 ms; adding 200,000 rating log records (15.3 MB) yielded recovery open 2151/2168 ms. Background checkpoint blocking median 4.20/4.44 ms, max 6.40/7.51 ms.

500 compactions is expected with 2,000-record thresholds and 4,096-photo segments: the dirty last span is inexpensive relative to the roughly 6.94 MB AddPhoto log per 2,000 records. The old benchmark's 11.945 GB cumulative snapshot figure summed **logical full snapshot sizes**, including reused segments, not bytes written. Process-wide Linux write accounting in the second complete run was 3.636 GB (`/proc/PID/io`, last sampled `write_bytes`; `ru_oublock` independently 7,102,064 blocks); the import log alone accounted for 3.472 GB. Storage backend and filesystem caching remain limitations. Do not relax checkpoint thresholds based on that misleading snapshot figure. For a 5M stress test, separately budget resident memory and reserve disk; this simultaneous live catalog plus reopen scenario does not safely extrapolate inside the 9.7 GiB cloud machine.

A separate 20,000-photo fixture sampled 100 actual AddPhoto log records during incremental import: average 3463.68 bytes per record, with the `develop` field taking about 2640 bytes (76.2%), meta 262 bytes and source 136 bytes. An analytical zlib level-1 + base64 envelope size estimate (90 bytes allowance for record metadata) averaged 1965.2 bytes, about 43.3% smaller, on an additional 100 synthetic records. No persistent encoding, schema, file, or recovery behavior was changed in this probe.

Next controlled experiment: journal-only, self-contained compressed records using a versioned, bounded representation of the existing complete serialized op. Preserve every sequence number, newline boundary, existing record CRC, durable append and retry semantics. Keep old plaintext decoder and writer when a legacy format cannot be upgraded; a new encoding requires a durable new catalog format (after v1003) before the first such record, so old programs explicitly refuse rather than silently skip it. Reject unknown codec, excess decompressed size, truncated/overlong payload and invalid decoded op; do not conflate an unknown future op with a torn final append. Compare mixed real-shaped RAW/JPEG/default/custom develop data plus edited/legacy settings; report encode/decode CPU, actual writes, bounded replay and crash-tail safety before enabling. Avoid global DevelopSettings default elision because process defaults/version semantics and cached-preview keys must remain stable. A later versioned, immutable default template or fixed dictionary could be tested separately, without depending on an evolving runtime default or previous record. No new content digest is required.

A second bounded 20,000-photo synthetic capture retained 5,834 actual AddPhoto bodies
across sequence positions 1–17,708 (1.72 s capture; 20.14 MB retained).
Three Python passes per codec, 250-record batches, all 17,502 semantic fixture
round trips per encoding passed (70,008 total). Mean body bytes and median encode/decode
throughput, excluding outer journal sequence/CRC:

| Encoding (experimental, not persisted) | Bytes | Encode ops/s | Decode ops/s |
|---|---:|---:|---:|
| Plain JSON | 3,432 | 32,439 | 22,027 |
| zlib level 1 envelope | 1,916 | 14,152 | 14,762 |
| zlib level 3 envelope | 1,885 | 13,653 | 14,180 |
| Frozen develop template reference, amortized template | 854 | 13,176 | 75,926 |

The latter's observed 75.1% body-size saving is compelling, but all captured fixtures
shared one synthetic default develop template. The implementation must not depend on
the current runtime defaults or silently substitute a different edit. Python throughput
is not a production Rust result; observed batch-normalized tail latency and real camera,
edited/preset and migration cases need further study. No production journal format
changed. Do not choose a codec until a diverse corpus and durable format/version,
compatibility and recovery tests establish a safe, measured gain.

A follow-up stress panel transformed 2,400 of the captured synthetic AddPhoto bodies
into six deliberately varied schema-shaped groups (400 each: JPEG default, RAW-shaped
WB/lens, exposure/crop, creative preset, three history entries plus one version, and
older process-26 dense settings). These are synthetic transforms, not real camera
files or Rust-validated captures. All 50,400 Python typed semantic round trips across
seven encodings passed; the tests included signed-zero preservation. The median
encode/decode rates are again batch measurements, not native application timing.

| Experimental encoding | Mean body bytes | Encode ops/s | Decode ops/s |
|---|---:|---:|---:|
| Plain JSON | 5,399 | 17,960 | 13,873 |
| zlib 1 | 2,255 | 8,719 | 8,984 |
| zlib 3 | 2,188 | 8,778 | 8,993 |
| Top-level frozen template | 3,025 | 9,542 | 5,289 |
| Nested patch | 2,312 | 6,971 | 5,235 |
| Pick smaller nested or zlib 1 | 1,800 | 3,876 | 6,786 |
| Heuristic hybrid (nested modern, zlib 3 dense/old) | 1,759 | 7,658 | 7,319 |

The zlib-3 envelope reduced mean body size 59.5% across this deliberately artificial
panel; hybrid saves a further 19.6% of those compressed bytes, with slower measured
Python throughput and substantial frozen-schema/template complexity. Qualify the
simpler self-contained zlib-3 encoding first against the real Rust journal, mixed
legacy/new ops, bounded decompression and crash/compatibility fixtures. No on-disk
encoding was changed. Any eventual codec requires its own format version after other
currently planned archive safety format changes; do not reuse one version for two
incompatible features.

## Measured exact-alpha metadata inventory and Cull scale (27 Dec 2026)

An alternating Linux x86-64 native CLI A/B compared the recovery-fixed
`9caee45e2219d7c2e00077548a4071563239dc20` baseline with the borrowed-path
inventory change at `eeeb524f524014f42f155e95de36eeffa1716119` (PR #14).
All 100 isolated 100,000-physical-record synthetic catalog processes and 740
command replies passed accounting oracles, with paired and matched unpaired
layouts. Five matched rounds, eight repeats per condition (first excluded
from warm medians): folder, volume, and flag storage grouping was 19.5–36.2%
faster across the six conditions; every matched round improved. Absolute peak
process RSS during storage grouping fell approximately 16–17 MiB, and
approximate baseline-adjusted grouping overhead fell from 42–43 to 8–9 MiB.
Catalog-open RSS itself rose about 17 MiB; a separate 18-process `/proc`
resident-memory probe isolated the difference to clean file-backed executable
pages. Anonymous resident memory stayed within 0.1 MiB; this was not observed
catalog/heap growth. The cause of differing executable residency was not
established. These are metadata-only results, not original-file I/O or
reclaimable-space measurements.

On the same optimized executable, a 250,000-physical-record mixed RAW/JPEG
synthetic catalog passed 21/21 checks: 150,000 exposed records, 100,000 hidden
companions, and 37,500 four-frame Cull stops. Fresh segmented catalog first
response median was 490 ms (three runs, no OS cache flush); Cull freeze was
190 ms. A 500,000-record run was skipped before allocation by the fixture's
local disk-staging reserve guard. That is not a product limit, nor is this
an extrapolation to a million or five million records, real archive media,
operating-system GUI responsiveness, or physical verification. The current
catalog-only inventory runs on the requested background worker; these
measurements do not justify relaxing any physical archive pilot bound.
