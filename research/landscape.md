# Competitive landscape, December 2026: what a 1M-image, burst-heavy archive tool must beat

Date of research: 2026-12-24. Behaviour descriptions only; no competitor source was read and no wording copied.

## 0. How far to trust this

- **Web pages could not be opened.** The session's network rules refuse direct fetches (home.camerabits.com, community.adobe.com and helpx.adobe.com all failed; I stopped there). Every web claim below comes from **search-result excerpts and summaries**, about 65 searches. Nobody here ran a competitor product.
- Confidence tags:
  - **[A]** vendor's own page or release notes as excerpted, or two or more independent sources agreeing.
  - **[B]** one independent source: a forum user, a reviewer, a GitHub issue.
  - **[C]** a rival vendor, an affiliate blog, or an old post. Direction only, never a number to plan on.
  - **[calc]** my arithmetic, inputs shown. **[inf]** my inference. **[code]** I ran the grep or opened the file.
- Narrative Select details marked **[T]** come from the owner's July 2026 teardown, which did read the vendor's pages: `prime-radiant-inc/teststrip/docs/design-spikes/2026-07-16-culling-redesign/narrative-research.md`.
- LightCraft state is taken from sibling reports in this folder: **[cull]** culling-existing.md, **[imp]** import-archive.md, **[spd]** previews-and-speed.md, **[qry]** queries-and-grid.md, **[cat]** catalog-core.md.
- "Nobody does this" always means "I found no evidence of it", not proof of absence.
- The "user panel" in the Teststrip folder is six **synthetic** personas. It is a design tool, not user research, and is not used as evidence here.

## 1. Bottom line

1. **The million-image culler's seat is empty.** Camera Bits withdrew Photo Mechanic Plus, the only fast culler with a large offline-capable catalog, at the end of February or start of March 2026, because its third-party database technology is unsupported and breaking **[A]**. Plain Photo Mechanic continues without a catalog. Common advice today is to pair a fast culler with a separate DAM **[C]**.
2. **The market splits three ways and nobody spans it.** Cullers (Photo Mechanic, Narrative, Aftershoot, FastRawViewer) treat a shoot as the unit and forget it afterwards. Archives (IMatch, digiKam, Excire, Peakto, Immich) are weak at burst decisions. Lightroom Classic spans both and is criticised at both: slow large catalogs, people-tuned reads.
3. **Adobe has moved and is the real bar.** In 2026 Lightroom Classic shipped generally available Assisted Culling, a per-face Eyes Open / Eye Sharpness panel, stacking by time or likeness, an exact-duplicate finder and an AF-point overlay **[A]**. Focus scores and burst stacks are now table stakes, not differentiators.
4. **The strongest trust lesson of the year is Adobe's.** Lightroom Classic 15.4 was pulled because Delete Rejected Photos, run inside the new Duplicates view, deleted photos that were not rejected; 15.4.1 disabled the command there **[A]**. A new grouping view changed what an old destructive command applied to. We are about to add several such views.
5. **No product I found addresses the backlog.** All culling AI is sold for tonight's shoot. Forum users with multi-terabyte archives say they will never go back and cull them **[B]**. This is the owner's actual problem and the clearest way to be best in class.
6. **One key per burst is not enough for a backlog.** See section 6: a linear walk of 1M photos is on the order of 100+ hours even at one key per stop. The backlog needs value-ordered triage and a many-bursts-per-page review, on top of the run in the tutorial.

## 2. What changed in 2026

| Date | Event | Consequence for us | Tag |
|---|---|---|---|
| Jan | Peakto 2.6: duplicate detection across all connected catalogs, folders, drives and NAS at once (macOS only) | Cross-source dedupe is now a shipped feature | A |
| 27 Feb or 2 Mar (sources disagree) | Photo Mechanic Plus withdrawn from sale; no new versions foreseen; existing owners supported while it runs | Orphaned users with large IPTC archives; **their data is already in IPTC/XMP**, so migration is a scan | A |
| 28 May | Capture One 16.8 Assisted Review (beta): closed eyes, unfocused eyes, black frames; human eyes only. 16.8.6 (Sep) runs it on tethered captures | Reads arriving as frames arrive is now expected | A |
| Jun | Lightroom Classic 15.4: Assisted Culling out of early access, Faces panel, exact duplicates. **Pulled for data loss**, replaced by 15.4.1 | Section 1 point 4 | A |
| 18 Jun | Photo Mechanic 2026.6: shortcuts for upload templates and the IPTC dialog, read-only AVIF and JPEG XL. No AI, no burst grouping found | The speed leader is not competing on burst intelligence | A |
| 10 Nov | Lightroom Classic 16.0: AF points for Canon, Nikon and Sony originals; import reads in-camera ratings, labels and protection | Our AF overlay covers two Sony bodies only | A |
| Nov | Immich: external-library scans about 13x faster at 1M and 14x at 5M assets; the old code ran out of memory at 10M | Open source is now engineering for millions | A |
| Dec | Narrative 2.10.0 (9 Dec); an earlier 2026 entry says First Pass now rates photos without people | Face-only scoring is no longer Narrative's gap | A |
| Ongoing | A wave of small, often AI-built cullers: BurstPick, SnapCuller, Kepla, imagic, PhotoTaken, RapidCulling, RawSuite Pick, BestOfBurst, Falcon and more | "Groups bursts, picks sharpest" is a commodity. Scale, honesty and safety are not | B/C |
| Coming | Photo Mechanic 6 stops running on Apple silicon from macOS 28 | A second wave of switchers | A |

## 3. Product by product

**Photo Mechanic.** Loved for: showing the camera's embedded JPEG at once, dual-destination ingest, incremental ingest, IPTC templates, code replacement for rosters. Complaints: dated interface; subscription-first since 2023 with visible grumbling (now $14.99/month, $149/year or $299 perpetual with one year of updates) **[A/C]**; embedded previews on many older Sony bodies are about 1616 x 1080, so focus cannot be judged at 100 % **[B, many threads]**; incremental ingest needs a writable card and keeps history per computer **[B]**. No AI reads or burst grouping found.
*Plus at scale:* one user's 1.5M files took six days to scan and made a 192 GB catalog **[B, about 2020]**, which is about 2.9 files/s and 128 KB per file **[calc]**. Another with 670,000 images needed days to rebuild a corrupt catalog **[B]**. Praised: search over unplugged drives, instant scrolling. Moderators advised against a catalog on a NAS.

**Narrative Select.** Loved for: instant feel, Scenes, the Close-Ups panel, context-aware eye labels, traffic-light colours, relative ranking that never deletes **[T]**. Survey compares up to 12 frames, or faces in up to 6 **[A]**. Strictness: Ruthless / Balanced / Cautious. Limits: $10 to $60 a month with Scenes and Close-Ups reportedly missing from the cheapest tier **[C]**; heavy on hardware; dark frames sometimes scored as duds; users call it no help for wildlife **[B]**. A focus-range filter silently drops unscored photos unless a box is ticked **[T]**. Shoot-scoped: no archive. One test measured 18 minutes per 1,000 images **[C]**, about 0.9/s; at that rate 1M photos take 12.5 days **[calc]**. (Rival pages calling it Mac-only or a Lightroom plug-in are contradicted by its own help pages. Several newer features did launch Mac first.)

**Aftershoot.** Loved for: local processing, duplicate groups, clear split between *automated* (it picks) and *assisted* (it only scores and groups). Survey shows up to 16 duplicates. Complaints: keeps too much and needs heavy re-checking, tuned for weddings, weaker for sports, gives no reason for a rejection **[C, several agree]**. Its reject-key habit was called backwards for wildlife, where one keeps few and drops most **[B]**. Shoot-scoped.

**FastRawViewer.** Loved for: judging the *raw* data. Per-channel raw histogram and clipping counts, over/underexposure overlays, focus peaking, shadow boost, low one-off price (about $24). Limits: no catalog, no burst grouping, no AI, one image at a time **[B/C]**. The developer declines AF points because the data is undocumented and must be verified per body and firmware **[A]**. Treat that as an honest cost warning for us.

**Lightroom Classic.** Assisted Culling scores subject focus, eye focus, eyes open and exposure with sensitivity sliders; stacks by time or likeness; per-face scores; AF overlay. Complaints:
- People-tuned. Adobe staff said the subject and eye models are trained on people and advise skipping them for birds **[A]**. A user's 300 distant-harrier frames all failed eye detection **[B]**. A sharp foreground bird is rejected when background birds are blurred **[B]**. Turned heads: the eye test is ignored rather than reported **[B]**.
- Trust and noise: tack-sharp frames called soft **[B/C]**, intentional high-key flagged as an exposure fault, users want one off switch, analysis stalls and long CPU use **[B]**.
- Stacks are second-class: a stack made in a folder is not seen in collections and vice versa, none in smart collections, none across folders **[A]**. This is a long-running complaint.
- Flags reach XMP only since 13.2 (Feb 2024), with a reported case where they are not written; other apps ignore the field **[B]**.
- Scale: opinions conflict. Some users run 1M+ happily; a 540k catalog was reported unusable and a new catalog did not help; 143k images took about 90 minutes to back up **[B]**. Blog advice to split at 20k to 100k images is unsourced; ignore the numbers, note the fear.
- Phantom metadata conflicts across old photos; bulk resolution can overwrite work **[B]**.

**Capture One.** Assisted Review (above), fast embedded-preview culling, loved for tethering and colour. Catalogs reported slow somewhere above 50k to 100k images **[C]**. Not an archive.

**Excire Foto (2027, v5.1.1, EUR 229 one-off).** Loved for: local AI search by text, people and content; culling groups sortable by sharpness, face or eye sharpness, eyes open, smile, aesthetics; saved culling profiles. Limits: **each culling project is capped at 10,000 images** **[B, two reviews of the 2025 version]**; duplicates can be missed; a folder import that skipped half its subfolders until synchronised **[B]**. Good at finding, weak at deciding at archive scale.

**Mylio.** Loved for: device-to-device sync without a cloud, backup copies across devices. Complaints: sync failures, duplicates created by sync, clashing XMP names **[B, repeated]**. Lesson: do not build multi-master sync casually.

**Peakto (macOS).** One view over many catalogs plus cross-source dedupe. Mostly vendor-sourced praise; one old harsh review on speed and tag quality; vendor says it tests with 500k+ images **[C]**.

**DxO PhotoLab 10.** Excellent raw rendering, folder browser with stars and colours, no grouping or culling AI **[B]**. Not a competitor here.

**ACDSee Ultimate 2027.** No import step, browses folders; Auto-Stack by GPS, time, likeness or any mix; a Reject tag cleared in one pass; local faces and keywords **[A]**. Best evidence that multi-signal stacking is understandable to ordinary users.

**digiKam 9 (features only).** Free, offline, strong metadata, hash-aware. 9.0 shipped slow on large libraries because of missing indexes, fixed in 9.1; face work has long been slow; the manual advises switching off the startup scan for huge collections **[A/B]**.

**IMatch (Windows).** Database praised as solid (a user processed 800,000 photos); developer-side claim of 2M+ assets for institutions **[B/C]**. Main complaint: a steep learning curve. **Photo Supreme** is liked at 150k; one thumbnail store passed 80 GB **[B]**, about 0.5 MB per photo **[calc]**.

**Immich / PhotoPrism.** Best timeline feel and fast-moving scale work. Failures seen at size: web UI freezes at 313K assets during repeated archive and album edits; People page 20 to 30 s with 3.34M faces until fixed to about 2 s; an endpoint returning all stacks crashed the server above about 100K stacks; the iOS app killed for memory at 1.19M items; a rename makes a file "new" and repeats all analysis **[B, GitHub]**. PhotoPrism auto-stacks RAW+JPEG; Immich was slow to.

**Wildlife specialists.** Tack, SuperPicky, Project Kestrel, birdflow, BirdSorter, BurstPick ($89 one-off): eye and head sharpness for animals, some with species or flight pose, mostly local. BurstPick keeps the zoom on the subject's eye while stepping **[A, vendor docs]**. All are young, small and shoot-scoped.

## 4. What people praise and complain about, by theme

| Theme | What users actually say | Design consequence |
|---|---|---|
| Next frame, now | The single most repeated reason for loyalty to Photo Mechanic. One Windows test: about 9 images/s for Photo Mechanic, 12 for FastRawViewer, 30 for a dedicated viewer **[B, one machine]** | Beat 30 frames/s stepping through prepared frames. Never swap in a low-res proxy silently |
| Focus truth | Small embedded previews make sharp look soft; AF box shows where the camera *aimed*, not whether it is sharp | Say what is on screen. Measure at sensor resolution around the subject |
| AI as first pass | Broad agreement: good at removing blinks and blur, not at choosing the moment. One source: AI cannot know frame 47 is the moment of contact | Mark, do not decide. Offer "same moment" alternatives by pose, not only sharpness |
| Fear of loss | Birders keep soft frames for identification; family archivists fear losing the only photo of a person | Reject stays a flag; warn on the last photo of a person or place |
| Unexplained verdicts | Repeated complaint about Aftershoot and Lightroom | Every mark has a one-line reason and the numbers behind it |
| Silent hiding | Filters drop unscored items; narrowed views change what commands hit | Permanent "showing N of M"; destructive commands name their set |
| Archive guilt | "Not going to happen", 11 TB from one year barely looked at | Backlog mode, section 6 |
| Never delete raws | New denoise and raw tools rescue decade-old files | Offer *compress* or *move to cold storage* before *delete* |
| Rebuild pain | Days to rescan or rebuild catalogs; backup slower as the library grows | Incremental everything; portable truth in XMP; resumable jobs |
| Ownership | Dislike of subscriptions, logins and cloud analysis | Local, no account, works unplugged |

## 5. Scale failures seen in the wild, as test cases for us

| Seen | Test to write |
|---|---|
| 10M-file import exhausted memory (Immich, before fix) | Import is a stream; memory flat between 100k and 2M rows |
| All-stacks response crashed at >100K stacks | No API or MCP reply returns all stops; page it |
| Repeated batch edits froze the UI at 313K | 200 stack commits in a row at 1M, each under budget |
| Rename treated as a new file, all analysis redone | Rename 10,000 files outside the app; zero re-analysis |
| 90-minute backup at 143K | Backup cost follows the change since last time, not library size |
| Delete Rejected hit unrejected photos in a grouped view (Adobe) | Property test: in *every* view, scope and stack state, disposal touches exactly the listed ids |
| Half the subfolders skipped on import (Excire) | Import report reconciles files found, taken and refused, with reasons |
| 10,000-image culling cap (Excire) | Start a run over 1M photos in under 1 s |

LightCraft hits several of these today: the walk stops at 1,000,000 directory entries, files and folders together (`crates/engine/src/walk.rs:33` `MAX_ENTRIES`) **[code]**; import reads every byte before cataloguing **[imp]**; any stack operation forces a full re-query **[qry]**; `rejectBelow` writes real reject flags (`crates/engine/src/cmd/cull.rs:145`) **[code]**.

## 6. The unmet needs, and the arithmetic of a backlog

Assumptions, to be replaced by real figures once the archive is scanned: 1M photos, 60 % in bursts averaging 8 frames. That gives 75,000 bursts and 400,000 singles **[calc]**.

| Method | Work | Time |
|---|---|---|
| Photo by photo, 1 s each | 1,000,000 | 278 h |
| The run, every stop, 1.5 s each | 475,000 | 198 h |
| The run, bursts only, 2.5 s each | 75,000 | 52 h |
| Bursts of 15+ first (say 15 % of bursts) | 11,250 | 8 h, for a large share of the reclaimable bytes (at least 28 % of burst frames; over half if these average 30 frames) |
| Review board, 12 bursts per page, 8 s per page | 6,250 pages | 14 h |

Unmet needs, strongest first:
1. **Backlog culling**: value-ordered, resumable for months, showing hours left and gigabytes recovered.
2. **A fast culler and a million-image archive in one program**, with an editor behind it (LightCraft supplies the editor).
3. **Honest reads for any subject**: birds, sport, landscapes, children, not only wedding faces.
4. **Bursts as first-class objects everywhere**: search, albums, map, people, export; unaffected by folder.
5. **Safe disposal** with a manifest, backup check, and undo that lasts beyond the session.
6. **Offline drives as normal life**: browse, search and cull while unplugged; flags apply on reconnect.
7. **Proof the archive is intact**: checksums over time, copies counted per photo. I found no mainstream photo app offering this.
8. **AI that learns one owner's taste, locally and inspectably.**

Unlike the July panel's assumption that this library has few bursts, the current brief says many. Keep both paths first class: 400,000 singles in the example above are still most of the stops.

## 7. Quality bars to hold ourselves to

| Bar | Target | Why this number |
|---|---|---|
| Step to a prepared frame | next display frame; 30+ frames/s held key | Fastest measured viewer is about 30/s |
| Step to an unprepared frame | under 100 ms local, visible "rendering" state otherwise | Photo Mechanic users feel anything slower |
| Return to next stack's landing frame | under 50 ms | This is the core cadence |
| Commit, flag, undo at 1M | under 16 ms | Current estimate is 150 to 400 ms per keypress with stacks **[qry, est]** |
| Cold open at 1M | usable grid under 2 s | Photo Mechanic Plus's promise, now vacant |
| First browse of a new folder or card | under 1 s, before import | ACDSee, FastRawViewer and DxO need no import |
| Any filter or token search at 1M | under 100 ms, cancellable | |
| Background reads | at least 10 photos/s: 1M in 28 h **[calc]** | About 10x the one Narrative figure found |
| Peak memory at 1M | under 4 GB | Current estimate about 6 GB **[cat, est]** |

## 8. The forty affordances, ranked

Rank = how often it matters to a million-image burst archive x how much it hurts today x how open the field is. "State" is LightCraft at a85e76c7e: **Has**, **Part**, **None**.

### Tier 1: without these it is not best in class (1 to 12)

| # | Affordance | Best today | How we beat it | State |
|---|---|---|---|---|
| 1 | **Never wait for the next frame**, and know when it is good enough to judge | Photo Mechanic (embedded JPEG); FastRawViewer (real raw) | A 2048 px cull preview made once at ingest; prefetch the whole stack plus the next landing frame; commit keys inert until decision quality is on screen. Solves the small-Sony-preview problem | Part: look-ahead is linear, 6 slots; no gate **[spd][cull]** |
| 2 | **One key settles a burst**: keep this and my picks, reject the undecided rest, next | Nobody cleanly; Narrative and BurstPick are nearest | Return as in the tutorial; one undo unit that also restores position; toast with counts and Undo | None **[cull]** |
| 3 | **Bursts found correctly by themselves** | Lightroom (time or likeness); ACDSee (GPS, time, likeness, mixed) | Use the camera's own evidence first: burst IDs and sequence numbers (Sony, Nikon, Fujifilm, Panasonic, iPhone record some), sub-second time, body serial, drive mode; then likeness. Hand merges and splits survive re-analysis | Part: whole seconds, no serial, no maker-note burst tags found by grep **[code]** |
| 4 | **Stays instant at 1M+** | Photo Mechanic Plus (withdrawn); IMatch on Windows | Columnar in-memory index, bitmaps, worker-side queries, paged history; publish the benchmark | Part: O(n) work per key **[qry][cat]** |
| 5 | **Backlog mode** for years never culled | **Nobody found** | Queue ordered by value (bytes reclaimed per decision, or by year, or confidence); sittings of 10 minutes; hours left and GB recovered; resumes for months | None |
| 6 | **Review board**: many bursts per page, proposed keeper outlined, fix only the wrong ones | Nobody found; BurstPick's one-frame-per-burst grid is a start | 12 to 20 bursts per page, keyboard cursor, page commit as one undo. A page can be committed only after every row was on screen; bursts "too close to call" are never pre-filled | None |
| 7 | **An honest recommendation with its reason** | Narrative (relative ranking); BurstPick (named weights) | ✦ only above a measured noise floor; "too close to call"; "no read yet"; one-line reason with numbers. Test on labelled real bursts and publish the hit rate | None: always names a best **[cull]** |
| 8 | **Zoom that follows the subject** across a burst | BurstPick (stays on the eye); Lightroom 16 (AF overlay) | Lock by subject track: eye, then head, AF point, then image registration. Same eye, same screen position, every frame. Key to freeze to plain pixel lock | Part: fixed pan; AF for two Sony bodies **[code]** |
| 9 | **Disposal that cannot surprise you** | Nobody; Adobe's 15.4 shows the risk | One ceremony: exact manifest, thumbnails, bytes, backup status, last-photo-of-a-person warning; Trash or quarantine folder; journaled undo across sessions; tentative rejects excluded and counted | Part: no desktop UI to delete originals **[imp]** |
| 10 | **Browse first, index later, never move my files** | ACDSee, FastRawViewer, Photo Mechanic | Point at a drive and cull within a second; header-only first pass, full hashing later, per-drive pacing | Part: reads all bytes first **[imp]** |
| 11 | **Unplugged drives are normal** | Photo Mechanic Plus (withdrawn); NeoFinder; Lightroom smart previews | Volume identity, last seen, "on drive Silver 4"; full cull from stored previews; queued sidecar writes and disposals run on reconnect | Part: path strings only **[imp]** |
| 12 | **Reads for animals, sport and faceless frames** | Tack, BurstPick, SuperPicky, Kestrel | Subject-first ladder: animal eye, head, body, AF point, salient region. Label which rung was used. Never score the background | None |

### Tier 2: what makes people switch (13 to 26)

| # | Affordance | Best today | How we beat it | State |
|---|---|---|---|---|
| 13 | **Per-face report cards** | Narrative Close-Ups; Lightroom Faces panel | Eyes, expression, focus, facing, light; kiss is not a blink; same person in the same slot across the burst, so you compare a face down the frames; worst-face dot on every rail thumb | None: boxes and names only **[cull]** |
| 14 | **Exact resume and complete accounting** | Narrative's triple counter | Resume the exact frame; end summary of picked, rejected, undecided, skipped, **never viewed**, hidden; each a one-key mini-run | None |
| 15 | **Tentative stays tentative** | Aftershoot's assisted mode; review-first keyword plug-ins | Provenance on every value: who, which model, version, when. Inert in counts, export, XMP and disposal until confirmed | None: machine writes real flags **[code]** |
| 16 | **Compare N frames with locked zoom** | Aftershoot (16 up); Narrative (12, or faces in 6) | 2 to 16 up, all sharp at 100 %, all subject-aligned; knock-out until one remains; `,` / `.` for A or B | Part: 2-up zoom; Survey of 48 at Fit only **[cull]** |
| 17 | **RAW+JPEG is one photo** | Photo Mechanic, PhotoPrism | Pair at import, one decision, one stop; sidecar collision handled; choose which file leads | None **[imp]** |
| 18 | **Search that composes everything** | IMatch and Lightroom rules; Excire for text | One token bar: metadata, decisions, burst facts (`burst:>10 undecided`), people, place, drive, reads; OR, NOT, ranges; mistyped fields flagged; counts as you type; unscored always counted | Part: AND only **[qry]** |
| 19 | **Duplicates across the whole archive** | Peakto (many sources); Lightroom (exact only) | Tiers: same bytes, same shot re-saved, same moment. Show copies per drive and say whether a copy is a *backup* or a *mess*. Never auto-reject | Part: content hash; Find Similar for one photo |
| 20 | **Integrity you can prove** | **Nobody mainstream found** | Checksum at ingest, slow re-verification per drive, copies counted per photo, `copies:<2` as a search, alarm on silent change, restore from the good copy | None beyond a hash **[imp]** |
| 21 | **People at archive scale** | Excire; Immich; digiKam | Suggest in batches, confirm by keyboard, merge and split safely, corrections never undone by re-clustering; 3M+ faces responsive | Part: detection, naming and suggestions exist |
| 22 | **Verified two-place ingest** | Photo Mechanic | Read-back verification, dedupe against the *archive* not the card, history in the catalog, resumable, persisted report, cull while copying | Part: verified copy, one backup; report not kept **[imp]** |
| 23 | **True raw exposure truth** | FastRawViewer | Per-channel sensor clipping and recoverable headroom in the reads panel and as a search term; high-key and silhouettes not called faults | Part: clipping measured on a 512 px decode **[cull]** |
| 24 | **Decisions that travel** | Photo Mechanic; Lightroom since 13.2 | Standard rating and label fields, Adobe's pick field, merge never replace, show a field-by-field conflict view, batched background writes | Part: a reject travels as `xmp:Rating=-1`, but a **pick is written only as the private `lc:flag`** (`docs/xmp-interop.md:36`); no code mentions Adobe's `xmpDM` namespace **[code]**. Auto-write is per photo |
| 25 | **Bursts are the same object everywhere** | Nobody; Lightroom's folder/collection split is a standing complaint | One global stop model used by grid, search, albums, map, people, export; collapse is view state, not library data | Part: two unrelated groupings **[qry]** |
| 26 | **Keyboard only, one hand, remappable** | Photo Mechanic, FastRawViewer | Full H/J/K/L and arrows; `?` map for the current mode; no hover-only facts; no dead keys on singles | Part: most bare keys already taken **[cull]** |

### Tier 3: what makes them stay (27 to 40)

| # | Affordance | Best today | How we beat it | State |
|---|---|---|---|---|
| 27 | **Scenes above bursts**: day, event, scene, burst | Narrative (scenes); phone galleries (days) | Several bursts of one bird on one branch are one scene; "keep best 3 of this scene" | None |
| 28 | **Time navigation at 1M** | Immich, phone galleries | Year-to-minute density strip showing undecided, not only volume; scrubbing never blanks | Part: `library.dateHistogram`; grid imprecise past about 200k photos **[qry, est]** |
| 29 | **Play the burst** | Nobody found as a culling feature | Hold a key to play at capture speed, registered on the subject; stop on the frame; great for wing and ball timing | None |
| 30 | **Same moment, different pose** | SuperPicky (flight pose) | Cluster a long burst by pose and offer one sharp frame per pose, because sharpest is not best | None |
| 31 | **Find by description, locally** | Excire, Peakto, Immich | Combine with tokens; show the cutoff and let the user move it; say "weak matches below" | None **[code]** |
| 32 | **Storage ledger and gentle reclaim** | Lightroom's compact DNG | Bytes by year, camera, burst rejects; choices per batch: keep, compress, move to cold drive, delete; preview the saving; originals verified first | None |
| 33 | **Files that move are still known** | digiKam (hash-aware); Lightroom relink | Hash plus size plus time; follows renames without re-analysis; unplugged is never "missing" | Part: strong relinking **[imp]** |
| 34 | **Background work you can see and trust** | Immich's job page | One queue: what, how far, how long, pause, "do this folder first"; yields to the user; survives restart; full off switch | Part: `activity.list`, focus scan as template |
| 35 | **NAS that feels local** | Nobody well | Previews and catalog local; per-volume reader limits; sequential reads on spinning disks; never block the UI on a dead share | Part **[imp]** |
| 36 | **Learns my taste** | Aftershoot (style); Narrative (strictness) | Learn from pairwise choices already made in commits, on device; show "agreed with you 87 % of last 500 bursts"; resettable; affects marks only | None |
| 37 | **Clocks put right** | Photo Mechanic, Lightroom (manual) | Detect two bodies drifting from matching scenes; propose an offset; preview the interleaved order | Part: `photo.setCaptureTime` |
| 38 | **Come in and leave freely** | LightCraft already imports Lightroom catalogs | Dry-run report; bring stacks, flags, collections, faces; read Photo Mechanic IPTC in place; export everything | Has/Part |
| 39 | **Library backup that scales** | Lightroom prompts, but slowly | Rolling, incremental, verified snapshots to another drive; tested restore | None on desktop **[imp]** |
| 40 | **Automation and a second seat** | IMatch scripting; Immich API; small remote-cull apps for tablets | Every cull action is a command (CLI, MCP). Agents may only write tentative marks. A tablet page for couch culling can follow on the same commands | Has/Part: commands and MCP exist; no remote UI |

Just below the line: caption tools with rosters (Photo Mechanic's code replacement; none found here by grep **[code]**), keyword vocabularies that limit AI to words already in use, in-camera rating import, contact-sheet delivery, video.

**Already strong in LightCraft, so do not rebuild:** raw development, maps, track logs, offline place names, smart albums, keyword lists with synonyms, verified copy and put-back, relinking, Lightroom catalog import, command registry with MCP. An editor behind the culler is something no dedicated culler offers.

## 9. Do not copy

1. Rank-ordered walking (Narrative). Capture order is the owner's validated rule.
2. "The AI picked your keepers" as a default (Aftershoot automated).
3. Filters that drop unscored photos silently (Narrative focus range).
4. A destructive command whose target changes with the view (Lightroom 15.4).
5. One global sensitivity slider applied to birds, weddings and night streets alike. Judge *within* the burst.
6. Ignoring a test that could not run. Say "eye not visible" instead.
7. Stacks that depend on the folder.
8. Multi-master sync between devices (Mylio's complaints).
9. AF point as proof of focus. It is where to look, not a verdict.

## 10. Recommendations

1. **Position:** *cull a lifetime, not just a shoot.* The heir to Photo Mechanic Plus, with an editor attached.
2. **Order of work:** 4 and 25 (index and one stop model) → 1 → 2, 3, 14 → 9 and 15 → 7, 8, 12 → 5 and 6 → 13, 16. Beautiful reads on a slow or unsafe base would repeat Lightroom's reviews.
3. **Fix before anything ships:** stop `photo.analyze` writing real picks and rejects; make stack operations incremental; lift the 1,000,000-entry walk limit; read and write Adobe's pick field, so picks survive a move in or out (the bug report calls it XMP:Pick; from memory it is `xmpDM:pick`. Confirm with exiftool on a Lightroom-written file first).
4. **Build a labelled burst set from the owner's own archive** (200+ bursts: birds, people, sport, static) early. Every competitor's accuracy figure is self-reported; ours should be measured and used to set the "too close to call" threshold.
5. **Settle with the owner:** the review board (6) commits many bursts in one gesture. The tutorial requires each kept frame to be rendered at decision quality before commit, so a small-tile board stretches that contract. My suggestion: the board records *tentative* decisions, or commits only bursts whose kept frame was opened or clearly separated. This needs the owner's decision.
6. **Validate on real data:** burst share, burst length, camera bodies and bytes per year. Sections 6 and 7 rest on assumptions until then.

Licensing: digiKam and RapidCulling are copyleft; do not open their source. RawSuite Pick and BestOfBurst are described in search results as MIT-licensed Rust; check the licence files before reading either. Several bird-species models are non-commercial.

## 11. Gaps in this research

- No page was opened, so tone, dates and small print may be off. Prices and tiers especially should be re-checked.
- No Reddit threads surfaced for any product.
- Not established: Photo Mechanic's own compare limits; whether Lightroom 16 zooms to the AF point (one guide says yes); whether 15.4's delete logic was repaired or only disabled; IMatch's offline-volume and event features; which Sony A1 II, Canon R5 II or Nikon bodies write usable burst IDs; how pre-capture frames are marked.
- No independent accuracy benchmark exists for any culling AI that I could find.

## 12. Sources (seen as search excerpts, not opened)

Photo Mechanic: home.camerabits.com/photo-mechanic-plus-is-no-longer-available-for-purchase/ · home.camerabits.com/photo-mechanic-update-with-new-custom-keyboard-shortcuts-avif-support-and-more/ · home.camerabits.com/photo-mechanic-6-on-mac-its-time-to-plan-ahead/ · forums.camerabits.com topics 13855, 13657, 12250, 13859, 11396, 12991, 13885, 14518 · picturestoryteller.com/2025/09/24/proud-of-failing-again/ · picturestoryteller.com/2026/09/08/photo-mechanic-plus-is-gone-heres-what-im-using-instead/ · fstoppers.com/software/photo-mechanic-plus-lightroom-killer-depth-review-part-2-image-catalog-544151 · insider.kelbyone.com/review-photo-mechanic-plus/ · filterpixel.com/blog/photo-mechanic-pricing · galleryid.ai/blog/galleryid-desktop/what-to-use-after-photo-mechanic-plus · parergon.io/photo-mechanic-plus-alternative/

Lightroom Classic: community.adobe.com/questions-675/p-assisted-culling-feedback-thread-lrc-1627467 · community.adobe.com/questions-675/early-access-assisted-culling-lrclassic-983825 · community.adobe.com/questions-680/early-access-assisted-culling-lightroom-ecosystem-desktop-908852 · community.adobe.com/feature-requests-681/p-ai-assisted-wildlife-burst-culling-in-lightroom-1628270 · community.adobe.com/bug-reports-674/p-delete-rejected-photos-in-duplicates-view-deletes-all-copies-1628661 · lightroomqueen.com/community/threads/lrc-15-4-download-not-available-due-to-bug-in-duplicate-detection.54960/ · tidbits.com/watchlist/lightroom-classic-15-4-1/ · photoworkout.com/lightroom-classic-15-4-update/ · helpx.adobe.com/lightroom-classic/desktop/organize-photos-in-lightroom-classic/find-and-manage-duplicate-photos.html · helpx.adobe.com/lightroom-classic/desktop/viewing-photos/view-focus-points-in-photos.html · newsshooter.com/2026/11/10/ (16.0) · community.adobe.com/feature-requests-676/p-stacking-in-folders-and-collections-should-be-global-666404 · asktimgrey.com/2026/10/26/stacks-lost-in-collection/ · community.adobe.com/t5/lightroom-classic-bugs/p-performance-slow-on-large-catalog-540k-images-crash-9690382/td-p/14868732 · community.adobe.com/questions-675/lightroom-catalog-backup-975333 · community.adobe.com/bug-reports-674/p-lightroom-classic-repeatedly-detects-metadata-conflicts-and-writes-xmp-changes-when-no-edits-were-made-1635848 · excire.com/en/lightroom-classic-ai-culling-vs-excire-search-plugin/ (rival's own test)

Narrative, Aftershoot, FastRawViewer, Capture One: narrative.so/changelog · narrative.so/library/best-culling-software-for-sports-photos · shotkit.com/narrative-select-review/ · getkepla.com/blog/narrative-select-review (rival) · filterpixel.com/blog/narrative-select-pricing (rival) · support.aftershoot.com/en/articles/9189985-using-grid-loupe-and-survey-mode-views · aftershoot.com/culling-faq/ · softorbits.net/how-to/aftershoot-review.html (rival) · filterpixel.com/blog/aftershoot-review-2026-features-pricing (rival) · fastrawviewer.com/usermanual17/exposure · fastrawviewer.com/node/826 · softorbits.net/how-to/fastrawviewer-review.html (rival) · support.captureone.com/hc/en-us/articles/35747427882653-Capture-One-16-8-release-notes · camerajabber.com (16.8.6) · flashview.net/en/fastest-image-viewer-windows (rival's own test)

Archives and others: aiarty.com/knowledge-base/excire-foto-review-dam.htm · promptquorum.com/power-local-llm/excire-foto-review · digitalcameraworld.com/tech/software/excire-foto-2025-review · sciencebase.com/science-blog/review-excire-foto.html · petapixel.com/2026/01/14/peakto-2-6-tracks-down-all-your-duplicate-photos-no-matter-where-they-are/ · community.mylio.com/posts/34837312 · picajet.com/articles/platforms/mylio/ · digikam.org/news/2026-03-08-9.0.0_release_announcement/ · docs.digikam.org/en/setup_application/miscs_settings.html · capterra.com/p/126559/IMatch/reviews/ · photools.com/community/index.php?topic=11510.0 · acdsee.com/en/photo-studio/whats-new/ · ricksreviews.org/blog/2026/12/01/dxo-photolab-10-review-no-subscription-also-no-bueno/ · immich.app/blog/2026-november-recap · github.com/immich-app/immich issues 32179, 32463, 33899, 23131 and discussions 2479, 32739 · majorfi.github.io/immich-stack/troubleshooting/

Bursts, wildlife, archives: burstpick.com/wildlife-culling-workflow/ · bcgforums.com threads 20120, 35196, 54652, 57227 · birdforum.net/threads/ai-for-bird-photo-culling.483067/ · wildlifecull.com (Tack) · github.com/thblue/SuperPicky · dove.vision (Kestrel) · github.com/pch/rawmakase/pull/741 (which maker-note burst fields exist) · dpreview.com/forums/threads/do-you-clean-out-purge-your-photo-library.4790423/ · fredmiranda.com/forum/topic/1889794/ · mark-heath.com/lossy-dng-vs-lossless-raw/ · github.com/topics/photo-culling
