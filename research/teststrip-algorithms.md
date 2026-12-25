# Teststrip algorithms: port reference for the Rust photo manager

Source: `prime-radiant-inc/teststrip` (Swift/SwiftUI, macOS, 58,455 lines, 1,983 commits, 323 of them fix/perf/revert).
Path shorthand: `Core/` = `Sources/TeststripCore/`, `App/` = `Sources/TeststripApp/`, `docs/` = `teststrip/docs/`.

Evidence labels:
- no label: I opened the code or document and it says this.
- **[reading]**: a defect or consequence I derived from the code. I did not run it, and found no test or commit confirming it.
- **[doc]**: a number or claim from a project document that I did not re-measure.
- **[not read]**: listed in section 20.

Guidance labels: **PORT** (keep the behaviour), **CHANGE** (keep the idea, fix the stated flaw), **DROP**.
Nothing was built or run for this report.

---

## 0. Decision table

| Subsystem | Verdict | Main reason |
|---|---|---|
| Burst stacking | CHANGE | Linear and simple, but order-dependent chain, no length cap, no camera identity, whole-second capture times |
| Composite read, tie logic, rationale honesty | PORT structure, CHANGE ranking | Ranking and tie detection use two different scores |
| "Focus" metric | DROP | It is the contrast of a 16x16 thumbnail |
| Verdict bands, likelyPick/likelyIssue | PORT shape, recalibrate values | Thresholds are percentiles of the dropped metric on 115 frames |
| Face report card (worst signal wins) | PORT | Best-measured part of the project |
| AI ghost labels | PORT | "Derive, don't store" model is sound; one confirm bug to avoid (6.4) |
| Autopilot planner | CHANGE | Ignores ties, always says "Sharpest" |
| Cull stops, armed commit, prefetch, completion | PORT | This is the validated UX contract |
| RAW+JPEG bonding | PORT | Watch every count surface |
| Preview pyramid with shared physical files | PORT idea | One render lane is too slow for 1M |
| Availability, reconnect | CHANGE | Reconnect stats every file inside one write transaction |
| Reject relocation with manifest | CHANGE | Manifest row is written after the file has already moved |
| Search grammar with token round trip | PORT, extend | AND only, no OR/NOT/ranges |
| People | PORT rules, replace clustering | O(n*k) greedy, 2,000-face cap, names lost on re-scan |
| Work sessions, queue, watchdog | PORT, raise lanes | One lane per kind |
| SQLite JSON-column catalog | DROP | Sorts and filters go through `json_extract` |

---

## 1. Burst stacking

`Core/Search/AssetStackBuilder.swift` (131 lines).

```
struct AssetStack { assetIDs: [AssetID]; rationale: String? }                      // :3
AssetStackBuilder(maximumCaptureGap: TimeInterval = 2,
                  maximumVisualSimilarityDistance: Double = 0.05)                  // :13-26
func stacks(from: [Asset],
            visualSimilarityVectorsByAssetID: [AssetID:[Double]] = [:]) -> [AssetStack]  // :28
```

```
current = []; rationale = nil
for asset in assets (IN THE ORDER GIVEN):
    prev = last(current)
    reason = joinReason(prev, asset)
    if reason: push asset; rationale = rationale ?? reason      // first reason wins
    else: emit(current, rationale if len > 1 else nil); start new with asset
emit last                                                       // singletons ARE emitted

joinReason(a, b):
    if a.capturedAt and b.capturedAt and parentFolder(a) == parentFolder(b)   // standardized path
       and |b.t - a.t| <= maximumCaptureGap:
           "Same folder, captured within {round(gap)}s"
    else if vectors exist, same non-zero length, L2(va, vb) <= 0.05:
           "Visual similarity distance %.3f <= %.3f"
    else none
```

App wiring: `AppModel.stackBuilder()` (`App/AppModel.swift:14432`) uses the preference `AppModel.burstIntervalSeconds` (:2734, key :2739). Similarity vectors are the highest-confidence `.visualSimilarity` signal, batch-fetched (:14445); the earlier N+1 fetch blocked the main thread for tens of seconds.

Flaws to fix, all **[reading]**:
1. Compares with the previous frame only, so a chain of 1.9 s gaps never ends. No cap on frames or duration.
2. Depends on input order. Sort by rating or filename changes the stacks.
3. No camera serial or body check. Two bodies shooting together in one folder merge into one stack.
4. Capture time has whole-second precision: `Core/Decode/ImageIODecodeProvider.swift:215` ignores `SubSecTimeOriginal` and `OffsetTime`, so order inside a second is import/file order.
5. Autopilot passes `[:]` for vectors (`AutopilotProposalPlanner.swift:35`, `AppModel.swift:11177`), so autopilot stacks can differ from the rail's stacks.
6. I found no calibration for the 0.05 visual threshold. It appears only as a default.

Rust design:
```
key      = (camera_serial or make+model, folder or import batch)
order    = (capture_time_with_subsec, file_number, path)       // independent of UI sort
join if  gap <= G   (G default 2s, user preference)
     and total duration <= Dmax and frames <= Nmax             // split at the largest gap
     prefer camera drive-mode / burst-id tags when present
similarity only as a second pass: may join neighbours across a longer gap, never alone join
     different cameras; may propose a split inside a long run
persist stack_id in the catalog; rail, navigation, commit and autopilot all read that one partition
```
Tests to mirror: `Tests/TeststripCoreTests/AssetStackBuilderTests.swift` (gap grouping; folder and large-gap splits; undated singletons; near vectors). Add: interleaved bodies, sub-second order, long chain, sort independence.

---

## 2. Quality score, ranking, tie

### 2.1 Component table (`Core/Evaluation/CullingQualityScore.swift:9-30`)
Only `.score` values rank. Score and confidence are clamped to 0..1. `weight = confidence * W`.

| Kind | Score | W | Confidence emitted | Effective weight |
|---|---|---|---|---|
| focus | s | 100 | 1.0 | 100 |
| eyesOpen | s | 90 | 0.7 | 63 |
| faceQuality | s | 80 | max face quality | varies |
| eyeSharpness | s | 70 | 0.6 | 42 |
| motionBlur | **1 - s** | 60 | 0.7 | 42 |
| aesthetics | s | 50 | 0.55 | 27.5 |
| framing | s | 45 | 0.6 | 27 |
| anything else | nil | | | |

Because motionBlur is computed as `1 - focus` and aesthetics contains `0.35 * focus`, on a photo without faces the thumbnail-contrast number carries (100 + 42 + 9.6) / 196.5 = **77%** of the composite. (My arithmetic from the constants.)

### 2.2 Two different totals
```
bestComponentByKind(signals): per kind keep the component with max score*weight     // App/LibraryGridView.swift:7089

qualityScore(signals)          = SUM over kinds of max(score*weight); nil if none     // CullingQualityScore.swift:35
normalizedQualityRead(signals) = ( SUM(score*weight) / SUM(weight), kindCount )       // LibraryGridView.swift:7103
                                 nil if SUM(weight) == 0
```

```
rankedCandidates(stack)  = frames with a qualityScore, sorted by RAW SUM desc,
                           then frameLabel as a STRING ascending                      // :7057-7073
tooCloseToCallMargin     = 0.03                                                       // :7115
tiedLeaderIDs(stack)     = frames whose NORMALIZED read is within 0.03 of the top;
                           nil if fewer than 2; capture order                         // :7117-7134
landingAssetID(stack)    = first tied leader, else top ranked, else nil               // :7145
                           (caller falls back to frame 1; preference
                            cullLandOnRecommendedFrame gates it, AppModel.swift:8359)
```

Flaws:
- **Ranking uses the raw sum, ties use the normalized read.** A frame with more scored kinds has a larger raw sum, so the top-ranked frame can be outside the tie set, or the "clear winner" can be a frame with a lower normalized read. The comment at :7121 admits the raw sum is "kind-count-dependent". **[reading]** for the visible effect.
- String tie-break puts "10" before "2". **[reading]**
- The comment at :7111-7114 calls 0.03 "an initial floor chosen below the composite read's frame-to-frame repeatability; revisit with corpus data". It was never revisited in what I read. If the margin really is below repeatability, some declared winners are noise.

Rust: one function returns `{read, kinds, coverage}`. Rank by `read`. Compare only over kinds that both frames have. Declare a tie when the gap is below the measured noise of the metric on near-identical frames. Break remaining ties by integer capture index.

### 2.3 Rationale text (honesty rules, PORT)
- `rationalePhrases` (:7156): "sharpest" only if at least 2 frames have a focus score and the winner is **strictly** greatest; "eyes open" only if eyesOpen >= 1.0.
- `comparativeQualifiers` (:7199): only if the leader's own focus exceeds the runner-up's. "{round((a-b)/b*100)}% sharper" if runner-up focus >= 0.1 (`minimumRunnerUpFocusForPercentageDelta` :7192), else plain "sharper". Then "eyes open" if >= 1.0.
- The recommended frame can win on a signal other than focus, so the text must never claim sharpness by default.

### 2.4 Compare and rail surfaces
Compare (`App/LibraryGridView.swift` about :5918-6270):
- `contenderCount = 3` (:5918), widened so that no tied leader is dropped.
- Clear winner: "Frame X edges it[ — qualifiers]". Tie: "Too close to call[ — frame X: qualifiers]".
- Under a tie, the recommendation, BEST mark and top-signal highlight are suppressed at the source. Rank badges are "#n"; tied leaders share a number.
- Flaw badges (:6267): "EYES CLOSED" only when eyesOpen <= 0.0; "SOFT" when focus <= 0.4 (`softFocusBadgeThreshold` :6243). Red is reserved for destructive state, so flaws use a separate tone.
- `eyeSharpnessSharpThreshold = 0.33` (:6574), `faceQualityStrongThreshold = 0.45` (:6580).
- Auto-populate: recommended and tied leaders first, cap 8.

Rail (`CullingStackRailPresentation`, about :6750-7005): banner "too close to call — 2·5"; "Stack N of M", "Frame i of n", "Standalone". Actions:
- "Keep frame i · cut n-1" (always).
- "Keep top 2" (stack > 2 and at least 2 ranked; allowed under a tie because it names a quantity).
- Keep recommended (suppressed on a tie; help "Keep frame X — sharpest, eyes open.").
- "Keep all n".

Labels: `App/CullStackLabelPresentation.swift` builds machine-fact names such as "IMG_0412–0417 · 6 · 14:02" (common prefix plus trailing digits, else "first…last"). `App/CullRunStripPresentation.swift`: one stop per stack including singles, window of 12 centred on the current stop; a stop is done when all frames have a **confirmed** flag.

---

## 3. Verdict and reads card

`App/CullingAssistPresentation.swift:14-37`
```
read = normalizedQualityRead(signals)
if read is nil or read.kindCount < 2: no verdict
if read >= 0.7: "Keep"
if read <= 0.5: "Toss"
otherwise: say nothing                          // middle band is silent on purpose
```
Comment :10-13: 0.7 picks about the top quarter and 0.5 the bottom quarter of the study corpus. The percentage was removed from the text (5b93e8ef).

`App/CullReadsCardPresentation.swift:30-115`: order focus, motionBlur, framing, aesthetics, eyesOpen, faceQuality, eyeSharpness, labelled Focus / Motion / Framing / Looks / Eyes / Face / Eye sharp. 0 kinds: "No read yet". 1 kind: "early read — 1 signal", and only if a visible row exists (5c4998be: a face-only signal once produced a caveat above an empty list). Missing kinds are absent, never drawn as zero.

`App/InspectorView.swift:169` `SignalVerdict.text`: bands >= 0.66 / >= 0.4 / below. Sharp | Slightly soft | Soft; Sharp eyes | Soft eyes | Blurred eyes; Motion blur | Slight motion | Steady; Strong | Decent | Weak; Well framed | OK framing | Loose framing; Clear face | Soft face | Poor face; Distinct | Similar | Near-duplicate. Exposure < 0.38 Dark, > 0.66 Bright, else Well exposed. eyesOpen >= 0.6 Eyes open; smile >= 0.6 Smiling.
Note: this uses 0.6 for eyes open while flaw badges and queues use exactly 0.0, so a 0.5 read shows "Eyes closed" in the inspector and no badge in Compare. **[reading]**

---

## 4. Evaluation providers

### 4.1 Contract
```
EvaluationKind  = focus motionBlur exposure aesthetics framing object faceCount faceQuality ocrText
                  colorPalette novelty visualSimilarity smile eyesOpen eyeSharpness
EvaluationValue = score | label | labels | text | count | vector
EvaluationSignal{ assetID, kind, value, confidence, provenance }
ProviderProvenance{ provider, model, version, settingsHash }
EvaluationProvider{ name; evaluate(assetID, previewURL) throws -> [EvaluationSignal] }
```
PORT the provenance tuple. Changing a scale bumps `version`. `recordEvaluationSignal` (`Core/Catalog/CatalogRepository.swift:3229`) upserts, then deletes older versions of the same (asset, kind, provider). Queries also exclude superseded rows through `currentScaleSignalSQL` (:3221), because raw-scale rows would all look like defects.

### 4.2 Local image metrics (`Core/Evaluation/LocalImageMetricsEvaluationProvider.swift`, `PreviewPixelMetrics.swift`)
```
pixels   = whole preview drawn into 16x16 RGBA
luma     = .2126 R + .7152 G + .0722 B
focus    = clamp( mean(|luma - right|, |luma - below|) / 0.15 )     // focusCalibrationCeiling, PreviewPixelMetrics.swift:35
motion   = 1 - focus
exposure = luma(mean colour)
framing  = 1 - min distance(centroid of |luma - mean|, 4 thirds points) / 0.5   ; 0.5 if total weight <= 0.0001
balanced = 1 - min(|exposure - .5| * 2, 1)
aesthetics = .35 focus + .25 balanced + .20 (maxRGB - minRGB) + .20 framing
```
**DROP the metric.** 16x16 samples cannot see focus; they measure scene contrast. A burst winner chosen this way is close to arbitrary among similar frames. Replacement: sharpness on a preview of at least 1600 px (or the embedded full-size JPEG), multi-scale, noise-normalized, measured at the subject (AF point from maker notes, else face and eye boxes, else the best tiles), compared **within the burst** on aligned regions. Motion blur must be its own measurement (directional gradient energy), otherwise leave it out.

### 4.3 Faces, eyes
- "core-image-faces" v2 (`FaceExpressionEvaluationProvider.swift`): eyesOpen = share of faces with both eyes open; smile = share smiling (never ranked); eyeSharpness = min over faces of (max over the two eyes of focusScore on a square crop with side .25 x face width, skipped under 8 px). No faces means no signals.
- "apple-vision" v1 (`AppleVisionEvaluationProvider.swift`): faceCount, mean face capture quality, OCR, object labels, feature print (revision pinned to 2). Label filter must be precision-based: keeping every label above 0 gave 100+ noise labels per photo and 1,684 keyword proposals for 4 frames (7d37d57d).
- Four or more concurrent CIDetector calls deadlocked (5b44634d), so detection goes through a gate. General rule: put a bounded pool in front of any detector.
- Apple Vision and CoreImage do not exist on Linux or Windows. LightCraft's `crates/faces` (YuNet) gives box, score and 5 landmarks; it does not give blink, smile, yaw/pitch or capture quality. Those need new pure-Rust or ONNX-type models with an allowed licence.

### 4.4 Auto-rotation ("orientation")
Face roll first (-roll), else horizon. Quantize to 90/180/270 with a tolerance of 25 degrees. Stored as `technicalMetadata.rotation`, applied on load, written to the sidecar as `ts:Rotation`. Face boxes and overlays must rotate with it (354dd084).

### 4.5 Optional model endpoint
`LocalHTTPModelProvider`: OpenAI-compatible chat, base64 image, 30 s timeout, 3 attempts, retry on 408/429/5xx/transport, parse from the first `{` to the last `}`. External calls must time out well below the worker watchdog (6736a714).

---

## 5. Face report card (PORT, best-measured part)

`Core/Evaluation/FaceReport.swift:22-72`, `FaceOrientation.swift:27-105`. Plan: `docs/superpowers/plans/2026-08-01-per-face-report-cards-final.md:30-49`.
```
grade(eyesOpen, sharpness?, light?, facing?, prominence):
    measured = [eyesOpen ? 1 : 0] + present(sharpness, light, facing)
    worst = min(measured)                               // never average; unmeasured = absent, not zero
    if worst < 0.33: prominence >= 0.021 ? RED : YELLOW // bystanders never turn a frame red
    if worst < 0.42: YELLOW
    else GREEN
facing = clamp(1 - max(|yaw|, |pitch|) / 86deg); nil if both unmeasured
light  = balancedExposure(face crop)
prominence = face area / frame area
match detector boxes to orientation boxes: greedy by IoU desc, floor 0.14, one-to-one
frame dot = worst prominent grade; no dot when unknown or no faces
```

| Constant | Value | How it was measured **[doc]** |
|---|---|---|
| prominenceFloor | 0.021 | sqrt(0.15929 x 0.00286), midpoint of smallest subject and largest bystander |
| redSignalCeiling | 0.33 | best catch rate on blur and +/-3 EV derivatives (19/21) without flagging a clean portrait (clean floor 0.4253) |
| greenSignalFloor | 0.42 | lowest per-signal p10 over 11 clean portraits |
| facing zero | 86 deg | keeps yaw -56.95 deg at or above the red ceiling |
| minimumBoxOverlap | 0.14 | 0.8 x worst correct match, 0.1809, floored (plan line 41); the code comment cites 0.228 from an earlier probe |

Lessons **[doc]**: reasoned constants graded 11 clean portraits 1 green / 9 yellow / 1 red; measured constants gave 9 green / 0 red. All remaining errors under-alarm. Area alone cannot separate a small distant subject from a bystander. A gradient metric can score heavy blur above a sharp low-texture face. Grades flap across preview sizes, so nothing is graded below 1600 px (`FaceReportPreviewFloor`). The sweep does the current frame first, then rail order, and cancels on stack change. "Absence means nothing known, never known good."

---

## 6. AI labels, ghosts, autopilot

### 6.1 Provenance model (PORT)
`Core/Domain/Metadata.swift` `AssetMetadata`: rating 0-5, colorLabel, flag (pick/reject), keywords, caption, creator, copyright, plus `aiUnconfirmedKeywords: Set` and `aiUnconfirmedFields: Set<flag|caption|rating|keyword>`.
Spec: `docs/superpowers/specs/2026-07-14-machine-label-provenance.md`.
1. AI labels apply to the catalog at once, marked unconfirmed.
2. They never go to XMP and never drive a destructive or committing action. `confirmedProjection` strips them; SQL uses `confirmedFieldClauseSQL` (`CatalogRepository.swift:3331`).
3. Confirming flips to user origin, then writes the sidecar.
4. Removing records `removed_ai_labels(asset, field, value)`, so re-evaluation cannot bring it back (`AppModel.swift:9401-9428`). "Not <name>" is sticky the same way.
5. A confirmed sidecar value beats an AI proposal (3e6ab371).
6. Provenance sets are encoded sorted and omitted when empty, because the encoded bytes drive the change generation; unsorted sets caused false XMP conflicts (dc945e32).

### 6.2 Ghost state
`AutopilotGhost.kind(in:)`: a ghost exists when `.flag` is in the unconfirmed set. No status table (the old `autopilot_proposals` table was dropped). P, X or U on a ghost replaces it and it is gone for good; U gives neutral. Keyword proposals are ambient and never nag.

### 6.3 Planner (`Core/Autopilot/AutopilotProposalPlanner.swift:32-120`)
```
for stack in timeOnlyStacks where len > 1:
    ranked = frames with qualityScore; if none: skip stack
    sort by raw score desc, then RAW before non-RAW, then id
    pick   winner  "Sharpest frame in its burst of N"
    reject others  "Weaker frame in a burst of N"          // unscored frames get nothing, silently
    confidence = 1 if only one ranked else clamp((win - runnerUp) / win)
keywords: "Detected X", confidence 0.6
```
Flaws: no tie check, so it rejects frames the Compare view calls "too close to call"; says "Sharpest" even if another signal won; a single scored frame gets confidence 1. **[reading]**
Rust: on a tie propose nothing, or keep all tied leaders and reject only the clearly worse frames. Reuse the same rationale function as the rail.

### 6.4 Bug to avoid: Return confirms the AI's pick
`promoteCurrentFrameAndRejectSiblings` protects siblings whose **raw** `metadata.flag == .pick` (`App/AppModel.swift:7307-7313`), not the confirmed projection. `applyCullingStackDecision` then writes them as picks and removes the unconfirmed mark (:7475-7480). So if autopilot ghost-picked frame A and the user presses Return on frame B, A becomes a user-confirmed pick, and the toast says "kept your pick of A". The comment at :7298-7303 predates or ignores the ghost model, and `StackDecisionTests.swift` has only the tentative **reject** case (:773-802). **[reading]** Protect confirmed picks only.

### 6.5 Batch actions and undo
- `runAutopilot` :10780, `commitAutopilotProposals` :11008 (one undo group), dismiss :11054.
- `undoAutopilotRun` :11085 with `revertAutopilotTentativeChange` :11117: per field and per keyword, only where the current value still equals what the run left; other edits survive; re-syncs the sidecar only if the confirmed projection changed; then refreshes counts (d3b358fb). PORT. Snapshot-restore undo lost user edits (d7dd041a).
- Import autopilot fires once, after the import's evaluations finish (:11261).
- `objectKeywordConfidenceFloor = 0.5` (:9392).

---

## 7. Potential picks and likely issues

`CatalogRepository.swift:3507-3596`
```
likelyIssue = EXISTS current-scale signal with
      focus <= 0.4 OR exposure <= 0.12 OR exposure >= 0.88 OR eyesOpen <= 0.0
   OR (faceQuality <= 0.1 AND asset not in dismissed_face_assets AND not in person_assets)

likelyPick  = flag IS NULL
   AND EXISTS (focus >= 0.8 OR aesthetics >= 0.65 OR faceQuality >= 0.45)
   AND NOT EXISTS (focus <= 0.4 OR exposure outside 0.12..0.88 OR eyesOpen <= 0.0)
```
Rules worth keeping: a value can never be both strong and defective; a redundant signal is not counted twice; fractional eye reads rank but never flag; a named or dismissed face suppresses the face-quality complaint.
Note that `flag IS NULL` also excludes frames with a ghost flag, so potential picks shrink after autopilot runs. **[reading]**

### Calibration study **[doc]** (`docs/superpowers/plans/2026-07-06-calibration-study.md`)
- 194 files, 115 unique frames, one photographer, 512 px previews.
- Raw focus ranged .044-.148 (p5/p50/p95 = .066/.095/.128). With thresholds written for 0..1, the result was 100% Toss, 0 potential picks and 194/194 likely issues.
- Fix: rescale by 0.15 and bump the provider version. aesthetics max was .453, so ">= .65" had been unreachable.
- faceQuality p5/p50/p75 = .10/.27/.45. Apple's score is only comparable for the same subject.
- eyesOpen < 1 on 24% of face photos; a 7-photo spot check found 1.0 reliable and lower values noisy. 4 of 56 RAW+JPEG pairs disagreed on eyesOpen.
- Median difference of the composite between a RAW and its JPEG was .003.
- There were **no ground-truth labels**. Thresholds are percentiles of one corpus, not proof that the ranking matches a photographer's choice.
- Conclusions: normalize inside the provider; one threshold per kind; never share a threshold across kinds.

Rust: build the calibration harness first. Use labelled bursts (which frame was kept), report top-1 agreement, tie rate and false-reject rate, and store thresholds as data with a version.

---

## 8. Culling behaviour (validated contract)

UX contract: `docs/design-spikes/2026-07-16-culling-redesign/tutorial.md`. Demands: `user-panel.md:510-644` (a **simulated** panel, not user research).

### 8.1 Keys (`App/AppModel.swift:245-300`)
Left/Right or h/l: stops. Up/Down or k/j: frames in the stack. Return: keep this, reject siblings. Space: skip without deciding. 0-5 rating. 6 red, 7 yellow, 8 green, 9 blue, v purple, - none. p / x / u. a auto-advance. / faces panel. z zoom. Z next face. i EXIF. s scope. g grid. c compare. b A/B. , keep A. . keep B. ? key map.
All bare keys have **one** dispatch owner. Double dispatch wrote flags to two photos per press (3f426d3c, 666dacfc). In egui: consume the event once and test "one press, one command".

### 8.2 Navigation
- Stop = every stack, singles included (`cullingStopSequence` :8064). Arrival lands on the recommended frame through one shared function (:8359, :8370).
- Rail, navigation and commit must use the same scope-filtered partition (c176c491, 4f392b3d, dc67c164).
- If a decision filters the current frame out of scope, the next navigation key snaps back into scope and does nothing else (:7928).
- Auto-advance (:7842): next undecided sibling, wrapping; if none, next stack. `U` only moves forward (8a36b8dc). "Undecided" = no **confirmed** flag.

### 8.3 Return and the armed commit (:7268-7375)
```
onReturn(frame):
    if not in a multi-frame stack: feedback only, no write
    if large preview of frame is not on disk:
        if source unavailable or render attempts exhausted: "Preview unavailable — not committed"; disarm
        else request render at queue FRONT (may throw), THEN armed = frame;
             "Rendering full preview… will keep when ready"
        return
    keep frame + already-picked siblings; reject the rest; one undo group; land on next stack
onPreviewReady(id):
    if armed == id: if still selected and still in a cull view: disarm, onReturn(id) else disarm
any other command: disarm
```
Toast: "Kept X (was ✕) · rejected n · kept your pick of Y · ⌘Z undoes". "(was ✕)" only for a confirmed reject.
**Conflict:** on a standalone frame the code writes nothing ("No stack to promote — P picks this frame", :7377-7385), while the tutorial and panel demand 4 say Return is **pick and advance**. Follow the tutorial.

### 8.4 Prefetch order (`App/CullPrefetchPlanner.swift`)
Current frame; rest of the burst forward; earlier frames backward; landing frames of the next 3 stops; landing frame of the previous stop. Deduplicate. Cancel only the prefetch's own undispatched items (20a72ce1). Prefetch of +/-1 was insufficient **[doc]**.

### 8.5 Completion (`App/CullCompletionPresentation.swift`)
```
counts from confirmed flags; skipped = skipped - decided; undecided excludes skipped; neverViewed = scope - viewed
show only for scope unrated/all and undecided == 0
numbered next steps, stable numbers, zero-count omitted, never renumbered:
  1 undecided  2 skipped  3 never viewed  4 review ✨  5 export (always)  6 move rejects
```
Ghosts already decided by the user are not counted as awaiting (f0729557).

### 8.6 Other contract points **[doc]**
Start card with counts ("211 photos · 63 stacks"), lens with a permanent "Showing 96 of 211 — 115 hidden by lens"; triple counter "47 of 211 · stack 12 of 63 · frame 3 of 17"; capture order always; zoom position locked between frames of a stack; exact resume "Resume run — 62% decided"; bare keys remappable; warn when a rejected frame holds a person with no other photo in the library; burst scrubbing at 5 keys/s without lag.

### 8.7 Zoom (`App/LoupeZoomView.swift`)
Focus is a normalized 0..1 point, offset = (0.5 - focus) x display size, clamped. Full resolution is needed when there is no cache, size is unknown, or the asset is larger than the cached level. Show satisfied / loading / unavailable; never present an upscaled preview as 1:1.

---

## 9. RAW+JPEG bonding

`Core/People/AssetBondPlanner.swift:16-35` `bonds(for:) -> [secondary: primary]`
```
group by (standardized parent folder, lowercase stem)
raws = RAW files sorted by path; if none: no bond
primary = raws[0]; every jpg/jpeg/heic/heif/tif/tiff/png in the group -> secondary of primary
other RAWs stay standalone                          // original RAW bytes are never hidden
```
Column `assets.bonded_to_asset_id`; repository :244-355; one-time backfill keyed `bonded_backfill_v1`; partial index on unbonded paths made folder scans about 10x faster **[doc]**.
Rules: exclude secondaries from every listing **and every count** (missed first: 312ac594, 67169699); metadata lives on the RAW and its sidecar; moves, trash and restore act on both; restore must re-pair because the bond column is lost with the row (b26c3de0); badge "RAW+JPEG"; export uses the RAW.
Gaps **[reading]**: no capture-time check, so a reused stem in one folder bonds unrelated files; edited exports such as `IMG_1.tif` beside `IMG_1.cr3` are treated as camera twins; RAW and JPEG in sibling folders do not pair. Rust: require equal capture time and camera when both are known, and let the user unpair.

---

## 10. Previews

Levels (`Core/Preview/PreviewLevel.swift`): micro 160, grid 512, medium 1600, large 3200, original full.
Physical files (`PreviewCache.physicalFile(for:)`): grid.heic (micro, grid; q .82), large.heic (medium, large; q .40), full.heic (original; q .25). Quality table `PreviewRenderer.swift:59-65`.
- Always render a physical file at the largest level it serves (:67-92), else `.large` is starved at 1600 px (77ad9069). One render completes every level it serves.
- Copy the original once to local temp, keep its extension, render all levels from it: one network read.
- Claim **[doc]**, tested on 5 RAWs of 10-102 MP: HEIC q .25 full-size looks like JPEG q .40 at about 1/5 the size.
- Rust: no HEIC encoder should be assumed. Keep the shared-file idea with JPEG or another allowed codec and measure size and decode time.

Priorities (`PreviewScheduler.swift`): grid distance <= 0 visible, <= 24 nearby, else background; loupe large or original. The spec for blaze-through culling notes that this priority is not consumed by the real queue **[doc]**.

Durable queue keyed (asset, level) with attempt_count: max 3 automatic attempts, recovery batch 40, manual retry bypasses. Attempts reset only on a blocked-to-available transition (`CatalogRepository.swift:2595-2634`). Failures caused by a blocked source must count, and every request path must honour the cap (b706e964, 5ef77c9a, 1c6b3645, 5a4b6397, 1bf4836d: a retry storm fixed five times).
UI publishes coalesce at 0.25 s (`App/AppCatalog.swift:178`). The grid never decodes originals.
Migration flaw **[reading]**: the format change deletes every old preview synchronously while the catalog opens, and its done-flag lives in user defaults, not in the catalog (`App/AppCatalog.swift:115-120`), so a second catalog or a restored one is handled wrongly. Keep a format version per preview row and re-render lazily.
Throughput: one preview lane. For 1M photos use one worker per core minus one, separate lanes per volume, and the embedded JPEG first.

---

## 11. Source availability, identity, reconnect

```
SourceAvailability = online | offline | missing | moved | stale     // blocking = offline, missing, stale
probe: stat fails -> /Volumes/X absent ? offline : missing ; fingerprint differs -> stale ; else online
FileFingerprint.matches: size equal, hashes equal if both present, |mtime diff| <= 0.001 s
ContentHash = SHA256( size as u64 big-endian + first 64 KiB + last 64 KiB ) ; whole file if size <= 128 KiB
```
(`Core/Domain/SourceAvailabilityProbe.swift`, `Core/Support/FileFingerprint.swift`, `Core/Support/ContentHash.swift`)
- I found no writer of `.moved`; only filters offer it. **[reading]**
- 1 ms mtime tolerance is too strict for FAT/exFAT (2 s) and some SMB servers; the hash is only a veto, so an equal hash cannot rescue a shifted mtime. **[reading]** Rust: cheap pass = size + mtime within 2 s; on mismatch compare the partial hash and heal the fingerprint.
- `/Volumes` is macOS-only. Use a volume identity (UUID, or share name) stored per root.

`reconnectSourceRoot(from:to:)` (:2682-2733): select rows under the old root, map the relative path, require a fingerprint match, update path, volume, availability and sidecar path; report scanned / reconnected / missing / mismatch.
Flaw: loads all rows and stats every file **inside one write transaction**, on a network volume. Rust: store root_id + relative path so moving a root is one row; sample-verify, then verify the rest in the background in batches.
`relocateOriginal` (:2740) adopts the destination fingerprint and updates the sidecar path in one transaction (PORT).

---

## 12. Import

`Core/Ingest/IngestService.swift`
```
modes: addInPlace | copyToDestination(flat keeps relative path | capturedDate YYYY/YYYY-MM-DD)
optional second copy: failures are listed per file and never fail the import
preflight: sum(sizes) + 256 MiB free on BOTH volumes            // zero free bytes bricks SQLite (ef780f3c)
path-first skip: known path and same size+mtime -> no hashing, no decoding
persist first 10 assets immediately, then batches of 500
```
Dedup (`isAlreadyInCatalog` :702-736):
```
batch twin with same hash and equal size + middle 64 KiB          -> duplicate
no cataloged asset with this hash                                 -> new
same path                                                          -> duplicate
cataloged file unreachable                                         -> duplicate (trust hash)
same filename and all photo metadata equal                         -> compare middle 64 KiB
else                                                               -> full byte comparison
```
Other rules: fold sidecars in at import, including rotation; an unreadable sidecar becomes a conflict, never an abort; unsynced catalog edits beat an old sidecar; EXIF dates are wall-clock parsed as GMT, mtime fallback uses the local zone (:523-545); scanner gives a 15 s heartbeat and separates video, unrecognized and sidecar files.

Flaws:
- Date folders with a repeated filename (two bodies, or counter rollover) hit "ingest destination already exists" (:583-586) and the file is skipped with an issue; no rename. **[reading]**
- Copies are not verified by hash, and are written straight to the final name. **[reading]**
- The duplicate skip when the cataloged copy is offline tells the user nothing special; the card may then be formatted while the only other copy is unreachable. **[reading]** Report these separately.
Rust: copy to a temporary name, fsync, re-read hash, atomic rename; on collision add "-2"; report copied / verified / duplicate / duplicate-unverified / failed.

---

## 13. XMP sync

Sidecar (`Core/Metadata/XMPSidecarStore.swift:17-124`): default `frame.cr2.xmp`; reads `frame.xmp` when only one catalogable file has that stem, or `photoshop:SidecarForExtension` matches (a0f1ccd7). Fields: xmp:Rating, xmp:Label, dc:subject, dc:description, dc:creator, dc:rights, `ts:Pick`, `ts:Rotation`; reads Rating = -1 as reject. Merge keeps unknown properties. Atomic write. Fingerprint = SHA256 of the file.

Planner (`MetadataSyncPlanner.swift:13-59`):
```
no sidecar:     write if any portable field or rotation set, else upToDate   // browsing never creates files (7b35c739)
never synced:   import
contentChanged = sha != lastSha
localChanged   = contentChanged ? generation != lastGeneration : confirmedProjection != parse(sidecar)
freshened      = mtime > lastSyncedAt
(local, content, fresh): F F F upToDate | T F * write | F T * import | F F T import | T T * conflict
```
Recording a pending write must not advance the last-synced generation; that made edits silently never reach the file (d66acf11). Rescan the whole catalog, mtime first (78c7830d).

---

## 14. Moving rejects, and moving them back

Planner (`Core/Relocation/RejectRelocationPlanner.swift:24-78`): destination = root + path relative to the longest common ancestor; "-2", "-3" suffix on collision, case-insensitive. `claimedNames` holds filenames only, so equal names in different folders get needless suffixes. **[reading]**

Scope (`AppModel.swift:13422`): confirmed rejects in the current scope only; counts of unavailable, already in destination, and rejects **outside** the scope are shown. Preflight carries sidecar count and total bytes; the sheet needs an explicit confirm toggle.

Execution (:13588 move, :13696 trash):
```
save running WorkSession
for each file:
    if abort requested: break
    snapshot row and person links; move sidecar then original (rollback on failure)
    update or delete catalog row; delete previews; WRITE MANIFEST ENTRY; then bonded secondaries
    on error: record issue, continue
```
Move Back (:13814): reverse order; re-insert snapshot and person links; separate permanent (Trash emptied, f374f33f) from temporary failures; keep manifest rows only for temporary ones; re-pair bonds.

Flaws:
- The manifest row is written after the file is moved and the catalog row deleted (:13736-13750). A crash in between loses the undo record. If the manifest write itself throws, the catch block's comment "its catalog row is left untouched" is false. **[reading]**
- The loop runs synchronously and is called from the view (`LibraryGridView.swift:3490-3505`), so Abort probably cannot be delivered mid-run. **[reading]**
Rust: write intent (paths, snapshot, links, state = planned) first; move; mark done; on startup finish or reverse any planned rows by checking which path exists. Run in the background with cancel. Prefer keeping the row with a "trashed" state over deleting it.

---

## 15. Search grammar

`App/LibrarySearchIntent.swift`; `parse(_:) -> { residualText, predicates, chips, nameParts }` (:32).
```
tokens: whitespace, "..." or '...' quoting ; separators tried in order  ":"  ">="  "="
camera: lens: keyword:|tag: person: folder:|path: color:|colour:|label:
iso:N (>=)   rating:|rated:|star:|stars: (>=, 1-5 or one..five)
from:|after:|since: (inclusive)   before:|until: (exclusive)   date:|day:|captured: (one day)   YYYY-MM-DD only, UTC
source:|availability:   signal:|evaluation:|kind:   xmp:pending|conflict(s)
session:|worksession:   import:|importbatch:|batch:
bare words: pick(s) picked keeper(s) select(s) selected -> pick ; reject(s) rejected rejecting -> reject
ratings: "4+ stars" "4 stars" "rating >= 4" "rated 4"
phrases: needs/missing/without/no keywords | needs evaluation/analysis/ai, not evaluated, unevaluated, unanalyzed
         faces|people found | ocr|text found | likely issue(s) | provider failure(s) | xmp pending|conflict(s)
```
- Unquoted values absorb following words until a new clause, a quoted token, or a value that would become invalid (:115-141).
- Invalid constrained values fall back to plain text, not to an empty result.
- Last flag or rating wins. Repeated `person:` means AND.
- Plain text searches path, labels, OCR, caption, keywords, creator, copyright (3336e00d).

Round trip: `losslessLibrarySearchText` (`AppModel.swift:13273`) serializes, re-parses and compares; if they differ it returns nil and the UI must hand over the query object, never text. `searchTextToken` (:13280) has no text form for likelyIssue, likelyPick, evaluationFailure, geo, assetSet or id lists, although "likely issues" and "provider failures" do parse. The natural-language box produces grammar text for the same parser (PORT).

Gaps for the goal: no OR, NOT or parentheses; no exact, <= or range; no month or year dates; no file type, aperture, shutter, focal length, unrated or no-label; no "likely picks" phrase; two `camera:` terms AND to nothing; the words "select", "picked" or "keeper" cannot be searched as text, because the main loop (:64) does not check `isQuoted`, so a quoted single word still becomes a flag filter **[reading]**. An unquoted apostrophe opens a quoted run (:477), so `person:O'Brien rating:4` becomes one token and the rating filter is lost **[reading]**.

---

## 16. People

### 16.1 Embedding
Detect rectangles, seed the landmark request with them (unseeded missed helmets and extreme angles, 694d7cf8), take 5 points, Umeyama similarity transform to 112x112 targets (38.2946,51.6963) (73.5318,51.5014) (56.0252,71.7366) (41.5493,92.3655) (70.7299,92.2041), embed 512-d, L2-normalize.
Model: AuraFace-v1, Apache-2.0 according to its vendor **[doc]**. InsightFace w600k_r50 is non-commercial and must not ship **[doc]**. Whole-image feature prints cannot separate identities. A vertical flip in alignment collapsed all identities together (58952187): test alignment with an upright-crop fixture.

### 16.2 Clustering (`Core/People/FaceSuggestionBuilder.swift:41-172`)
```
threshold (match and cluster) = 1.23 L2 on unit vectors  (cosine about 0.243)   ; min cluster 2 faces
sort faces by (asset id, face index)
for face: nearest person centroid (normalized mean of confirmed faces); <= 1.23 -> suggestion
          else nearest cluster running mean; <= 1.23 -> join, else new cluster
```
Basis: 11 photos, same person max 1.178, different person min 1.284 **[doc]**. That gap will not hold over thousands of identities; 1.23 is very loose. Input capped at 2,000 faces (`AppModel.swift:4013`). Order-dependent, O(faces x clusters), one centroid per person (fails for children growing up).
Rust: approximate-nearest-neighbour index, density or connected-component clustering with a strict threshold, several prototypes per person, quality gate on input faces, incremental assignment, and a "maybe same person" merge queue. Similarity display (PORT): percent = round(clamp(1 - d^2/2) x 100).

### 16.3 Rules (PORT) (`CatalogRepository.swift:1455-2155`)
origin is 'user' or 'ai'. AI suggestions never overwrite a user name and do not create `person_assets` (:1969). Confirm :1986, assign :2005, dismiss :2045, `rejected_face_people` is sticky, unassign removes orphan links :2115, key face = best quality confirmed face :1745. "✨ Proposed" photos show only when the query is exactly one person.

### 16.4 Data-loss bug to avoid
`replaceFaceObservations` (:1465-1545) looks up old boxes only for the **new** provenance and requires exact equality. Any detector jitter, or any model or version upgrade (no previous rows), deletes all `person_faces` and `dismissed_faces` of the asset, including user-confirmed names. `person_assets` survive, and whole-asset assignment hides that asset's faces from the review queue, so the loss is not visible. **[reading]**
Rust: give faces a stable id; on re-scan match by IoU (then embedding), carry names over, and queue only unmatched confirmed faces for review.

---

## 17. Work sessions, queue, worker

- `WorkSessionKind`: ingest, previewGeneration, recognition, culling, collecting, searchSort, keywording, xmpSync, sourceScan, export, relocation, geocoding, locationBackfill. Session holds input and output sets, counts, issues, starred. States queued/running/paused/completed/failed/cancelled. Running sessions found at launch are marked failed: "Import interrupted before completion". PORT: activity as a browsable object is one of the best ideas here.
- `BackgroundWorkQueue(maxRunningCount: 8, one per kind)` (`App/AppCatalog.swift:43,155`).
- `WorkerSupervisor`: a cancelled item keeps its lane until it really ends; 120 s of silence kills the worker; on worker death each in-flight item is retried once, then failed (9c886c53, poison guard).
- The import silence timeout is `greatestFiniteMagnitude`, so the import watchdog is off. **[reading]**
- A worker error line without an item id is charged to the first dispatched item (`WorkerSupervisor.swift:346-358`), so with several lanes running the wrong job can be marked failed. **[reading]** Every worker message must carry its job id.

---

## 18. Catalog

Schema v23, `Core/Catalog/CatalogMigrations.swift`. Metadata and technical data are JSON text; all bindings and results are strings; one recursive lock per handle; capture-time sort is a `json_extract` expression (`CatalogRepository.swift:532-573`), so a scan and sort. DROP this shape.
Published figures **[doc]** (`docs/architecture/performance.md`, synthetic 1M, debug build): count .006 s, first page .008 s, middle page .032 s, filter count .271 s, camera count 1.030 s. Their own limit at 1M was 1.5 s, which is too slow for interactive filtering.
Rust: typed columns, integer ids, covering indexes for (capture_time, id), an evaluation table with real columns, FTS5 for text, precomputed counts.

---

## 19. Lessons from history (do not repeat)

Commit subjects were checked with `git show`; figures come from commit bodies and were not re-measured.

**Scale and responsiveness**
- 52592507: one stat per folder on SMB, about 8 ms x 984 = 8 s at startup; GROUP BY folder on each navigation 12 s; N+1 signal loads.
- 96aefde0: a stat per decoded row; fetch ids when ids are enough. 3341e9fc: republishing unchanged state 4 times/s. 548e69c2: a debug counter observed by the view caused 100% CPU.
- 05a346f3: rollback journal made an overnight import fail with "database is locked". Use WAL, busy timeout 30 s, synchronous NORMAL. A failed import must still refresh the grid.
- 1d7d59b8: contacts fetch and embedding on the main thread crashed import. 7c59311e: a temp model copy per launch leaked 84 GB.

**Progress and failure**
- 9eff03e0, 609cdad7, aff4887b: heartbeats must be time-based and sent even if the count is unchanged; wall-clock limits kill healthy imports.
- bdfc6e61: never show a misleading "300+". ae565378: preflight duplicate counts must use the importer's own rule.
- 68e9cdfe: one malformed queue row made the catalog permanently unopenable. Skip and log bad rows.
- 5b77999b: a button offered work that always failed; failed work blocked its own retry.

**Culling**
- Audit 2026-07-06: assistance was dark because nothing evaluated photos after import; Return kept frame 1, not the recommended one; the recommendation was computed but never shown; no completion step.
- 11cdf360, 20a72ce1: every write path must disarm; arm only after the request succeeds.
- 911ab2d5, fef004f5: tie honesty was missed on some surfaces. Compute it once.

**Labels, undo, integrity**
- 9dec8b97, d3529b70: export and the Picks set must exclude tentative labels. 1f831aa1, 9e7b6101: every removal path must record the rejection.
- 80415a8b: deletes must cascade; an orphan row crashed launch. 01a7efeb: an unconditional save hid persistence bugs.
- 7fddb6be: confirmed people vanished through an "unassigned" filter; clusters need stable keys. 69fcf7ff: merging people must move contact references. e7d51490: a threshold belongs to one embedding model.
- fe18f619: batch metadata forms are never prefilled. 8bc78520: exports must embed IPTC. a04f6fef: the release bundle lacked the face model.
- 0a51ee7a, b460daf9: unhandled-key beep and focus traps.

---

## 20. Not read
`Core/Ingest/LibraryImportService.swift`, `ExportService.swift`, contacts import details, `docs/.../2026-08-07-unified-shell-design.md`, and most of `narrative-research.md`. I did not check whether later commits re-measured the 0.03 tie margin beyond the current code comment.

## 21. LightCraft side (from sibling note `culling-existing.md`, not re-verified here)
Assisted Culling (`crates/pipeline/src/cull.rs`, `photo.analyze`) runs serially on the UI thread at 512 px, writes real flags even over existing picks, and drops sub-seconds. Bursts (`Analysis.group`) and Stacks are separate. There is no RAW+JPEG pairing in the catalog and no cull run. Reusable: `engine/src/focus_scan.rs` as the background job pattern, YuNet in `crates/faces`, `panels/detail/look_ahead.rs`, Compare.

## 22. Suggested port order
1. Sub-second, camera-aware burst partition persisted once, used by every surface.
2. AI provenance on flags, keywords, captions, with the confirmed projection; stop Assisted Culling from writing real flags.
3. Cull run: stops, armed commit, prefetch order, counters, completion, resume.
4. Real sharpness and eye metrics with a labelled-burst harness; then single-score ranking, tie, rationale; then autopilot.
5. RAW+JPEG pairing with count tests.
6. Verified import copies; write-ahead manifest for reject moves.
7. Query language with OR, NOT and ranges, and a lossless round trip.
8. People: stable face ids and re-attachment before any naming UI.
