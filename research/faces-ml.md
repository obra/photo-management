# Faces, ML and image-quality signals: what exists, and a zero-weights read suite

Scope: `obra/photo-management` (LightCraft fork) and lessons from `prime-radiant-inc/teststrip`.
Read-only study. No cargo, no Rust tests, nothing in either repo was changed. `path:line` is relative to the fork unless it starts with `teststrip/`.

Evidence labels: **[code]** read in source. **[doc]** claimed by the project's docs, not re-measured. **[sim]** measured by me in a numpy simulation (section 9 gives the method and limits). **[design]** my proposal, untested. **[unverified]** from memory or not opened.

## 0. Bottom line

1. The tree finds faces (YuNet, five landmarks) and embeds them (SFace / AuraFace) in pure Rust. There is **no** eye state, smile, head pose, face sharpness or face-quality output anywhere, and the background scan **throws the landmarks and score away**.
2. No weights are bundled; all are opt-in downloads. With YuNet alone, **nothing scans in the background**: `faces.pump` stays inactive until recognition is on *and* an embedder is installed.
3. An assisted-culling feature already exists (`photo.analyze`, Bursts panel). Its focus metric runs at **512 px**, on the session thread, one photo at a time, and can write real Pick/Reject flags. It cannot support the culling contract. Replace it; do not extend it.
4. A zero-weights suite is practical for focus, motion versus defocus, exposure, near-duplicates and ties. Focus and motion hold up in simulation (section 5). **Eyes from pixels is the weak link**: untested, and it should ship tentative or wait for a small model.
5. Two obvious algorithms failed when I tried them: per-pixel edge width collapses under light noise plus JPEG, and a tie rule built only on the tile standard error is up to about 10x too confident.

## 1. Models and runtimes

### 1.1 `crates/faces` (L1; ndarray + matrixmultiply; no image types)

Known models, by SHA-256 (`known.rs:9-160`), all user-downloaded:

| id | role | size | licence of weights | input | output | thresholds |
|---|---|---|---|---|---|---|
| `yunet-2023mar` | detector | 232,589 B | MIT | 640x640 BGR 0..255, letterbox | box, score, 5 landmarks | score 0.6, NMS 0.3 |
| `sface-2021dec` | embedder | 38.7 MB | "Apache-2.0", commercial use Unknown | 112x112 RGB aligned | 128-d | cosine 0.55 |
| `auraface-v1` | embedder | 260.7 MB | Apache-2.0 | 112x112 RGB aligned | 512-d | cosine 0.40 |

- `known::{lookup(sha256)->Option<ModelManifest> :104, download(id)->Option<Download> :137}`. User additions go in `catalog.json` in the models folder (embedders only).
- `yunet.rs:52` `pub struct Face { x0, y0, x1, y1, score: f32, landmarks: [(f32,f32);5] }`, 0..1. Landmark order: right eye (image-left), left eye, nose tip, right mouth corner, left mouth corner.
- `Detector::new(&[u8]) :79`, `detect(&self, rgb:&[u8], w, h, &Options)->Result<Vec<Face>,DetectError> :121`, `accelerate(Arc<dyn Accelerator>, bool) :109`. The whole photo is area-averaged to 640 px long edge. One landmark pixel there is about 3 px at 2048 and about 13 px on an 8256 px frame; small faces are lost.
- `align.rs`: `TEMPLATE_112 :12`; `fit_similarity(from,to)->Option<Similarity> :86`; `align_to_template(&Rgb,&[(f32,f32);5],out_w,out_h)->Option<Vec<u8>> :143`; `crop_box(&Rgb,FaceCrop)->Option<Vec<u8>> :166`; `mirror :157`.
- `runtime.rs`: `Embedder::{load :66, embed :140, embed_faces :157, embed_batch :173, self_test :254}`, `BATCH=16 :44`. `unit()` normalises and discards the raw vector norm (a possible quality proxy).
- `matching.rs`: `suggest(ranked, threshold, margin)->Option<Suggestion> :108` needs a threshold **and** a margin over the runner-up. Good precedent for "too close to call".
- `net.rs`, `net/shape.rs:93-116`: own checked float32 interpreter, single-threaded per call. Ops: Conv, BatchNormalization, PRelu, Add, Sub, Mul, Relu, Sigmoid, GlobalAveragePool, Identity, Dropout, Flatten, Gemm, MaxPool, Resize, Transpose, Reshape. **Missing** for most landmark, eye-state and CLIP models: Softmax, Concat, Clip, HardSwish/HardSigmoid, AveragePool, Div, MatMul, Slice, Split, LayerNorm.
- GPU path `crates/gpu/src/faces.rs`: used only if output is within 1e-3 of the CPU and faster.

Speed **[doc, docs/faces.md; other people's machines]**: YuNet 58-60 ms CPU, 21 ms GPU per photo; SFace 34-42 ms CPU, about 8-10 ms GPU per face; AuraFace 233-308 ms CPU, about 71 ms GPU per face. Whole scan: about 6.4 photos/s at full pace on a 32-thread desktop (earlier runner). **At that rate 1,000,000 photos take about 43 hours.**

### 1.2 Other ML code

- `crates/segment` (L3): SAM 3 on candle 0.11.1, native only, input 1008 px, weights user-downloaded (`facebook/sam3`); no mirror is configured in the build (`segment/src/fetch.rs:46`). API `Sam3::{load,encode,segment_clicks,segment_text,segment_subject}`. Far too heavy for a million-photo scan. Usable on demand.
- `crates/denoise`, `denoise-core` (L1): a second in-house ONNX runner (Conv, ConvTranspose, MaxPool, Concat, Add, LeakyRelu, DepthToSpace) plus classical BM3D/NLM. Nothing for cull reads.
- Rust-only runtimes in the tree: the two in-house interpreters and candle. No tract, burn, ort or rten in `Cargo.lock`. For a small CNN extend `crates/faces/src/net`; for a ViT/CLIP use candle.
- Downloads: `crates/fetch` (pure-Rust HTTPS, resume, size and SHA-256 check), driven by `engine/src/face_download.rs` and `model_download.rs`; staged in `.downloads`, installed after licence acceptance. Reuse as is for any new model.

### 1.3 Command ids

`faces.detect`, `faces.enable`, `faces.gpu`, `faces.index`, `faces.suggest`, `faces.person`, `faces.unnamed`, `faces.setName`, `faces.nameFaces`, `faces.renamePerson`, `faces.evaluate`, `faces.pump`, `faces.models.{list,download,downloads,downloadCancel,inspect,install,remove,select,test}`; `segment.model.{status,download,cancel}`; `denoise.*`; `photo.analyze`, `photo.moveToBurst`, `library.findSimilar`, `photo.readFocusPoints`, `focus.pump`; UI-only `dialog.cull`.

## 2. Face data and the background worker

**Where it lives**

| data | place | cost and notes |
|---|---|---|
| boxes, names | `Photo.meta.regions: Vec<lightcraft_meta::Region>` (`meta/src/lib.rs:99`: `rect, kind, name, description`), upright EXIF frame | catalog + op log via `Op::SetMeta`, which clones the whole `Meta` per photo; never written to XMP |
| embeddings | `<library>/face-embeddings-<model id>.bin` (`engine/src/faces_index.rs`, magic `LCFE` v3 :30) | **all in RAM**: dim*4 + 144 B per face (:38). 1.5M faces = about 3.3 GB at 512-d, 1 GB at 128-d; file cap 16 GiB :35 |
| "already searched" | `<library>/face-scanned.bin` (`Scanned::new(magic,tag)` :598) | reusable tagged id set |
| landmarks, score | **nowhere** | returned only by `faces.detect` |

**Worker** `engine/src/faces_worker.rs`: `process(Prepared,&Embedder)->Done :194`. Loads the raw's embedded preview at 2048 (accepted if >= 1000 px, :33) or renders the photo, detects at score 0.5 (:210), aligns, embeds. `Done :163` carries only `results: Vec<(Rect,Option<Vec<f32>>,Rect)>` and `found: Option<Vec<Rect>>`. This is the one place where decoded pixels and landmarks are both in hand. About 180 MB per photo in flight (:39), at most 24 workers (:36). Do not wait on `memory::work_gate` inside its pool threads (deadlock, documented at the pool code).

**Pump** `engine/src/cmd/face_recognize.rs`: `pump :698`; not enabled or no embedder returns `{"active":false}` (:691). `pending :506` walks **every photo** each time the queue drains and the catalog revision has moved; `prepare :399`; `add_found :420`.

**People view** `ui-egui/src/panels/{people,person,unnamed}.rs`; tiles from embedded previews `engine/src/face_tiles.rs`; look-alike ordering capped at 1,500 faces (`faces_arrange.rs:16`). No stored "not this person" (Teststrip has `rejected_face_people`).

**Tests without weights** `crates/faces/src/synthetic.rs`: `embedder_model(dim)`, `tiny_embedder_model(dim)`, `recognition_model(seed)`, `positional_embedder_model(dim)`, `tiny_detector_model()` (reports no faces), `tiny_detector_manifest()`, `every_operator_graph()`. `engine/src/tests/face_recognize.rs` has about 30 tests on these. Real-model tests need `LC_YUNET_MODEL`, else `lightcraft_testkit::skip!(Model, ..)`. Gap: no synthetic detector that *returns* a face, so landmark-dependent code needs either one or an injected `Vec<Face>`.

## 3. Existing culling code

- `pipeline/src/cull.rs`: `sharpness :36` = 90th percentile of 16x16-block mean squared Laplacian on luma at `EDGE=512 :8`, mapped `100*(1-exp(-v/0.012))`; `clipped :69`; `signature :76` = 8x8 luma, zero mean, unit norm; `similarity :99`.
- `engine/src/cmd/cull.rs:80` `photo.analyze {ids?,rejectBelow?,pickBest?,stackGroups?,burstGap?=10,similarity?=0.93,resetBursts?}`. Problems:
  - decodes each photo synchronously on the session thread (`source_now(.., Thumb)`), and with nothing selected takes the whole view;
  - best = plain argmax, no tie; `rejectBelow`/`pickBest` write real `Flag`s;
  - whole-second times, consecutive photos only, so interleaved cameras break bursts;
  - results sit in the catalog as `Analysis{sharpness,clipped,group,best,rank}` (`catalog/src/model.rs:486`, `Op::SetAnalysis` `catalog/src/lib.rs:224`).
- `catalog/src/bursts.rs`: `burst_index :45`, `burst :61`, `bursts_among :68`, `next_burst_id :86` are full scans.
- `engine/src/cmd/similar.rs` `library.findSimilar`: good plan/measure/keep/apply split, but signatures live only in session memory and search is linear.
- No pHash or dHash anywhere in the tree or in craft-libs (grep).

**Why the 512 px metric is not usable [sim]:** identical re-shots (sub-pixel shift, +/-0.2 EV, noise, JPEG) scatter by 3-8 points on its 0-100 scale. Extra blur of sigma 0.7 px at 2048 scale moved it 2-12 points. Lowering contrast to 40 % took one sharp picture from 98 to 48. On a 320 px face crop the same blur moved it 0.5 against a scatter of 0.6.

## 4. Pixels and primitives to build on

- `SourceLevel::{Thumb 512, Preview 2560, Full}` (`engine/src/media/source.rs:79`). `Session::scan_preview_of(&Photo)->Option<(String,PreviewLoader)>` (`media/session.rs:642`) returns the embedded preview, **raws only**; JPEG originals take a full render.
- `files/preview.rs`: `fs_preview_loader :123`, `preview_window(path,max_edge) :180` (reads header + preview only; NEF, ORF and PEF fall back to the whole file [doc]).
- JPEG originals: `lightcraft_codecs::decode_jpeg_srgb8_fit(bytes,max_w,max_h)->Result<Option<(Rgba8,u16)>>` (`codecs/src/lib.rs:185`; `None` for ICC/Adobe RGB). craft-jpeg `decode_reduced(..,shrink) lib.rs:356`; `Bands`/`Reader` (`bands.rs:90,356,427`) decode native-resolution bands. Random access needs restart markers (`find_seek_points :320`); otherwise it reads in order. Progressive files must be decoded whole.
- raster: `Plane`, `Rgb32f::luminance()`, `Rgba8::{crop,to_linear}`, `resample::{resize,fit,half}`, `blur::gaussian(img,sigma)`, `Histogram::{of_srgb8,clipping,percentile}`. **No Sobel, Laplacian, structure tensor or noise estimator**: `pipeline/src/upright.rs:76 detect_segments` has an inline Sobel to lift.
- color: `transfer::{linear_to_srgb,srgb_to_linear}`, `luminance_2020`, `perceptual::oklab_from_2020`.
- Subject without faces: `pipeline/src/lens_blur.rs:325 subject_point(&Rgb32f,&DevelopSettings,Option<&Mattes>)->Option<Point>` at 256 px. Its heuristic (`masks.rs:698-714`) is centre-weighted local contrast: **a centre prior, not saliency**.
- AF point: `Meta.focus: Option<FocusPoint{rect,mode,area,tracking}>` (`meta/src/focus.rs:17`), **Sony bodies only** (44 models).
- Alignment: `crates/merge` has `features::{detect :54, match_features :366}`, `align::align_pair :118`, `flow::estimate :73`. It is L3, so an L1/L2 reads crate cannot call it.
- Skin mask and landmark geometry: `pipeline/src/blemish.rs skin_mask` (private). Red-eye pupil finder: `redeye.rs:82`.
- Synthetic scenes for tests: `lightcraft_scenes::demo_library()[i].render(w,h)`.
- Best background-job template: `engine/src/focus_scan.rs` (`candidates :184`, `start :203`, `commit :262`, `step :305`, `pump :370`): one worker, pace, activity row, `guard::catch` per file, batches of 200 or 3 s, library-identity check, tagged record.

## 5. The zero-weights read suite

Rules for every read:
1. Input is an upright, sRGB-encoded luma `Plane` at 2048 px long edge (tier A), or native-resolution patches (tier B).
2. Compare only frames with the same camera, pixel source kind (embedded preview, JPEG, render) and measured size.
3. A read returns `Option`. `None` means "No read yet" or "can't tell", never zero.
4. Every stored value carries the algorithm version.

### 5.1 Focus: pooled two-scale gradient energy [sim: works]

```
A = 0.7, C = 2.8                      // Gaussian sigmas, px at measured scale
gA = sobel(gauss(I,A))/8;  gC = sobel(gauss(I,C))/8
sn = p10 over 32x32 blocks of Immerkaer(I)      // see noise note
mask = |gC| > max(6*sqrt(NF_C)*max(sn,0.004), 0.004)      // edges picked at the COARSE scale
per tile (64 px; 32 px inside faces):
  n  = count(mask)
  EA = sum(mask*|gA|^2) - n*NF_A*sn^2           // NF_A = 0.0987
  EC = sum(mask*|gC|^2) - n*NF_C*sn^2           // NF_C = 0.00118
  valid if n >= 200 (64 px tile; I used the same 200 at 32 px) and EA > 0 and EC > 0
  f = ln(EA/EC)                                  // higher = sharper; contrast cancels
```

- Immerkaer kernel `[1 -2 1; -2 4 -2; 1 -2 1]`, sigma = sqrt(pi/2)*mean|I*N|/6.
- **Noise note:** after JPEG q90, noise of 0.010 reads as 0.0026 because JPEG flattens quiet blocks. `sn` is therefore a floor, not the noise. The design survives because edges are chosen at the coarse scale.
- **What failed:** per-pixel edge width (`sigma0/sqrt(R^2-1)` at local maxima). Clean images: blur 3.0 read 2.5-3.0. With noise 0.01 and JPEG q90 it read **1.08**, because fine-scale maxima pick noise. Do not implement it.
- Within one scene f is stable: dropping contrast to 40 % moved it by 0.02 or less, exposure x0.7 by 0.01 or less.
- **An absolute reading does not work across scenes.** Median tile f (noise 0.010, q90):

  | blur sigma at 2048 | 0 | 0.7 | 1.5 | 2.5 |
  |---|---|---|---|---|
  | landscape | 1.58 | 1.37 | 0.97 | 0.62 |
  | portrait | 1.11 | 0.96 | 0.69 | 0.47 |

  The landscape at blur 1.5 equals the portrait at blur 0.7. Outside a stack say "looks soft" only at the extreme (frame p90 below about 0.8, provisional), and never "sharp" with a number.
- **Resolution limit:** the tie floor below equals about 0.5-0.9 px of extra blur at 2048. On an 8256 px frame that is about 2-3.5 native px. Tier A finds missed focus; it cannot settle critical sharpness at 100 %. That needs tier B.

**Subject region**, first that applies: near eye of each prominent face (box 0.6 x inter-ocular distance) -> face box -> camera AF rect -> largest connected cluster of tiles within 0.15 of the sharpest -> whole frame. Do not use `subject_point` for this. Store which was used, so the UI can say "sharp at the eye" or "sharpest area, subject unknown".
**Missed focus.** Comparing the face with the rest of the frame by a fixed gap does **not** work: tiles of a uniformly sharp picture spread by about 1.2 between p10 and p90, and a perfectly sharp face read 0.36 below the frame median because skin is smooth. What separated the cases in one portrait [sim, 32 px tiles]:

| face blur (rest sharp) | 0 | 1.0 | 1.5 | 2.5 | 4.0 |
|---|---|---|---|---|---|
| face median f | 0.79 | 0.69 | 0.54 | 0.37 | 0.26 |

Provisional rule: face median f < 0.45 **and** the rest of the frame has p90 > 1.2, with at least 6 valid face tiles. This is one face; treat 0.45 as a placeholder. In a stack, prefer the paired comparison of the same face (5.7).

### 5.2 Motion blur versus defocus: directional loss [sim: strong inside a stack, weak alone]

For each valid tile store the structure tensor at both scales, `J = sum(mask*[gx^2, gx*gy, gy^2])`, normalised by the tile's trace of `J_C`.
Within an aligned stack, sum the `J_A` of frame b and of reference r over tiles valid in both and take the eigenvalues of `J_A(r)^-1 * J_A(b)`: `hi` and `lo` are the detail kept along the best and worst direction; the eigenvector of `lo` is the motion direction.

| case (reference sharp, noise 0.012, q90) | hi | lo/hi |
|---|---|---|
| same sharpness | 0.96-1.03 | 0.95-0.99 |
| defocus sigma 1.2 | 0.74-0.82 | 0.94-0.98 |
| defocus sigma 2.5 | 0.50-0.60 | 0.92-0.93 |
| motion 3 px | 0.87-0.96 | 0.79-0.93 |
| motion 5 px | 0.82-0.90 | 0.65-0.81 |
| motion 9 px | 0.78-0.88 | 0.46-0.67 |

Direction was within 10 degrees in every motion case. Rule: motion if `lo/hi < 0.85` and `hi > 0.75`; defocus if `lo/hi > 0.90` and `hi < 0.85`; otherwise "soft" with no cause named. 3 px motion was caught in 4 of 6 cases.
Single frame (`J_C^-1 * J_A`): sharp pictures already read 0.81 and 0.99, and 8 px motion 0.52-0.76, so only claim motion below 0.60, and never from a scene with nearly one edge direction (condition number of `J_C` > 8).
Camera shake = same direction in face and background tiles; subject motion = only subject tiles. Use shutter x focal length (`Meta::shutter_seconds()` `catalog/src/model.rs:264`, `focal_mm` :181) to support a claim, never to make one. **[design]**

### 5.3 Exposure [design]
- Blown: a channel >= 250/255; crushed: all channels <= 4. Count 16x16 blocks with more than half their pixels clipped, which ignores speculars. Report the largest connected area, separately for faces and frame.
- Label it "clipped in the preview": the raw may hold the highlights. A true raw check needs sensor data; run it on demand only.
- Within a stack: median subject luma more than 1 EV from the stack median = exposure outlier (flash misfire). Skip when `exposure_bias` differs (a bracket).

### 5.4 Head pose from five landmarks [sim, synthetic geometry]
De-roll by the eye line. `yaw = atan((nose_x - eye_mid_x)/IOD / 0.444)`; pitch from `(nose_y-eye_y)/(mouth_y-eye_y)`: 0.277, 0.359, 0.429, **0.495**, 0.560, 0.629, 0.706 at -30..+30 degrees.
Error (1 SD, landmark noise 1 px at 640, varied noses):

| inter-ocular px at 640 | yaw | pitch |
|---|---|---|
| 12 | 15-18 | 13-14 |
| 20 | 9-12 | 9-10 |
| 40 | 5-10 | 7 |

Use it for "looking away" (|yaw| > 35 and IOD >= 20) and to skip the far eye. Do not print degrees. To gain accuracy with no new weights, re-run YuNet on an enlarged crop of each prominent face.

### 5.5 Eyes open/closed [design, UNTESTED]
Five landmarks give eye **centres**, never lids: openness must come from pixels. I had no closed-eye images, so nothing here is validated.
1. Native-resolution patch, IOD >= 40 px in that patch, else "too small to read". |yaw| > 35: near eye only.
2. Warp to 48x32 on the eye line. Features: vertical extent of the dark blob on the centre columns; horizontal over vertical gradient energy (iris sides versus a lash line); brightness of the flanks (sclera); catchlight.
3. Calibrate per person track inside the stack: closed = median minus 3 MAD on at least two features, in **both** visible eyes, with at least 4 frames in the track.
4. If every frame looks closed, say nothing (kiss, prayer, laughter, sunglasses).
5. Always tentative wording. Never an input to anything destructive.
The robust route is a small model, 32x32 input. OpenVINO `open-closed-eye-0001` is one candidate **[unverified: licence, size and operators from memory]**. It needs a new `Role`/`OutputSpec` in `manifest.rs` and probably Softmax in `net`.
**Smile:** mouth width/IOD, only as "bigger smile than the other frames of this person". Never absolute. Confounded by yaw.

### 5.6 Near-duplicates and stacks [hashes sim; grouping design]

| change | dHash /64 | pHash /63 | existing 8x8 similarity |
|---|---|---|---|
| re-encode, exposure, blur, noise | 0-2 | 0-4 | 0.998-1.000 |
| pan 2 % of width | 3-14 | 6-8 | 0.988-0.992 |
| pan 4 % | 5-18 | 12-14 | 0.96-0.97 |
| pan 6 % | 14-23 | 16-18 | 0.92-0.95 |
| pan 10 % | 24-30 | 22-24 | 0.82-0.90 |
| zoom 10 % | 9-14 | 8-12 | 0.93-0.96 |
| zoom 25 % | 23-29 | 26-30 | 0.64-0.74 |
| unrelated pair | 31 | 32 | -0.39 |

- pHash (32x32 box, DCT, 8x8 low block less DC, median threshold) is right for "same picture, other file": distance <= 6, 16-bit multi-index bands plus a check of candidates. Blur does not change it, so it says nothing about quality.
- **No hash survives a 6-10 % pan** (unrelated pairs sit near 31), and the current 0.93 similarity threshold starts splitting bursts at about 6-8 % between frames. Stack by time first: same camera and serial, sub-second time, sequence numbers, gap <= max(2 s, 4 x the running median interval). Use content only to split: phase correlation at 256 px, then NCC of the overlap < 0.5.
- The same shift aligns tiles for 5.1, 5.2 and 5.7.
- Exact duplicates: content hash, not perceptual.

### 5.7 Noise floor and "too close to call"

```
d_t   = f_leader(t) - f_other(t)       // aligned, tiles valid in both, same region
D     = median(d_t)                    // needs >= 6 tiles, else None
SE    = 1.2533 * 1.4826 * MAD(d_t) / sqrt(n)
better if D > max(FLOOR, 2.5*SE)       // FLOOR = 0.06
```

- **[sim]** With identical sharpness, D scattered with SD 0.009-0.024 while the tile SE said 0.002-0.010. The error is common to the whole frame (sub-pixel phase, re-encoding), so more tiles do not reduce it. The fixed floor does the work.
- With FLOOR 0.06: 0 % false calls in 96 comparisons of equal frames. Extra blur sigma 0.7 px was called 100 % on full frames but only 12-38 % on a 320 px face crop; extra blur 1.0 px 100 % and 88-100 %. My simulated shift was bilinear and adds a little blur itself, so real scatter may be lower.
- In a long burst the *worst* of several equal frames can fall more than 0.06 behind the leader by chance, so leaving the tie set is weak evidence. A star needs the leader to beat **every** other frame, which chance makes less likely as the burst grows. [design]
- **Tie set** = every frame not beaten by the leader. If it has more than one frame: no star, land on its first frame in capture order, say "too close to call".
- **Order:** defects first (missed focus on the subject, motion, blown face, eyes closed when trusted), then focus, then expression or gaze. No weighted sum: a sum hides which read decided.
- A percentage is shown only when one read leads by more than its floor. A frame without reads is left out, not scored zero.
- Measure FLOOR again per source kind on real bursts and store it with the algorithm version.

## 6. What to take from Teststrip

- **Semantics, yes.** Worst measured signal governs and unmeasured signals abstain (FaceReport); both eyes must read shut; tie handling with `tooCloseToCallMargin` (`teststrip/Sources/TeststripApp/LibraryGridView.swift:7115`), `tiedLeaderIDs` (:5987) and landing on the first tied frame; signals keyed by provider/model/version/settings; pending proposals and removed-label memory; `rejected_face_people`.
- **Metrics, no.** Its `focusScore` works on a 16x16 resample (contrast, not focus) and `motionBlur` is 1 - focus. Eyes, smile and pose came from Apple Vision / CIDetector, which do not exist here.
- **Weights, not as they stand.** Its tie read is a weight-normalised mean (`normalizedQualityRead`, `LibraryGridView.swift` just above :7115; margin 0.03 on 0..1), while `CullingQualityScore.qualityScore` is a plain sum that `LibraryGridView.swift:7121` itself calls kind-count-dependent (focus 100, eyes 90, face 80, eye sharpness 70, motion 60 inverted, aesthetics 50, framing 45). Either way a mean can trade closed eyes against sharpness. Use the ordered rule in 5.7.

## 7. Architecture proposal [design]

1. **New L1 crate `crates/reads`**, `#![forbid(unsafe_code)]`, on `raster` and `color`, no engine types:
   ```rust
   pub const VERSION: u16;
   pub struct FaceIn { pub rect: Rect, pub score: f32, pub landmarks: [(f32, f32); 5] }
   pub struct Tile { pub f: f32, pub ja: [f32; 3], pub jc: [f32; 3], pub n: u16 }
   pub struct FrameReads { pub grid: (u16, u16), pub tiles: Vec<Option<Tile>>, pub clip: Clip,
                           pub phash: u64, pub noise: f32, pub faces: Vec<FaceReads> }
   pub fn measure(luma: &Plane, rgb: &Rgba8, faces: &[FaceIn]) -> FrameReads;
   pub fn compare(a: &FrameReads, b: &FrameReads, shift: (f32, f32), area: Area) -> Option<Delta>;
   pub fn rank(stack: &[&FrameReads], shifts: &[(f32, f32)]) -> StackVerdict; // Leader{..} | TooClose{tied} | NoRead
   ```
   Alignment (phase correlation) goes here too, because `merge` sits above it.
2. **Worker.** Carry `Vec<Face>` out in `Done`; make the embedder optional in `Prepared`/`process`/`Worker::submit`; run reads in the same decode. Give JPEG originals a fast path through `decode_jpeg_srgb8_fit` instead of a render.
3. **Order of work:** the run being culled, then the next run, new imports, then the archive. Tier B only for stacks being viewed. Never require the 43-hour scan first.
4. **Storage:** a versioned fixed-record sidecar beside the library, keyed by photo id + `content_key` + VERSION. Summary about 200 B per photo + 96 B per face, so about 350 MB at 1M photos and 1.5M faces. Tile grids (32x22 tiles, 16 B quantised = about 11 KB) only for stack members, in a bounded cache. Not `Op::SetMeta`, not the op log, not undo.
5. **Catalog:** keep `Analysis` only as a derived summary for filters. Proposals are separate from `Flag`; only the user's Return writes flags. Retire `rejectBelow`/`pickBest`.
6. **Embeddings:** i8 quantisation (512-d = 512 B; 1.5M faces = 0.77 GB) and streamed search; add stored negatives per person.
7. **Scale fixes on the way:** `pending()` and the `bursts.rs` lookups must become incremental.

**Suggested order:** (1) `crates/reads` with 5.1, 5.7, pHash, exposure and synthetic tests; (2) landmarks kept and scan decoupled from the embedder; (3) time-first stacks with alignment; (4) directional motion; (5) tier B; (6) eyes, only with real labelled frames or a model.

**Tests without weights:** render `lightcraft_scenes`, then blur, smear, add noise, shift, JPEG round-trip. Assert: f falls with blur; f unchanged (+/-0.05) under exposure change; equal frames tie; motion direction within 10 degrees; no-edge frames give `None`; NaN, empty and 1x1 inputs do not panic.

## 8. Risks and unknowns

- No real calibration data here: `corpus/` is absent, `corpus/public-faces` is only mentioned in `docs/faces.md`, Teststrip's face corpus is not in its repo (`teststrip/sample-data` holds 5 files). One session with a few hundred of Jesse's own bursts, with the owner's keep choices, would let us set the thresholds above on real data.
- Camera previews are sharpened and denoised in camera, differently by ISO. Comparing within one stack mostly cancels this; absolute words do not.
- YuNet at 640 px misses small faces in group shots; tiled detection costs a multiple of 58 ms.
- YuNet was trained on WIDER FACE, whose terms the project itself flags; SFace has open licence questions **[doc]**.
- Per-photo cost of the reads in Rust is not measured.

## 9. How the simulations were done

numpy 2.5.3, one thread, scripts in `$WORK/faces-ml/py/` (`m.py` helpers, `e1` edge width, `e2` pooled focus, `e3` ties, `e4` single-frame motion, `e5` pose and hashes, `e6` paired motion, `e7` absolute focus and pans, `e8` missed focus). They are throwaway and the folder may be cleared.
Images: the photo areas of two UI screenshots in `docs/images` (`hero-tetons.jpg` 1790x1425, `ba-migrant-mother.jpg` 1100x1425, and a 320x320 face crop from the second), already resampled and JPEG-coded.
Ties: 8 + 8 simulated shots per setting, 16 pairings each, so the comparisons are not independent. Shots had random +/-3 px shift, +/-0.2 EV, noise 0.008 or 0.025, JPEG q90.
**Limits:** two pictures, both scans of film, greyscale or nearly so; synthetic Gaussian and straight-line blur; no real bursts, no closed eyes, no real camera noise. The results are good enough to choose between algorithms, not to fix thresholds.
I tried to fetch the YuNet model and a sample raw; both were refused by this session's network rules, so no real detector output was examined.
