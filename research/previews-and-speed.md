# Previews and speed: the image delivery path in the LightCraft fork

Repo: `obra/photo-management` at `a85e76c7e`. Paths below are relative to it unless absolute.
Old app: `prime-radiant-inc/teststrip` ("TS").
craft-libs = `/root/.cargo/git/checkouts/craft-libs-d830b991a08c6c3d/ef61dfc/crates` (external git dependency; changing it means vendoring or patching it).

## 0. How far to trust this

- Everything with a file:line was read in the source. Nothing in the app was run: no cargo, no benchmark, no test (a build was using the machine).
- **[doc]** = number quoted from the project's own docs. **[calc]** = arithmetic on constants read from the code. **[est]** = my estimate, not measured.
- **[probe]** = I measured it, but on a proxy, not the app: Pillow 13 / libjpeg-turbo 3.2, CPU time, best of 3 to 5, machine busy with rustc, synthetic 8192x5464 4:2:2 JPEG (8.9 MB, mosaic of screenshots plus noise). The app uses zune-jpeg, so use the ratios, not the absolute times. Script: `$WORK/jpegprobe/probe.py`.
- Section 9 lists what I did not check.

## 1. Bottom line

1. The design is right (stand-ins, look-ahead, settle, memory gate) but the loupe always asks for a >= 2560 px stand-in, and on most high-resolution raws that means decoding the full-size camera JPEG: ~150 ms for a 45 MP CR3 **[doc]**. At 10 keys/s each photo gets 100 ms.
2. It keeps up only if the look-ahead keeps up. On macOS and Windows the default budget lets it prepare **one** neighbour for raws over ~36 MB **[calc]**, so it cannot. It falls back to a magnified 256 to 512 px thumbnail, or nothing.
3. Faster JPEG decoding does not fix this. DCT-scaled decode of the 45 MP proxy only went from 214 to 136 (1/2), 140 (1/4), 94 ms (1/8) **[probe]**, because entropy decoding dominates; docs/raw-preview-reads.md says the same (~100 ms however small). A stored 2048 px JPEG decoded in 15 ms: **about 14x cheaper**. The fix is a cull-size preview made once, at ingest.
4. JPEG originals have no fast loupe path at all. Only unedited raws do.
5. At 100 % zoom, stepping a burst never shows real pixels: the full-size camera JPEG is dropped on every fast step and never prepared ahead.
6. The disk cache is one file per picture in 256 folders, with a full stat scan under a lock on the first write of each session. At 1M photos that is 2M+ files and a 1.43 TiB automatic budget **[calc]**.
7. The grid computes positions in f32 points. Past ~16.8M points, small scroll deltas round away to nothing; a 1M grid is ~30 to 38M points tall **[calc]**.

## 2. Key press to pixels, step by step

### 2.1 Code path

| # | Step | Where |
|---|---|---|
| 1 | Right arrow runs command `library.next` (`library.previous`); in Compare/Survey the key is rerouted | engine/src/cmd/library/specs.rs:681; ui-egui/src/shortcuts.rs:1458-1466 |
| 2 | `step(s, d)`: linear search of the active id in `visible_shared().1`, then `Selection::single` | engine/src/cmd/library/selection.rs:235 |
| 3 | Next egui frame: `Renderer::poll` drains results into textures | ui-egui/src/app/frame.rs:167; render.rs `take_finished` :2460, `collect` :2779 |
| 4 | `detail::show` works out `want` = `whole_frame_edge`: at rest at least `min(2560, native)` unless the user set a Preview size | panels/detail.rs:198, :1198 |
| 5 | `request_main_or_settle`: previous photo left within 0.25 s and this one up for < 0.12 s = "settling", so no raw render | detail.rs:1224; loupe_timing.rs:20, :24, :110 |
| 6 | `request_stand_in(id, want)` -> `Session::quick_view_job` -> `Renderer::request_quick(Slot::Preview, q, 110)` | detail.rs:314, :1705; engine/src/media/session.rs:651; render.rs:1424 |
| 7 | If a look-ahead texture matches photo, key and edge, `take_ahead` moves it into `Slot::Preview` in the same frame | render.rs:1522 |
| 8 | Else a worker runs `QuickJob`: cached render, then embedded JPEG, then a 512 px render | engine/src/media/quick.rs |
| 9 | Worker converts to `ColorImage`, wakes the UI after 4 ms (`RESULT_WAKE`) | render.rs:446, :812 |
| 10 | `slot_texture` draws Main, else Preview, else any thumbnail, else nothing | detail.rs:1506 |
| 11 | `plan_neighbours` / `look_ahead::update` queue the next neighbours | detail.rs:686; detail/look_ahead.rs:133 |

### 2.2 Time budget (45 MP CR3, local NVMe, 100 ms per photo)

| Case | Cost | Result at 10 keys/s |
|---|---|---|
| Look-ahead hit | next frame, 0 to 16.7 ms, texture already uploaded | good |
| Miss, 2560 px asked | queue wait (running jobs cannot be cancelled) + open and planned reads, few ms + full JPEG read and decode ~151 ms **[doc]** + orient, clone 17.5 MB, histogram, colour convert, upload 20 to 60 ms **[est]** | ~170 to 250 ms **[est]**: photo already left |
| Miss, <= 1620 px asked | loader 31 ms **[doc]** (uses the CR3's 1620x1080 `PRVW`) | would fit |
| Miss, cull preview on disk (proposed, 2048 px) | read < 1 ms + decode ~15 ms **[probe]** + upload | would fit, 6x headroom on one core |
| Miss, NAS | ~1 s for a RAF preview over SMB, 10 s for the whole file **[doc]** | hopeless without a local store |
| Raw render (Main) | not requested while settling; first at 120 ms after stopping | by design |

Throughput needed: 10 stand-ins/s. At ~200 ms of worker time each that is 2 cores permanently busy, and one hiccup empties a 5-deep queue.

### 2.3 Why the look-ahead collapses

- `ModePrep::default` ahead = 5; `AHEAD_SLOTS = 6` (render.rs:792) and `BEHIND = 1` (look_ahead.rs:15) cap decoded stand-ins at 5 ahead + 1 behind whatever the setting (`MAX_AHEAD 20`, engine/src/prep.rs:63).
- `NeighbourCost::of` (prep.rs:82) charges an embedded stand-in `file_size*2 + edge^2*12` although only ~5 to 10 % of the file is read. 60 MB raw at 2560: 199 MB.
- `NeighbourPlan::new(costs, room)` charges the two costliest together (`LIGHT_AT_ONCE 2`, prep.rs:178).
- `neighbour_room(budget, available, foreground)` (engine/src/memory.rs:153): with a live sample up to `budget*3/8` = 576 MiB; **without one `budget*3/16` = 288 MiB**. `NeighbourMemory::poll` (:103) samples on Linux only. So on macOS/Windows with the default 1.5 GiB budget, 2*(2f + 78.6 MB) <= 302 MB holds only for f <= ~36 MB **[calc]**. Bigger raws get one stand-in ahead and no neighbour thumbnails.
- Unedited 24 MP JPEG originals are charged `max(px*15, file*3)` = 360 MB each: none fit on macOS, one on Linux **[calc]**.
- `fs_preview_loader` (engine/src/files/preview.rs:123) also takes `file length * 2` from the 384 MiB `work_gate`.

### 2.4 What happens after the first pass

- 2560 px stand-ins live only in the memory LRU (`rendered_budget`, 192 MiB by default, engine/src/media/cache.rs): ~11 of them **[calc]**. Going back through a 60-frame burst re-reads and re-decodes everything.
- Stepping replaces `Slot::Preview`, so the previous texture is destroyed; only `BEHIND = 1` softens a flip-back comparison.
- `collect` uploads every finished result in one frame with no byte cap. Several 17.5 MB stand-ins landing together can drop a frame **[est]**.

## 3. Where preview pixels come from

### 3.1 Raw files

- `Session::embedded_of(&Photo)` (session.rs:612) gates everything: `MediaKind::Raw`, no infrared, `import::has_import_look`. Public form: `embedded_thumb_is_final(&Photo) -> bool` (:634).
- `preview_window(path, max_edge) -> Result<Option<(Vec<u8>, Vec<u8>, PreviewRead)>, String>` (files/preview.rs:180): RAF via its header; other containers via `planned_preview` (:270) and `lightcraft_raw::sparse::preview_plan`, up to 8 rounds, into a zeroed buffer of the file's whole length.
- `embedded_preview_covering(bytes, min_edge)` (craft-libs raw/src/preview.rs:330) picks the smallest JPEG covering the edge, same aspect within 1 %.
- **NEF, NRW, ORF, PEF, ERF, MEF are read whole for every preview**: `tiff_plan` returns `HeaderPlan::Whole("its header probe reads samples")` (craft-libs raw/src/sparse.rs, `tiff_plan`). That reason applies to the header probe, not to the preview, so it looks relaxable for `preview == true` (**not tested**; Nikon and Olympus previews can hang off maker notes, which `walk_tiff` would have to include). SRW is also read whole **[doc]**: its plan wants more than the 60 % limit.
  - A 60-frame NEF burst at 50 MB each = 3 GB of reads per pass. On 1 GbE that is ~27 s **[calc]** for a 6 s burst.
- Preview offsets are not stored in the catalog. Every read replans the file.

### 3.2 JPEG decoding

- `lightcraft_codecs::decode_jpeg_srgb8_fit(bytes, max_w, max_h) -> Result<Option<(Rgba8, u16)>>` (codecs/src/lib.rs:185, jpeg.rs:605): **full-size** single-threaded zune-jpeg decode, then linear-light box average. Returns `None` (slow float path) for any ICC profile, Adobe marker or Adobe RGB hint.
- docs/raw-preview-reads.md calls it "DCT-scaled". That is stale; `decode_for_fit` (jpeg.rs:109) uses `craft_jpeg::decode_reduced` for 12-bit files only.
- The reason given there ("coefficient-buffered decoder") is also out of date: the pinned craft-jpeg reduces sequential 8-bit files band by band (jpeg/src/lib.rs, `decode_reduced` docs). Its speed against zune-jpeg is unmeasured.
- `JpegBands` (craft-libs image-codecs/src/codecs/jpeg.rs:806) decodes on all cores **where the file has restart markers**; the app never uses it. Whether Jesse's cameras write restart markers is unknown and worth checking first. It could also decode only the rows of a 1:1 window.
- `lightcraft_codecs::decode_thumbnail(bytes, max_edge)` (lib.rs:381) already uses EXIF and MPF embedded previews of JPEGs, but **no production code in the engine or UI calls it**. The JPEG grid thumbnail goes through the ordinary full decode and render. Free win for JPEG archives.

### 3.3 Measured sizes and decode costs [probe]

| Edge | JPEG q75 | q85 | Decode CPU |
|---|---|---|---|
| 8192 (full, 8.9 MB) | | | 214 ms |
| 2560 | 834 KB | 1119 KB | ~21 ms |
| 2048 | 562 KB | 751 KB | ~15 ms |
| 1620 | 377 KB | 503 KB | ~11 ms |
| 512 | 51 KB | 67 KB | ~1.1 ms |
| 256 | 15 KB | 20 KB | ~0.5 ms |
| 128 | 4.8 KB | 6.0 KB | ~0.1 ms |

The synthetic image is noisy, so real sizes are probably lower **[est]**.

## 4. Zoom and 1:1

- No tile pyramid. Past the whole-frame texture the loupe renders one window: `Session::region_job(id, full_w, full_h, PixelWindow, apply_crop)` (session.rs:553), snapped to 256 px, margin 4.5 %, `MAX_SPAN` 6144 (ui-egui/src/region.rs). Nothing is cached.
- It needs the Full source: linear f32 RGB, 12 B/px, 540 MB for 45 MP, and only one is kept (cache.rs `full_capacity 1`). First 100 % raw view ~5 s, camera JPEG at 100 % ~0.9 s **[doc]** (docs/gaps.md:43).
- `embedded_full_job(id, max_edge, match_view)` (session.rs:703) is the fast focus check. It is never cached (~180 MB), has one slot (`Slot::QuickFull`) and no look-ahead.
- Bug-like behaviour: while settling, `window_views` is empty (detail.rs:337), so `request_camera_full(.., zoomed = false, ..)` (:1268, called :348) calls `renderer.forget(Slot::QuickFull)`. Stepping quickly at 100 % therefore always shows a magnified 2560 px picture.

## 5. Disk thumbnail store

`crates/preview/src/disk.rs`, folder `<library>/thumbs` (engine/src/library.rs:453).

- One file per picture: `<2 hex>/<32 hex>.lcthumb`, JPEG q90 4:2:0. 256 folders, one level.
- `THUMB_SIZES = [128, 256, 384, 512]` (engine/src/media/source.rs:27); the grid asks for 256, 384 or 512 (`thumb_px`, panels/grid.rs:34). View renders are stored as well.
- `put` (:287) holds one mutex over file write, rename and accounting, so writes are serial. **The first `put` of a session calls `scan()`** (stat of every file) inside that lock. At 2M files: seconds locally, minutes on a slow disk **[est]**.
- `prune` (:473) rescans and sorts everything, then deletes down to 80 %.
- Automatic budget `disk_cache_bytes(photos, extra)` = max(2 GiB, 1.5 MiB * photos + extra) (source.rs:68): 1.43 TiB at 1M. It only checks free space separately (`check_disk_space`, not read).
- Keys include `RENDER_CACHE_VERSION` (= 102, source.rs:24) and `camera_profiles::cache_key()`. `embedded_thumb_key` (quick.rs:165) is derived from that key, so **camera-JPEG thumbnails, whose pixels do not depend on the renderer, are orphaned on every renderer bump**: 1M thumbnails to rebuild, old files left for prune.
- `put_deferred` skips writes beyond a 128 MiB queue (`MAX_QUEUED_BYTES`), so a fast import can silently not persist thumbnails.

## 6. Background builds

- `library.buildPreviews` and the automatic preparation use `jobs_for(s, id, edge)` (engine/src/cmd/previews.rs:281): a >= 2048 px view render plus a 512 px thumbnail. Both **develop the raw**, even for untouched photos whose loupe shows the camera JPEG first anyway. At 1 to 2 s per photo, 1M photos is 12 to 23 days on one lane **[est]**.
- `BuildPlan` (:842) keeps every photo's `RenderJob`s in a `Vec`, planned on the UI thread, 256 photos or 3 ms per frame (:860). 1M photos = at least 3,900 frames and gigabytes of jobs **[est]**.
- Default `previews: true, scope: All` (engine/src/prep.rs:311): after the user steps through 3 photos in the loupe (`STEPS_BEFORE_BUILD`, :438) of "All Photos", the app starts building the whole 1M view by itself.

## 7. Grid at 1M

- Good: only rows within one screen above and below are touched (`rows_between`, grid.rs:306); layout, runs and shapes are cached; edits are followed (`ListRead::follow`). `evict_thumbs` (render.rs:3196) drops queued work that scrolled away.
- One egui texture per thumbnail, no atlas. Budget = memory budget / 4 = 384 MiB, ~550 thumbnails of 512 px **[calc]**.
- No tiny always-resident tier: a fast scrollbar drag shows placeholders until 256 to 512 px files decode.
- Request priority is on-screen 10, near 5; no scroll direction or speed.
- **f32 overflow of precision**: `GridLayout { cells: Vec<Rect>, height: f32 }`, `y` accumulates in f32 (grid.rs, `layout` :720). At the default `thumb_size` 220 and a 1400 pt wide grid, about 5 landscape photos per row and ~189 pt per row: 1M photos = ~200k rows = ~38M pt **[calc]**. In f32, 18e6 + 1 = 18e6 and 36e6 + 2 = 36e6 (checked in Python). So slow trackpad scrolling stalls from roughly 450k photos down, and 6 pt gaps are drawn as 4 or 8 in the last part. Inferred from arithmetic, not seen on screen.
- `caches.rs` in ui-egui holds counts and trees only; it is not on the image path.

## 8. What to build

Definition to test against: **decision-quality** = the right photo, long edge >= 1600 px (or >= canvas / 1.25), on the first frame after the key.

### 8.1 Do first (small changes, no new storage)

1. **Two-stage stand-in.** While `settling`, pass `min(want, 1620)` to `request_stand_in` and to the look-ahead; upgrade to `want` on settle. `take_ahead` compares `quick_edge`, so the look-ahead and the request must use the same edge. Helps CR3 and any raw with a mid-size JPEG; does nothing for RAF, which holds one full-size JPEG on this path.
2. **Honest costs.** Charge preview bytes, not `file*2`, in `NeighbourCost::of` and `fs_preview_loader` for planned formats; keep the pessimistic charge for whole-file formats. Sample free memory on macOS and Windows.
3. **JPEG originals.** Extend `embedded_of` / `quick_view_job` to unedited JPEGs through `decode_jpeg_srgb8_fit`, and use `decode_thumbnail` for their grid thumbnails. ICC-tagged files need a fast matrix-profile path.
4. **Keep `Slot::QuickFull` while settling at 100 %**, and prepare it for the next frame.
5. **Give camera-JPEG products their own version constant**, separate from `RENDER_CACHE_VERSION`.
6. **Upload budget per frame** in `collect` (current photo first, then ~16 MB).

### 8.2 Cull previews at ingest (the change that makes the target reachable)

- For each photo, in the same read that hashes it (docs/gaps.md says import reads whole raws): locate embedded JPEGs, decode **once**, write 256 px and 2048 px products. If the file has a 1600 to 2100 px camera JPEG, copy its bytes instead.
- Persist per photo: `[{offset, len, w, h, colour_space}]` + orientation, keyed by size and mtime. Later full-size reads are then one ranged read, including NEF.
- Develop raws only for photos that are edited, picked or being viewed.
- Cost for 1M: ~0.25 CPU-s each = ~9 h on 8 cores **[est]**, plus reading. It must be resumable; TS's durable `preview_generation_queue` keyed `(asset_id, level)` with attempt count and last error is a good model (TS docs/architecture/preview-pipeline.md).

### 8.3 Burst-aware ring

- Port TS `CullPrefetchPlanner.warmAssetIDs(stops:stagedAssetID:nextStackCount:landingAssetID:)` (TS Sources/TeststripApp/CullPrefetchPlanner.swift): rest of the current burst forward, then backward, then the landing frames of the next 3 stacks, then one back. LightCraft's look-ahead knows only list order.
- Hold the compressed 2048 px JPEGs of the whole run in RAM: 60 frames = ~34 to 45 MB **[probe sizes]**. Decoded and uploaded ring: 12 ahead, 4 behind = 16 * 11.2 MB = 179 MB. That needs its own budget line beside `STAGE_BUDGET_SHARE` / `THUMB_BUDGET_SHARE`.
- Load: 10/s * 15 ms = 15 % of one core.
- Raise `AHEAD_SLOTS`; keep textures behind instead of destroying them; same ring feeds Compare and the burst rail.
- Focus crops: for burst frames store a ~1024 px 1:1 crop at the AF point or best eye, so sharpness can be compared at speed. ~0.2 to 0.3 MB each **[est]**.

### 8.4 Pack store for thumbnails

- Append-only segments (~256 MB) per tier, records in capture order so neighbours in the grid are neighbours on disk. Index `{key: u128, segment: u32, offset: u32, len: u32, w: u16, h: u16, flags}` = ~32 to 40 B, ~40 MB for 1M, loaded or mmapped at open.
- Size accounting kept in the index (no scans), eviction by segment, compaction in the background, rebuildable from the segments after a crash.
- Keys: content identity + tier + product version for camera pixels; settings hash added only for rendered pixels.
- Sizes at 1M **[probe sizes]**: 128 px ~5 GB, 256 px ~15 GB, 512 px ~50 to 65 GB, 2048 px ~560 GB. So 256 always, 512 on demand, 2048 for recent and un-culled work with an explicit user budget rather than 1.5 MiB per photo by default.
- Add a resident micro tier (~32 B per photo colour blur, ~32 MB for 1M **[est]**) so the grid never shows blank cells.
- `PreviewCache` (`get_at`, `put_at`, `put_deferred_at`, `dims`, `stored_dims`, `clear`, `retire`) is the seam: replace `DiskCache` behind it. Its one shared library folder and "gate" semantics (closed folders, mounted shares) must survive.

### 8.5 Grid

- Keep layout in f64 or as (row index, offset), and give egui only viewport-relative f32 positions. `egui::ScrollArea` itself holds an f32 offset, so it needs a custom virtual scroller for very tall content.
- Texture atlas or array for thumbnails; request by scroll direction; while the scrollbar is dragged ask only for the micro and 256 px tiers.

### 8.6 Background builds

- Make `BuildPlan` a cursor that yields jobs as lanes free up, off the UI thread. Default to extraction, not development. Never start developing a whole library because three photos were opened.

### 8.7 Tests and benchmarks to add

- `tools/cull-bench.py PORT FOLDER --hold-ms 100 --steps 60` reads `ui.inspect` -> `perf.loupeSteps` (`fullMs`, `fullSource`). Caution: `full_size()` (loupe_timing.rs:73) counts any `cached` or `preview` source as full whatever its pixel size, so a 512 px one passes. **Record the pixel edge first**, then assert p99 of first >= 1600 px picture <= 33 ms, zero misses, forward, backward and at 100 %, under `LIGHTCRAFT_MEMORY_MB` of 1536 and with the non-Linux room.
- Store bench: 1M synthetic records; open, first write, random read, sequential screenful, eviction.
- Grid test at 1M photos asserting a 1 pt scroll moves the last row by 1 pt.
- `lightcraft-cli bench-cull FOLDER` for decode baselines on Jesse's own cameras: this decides between 8.1 and 8.2 for each format.

### Order

8.1, bench (8.7), 8.2 with 8.4 (same data), 8.3, 8.5, 8.6. Items 8.1.1 and 8.1.2 may already meet the target for CR3; RAF, NEF, NAS sources and going back through a burst need 8.2 and 8.3.

## 9. Not checked

- Any timing in the real app, on macOS or on a GPU; upload cost; zune-jpeg against craft-jpeg.
- Which cameras and formats Jesse has, whether their JPEGs carry restart markers or MPF previews, and which mid-size previews NEF/ARW files of the owner's hold.
- `check_disk_space`, the second window's grid, Compare/Survey slot limits, the wasm build.
- egui's internal scroll precision beyond its use of f32.
- Whether relaxing the NEF/ORF/PEF preview plan finds the same JPEG as the whole-file path.
