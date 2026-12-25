# Reads foundation validation (2026-12-25)

This is a record of independent checks of the paused reads work, not proof of user
keeper accuracy. No original photo fixtures or derived images are checked into
this repository.

## Bugs exercised

- The original paused branch passed 40/45 integration tests; the five failures
  matched the handoff audit.
- Restoring the previous noise estimator did not fix the stored-blur regression.
  Relaxing the look-related gate in isolation did, but removing the gate would
  let unrelated scenes compete. V2 stores a compact coarse luminance descriptor
  to corroborate moderate fingerprint divergence, and a packed local-detail map
  to notice regional opposition when the full pixels are unavailable.
- The small-subject case had two adjacent tiles with strong opposite paired
  detail, below the old three-tile rule. Lowering that rule to two unconditionally
  regressed ordinary blur and motion tests. Two tiles now require stronger
  paired evidence. The moderate light allowance is reduced, with synthetic
  regression coverage.
- A frame that is alone in having sharp detail can beat a strongly blurred
  frame when there is same-scene evidence, even if the delta is ambiguous.
  Different source/size frames cannot use that fallback.
- The moon test now explicitly expects no detail and no wrong exposure, not an
  artificial tie; a test that requires a clear winner was not weakened.
- The eye baseline uses an upper rank rounded up, not down, so two closed eyes
  can be identified in a three-frame track with one genuinely open-eyed frame.
- The bracket does not advertise a focus-moved cue arising from its changes in
  exposure. Summary VERSION is incremented, and old records are skipped.
- Added tests for the stored small-subject case, unrelated blurred scene,
  source mismatch, and the reviewer’s unrelated extreme-exposure case. A light
  issue remains visible even when it is not evidence that another scene wins. Scratch attack example removed.

## Measurements and caveats

Release integration tests: 48 passed, 0 failed on Linux, in a standalone copy
of the exact reads crate with the workspace's lint rules and dependencies
(Serde, serde_json). Native workspace crate tests: 49 passed, 0 failed on macOS with Rust 1.98;
strict all-targets clippy also passed. The full workspace integration check is separate.

On the Linux one-core timing path at 2048x1365, median measure with five faces
16.29 ms; no faces 13.96 ms; aligned comparison 2.10 ms; six-frame verdict
13.27 ms; six stored reads 0.01 ms. A v2 encoded record is 92 bytes plus
18 bytes per face (182 bytes with five faces), still compact for a million
images. The earlier v1 56-byte record cannot carry the extra local evidence.

### Full synthetic benchmark

`cargo run --release --example reads_bench -- 120 sharpness looks faces` on the
standalone Linux crate completed successfully. This run preceded the final
reviewer-requested unrelated-light guard (which is covered separately by the
native 49-test suite).

| Check | Result |
|---|---|
| Equal pairs (grain, shift and encoding) | 0/480 false calls |
| Equal five-frame stacks | 0/120 false winners; stored 119 ties, 1 unread, no false winner |
| One sharp of five, other frames 0.4px blur | 35.8% correct, 64.2% ties; stored 17.5% correct |
| One sharp of five, other frames 0.7/1.0/1.6px blur | 98.3% / 100% / 100% correct; stored 57.5% / 72.5% / 85% correct, remainder ties |
| Distinct focus locations | 90/90 tied |
| Synthetic eye reads | 100% correct at 60/110px faces; 30px eyes withheld |
| Small face version | 1/1440 false version at 30px faces, 1px blur; 4/1440 ties; all others correct |
| Motion at 3/5/9px | 98.3% / 99.2% / 99.2% correct winner; cause often withheld |

On 3px motion pairs, 1.7% of 118 calls assigned focus rather than motion;
none did so at 5 or 9px. Motion was explicitly named in 30.5%, 90.8% and 91.6%
of called 3/5/9px pairs respectively. Do not advertise motion cause as certain
or all small differences as detectable. Independent synthetic other-scene
alignment succeeded incorrectly on 5/120 pairs (4.2%); this is an alignment
failure rate. A follow-up regenerated all 120 exact pair draws using the final
reviewed code on macOS and checked both verdict paths. Cases 10, 26, 58, 102
and 114 (all Building) aligned; full verdicts were one Unread and four
FocusMoved ties; stored verdicts were all Unread. Across all 120 unrelated
pairs there were zero false clear winners on either path. The look-alike threshold
recognized none of those 120 other scenes, but matched only 60.8% of 4% pans.
The stored record remains deliberately weaker than pixels.

### Real data (private validation only)

- Hasinoff et al., *Burst photography for high dynamic range and low-light
  imaging on mobile cameras*, ACM TOG 35(6), 2016.
  [HDR+ Dataset](https://hdrplusdata.org/dataset.html), CC BY-SA. Tested the
  first up to five camera-native DNG frames from four curated real captures:
  `0006_20160722_115157_431`, `0006_20160727_185921_651`,
  `0009_20160702_154921_383`, `0039_20141005_130438_317`.
  Used LibRaw/rawpy with camera white balance, no auto brightening and half-size
  development. The 19 actual frames yielded four ties from both full and stored
  reads. No human keeper labels were available; ties are not evidence of
  keeper accuracy.
  As a separate negative control, all 12 ordered pairs between the four unrelated
  capture sources, with the second source blurred by 4 pixels, returned Unread in
  both full and stored reads. This is not a large corpus of unrelated pictures.
- From each of the four first frames, independently imposed Gaussian blur of
  1.8, 3.5, or 8.0 pixels on two of three frames and repeated small integer
  shifts (seed 1, 2, or 3; ±8 pixels). The unblurred frame moved between
  positions 0, 1 and 2. Full and stored results: 11/12 correctly named the
  unblurred reference, 1/12 tied, no wrong clear winner. The four scene sources,
  not twelve independent camera bursts, are the independent observations.
- Clément Bucco-Lechat (Pleclown), [20140529 - Blinking.webm](https://commons.wikimedia.org/wiki/File:20140529_-_Blinking.webm),
  CC BY-SA 3.0, an actual filmed blink rather than a synthesized face. Extracted
  original-resolution 1280x720 images at 5 frames/s; labeled obvious open/closed
  states by visual inspection and manually supplied fixed face rectangle and
  landmarks (no detector accuracy claim). Groups of frame indices:
  [0,3,4,7], [6,7,8,12], [11,0,12], [20,22,25,27].
  All five clearly closed frame occurrences got a tentative Poor eye cue and all
  ten clear open occurrences got Good; all four verdicts remained ties, excluding
  the closed frames. These are overlapping occurrences of one subject, not
  fifteen independent people. No broad real-smile or camera-portrait benchmark
  has been completed.

The data above was not committed. Validation is a small safety and behavior
screen; a few hundred varied real bursts with human keeper labels and diverse
real faces with closed eyes, smiles, and landmarks remain necessary before
trusting the cue broadly or advertising keeper accuracy.
