# reads: built

**`crates/reads` is finished and committed on `wip/reads` (0060e086f). `git status` is clean and nothing outside the crate changed.**

**Checks on the final code**
- 33 of 33 integration tests pass (about 2 min on the loaded machine; run them with `cq test -p lightcraft-reads`).
- `cq fmt`, clippy with `-D warnings` and the wasm32 check are clean.
- Bench: `cq run --release -p lightcraft-reads --example reads_bench -- 120 sharpness looks faces`, or pass PPM files.

**False winners: 0 of 480 pairs and 0 of 120 stacks of 5** (synthetic, differing only by noise and shift). It was also 0 of 160 pairs on 5 real pictures re-shot synthetically. If one frame has 1.6x the grain, a wrong winner is named in 0.8 % of synthetic pairs and 2.5 % of real ones (1 of 40).

**Other rates, synthetic**

| Case | Result |
|---|---|
| Blur of 0.7 px or more | 100 % found |
| Blur of 0.4 px | 78 % found, the rest "too close" |
| Motion named as the cause at 3 / 5 / 9 px | 48 / 96 / 95 %, the rest mostly "unclear" |
| Direction of motion | middle error 1.4 to 2.6° |
| Stored summaries only, 0.4 / 0.7 / 1 / 1.6 px | 22 / 78 / 95 / 98 % found, none wrong |
| Closed eyes, 60 px or more between eyes | 100 % found, no false alarms; silent at 30 px |

The face figures were measured before the last two fixes to the light rules. The face tests pass after them.

**Timings** (one core, best / middle)
- Measure 2048 px with 5 faces: 18 / 24 ms.
- Compare two frames, alignment included: 2.0 / 2.0 ms.
- Verdict on 6 frames: 13 / 17 ms, or 0.01 ms from stored summaries.

**What others need to know**
- `Input` also takes `about` (source, bias, shutter, focal length), and `FaceIn` takes an optional `who`. There is no face score, so callers filter detections.
- `verdict` takes frames, `verdict_stored` takes `Option<&Summary>`, and `judge` takes a mix of `Reading::{Missing, Stored, Full}`. There is no verdict until every photo in the stack is read.
- Reasons beyond the design are `FocusMoved`, `NotAlike`, `StillReading` and `OnlyOneRead`. There is also `Issue::TooBright`.
- A `Summary` is 56 bytes plus 18 per face, little-endian: version `u16`, length `u16`, body. `read` returns `Ok(None)` for another version, which means measure again.
- A `Frame` is about 0.6 MB in memory. Below `SMALLEST` (1000 px) the answer is a gap.
- `LOOK_ALIKE` is 10 bits. Re-saving, light, blur and small turns stay within 8; other scenes start at 22.
- `words::all()` lists every template for translation. The keys reach `tr` through variables, so the translation gap scanner won't find them itself.

**Limits**
- Eyes and smiles are tuned on synthetic faces. On 5 real portraits with lids closed artificially, 90 % of closed eyes were found and 0 of 540 open eyes were called closed. **I had no photos of really closed eyes, so check this on real ones.**
- Stored-only verdicts are weaker on real pictures: 53 % found at 0.7 px, 90 % at 1.6 px.
- Heavy grain can hide that nothing is sharp.
- Moving a picture 2 % lands near the look-alike limit (one of 8 test scenes went over), and a 4 % move matched only 61 % of the time.
- The hash can't tell a re-save from the next photo in a burst.
- 4 % of unrelated scenes, mostly regular buildings, still line up.
- The night-scene test passes with or without the darkness floor in `tone.rs`, so nothing guards that floor.

**Build machine:** one release build failed because its incremental folder vanished mid-build, with the disk at 93 %. The retry passed.
