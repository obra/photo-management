# reads: where it stopped

An audit of the branch `paused/reads`, made on 25 December 2026 without changing it.

lightcraft-reads is a pure Rust crate that measures focus, movement, light, faces and look-alikes in a 2048 px picture, compares the frames of a stack, and either names the best frame or says "too close to call". Five commits on wip/reads (HEAD 0060e086f) hold a version that covers the whole spec and passed its 33 tests, but a reviewer with its own test pictures then found it naming winners without evidence. The reviewer rewrote the verdict rules in 20 files and was stopped before compiling the last edits, so those edits are uncommitted locally and saved only in the "Paused" commit on branch paused/reads (dfb6657f0). I tested that current state: it compiles, clippy and wasm32 pass, but 5 of 45 tests fail, one of them a regression, and the formatter wants changes. The new rules remove nearly all the false winners, but they also refuse some clear cases: on 24 simulated stops made from real photos, the right winner was found in 6 of 10 bursts instead of 9, with no wrong winner in a burst either time. The crate is not on the main line (which has only an empty stub) and no engine code calls it yet.

## Done

- All items below exist in the current state of paused/reads. Paths are under crates/reads/ unless they start with docs/.
- measure(): luma, two-scale gradient energy, grain, tone, hash and faces from one Input; nothing outside Input is read (src/measure.rs, src/kernels.rs, src/cells.rs, src/input.rs)
- align(): phase correlation on a small brightness plane (src/fft.rs, src/align.rs)
- compare(): paired tiles, a noise floor, and the region judged in the order eyes, face, focus point, sharpest area, whole (src/compare.rs)
- verdict() / judge() / verdict_stored(): Clear, Tied or Unread, with a reason as data, per-frame issues, standing and cues (src/verdict.rs, src/stack.rs)
- Motion against defocus, with a direction. The angle is in Delta.softness, not in FrameVerdict (src/smear.rs)
- Blown and dark areas, judged on the subject first (src/tone.rs, src/exposure.rs)
- Face reads: sharpness at the eyes, light on the face, facing from five landmarks, and tentative 'eyes may be closed' and 'bigger smile' relative to the same person in the stack (src/face.rs, src/eyes.rs, src/faces.rs)
- Following faces from frame to frame after alignment; FaceCard has person, version (Best/Shared/Behind/Unknown) and four levels, each with a reason when missing (src/track.rs, src/faces.rs)
- 64-bit look-alike hash with the exported threshold LOOK_ALIKE = 10, the same number as ALIKE_BITS in crates/cull/src/stops/mod.rs:381 (src/hash.rs)
- Summary, the stored form: 56 bytes plus 18 per face (146 with 5 faces), versioned, hand-written little-endian; damaged data is an error, another version reads as None (src/summary.rs)
- words: all English templates plus arguments in one place, and words::all() for the translators (src/words.rs)
- forbid(unsafe_code), no unwrap or panic outside tests, builds for wasm32 (src/lib.rs)
- Bench that prints error rates and timings (examples/reads_bench.rs)
- Integration tests on generated pictures (tests/it/*.rs, tests/support/synth.rs)
- Speed targets hold in release on the current code, 2048 px, one core of a busy 4-core machine: measure with 5 faces 16-22 ms (budget 60), compare 2.7 ms (budget 5), verdict on 6 frames 17-18 ms, 0.02 ms from stored reads
- False winners under 2 % on the current code: 0 of 120 equal pairs and 0 of 30 equal stacks of 5 with the author's generator, 0 of 60 equal stacks with the reviewer's generator. The committed code had 3 of 60 (5 %) on the reviewer's generator
- docs/design.md section 6 is rewritten to match the new rules (on paused/reads only)

## Not done

- The review is not finished. The reviewer's edits (20 files, +822/-407) change: Input::about is gone, with source and bias_thirds now direct fields and shutter/focal dropped; camera shake is no longer named on a single photo; the noise floor is raised and allows for light differences; a frame that is sharper in one connected place elsewhere makes a tie; exposure brackets have no winner; eyes are not read on soft faces; closed eyes only narrow a tie; frames are lined up with the most typical frame. They are written and compile, but 5 tests fail
- Verdicts from stored Summaries alone do not follow the new rules: stored() in crates/reads/src/stack.rs has no check for a small patch that is sharper elsewhere, so early verdicts still praise a sharp background
- No agreed false-winner rate for the final rules on a large sample: the author's 480 pairs and 120 stacks were run on the committed code only, my runs on the current code are smaller
- The three real-picture observations in feedback-reads.md are fixed only in the uncommitted edits, and no regression test uses those pictures
- Eyes and smiles were tuned on synthetic faces only; no photo of really closed eyes was available
- Nothing calls the crate: the engine's reads worker (docs/design.md section 7) does not exist
- The keys in words::all() reach the translation function through variables, so the author expects the translation gap scanner to miss them; nothing registers them yet

## Open defects and doubts

- OBSERVATION 1, eagle DSC_0412, defocus called camera shake: the committed code still does it. The current code does not: it says SoftFrame, focus Poor, motion 'cause not clear'. Side effect: truly shaken frames are named less often (DSC_0413 is now SubjectMotion, DSC_0421 only 'soft, cause not clear')
- OBSERVATION 2, portrait DSC_0419, 'eyes closed' on a very soft face: the committed code still does it. The current code does not: eyes have the gap TooSoft. Side effect: with two of four faces too soft, the other two now say 'too few frames' instead of Good
- OBSERVATION 3, bracket called 'Too close to call': the committed code still does it and calls the third frame blown out. The current code says 'Exposure bracket', all tied, no light issues, but only when Input.bias_thirds is given. Leftover: the +2 frame's focus and motion cues say 'Sharp in a different place'
- REGRESSION, tests/it/focus.rs:193 stored_reads_find_plain_blur_and_say_that_they_are_early: 6 of 8 found, 80 % needed (scenes 0 and 5 missed). It passed at 0060e086f. The bench agrees: one sharp of 5, others 1.6 px softer, from stored reads: 100 % right committed (12 scenes), 67 % now (12 and 30 scenes). Cause not proven; suspects are the change to noise() in src/kernels.rs (dark blocks left out) and the ANOTHER_SCENE = 20 gate in src/stack.rs (one large-pan stack of mine was refused as NotAlike)
- FAILING, focus.rs:225 a_sharp_background_is_no_reason_to_praise_a_soft_subject (new): a small soft subject that nobody marked still gives Clear(1), 'Sharper 99 %', in scenes 0, 1 and 2
- FAILING, focus.rs:244 a_frame_blurred_beyond_recognition_still_loses (new): blur 22 px gives a tie (FocusMoved) although the other frame is marked SoftFrame. My reading: only_one_sharp is asked only when there is no Delta, and here there is one with elsewhere set. A similar miss on a real photo: one sharp, two blurred by 30 px gives 'Too close to call' (the committed code tied too)
- FAILING, light.rs:77 a_small_light_in_the_dark_and_a_thing_on_white_are_no_problem (new): the moon gives Unread/NoDetail with correct light reads; the helper nothing_wrong demands Tied. Probably the expectation is wrong, not the code
- FAILING, people.rs:56 closed_eyes_are_a_guess_that_breaks_ties_only (new assertion): with 2 of 3 frames closed, the 'usual' openness is itself a closed eye, so the open-eyed frame is not preferred
- TOO CAUTIOUS: on the simulated shoot (24 stops made from real photos) the committed code found 9 of 10 clear burst winners, the current code 6; the other 4 are ties. Stop 14 is lost to the new light allowance in compare.rs: a frame blurred by 8.9 px is 0.194 behind but the floor became 0.236. Stops 9, 13 and 20 say 'Sharp in different places' although one frame is best
- When the camera's focus point is known and the frames focus differently (6 cases), the committed code named the wrong frame every time; the current code ties every time and never finds the right one
- Stored-only (early) verdicts still name the frame with the sharp background as Clear in all 18 'soft subject, nobody knows the subject' cases of the reviewer's generator
- Small blur is found less often than before: 0.4 px softer in pairs 47 % (30 scenes) against 75 % on a smaller committed run (12 scenes); 0.7 px 93 % against 100 %
- Two frames of equal sharpness with strongly different grain still get a winner in 2 cases of the reviewer's generator, both naming the cleaner frame
- One bracket of 24 with unknown exposure bias (teton 0/-2/+2) still names a winner
- Summary VERSION is still 1 although two stored fields changed meaning (smear/angle became nearly_blown_area/lit). Harmless while nothing is stored; data written by the committed code would be misread
- The look-alike threshold 10 is written twice, as LOOK_ALIKE here and ALIKE_BITS in cull, with nothing to keep them equal
- reads_bench still asks whether one photo alone is called shaken ('moved by N px: alone'), which the code can no longer say, so that row always reads 'silent'
- Existing test changed by the reviewer: the sharp frame with closed eyes in people.rs now uses blur 0.55 instead of 0.45 and runs 4 seeds; it also asserts more. Check that this is not a weakening
- Limits stated by the author, not re-measured by me: heavy grain can hide that nothing is sharp; a 4 % pan matches the look-alike hash only 61 % of the time; about 4 % of unrelated scenes still line up

## What to do next

1. Start from branch paused/reads, whose files are identical to the reviewer's worktree. Read docs/design.md section 6 there, then src/verdict.rs, src/stack.rs and src/compare.rs. Remove crates/reads/examples/attack.rs from the branch (keep a copy outside the repo: it reads stacks as JSON on standard input and is handy for testing)
2. Fix the regression at tests/it/focus.rs:193 first. Put the old noise() from commit 0060e086f back in src/kernels.rs and rerun; if that is not it, test without the look_related gate in src/stack.rs. Do not lower the 80 % in the test
3. Settle light.rs:77: decide that a moon in a black sky may be Unread/NoDetail and change the test's expectation, or make it a tie
4. Fix people.rs:56 in src/eyes.rs / src/faces.rs so that the 'usual' openness of a person is not taken from closed eyes when most frames are closed
5. Fix focus.rs:244 in src/verdict.rs: a frame that is alone in having any sharpness must win even when a Delta marked 'elsewhere' exists
6. Fix focus.rs:225, and add the same 'sharper in one connected place elsewhere' rule to stored() in src/stack.rs, so that early verdicts stop naming the sharp background. Add a test for the stored case
7. Win back clear winners: soften PER_LIGHT in src/compare.rs, which lets an 8.9 px blur pass as a tie when the light differs, and MOVED_TOGETHER, which ties bursts with one best frame. Target: at least the 9 of 10 burst winners the committed code found, still with no wrong one
8. Ask the owner about two trade-offs: naming camera shake less often in exchange for never calling defocus shake, and a tie instead of a winner when the camera's focus point is known but the frames focus on different places
9. Hide the 'Sharp in a different place' cue inside a bracket, and drop the 'alone' rows from examples/reads_bench.rs
10. Run cq fmt, clippy with -D warnings, the tests and the wasm32 check, then the full bench: cargo run --release -p lightcraft-reads --example reads_bench -- 120 sharpness looks faces. Update the numbers quoted in comments and in docs/design.md
11. Finish the review the spec asks for with a fresh reviewer, then merge to the main line claude/lucid-cray-w0bqot. Keep one source for the look-alike threshold, for example a test in a crate that depends on both
12. Test on real bursts, including photos with really closed eyes, before the interface shows eye or smile cues
13. Build the engine's reads worker and the storage of Summaries (docs/design.md section 7). Raise VERSION whenever stored fields change from then on

## Checks

- **NOT PASSED**: `cq test -p lightcraft-reads (current uncommitted state, same files as paused/reads)`: FAIL, exit 101: 40 passed, 5 failed, 0 ignored, 84 s. Failures: focus.rs:193, focus.rs:225, focus.rs:244, light.rs:77, people.rs:56
- passed: `cq clippy -p lightcraft-reads --all-targets -- -D warnings (current state)`: Pass, exit 0
- passed: `cq check -p lightcraft-reads --target wasm32-unknown-unknown (current state)`: Pass, exit 0. The first attempt waited 49 minutes for a build slot and was replaced by a second one
- **NOT PASSED**: `cq fmt -p lightcraft-reads -- --check (current state)`: FAIL, exit 1: 4 places, three in the scratch file examples/attack.rs and one in src/faces.rs:324
- passed: `cq build --release -p lightcraft-reads --examples (current state)`: Pass, exit 0
- passed: `target/release/examples/reads_bench 30 sharpness, then 30 faces (current state)`: Exit 0. 0 of 120 equal pairs and 0 of 30 equal stacks named a winner. Pairs softer by 0.4/0.7/1/1.6 px: 47/93/100/100 % right, no wrong winner. Stored-only stacks, others softer by 0.7/1/1.6 px: 50/70/67 % right, rest ties. Faces of 60 and 110 px: closed and open eyes 100 % right (synthetic). measure 16-22 ms, compare 2.7 ms, verdict on 6 frames 17-18 ms. A longer run with 60 scenes hit my 560 s limit and gave timings only
- passed: `Reviewer's own generator and the simulated shoot, run against the current code (no pass mark of their own)`: Equal stacks naming a winner 0 of 60 (committed 3); brackets 1 of 24 (committed 9); soft subject nobody marked 0 of 18 (committed 13), but 18 of 18 in early verdicts; faces in front of a background 47 of 48 right in both. Simulated shoot: 6 of 10 burst winners found (committed 9), no wrong burst winner in either
- passed: `cq test -p lightcraft-reads at commit 0060e086f`: Not run by me. The author reports 33 of 33, and the reviewer's transcript shows the same
- **NOT PASSED**: `cargo xtask ci --quick (layers, assets, parity, roots)`: Not run
- passed: `git merge-tree --write-tree claude/lucid-cray-w0bqot paused/reads`: No text conflicts with the main line, docs/design.md included. The merged tree was not built or tested

## API

```
Current state on paused/reads (crate lightcraft_reads):
const VERSION: u16 = 1; const SMALLEST: usize = 1000; const LOOK_ALIKE: u32 = 10; fn apart(a: u64, b: u64) -> u32
struct Rect { x0, y0, x1, y1: f32 }  // 0..1; WHOLE, new, width, height, area, center, moved
struct FaceIn { rect: Rect, landmarks: Option<[(f32, f32); 5]>, who: Option<u64> }
enum Source { Unknown, Preview, File, Render }
struct Input<'a> { rgb: &'a [u8], width: usize, height: usize, faces: &'a [FaceIn], focus_point: Option<Rect>, source: Source, bias_thirds: Option<i8> }
fn measure(&Input) -> Frame;  Frame::summary() -> &Summary
Summary: write(&mut Vec<u8>), read(&mut &[u8]) -> Result<Option<Self>, Damaged> (Ok(None) = another version), is_current(), look() -> Option<u64>, faces() -> &[FaceSummary], size();  FaceSummary::rect()
fn align(&Frame, &Frame) -> Option<Shift>;  fn compare(&Frame, &Frame) -> Option<Delta>
struct Delta { region, detail, floor, tiles, elsewhere, softness, around: Option<Around { detail, softness }>, shift }  // sharper() -> Ordering
enum Region { Eyes, Face, FocusPoint, Sharpest, Whole };  enum Softness { Focus, Unclear, Motion { angle } }
enum Reading<'a> { Missing, Stored(&Summary), Full(&Frame) }
fn judge(&[Reading]) -> Verdict;  fn verdict(&[&Frame]) -> Verdict;  fn verdict_stored(&[Option<&Summary>]) -> Verdict
struct Verdict { best: Best, reason: Reason, frames: Vec<FrameVerdict>, people: Vec<Person>, early: bool }
enum Best { Clear(usize), Tied(Vec<usize>), Unread }
enum Reason { Sharper { percent, over }, OthersHaveIssues { issue, over }, TooClose { tied }, FocusMoved { tied }, NotAlike { tied }, NoDetail, Bracket, StillReading { read, of }, OnlyOneRead }
struct FrameVerdict { standing: Option<f32>, issues: Vec<Issue>, region: Option<Region>, focus: Cue, motion: Cue, light: Cue, faces: Vec<FaceCard> }
enum Issue { SoftSubject, SoftFrame, CameraShake, SubjectMotion, BlownFace, BlownArea, TooDark, TooBright, EyesClosed }  // ALL, is_tentative()
struct Cue { level: Option<Level>, gap: Option<Gap> };  enum Level { Poor, Fair, Good };  enum Gap { 16 reasons }
struct FaceCard { person, prominent, version: Version, eyes: Cue, sharpness: Cue, facing: Cue, light: Cue, bigger_smile };  enum Version { Best, Shared, Behind, Unknown };  struct Person { faces, prominent, best }
mod words { verdict, standing, short, issue, gap, cue(About, Cue), name, region, version, all; EARLY, NO_FACES, BIGGER_SMILE; Phrase { text, args }.fill }
At commit 0060e086f instead: Input.about: About { source, bias_thirds, shutter, focal }, Reason::NotAlike without a field, no NoDetail or Bracket reasons, Delta.around: Option<f32>.
Bench: cargo run --release -p lightcraft-reads --example reads_bench -- [scenes] [sharpness] [looks] [faces] [picture.ppm ...]
```

## Files

- worktree reads - worktree of wip/reads with the uncommitted edits; its files equal the pushed branch paused/reads (dfb6657f0). The scratchpad is temporary, the branch is not
- crates/reads/src/lib.rs - what the crate exports
- crates/reads/src/input.rs, measure.rs - the input and the measuring pass
- crates/reads/src/kernels.rs - filters and noise(), first suspect for the regression
- crates/reads/src/cells.rs, fft.rs, align.rs - tile sums and lining up
- crates/reads/src/compare.rs - two frames, FLOOR, PER_LIGHT, MOVED_TOGETHER
- crates/reads/src/smear.rs - movement against defocus
- crates/reads/src/tone.rs, exposure.rs - blown and dark areas and light issues
- crates/reads/src/face.rs, eyes.rs, faces.rs, track.rs - faces, eyelids, face cards, the same person across frames
- crates/reads/src/stack.rs - lining up a stack, brackets, stored() for early verdicts
- crates/reads/src/verdict.rs - the rules that name a winner; most changed file
- crates/reads/src/summary.rs, hash.rs - the stored form and the look-alike hash
- crates/reads/src/words.rs - every English template
- crates/reads/examples/reads_bench.rs - error rates and timings
- crates/reads/examples/attack.rs - the reviewer's scratch judge, delete before merging
- crates/reads/tests/it/ (focus, hostile, light, people, scene, stored, words) and tests/support/synth.rs - tests and the picture generator
- docs/design.md section 6 - the contract; the rewritten text is on paused/reads only
- crates/cull/src/stops/mod.rs - ALIKE_BITS, the twin of LOOK_ALIKE
- reports/feedback-reads.md - the three observations on real pictures (temporary)
- $WORK/tmp/reads-review/ and $WORK/tmp/audit-reads/rv/ - the reviewer's generator (gen.py, real.py) and the outputs for committed and current code (temporary; save them if they should survive)
