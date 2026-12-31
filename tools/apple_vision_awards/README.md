# Apple Vision award aesthetics: source-only research pilot

No native compile/inference, CI, remote photos, external weights or product changes performed. This pilot targets the standard public macos-15 Apple Silicon runner; requires native arm64 and exact OS major 15. The Apple virtual machine may lack supported devices; fail rather than substituting. No Jesse Mac, user media, paid runner, product integration or model distribution.

## Review and run
Copy this directory's Python/Swift, panel.json, and README into tools/apple_vision_awards/; place apple-vision-awards.yml under .github/workflows/. The existing owner/same-origin ready research PR authorization shape is copied from optional SigLIP qualification: base main, label dot-vision-awards applied by verified owner, head dot/apple-vision-awards or hyphen suffix, exact immutable event identifier checked before checkout, read-only, public repo only. No pushing/merging requested. 25-minute bound, pinned existing checkout/setup-python revisions, no persistent credentials or photo/model output artifacts/cache. Only scalar report logs.

Python 3.12 and Pillow 13.0.0 exact previous transform version. The official PyPI CPython3.12 macOS arm64 wheel is 4,852,329 bytes. Seven local model-free tests passed: python -B -m unittest -v test_pilot. Linux has no Swift or Apple SDK; native compilation and request, device, network sandbox behavior remain unverified.

## Frozen panel
47 unrestricted public-license display views: 33 podium, 14 lower finalists, 14 intact matched pairs. Original 52 measured included five personality/private-local-only records (P001, P002, P008, P009, P016), excluded from this public ephemeral runner; two of original 16 measured pairs lost; no substitutions. Exact comparable NIMA subset: 8 wins, 6 losses, rounded displayed values. The provenance manifest includes public author/title/license/source/award references and dimensions; it isn't a photo corpus. Acquisition only exact prior display URLs/HTTPS Wiki hosts/path, bounded 8 MiB source, two retries, 2-second spacing, dimensions checked, no identity or URL in output. Same prior orientation-normalized RGB -> Pillow13 LANCZOS 800 max -> JPEG q94/subsampling0; no claim of byte-identical cross-platform JPEG output. No content hashing, no original images, unrelated private data or user asset access.

## Apple API
https://developer.apple.com/documentation/vision/vncalculateimageaestheticsscoresrequestrevision1
https://developer.apple.com/documentation/vision/vnimageaestheticsscoresobservation/overallscore
https://developer.apple.com/documentation/vision/vnimageaestheticsscoresobservation/isutility
https://developer.apple.com/documentation/vision/vnrequest/supportedcomputestagedevices
https://developer.apple.com/documentation/vision/vnrequest/computedevice(for:)
https://developer.apple.com/videos/play/wwdc2024/10163/?time=539

Explicit VNCalculateImageAestheticsScoresRequest revision1, CGImage handler orientation .up after EXIF normalization. Unforced default, separately explicit CPU assigned and read back for every declared supported compute stage, or unavailable. No deprecated forced fallback. Two independent passes per mode with fresh request per image. Raw overallScore (-1..1) and separate isUtility, perform-only latency, exact OS/build/SDK/arm64. First successful perform not guaranteed cold OS service. Apple opaque training pedigree and no public model weights. No direct numerical equivalence to NIMA or promise of calibrated winner probability.

Process-level macOS sandbox-exec deny network policy tested via unsandboxed loopback control and sandboxed permission-denial probe, then Swift binary under same restriction. This is not proof of global runner isolation or every OS helper's behavior. Fail if policy unavailable; no framework fallback network path. Sanitized environment/no credentials passed, ephemeral temp only, no raw stderr/identities/tensors/paths/bytes in final JSON. Strict schema admits anonymous row ID/status/revision/mode/score/utility/timing and aggregate paired cohort/coverage/repeat metrics. Partial default acquisition/inference fails after emitting report; unsupported CPU separate. All temporary files removed.

Interpretation: compare same available pairs to displayed rounded NIMA, descriptive distributions for wider cohort. Small heterogeneous competition panel, not randomly sampled or calibrated aesthetic ground truth, no automatic marks/rejection/threshold fitting. Larger independent blinded human preference evidence and native product qualification separately required.
