# Import and archive management in LightCraft (fork HEAD a85e76c7e)

Read-only survey. Paths are relative to `obra/photo-management/` (LC) and `prime-radiant-inc/teststrip/` (TS).
`E/` = `crates/engine/src/`, `C/` = `crates/catalog/src/`, `U/` = `crates/ui-egui/src/`.
Tags: **[code]** read in the code; **[doc]** stated by LC docs or commit messages, not re-measured; **[calc]** arithmetic from the code, unmeasured; **[?]** unverified.
Nothing was built or run.

---

## 0. Bottom line

1. Import reads **every byte of every file** to hash it (`E/files/fs.rs:80-97`). 1M files x ~25 MB = ~25 TB before the archive is catalogued [calc]. This is the blocker. A header-only planner that would fix it for most raws **already exists and is not wired in**: `lightcraft_raw::sparse::header_plan` (section 3.1).
2. The walk stops at **1,000,000 directory entries per root** (`E/walk.rs:33`), counting sidecars, folders and non-photos. A 1M-photo archive with XMP files is silently cut on the drag-and-drop path.
3. There is no concept of a volume, a verification date, a second copy, an import session or a RAW+JPEG pair in the catalog. `Photo` has an absolute path string and one non-cryptographic hash.
4. The desktop app has **no UI to delete originals** (only an engine/MCP/control command), and **no library backup** on desktop. Both are needed for an archive tool.
5. The safety primitives (verified copy, hard-link placing, compensating put-back, no-guess relinking) are excellent. Build on them; do not rewrite them.

---

## 1. Pipeline map

```
walk (E/walk.rs) -> expand (E/import/files.rs) -> probe whole file (E/files/fs.rs, E/files/probe.rs)
  -> dedupe path/content + sidecar lookup (E/import/job.rs) -> place copies (E/import_move.rs)
  -> commit_batch on the session/UI thread (E/import/commit.rs) -> journal (C/journal.rs)
```

| Step | Entry point | Notes |
|---|---|---|
| Walk | `walk::files_in(root,&library,Limits,keep)->Walked` `E/walk.rs:126`; `files_in_entering` `:298`; `files_in_noting_timed` `:331` | One thread, DFS. `Limits{max_depth:32,max_entries:1_000_000}` `:16-33` |
| Expand | `expand_report(&[String],Option<&Path>,Limits)->Expansion` `E/import/files.rs:116` | `Expansion{files,truncated,unreadable,inaccessible,unsupported}`; all paths held as `Vec<String>` |
| Review scan | `ScanInput::new(&mut Session,&[String])` `E/import/scan.rs:108`; `scan_with(ScanInput,&[String],&ScanProgress)->ScanOutput` `:346` | Probes **all** files before the review opens |
| Job | `ImportJob::new(&mut Session,ImportOptions)` `E/import/job.rs:936`; `expand` `:1011`; `prepare_files(Vec<String>,&AtomicBool)->Prepared` `:1185` | `look_up_library` `:1049` builds `by_path`+`by_hash` for the whole library, off the UI thread |
| Probe | `probe_all(probe,paths,done,cancel)` `E/import/files.rs:338` | `std::thread::scope`, `workers()` = cores clamped 1..8 (`E/import/commit.rs:68`) |
| Commit | `commit_batch(&mut Session,&ImportOptions,&str,Prepared,&mut ImportCleanup)` `E/import/commit.rs:934` | `batch_size()` = workers x 2 clamped 8..16 (`:75`) |
| Headless | `import_with(&mut Session,&[String],&ImportOptions)` `E/import/job.rs:16` | CLI/MCP: everything prepared, then one commit |
| UI driver | `U/dialogs/import/task.rs` (`start`, `start_paths`, `tick` `:427`, `commit_batch`) | worker thread `lc-import`, `sync_channel(4)` `:257`, up to 4 batches a frame |

Options and results: `E/import/types.rs` `ImportOptions` `:47`, `Organize` `:111`, `MissingDate` `:101`, `OnDeleted{Skip,Restore,Fresh}` `:23`, `ImportCandidate` `:176`, `ImportReport` `:270`, `BackupCopy{path,to}` `:381`, `Kept{path,reason}` `:390`. The report is a return value only. It is never persisted.

### Commands [code]

| Area | Ids |
|---|---|
| Import | `library.import`, `library.importPreview`, `library.devices`, `library.autoImport`, `library.autoImportScan`, `library.importLightroom`, `library.inspectLightroom` (`E/cmd/library/specs.rs:629,1727-1942`) |
| Browse without importing | `library.browse {path, subfolders?}`, `photo.addToLibrary`, `library.forgetLocal {dryRun?,days?}` (`E/cmd/browse.rs:264-345`) |
| Folders | `folder.create/rename/move/label/readMetadata/saveMetadata/metadataPump`, `folder.scanChanges`, `folder.synchronize` (`E/cmd/sync.rs:20-48`), `folder.updateLocation` (`E/relocate.rs:617`), `library.removeFolder`, `library.folders` |
| Files | `photo.moveToFolder` (`E/cmd/browse.rs:314`), `photo.rename`, `photo.renamePreview`, `photo.renameTokens`, `photo.duplicate`, `photo.reload`, `photo.convertToDng` |
| Missing | `library.missing` `E/cmd/missing.rs:1168`, `photo.relink` `:1172`, `library.findMissingOnOtherDrives {hash?,paths?}` `:1181`, `library.findMissing {folder}` `:1190`; UI wrappers `file.findMissing`, `file.findMissingOnOtherDrives` |
| Trash | `photo.delete` (soft), `photo.restore`, `photo.deletePermanently` (record only), `photo.trashFiles {ids?,noTrash?:keep|delete,retryOf?}` (`E/cmd/trash.rs:127`), `library.emptyRecentlyDeleted {files?:keep|trash,...}` (`E/cmd/library/specs.rs:978`), `library.retryTrashRestores`, `library.lastFailedTrashCommit` |
| Offline | `library.smartPreviews {ids?,discard?,background?,queue?}`, `library.smartPreviewsLocation`, `photo.smartPreview` (`E/cmd/previews.rs:1789+`) |
| Similar | `library.findSimilar {id,similarity?=0.8,filter?}` (`E/cmd/similar.rs`), `stack.auto {gap?=60,...}` (`E/cmd/organize.rs`) |
| Jobs | `activity.list`, `activity.cancel` |
| Library | `library.info`, `library.compact`, `library.memory` |

---

## 2. What happens importing 1,000,000 files in place from several NAS/external drives

### 2.1 Throughput [calc]

`fs_hooks()` probe: opens the file, `work_gate().acquire(len)`, `read_open(file, MAX_MEDIA_BYTES)` = whole file, then `probe_bytes` hashes it (`E/files/probe.rs:190`). LC's own gap list says so: "browsing or importing still reads and hashes every raw whole (~10 ms a file on SSD, ~1 s a 25 MB file from a NAS)" (`docs/gaps.md:43`, gap 26) [doc].

| Source | Sustained read | 25 TB takes |
|---|---|---|
| 1 GbE NAS | 110 MB/s | ~63 h |
| USB spinning disk | 180 MB/s | ~39 h |
| 10 GbE / SATA SSD | 500 MB/s | ~14 h |
| NVMe | 2 GB/s (hash and 4-8 cores permitting) | ~3.5 h |

Header-only: the planner's measured shares are CR3 2.7 %, DNG 2.4 %, CR2 3 %, RAF 6 %, RW2 7 %, ARW 8 % of the file (commit `bbd973f32` message) [doc]. At ~4 % that is ~1 MB a file, ~1 TB in all: ~2.5 h over 1 GbE, plus round trips (open, 2-4 reads, close). NEF, ORF, PEF and ARW6 still need the whole file or a metadata-only first pass.

### 2.2 Structure problems

| # | Problem | Where |
|---|---|---|
| 1 | **Entry cap** 1M per root, all entries counted. Review shows `scanLimited`. Drop (`start_paths`) and the UI job use `ImportJob::expand`, which returns only `.files`: `truncated` and `unreadable` are dropped, at best logged | `E/walk.rs:33`, `E/import/job.rs:1011` |
| 2 | Walk cannot be cancelled and reports no count | comment `E/import/scan.rs:352-353` |
| 3 | Import walk does not skip `@eaDir`, `#recycle`, `.lrdata`, `$RECYCLE.BIN`. Synology `@eaDir` holds JPEG thumbnails, so they would be offered as photos. Only `files_in_entering` can exclude, and import does not call it | `E/walk.rs:296-298` |
| 4 | **Review reads all bytes before showing anything**, keeping every `ProbeInfo` incl. XMP text in a `HashMap` | `E/import/scan.rs:372-420` |
| 5 | Concurrency is global (max 8 readers), not per drive; roots are processed in order, so three drives are read one after another | `E/import/commit.rs:68` |
| 6 | Batch barrier: a batch of 8-16 waits for its slowest file | `probe_all`, `E/import/files.rs:338-380` |
| 7 | **A hung read hangs the import.** `probe_all` uses scoped threads. The abandonable-reader pool that names stalls and offers Skip (`E/import/reads.rs`) is documented "**Not used yet** ... nothing outside this module's tests calls `Pool::run` today" | `E/import/reads.rs:3-5` |
| 8 | 62,500-125,000 commits on the UI thread. Each: catalog op, op clone for the journal, `UndoEntry`, serde JSON report, new view | `U/dialogs/import/task.rs:tick`, `E/lib.rs:1380` |
| 9 | Undo: `UNDO_LIMIT = 1000` (`E/lib.rs:162`). More than ~8,000-16,000 files evicts all earlier history; `merge_undo` then folds only the last 1000 batches, so "undo import" removes only the tail of the import | `E/lib.rs:1427,1759` |
| 10 | View refresh: `visible_unnarrowed` follows <=256 touched photos per revision, but arriving photos still cost an O(view) copy plus `arrange_stacks`; Recently Added is requeried and sorted whole | `E/lib.rs:3165+`, `MAX_FOLLOWED` `:473` |
| 11 | `existing_hashes(s)` rebuilds a full-library hash map with cloned Strings for a batch holding a content duplicate of an earlier batch of the same import: O(N) per such batch, quadratic for an archive with many copies | `E/import/commit.rs:806,989` |
| 12 | `OnDeleted::Fresh`: `fresh_replacement_targets` O(N) per batch | `E/import/commit.rs:738` |
| 13 | `start()` puts every selected path into JSON twice on the UI thread | `U/dialogs/import/task.rs:397,431` |
| 14 | No free-space preflight for copy imports (no use of `disk_space` outside the preview-cache alert) | grep of `disk_space`, `statvfs` |
| 15 | One import at a time; also excludes Synchronize and Lightroom import. Import has no `Lane`, so a second request is refused, not queued | `U/dialogs/import/task.rs:start`, `E/activity.rs:31-45` |

### 2.3 Persistence and memory

- Catalog is a `BTreeMap<PhotoId, Arc<Photo>>` (`C/lib.rs:333`), one JSON snapshot plus a JSON-lines log. ~3.7 kB a photo; 100k photos: 2.1 GB written over an import, 1.5 s a snapshot (`docs/catalog-persistence.md`) [doc]. At 1M: ~3.7 GB snapshot, ~15 s to write, rewritten several times per import [calc].
- In RAM at 1M during import: catalog, `by_path`, `by_hash`, `StemRivals`, `ListedFolders`, `Availability.known` (a String and Instant per file), undo inverses. Budget several GB [calc]. `library.memory` counts only fixed record size (`E/memory.rs:434`), so it under-reports.
- Upstream has users/tests at 312k, 427k, 1.66M and 3.5M photos (`docs/whats-new.md:465,2325,2922`; `U/missing_count.rs:16`) [doc]. The in-memory model is not hopeless, but it was tuned path by path, and 100k is the stated grid scale test (`docs/gaps.md:43`).

### 2.4 Resumability

- Nothing is persisted about an import: no queue, no failures, no "where I was". Activity rows are in memory only.
- After a crash the committed batches survive in the journal. Re-running walks again, skips known paths by string without opening them (`sort_by_library` `E/import/job.rs:1099`), and continues. So re-run is a workable but undiscoverable resume.
- A known path is trusted by name alone: a changed file at a known path is not noticed by import. `folder.scanChanges` notices only a different **byte length** (`E/sync.rs`, `changed`).
- Content duplicates are not recorded, so each re-run **reads and hashes every duplicate in full again**.

### 2.5 `library.browse` (Local) is the better incremental model

`browse_queue` (`E/import/scan.rs:140-147`) reads nothing up front and orders files by mtime/name so the first screen fills first: 30.6 s to first photo became under 1 s on 2,933 CR3s [doc]. It still hashes whole files as it adds them. Use this ordering for archive ingest.

---

## 3. Useful parts already there

### 3.1 The unused header planner (most valuable find)

`craft-libs crates/raw/src/sparse.rs` (git dep pinned in LC `Cargo.toml:13-17`; local copy `/root/.cargo/git/checkouts/craft-libs-d830b991a08c6c3d/ef61dfc/crates/raw/src/sparse.rs`):

```rust
pub enum HeaderPlan { Need(Ranges), Ready, Whole(&'static str) }          // :191
pub fn header_plan(bytes: &[u8], loaded: &Ranges) -> HeaderPlan           // :203
pub fn preview_plan(bytes: &[u8], loaded: &Ranges) -> HeaderPlan          // :210
```

- Written for this exact problem: "an import from a slow drive spends nearly all its time reading samples nothing looks at". `Ready` = probing the sparse buffer equals probing the whole file. The parity test exists: `crates/raw/tests/it/sparse_corpus.rs` checks `probe_info`, `lightcraft_meta::extract` and the XMP over a CC0 corpus with skipped bytes 0x00 and 0xFF (skips when `corpus/raw` is absent: `cargo xtask corpus --download`).
- Covers CR3, RAF, RW2 and TIFF-based raws (DNG, ARW, CR2...). Returns `Whole` for NEF, ORF, PEF and ARW6 (their probes read samples).
- LC uses only `preview_plan`, in `planned_preview` (`E/files/preview.rs:270-340`): zeroed full-length buffer, load named ranges, ask again. Median 7.8 % of bytes read [doc]. **Nothing outside that test calls `header_plan`**, although the comment at `E/files/preview.rs:120` says the import path probes with this module.
- To build: `fs_header_probe()` = copy of `planned_preview`'s loop with `header_plan`, then `probe_bytes` on the buffer **with hashing skipped** (`probe_bytes` hashes unconditionally at `E/files/probe.rs:190`; split it into `probe_bytes_with(name, bytes, hash: Option<..>)`). JPEG: read the first 512 KB, as `file_capture_time` does (`CAPTURE_PREFIX`, `E/cmd/missing.rs`). `lightcraft_codecs::read_header` refuses truncated files, so JPEG needs its own prefix route [?]. NEF: prefix Exif for metadata and the full probe later in the background.

### 3.2 Safe file moves

`E/import_move.rs`: `copy_new`, `place` (hard link, else copy), `copy_verified` (fsync, read-back hash), `backup_copy(file,root,backup,expect:Option<Hash128>)->Result<(PathBuf,bool),String>` `:357`, `backup_intact` `:390`, `rollback`, `hash_file(&Path)->io::Result<Hash128>` `:630`. Never overwrites; a move removes the source only after copy, catalog save and backup check. `photo.moveToFolder` copies, verifies, then removes across volumes. `folder.move` is a plain `std::fs::rename` (`rename_folder_on_disk` `E/cmd/browse.rs:347-377`), so moving a folder to **another drive fails**; only `photo.moveToFolder` crosses volumes, into one flat folder.

### 3.3 Missing and relocated files

- `plan_find_missing(&FindSnapshot,&str)`: name+size+hash, then size+hash, then a single name+size match; ambiguity is reported, never guessed. Uses `expand` (1M entry cap applies).
- `plan_other_drives(&FindSnapshot,&[String],verify_hash,only)`: same relative path on another mount, proven by hash or size + capture time. `split_volume(path,user)->Option<(&str,&str)>`, `drive_roots()->Vec<String>`. This is most of a reconnect feature.
- `Relocation::new/look` and `Located::commit` (`E/relocate.rs:241,291,525`): remap a folder, checking sizes.

### 3.4 Volumes, partly

`C/folders.rs` derives a mount from a path string: `volume_of(&Photo)->Option<String>` `:161`, `is_disk_root` `:169`, `place()` `:128` (handles `/Volumes`, `/mnt`, `/media/u/n`, `/run/media`, gvfs, `/net`, UNC, drive letters); the folder tree has `volume` nodes. There is no identity (UUID/label), capacity, online state or history. `FolderRecord` (`:76`) holds only a colour label, but it is a ready-made per-folder record with an op (`Op::SetFolderRecord`) and rename-following.

`E/availability.rs`: background per-path existence cache. A dropped drive means one `stat` per photo; its docs say a sweep of a large library takes tens of minutes. No "drive offline" shortcut. UI says "Original offline" for any absent file, so **deleted and unplugged look the same**. Teststrip separates them (section 5).

### 3.5 Offline editing

`E/smart.rs`: ~1 MB proxy per photo, scene-linear with decoder facts, keyed by content hash, sharded folders, editable and exportable at proxy size. Good quality. Gaps: built only on request (menu), never at ingest; no per-drive policy; 1M photos = ~1 TB [calc], so it needs a policy (picks, last N years, or smaller proxies for the rest). Keyed by `content_key`, so **provisional identities must not change the key later**, or proxies are orphaned.

### 3.6 Trash

`E/trash.rs`, `E/trash_job.rs`: system Trash with undo, shared-sidecar protection, disks without a Trash asked about separately, compensating put-back. Quality is high. Problems:
- **`photo.trashFiles` is not reachable from the desktop UI.** No reference in `crates/ui-egui` or `apps`; the Empty Recently Deleted dialog runs `library.emptyRecentlyDeleted {}` = keep files (`U/dialogs/confirm.rs:351`).
- The threaded form `ResolvedTrashPlan::work_real` (`E/trash_job.rs:159`) has no caller, so a large trash runs on the session thread.
- Windows: no Trash (`available()` = unix).
- No deleted-at date, so no "older than 30 days" (`docs/parity-checklist.md:123`).

### 3.7 Duplicates

- Exact: smart-album rule `sameContent` "Same Content as Another Photo" (`C/rules.rs:129`, index in `C/index.rs:578-592`). Finds only copies that are catalogued. Import skips content duplicates by default, so **extra copies on disk are normally unknown to the library**. The report lists them once (`duplicates:[{path,existing,reason}]`) and forgets them.
- Near: `library.findSimilar` answers for **one** photo, from 64-float signatures held only in `Session.signatures` (not persisted; the first search reads the library). No whole-library grouping, no near-duplicate rule, no pHash.
- Hash: `lightcraft_preview::Hash128` = SipHash-1-3-128 with a fixed key (`crates/preview/src/hash.rs`). Fine for accidental damage and dedupe; not cryptographic and not checkable with other tools.

### 3.8 RAW+JPEG

Two photos, always. The only pair logic is who owns the shared `IMG_0001.xmp` (`E/sidecar.rs:17-24`, `StemOwners`, `StemRivals`, `ImportStems`). No pair field, option, filter or badge. A raw+JPEG shooter sees every frame twice, and rating one leaves the other behind. `stack.auto` groups by whole seconds (fractions ignored: `iso_seconds`, `C/stacks.rs:311`), so it also merges the pair into bursts.

### 3.9 Sidecars

XMP merge keeps foreign properties byte for byte, writes atomically, resolves naming (`E/sidecar.rs:1-34`). `XmpPrefs.auto_write` is **off by default**. Then ratings, flags and edits exist only in the catalog folder.

### 3.10 Library backup

`file.backupLibrary` / `file.restoreLibrary` work only on the web build. Desktop passes `backup_library: None` ("the library is a folder on disk: backed up with the user's other files", `apps/lightcraft/src/session.rs:269-271`). No scheduled snapshots, no rotation, no verification.

### 3.11 Other importers

- Lightroom `.lrcat`: direct, pure Rust, read-only; ratings, flags, labels, keywords, collections, virtual copies, mapped edits; missing originals are kept as offline records. Limit: a table over 1,000,000 rows cannot be read (`E/lightroom_sqlite.rs:85`, `E/lightroom_catalog.rs:151,246`). A required table (images, files) then **fails the import**; an optional one is skipped with a warning (`optional_table`), so edit history (`Adobe_libraryImageDevelopHistoryStep`, `:789`) is lost well below 1M photos. This matters if the owner's archive has a >1M-image Lightroom catalog.
- Apple Photos: **export only** (`docs/apple-photos.md`). No `.photoslibrary` import.
- Devices: mounted DCIM volumes only, no PTP/MTP.
- Watched folder: one, non-recursive, polled every 3 s. `notify` is in Cargo.lock only through `craft-platform`.
- Video: not in `EXTENSIONS` (`E/import/files.rs:14`), so an archive's clips are invisible (counted as `unsupported`).
- Cloud placeholders are detected (`E/cloud_files.rs:37` `is_placeholder`, macOS/Windows). Callers: `E/media/cache.rs:71`, `E/lightroom_job.rs:306`, `E/cmd/previews.rs:719`. The ordinary import and browse do not ask, so importing an iCloud/Dropbox folder downloads everything.

### 3.12 Activity stack

`E/activity.rs`: `Session::activity.start(kind:&'static str,label,Cancel::{No,Yes,Flag(Arc<AtomicBool>)})->TaskGuard` `:277`; `progress`, `detail`, `label`, `set_unit(Unit::{Count,Bytes,Percent})`, `set_cancellable`, `set_automatic`, `handle()->TaskHandle`. Dropping the guard removes the row. Queue: `enqueue(kind,label,Request{command,params})`, `MAX_WAITING=100`, only `Lane::Previews`. Missing for long jobs: persistence, pause, history, throughput/ETA, issue list, per-drive lanes.

### 3.13 Synchronize Folder

`SyncMode::{Full,Fast}`; `FolderChanges{new,duplicates,unreadable,missing,changed,metadata,moved,offline,sidecars}` (`E/sync.rs:121`); `SyncJob` runs on a worker with commits by batch. Shares the import's caps and its whole-file probing of new files. `removeMissing` moves records to Recently Deleted: with a half-mounted share this is dangerous; `offline` guards only the root not being a directory.

---

## 4. Missing archive affordances

| Affordance | State in LC | Reusable parts |
|---|---|---|
| Fixity / bit-rot check | None. One hash at import, no verified-at, no re-hash command | `import_move::hash_file`, `cmd::missing::file_hash`, activity rows |
| "Corrupt vs edited elsewhere" | None. mtime is not stored, so the two cannot be told apart | add mtime to `Photo` |
| Exact duplicates, whole archive | Smart rule on catalogued copies only | `Indexes.contents`; import `duplicates` report |
| Near duplicates, whole archive | One photo at a time, not persisted | `lightcraft_pipeline::cull::signature/similarity` |
| Storage dashboard | None. `file_size` is stored, `disk_space::read(&Path)->Option<DiskSpace{available,total}>` exists | both |
| Offline drives | Per-file "offline"; no drive state | `folders::volume_of`, `split_volume`, smart previews |
| Backup copies | One mirror made at copy import, then forgotten | `backup_copy`, `backup_intact` |
| RAW+JPEG as one photo | None | TS bonding (section 5) |
| Cleanup ceremony | Engine trash only, no UI, no reclaimed-bytes figure | `trash_job` |
| Ingest manifest / sessions | None | `ImportReport`; TS `WorkSession` |
| Resume after quit | Implicit re-run | `sort_by_library` |
| Card-safe-to-format statement | None (needs manifest + verified copies) | `copy_verified` results |
| Catalog backup on desktop | None | `Journal` snapshot |

---

## 5. What to take from Teststrip

| Idea | Where in TS | Use |
|---|---|---|
| **Bonding**: raw primary; same-folder, same-stem JPEG/HEIC/TIFF become hidden secondaries; several raws are never hidden; listings and counts show one tile; processing still sees both; metadata goes to the raw only; "RAW+JPEG" badge; moves and trash carry both; Unbond | `docs/superpowers/specs/2026-07-15-raw-jpeg-bonding-design.md`, `Sources/TeststripCore/People/AssetBondPlanner.swift` | Port the rule as is |
| **Availability enum** `online/offline/missing/moved/stale`; an absent file under an unmounted volume is *offline*; size+mtime mismatch is *stale* | `Domain/SourceAvailability*.swift`, `docs/architecture/source-availability.md` | Fixes 3.4 |
| **Quick hash**: SHA-256 over size + first 64 KB + last 64 KB (whole file if <=128 KB); accept as duplicate only after a middle-chunk check with matching name+metadata, else a full compare | `Support/ContentHash.swift`, `Ingest/IngestService.swift:702-800` | Provisional identity for in-place ingest |
| **Path+size+mtime short circuit** before any read: a 130k-file SMB re-import becomes 130k stats | `IngestService.swift:131-170` | Safe re-run |
| **Free-space preflight**, for the second copy too | `IngestService.swift:419-453` | Fixes 2.2 #14 |
| Preflight rules for source/destination/second copy | `Ingest/CardImportDestinationPreflight.swift` | Port messages |
| **WorkSession**: persisted record with kind, status, counts, issues, input/output sets; interrupted runs are marked so on relaunch | `Work/WorkSession.swift`, `docs/dogfooding.md` | Model for ingest sessions |
| **Trash with Move Back**: manifest per file (from, to, sidecar, row snapshot), verb button "Move N to Trash" | `Relocation/*`, `docs/superpowers/specs/2026-07-11-trash-and-ux-coherence-design.md` | UX for the cleanup ceremony; LC's engine is stronger |
| Scale gates: 1M rows, first page 0.008 s, filters <=1.03 s | `docs/architecture/performance.md` | Acceptance targets |

---

## 6. Recommended design

### 6.1 Data model

New optional serde fields read cleanly in old catalogs, but a new `Op` needs a journal format bump (constants at `C/journal.rs:166-190`).

```rust
// C/model.rs, on Photo
#[serde(default, skip_serializing_if = "Option::is_none")] pub modified: Option<i64>,      // mtime, unix ms
#[serde(default, skip_serializing_if = "Option::is_none")] pub quick_hash: Option<String>, // size+head+tail
#[serde(default, skip_serializing_if = "Option::is_none")] pub companion_of: Option<PhotoId>, // JPEG -> its raw
#[serde(default, skip_serializing_if = "Option::is_none")] pub ingest: Option<IngestId>,
```

Keep `content_hash` = full-file hash (`None` until read). Outside `Photo`, in their own store, so the 1M-row catalog does not grow:

- `volumes`: `VolumeId, uuid?, label, fs, last_mount, total, last_seen, role: Original|Backup, readers`.
- `replicas`: `content_hash or quick_hash, VolumeId, rel_path, size, mtime, seen_at, verified_at, state`.
- `fixity`: `PhotoId -> {hash, verified_at, result}`.
- `ingests`: `IngestId, started, finished, sources, options, counts, status` plus a JSONL ledger, one line per file `{path,size,mtime,quick,hash?,dest?,backup?,outcome,reason}`.

If the catalog moves to SQLite or similar, these are the first tables to put there. Until then use append-only files beside `catalog.log`. Do not rewrite photo paths as volume-relative in the first step: too much code compares `Source::File{path}` strings. Resolve volume → mount in a side table and use `Relocation` when a mount moves.

### 6.2 Two-stage ingest

- **Stage A, a few hours for 1M on a NAS, less on SSD [calc]:** streaming walk per volume → stat → known path+size+mtime skipped → header plan or 512 KB prefix → quick hash → commit rows and embedded-preview thumbnails. Newest folders first (`browse_order`).
- **Stage B, background, per volume, resumable, pausable:** full read once → `content_hash`, fixity baseline, exact-duplicate confirmation. Copy and move imports keep today's full verification: never weaken those.
- `smart::file_name`, preview keys and `content_key` use `content_hash` when present: define the fallback key as `quick_hash` **and keep it as the key for that photo's life**, or derived files are lost when Stage B lands.
- Destructive operations require a full hash on both copies. A quick hash is never enough.

### 6.3 Engine changes, in order

1. `fs_header_probe` using `sparse::header_plan`; make hashing optional in `probe_bytes`. Extend `sparse_corpus.rs` to compare the engine's `ProbeInfo`, except the hash. Unknown layouts (`Whole`) fall back to a metadata prefix now and a full probe in Stage B.
2. Walk: iterator/callback form, `&AtomicBool` cancel, live count, no entry cap for user-chosen roots, default exclusions (`@eaDir`, `#recycle`, `#snapshot`, `$RECYCLE.BIN`, `System Volume Information`, `.Trashes`, `*.lrdata`, `*.photoslibrary`, LC libraries). Always surface `truncated` and `unreadable`.
3. One reader pool per volume, on the existing `reads::Pool`/`ReadWatch` (SSD 8, HDD 2, NAS 16 for headers and 4 for full reads). No batch barrier: commit whatever is ready every ~100 ms or 2,000 files.
4. Bulk commit path: one `Op::Batch` of up to a few thousand `AddPhoto`; one undo entry per *ingest* whose inverse is "remove ingest N" instead of 1M inverse ops; a session-lifetime `hash -> PhotoId` index instead of `existing_hashes`; view refresh at most ~2 Hz while ingesting.
5. Persisted ingest sessions with resume prompt and retry-failed.
6. `companion_of` pairing at ingest plus a one-time backfill; filter secondaries in `Catalog::query` and counts; culling, trash, move, rename carry both.

### 6.4 New commands (proposed ids)

| Command | Purpose |
|---|---|
| `archive.volumes`, `archive.volume.set {id,label?,role?,readers?}` | Drives: online/offline, last seen, space |
| `archive.ingests`, `archive.ingest.resume {id}`, `archive.ingest.manifest {id,format:jsonl|sha256sum|csv}` | Sessions and manifests |
| `archive.verify {scope,maxAgeDays?,budgetMBps?}` | Re-hash oldest-verified first; report `ok / changed (mtime differs) / CORRUPT (same mtime, other hash) / missing / offline` |
| `archive.duplicates {kind:exact|near,scope}` | Groups with bytes reclaimable; includes uncatalogued copies |
| `archive.backups`, `archive.backup.verify {volume}` | Photos with 0/1/2+ copies; "not backed up since" |
| `archive.storage {by:volume|year|camera|format|flag|rating}` | Dashboard figures |
| `archive.cleanup.plan` / `.commit` | Ceremony below |

Offer SHA-256 as an additional manifest hash (`sha2` is already in the lock file), computed in the same pass as Stage B, so the manifest can be checked without this program.

### 6.5 UX

- **Ingest screen:** a lane per drive with files/s, MB/s, ETA, current folder and stalled-file Skip; photos usable at once; end card: "61,204 added, 3,011 already here (copies recorded), 14 unreadable [show]". For cards: "All 1,204 files copied and verified in 2 places. Safe to format."
- **Drives in the sidebar:** dot for online/offline, free space, last seen. An offline drive never fills Missing Photos. On reconnect: check a sample, then clear silently.
- **Health page:** verified in the last year %, corrupt, single-copy, unbacked picks. If a photo is corrupt and a replica verifies, offer Restore from Copy (writes a new file, keeps the bad one aside).
- **Cleanup ceremony:** inputs are only decisions the person made (reject flag, committed stacks, confirmed duplicates). Tentative machine reads may *sort* the queue but never add a file to it. Steps: review contact sheet → totals per drive in GB → warn for "last copy", "rated", "edited", "not backed up" → "Move 1,204 files (38 GB) to Trash" → receipt with Put Back. Run on a worker through `ResolvedTrashPlan::work_real`, in chunks; a plan on an offline drive waits for the drive.
- **Smart previews by policy:** on ingest for picks and recent years; a size estimate before a whole-archive build.
- **Library backup on desktop:** rolling verified snapshots (daily 7, weekly 4), to a different drive if one exists, plus auto-write XMP offered in first-run setup.

### 6.6 Tests worth writing first

- 1M synthetic entries through walk → prepare → commit with an in-memory probe: commits/s constant from 0 to 1M (guards 2.2 #8-#12).
- Kill at a random point, resume, same final catalog as an uninterrupted run.
- A probe that blocks for ever on one volume; the others finish.
- `verify` tells a flipped bit from an edited file.
- Unmounted volume: `folder.synchronize {removeMissing:true}` and cleanup refuse.

---

## 7. Unverified

- All 1M timings and memory figures are arithmetic, not measurements.
- JPEG prefix probing through `read_header` (refuses truncated input).
- `header_plan` equality with the full probe is covered by the corpus test; the test was not run here.
- Folder panel and People/faces costs at 1M are outside this report.
