# Teststrip: design

Teststrip is a photo manager for people with a lifetime of pictures: a million raws and JPEGs, many of them shot in
bursts, most of them never culled. It is a fork of LightCraft (a pure-Rust photo library and non-destructive raw
developer), so there is a full editor behind the culler. This document says what the fork adds, the rules it keeps, and
the contracts between its parts. It is the source of truth for anyone changing them.

The one-line position: **cull a lifetime, not just a shoot.**

## 1. Rules that never bend

1. **Original bytes are never written.** Files move only in an explicit, reviewed ceremony with a manifest and a way back.
2. **The machine proposes; only the person decides.** No score ever writes a flag, a rating, a label, a sidecar or a
   file. Machine reads are derived when shown, never stored as decisions, and never counted as progress.
3. **Never claim more than was measured.** Below the noise floor the answer is "too close to call". Before a photo has
   been measured the answer is "no read yet". When a read could not be made it says why ("no faces", "eyes too small
   to read"). Silence is never dressed up as "good".
4. **Capture order always.** Scores tint and mark; they never reorder the walk.
5. **Hiding is loud.** Anything that narrows what is shown says how much it hides, permanently, next to what it shows.
6. **One home per fact.** A number is worked out in one function and shown in one place.
7. **A decision requires having seen the photo.** Return acts on a frame that was on screen at decision quality. Pressed
   early it arms, and fires when the frame lands; any other key disarms it. It never rejects a frame that the current run
   or scope is hiding: hidden frames stay as they are and the summary counts them. On the review board a frame counts as
   seen once its row was fully on screen with every picture drawn; the end card says how many were decided there.
8. **Undo takes back a gesture.** A stack commit, a board page and a cleanup each undo as one step, and undo puts you back
   where you were.
9. **Nothing slow in the frame path.** No scan, stat, decode or count over the library while drawing or handling a key.
10. **A run is safe to leave.** Quit, crash or unplug the drive: decisions are in the catalog and the place is kept.

## 2. Words

| Word | Meaning |
|---|---|
| **photo** | One exposure. A raw and its camera JPEG are one photo (the raw leads; section 4.2) |
| **stop** | What the walk stops at: a stack, or a photo on its own |
| **stack** | Frames that belong together: a burst, a bracket, a look-alike re-shoot, or a stack made by hand |
| **run** | A pass over a batch of photos, stop by stop. Any source can start one: a search, an import, a folder, a day |
| **staged frame** | The photo on the stage |
| **✦ recommended** | The one frame of a stack that measurably beats the others. At most one; often none |
| **read** | What was measured about a photo: focus, motion, exposure, faces |
| **verdict** | What the reads of a stack say when compared with each other |
| **backlog** | Everything in the library that nobody has decided about |

Interface words: photos (never "assets" or "images"), "Not analyzed yet", "too close to call", "Find Best Shots",
"Cull These". Not in the interface: signals, provider, scope (as jargon), copilot, autopilot, pipeline names, raw floats.

## 3. Shape

```
L1  cull    stops, the run, prefetch order, board pages, backlog, taste          pure; ids are u64
L1  reads   focus, motion, exposure, look-alike hash, alignment, stack verdicts  pure; pixels in, facts out
L3  catalog columns, stop index, raw+JPEG pairs, segmented storage               1M photos
L3  preview pack files for thumbnails and cull previews (section 4.5)
L4  engine  cull.* reads.* archive.* commands, reads worker, stores, ingest
L5  ui-egui the Cull view, review board, backlog, sources and lenses, archive views
```

Everything the interface does is an engine command, so the command line, MCP and tests can do it too.

## 4. The catalog at a million photos

### 4.1 Budgets (1,000,000 photos, a third of presses in bursts, release build, 4 cores)

| Action | LightCraft 0.24 | Budget |
|---|---|---|
| Open the library | 20.4 s | under 4 s |
| Snapshot after a cull | 9.7 s, whole library | under 0.5 s, only what changed |
| Catalog bytes per photo on disk | 3,494 | under 500 |
| All photos by capture date | 1,017 ms | under 60 ms |
| Flag one photo and refresh the view | 319 ms | under 5 ms |
| Collapse or expand one stack | full re-query | under 10 ms |
| Memory once open | 2.2 GB | no more than that, with the columns |

Measured by `crates/catalog/examples/archive_bench.rs`, which is also how changes are judged.

### 4.2 One exposure, one photo

A raw and a camera JPEG/HEIF with the same folder and stem, whose capture times agree when both are known and whose
cameras agree when both are known, are one photo. The raw leads; the JPEG is its *companion*. This is a derived index
(`Catalog::companion_of`, `Catalog::companions`), not a stored field. Companions are always folded out of exposure lists and
counts, with an explicit file list and an individual Detail inspection route. The saved `pairs` setting is a separate
action policy: new journals link supported flags, ratings, labels and file gestures across the exposure; old journals with
the policy off retain the original exact-file action scope. Changing the policy never separates the visible exposure or
rewrites prior decisions. Mixed file decisions remain inspectable; implicit Cull proposals leave conflicting flags alone. Exposure lists, their counts, and display marks show Pick if any member is picked, Reject only if every member is rejected, and Open otherwise. Physical flag values and exact-file archive eligibility remain independent.
A frozen run records exact exposure membership and action policy, and an older or changed scope must be restarted explicitly
when the membership cannot be proved unchanged. "JPEG" and "raw" in a search look at the companions too: a pair is both.
An edited export (a TIFF, or a JPEG whose capture time or pixel shape differs) is never a companion.

### 4.3 Stops

One partition of the library, used by the grid, the run, navigation, search and counts. Built by `lightcraft_cull::stops`
from plain facts; hand edits win. Order: capture time with fractions, then file number, then path.

- **Same stack** when the same camera body (serial, else make and model) pressed again within `gap` (2 s by default), or within
  4x the stack's own running median interval, up to 10 s; never across bodies or folders-with-different-days. A pace takes three
  photos to have, and one slower than `gap` is not a burst's. A burst goes on in another folder of the same day only when the file
  numbers run on, as when the camera fills a folder: a copy of the photos in another folder is a stack of its own.
- **Brackets** (three or more exposures in even steps) are one stack even at a slower pace. A stack is a bracket only when it is one
  bracket after another and nothing else: a burst in which the exposure dial was turned is still a burst.
- **Look-alike re-shoots** are joined when the look-alike hash says "same picture" and the gap is short of 5 minutes, or
  when there is no capture time at all and the files are neighbours in one folder. Marked as such.
- **A date somebody typed**, as on scans, is no capture time: more than 120 photos from one camera at the very same time are
  joined only when they look alike.
- **By hand**: a stack in the catalog (`Stack`) is one stop whatever the clock says. `Break`/`Join` hints on a photo
  (`Photo::stop_hint`) split a stack before a photo or glue it to the one before: the photo before it from the same camera and
  folder, in a hand-made stack or not, or when that is out of reach the stop before it in the walk.
- A stack longer than 400 frames or 5 minutes is cut at its longest pause.

Every stop knows why it is one: `Single, Burst, Bracket, LookAlike, ByHand`.

Stops are derived, never stored; only hand-made stacks and hints are. Look-alike hashes arrive for days while a library is
being read, so the partition can change: the catalog publishes a generation, a run keeps the stops it started with, and
anything that remembers a stop (what is expanded, a link) names it by its first frame, never by its position.

Capture order is: capture time with fractions, then file name in natural order, then when it was added, then id. The frames of
a stack are in capture order even when the library is shown newest first.

### 4.4 Files on disk

`catalog.snap` is a small manifest and the only commit point; photos are in compressed, immutable files in `catalog.segments/`; `catalog.log`
holds what came after. A small library (up to 2,000 settings) stays in one `catalog.snap`. (The folder isn't named `segments`: LightCraft tells
its own next layout by that name, and an upgrade that was cut short must leave a library it still opens.) Teststrip numbers its formats from 1001, so neither app can misread the other's library. Everything that can be measured or made again
(previews, reads, look-alike hashes, checksums, the record of imports) is kept beside the catalog in files of its own, keyed by what
the photo was when first seen (`Photo::quick_hash`, else `content_hash`), and never on the photo record.

```rust
impl Journal {
    /// Refuses a damaged library (`CatalogError::Damaged` names the file and its photos) and writes nothing.
    pub fn open_with(store, policy, progress: &Arc<LoadProgress>, resolve) -> Result<(Journal, Catalog, LoadReport)>;
    /// Opens it all the same: a file that can't be read is replaced by the last whole one, `LoadReport::lost` says which.
    pub fn open_mended(store, policy, progress, resolve) -> Result<(Journal, Catalog, LoadReport)>;
    /// The library's earlier states, newest first; one of them to look at; the library put back to it.
    pub fn points(store: &mut dyn Store) -> Result<Vec<Point>>;
    pub fn open_point(store: &mut dyn Store, name: &str, progress) -> Result<Catalog>;
    pub fn restore(&mut self, current: &Catalog, name: &str, progress) -> Result<Catalog>;
}
```

### 4.5 Preview packs

`lightcraft_preview::pack` keeps a million thumbnails and the cull previews in a few files of some 256 MB each, in a folder of their own.
Finding one touches no disk; reading one is one positioned read, checked against its checksum and its key.

```rust
pub enum Kind { Thumb, Cull }                            // each with packs, a budget and a version of its own
pub enum Class { Rest, Recent, Keep, Run }               // what goes first when room runs out: the lowest, then the longest unused
impl PackStore {                                         // every method takes &self, from any thread
    pub fn open(dir: &Path, options: &Options) -> Result<PackStore, OpenError>;
    pub fn access(&self) -> Access;                      // ReadWrite, or ReadOnly(InUse | DiskFull | Closed | Retired | Failed)
    pub fn contains(&self, kind: Kind, key: Hash128) -> bool;                    // no disk access
    pub fn get(&self, kind: Kind, key: Hash128) -> Option<Picture>;
    pub fn get_many(&self, kind: Kind, keys: &[Hash128], each: impl FnMut(usize, Option<Picture>));   // in disk order
    pub fn put(&self, kind: Kind, key: Hash128, size: (u32, u32), bytes: &[u8], class: Class) -> Result<(), PackError>;
    pub fn remove(&self, kind: Kind, keys: &[Hash128]) -> Result<usize, PackError>;
    pub fn set_class(&self, kind: Kind, keys: &[Hash128], class: Class) -> usize;
    pub fn room(&self, kind: Kind, class: Class) -> Room;                        // what fits, and what would make way
    pub fn tidy(&self, bytes: usize) -> Result<Tidied, PackError>;               // one small step of upkeep, for a worker
}
```

- A key names one content: another rendering of a photo has another key. Changing what makes a kind's pictures means a new `version`,
  which drops that kind and leaves the other alone.
- When a kind's budget is used up, a put drops what matters least, up to its own class and never above; when that is not enough it says
  `NoRoom` and drops nothing. A worker that makes pictures ahead of need stops when `room().free` runs out.
- The packs are the truth and the index file a shortcut: it can be lost, old, or damaged. A crash costs the picture being written.
- Whatever is damaged or gone on disk is a miss, `contains` says so from then on, and the picture is made again. It is never another
  photo's picture. A folder that is merely away (an unplugged drive, a closed gate) costs nothing.
- One process writes. Another one that opens the folder reads what is there; what is moved or dropped later is a miss to it.

## 5. `lightcraft-cull` (L1, pure)

`Key = u64` (the photo id). No I/O, no clock, no threads. Compiles for wasm.

```rust
pub mod stops {
    pub struct Shot { pub key: Key, pub at_ms: Option<i64>, pub body: u32, pub folder: u32, pub number: Option<u32>,
                      pub bias_thirds: Option<i8>, pub hint: Hint, pub hand: Option<u32> }
    pub enum Hint { None, Break, Join }
    pub struct Rules { pub gap_ms: i64, pub max_gap_ms: i64, pub max_frames: usize, pub max_span_ms: i64, pub reshoot_ms: i64,
                       pub max_at_once: usize }
    pub enum Why { Single, Burst, Bracket, LookAlike, ByHand }
    /// Flat, with the way from a photo to its stop. 1M photos cost ~25 MB.
    pub struct Stops { .. }
    impl Stops {
        pub fn len / photos / stacks / photos_in_stacks(&self) -> usize;
        pub fn frames(&self, stop: usize) -> &[Key];  pub fn first(&self, stop: usize) -> Option<Key>;  pub fn why(&self, stop: usize) -> Why;
        pub fn when(&self, stop: usize) -> Option<When>;  pub fn from_time(&self, at_ms: i64) -> usize;
        pub fn stop_of(&self, key: Key) -> Option<usize>;  pub fn locate(&self, key: Key) -> Option<(usize, usize)>;
        pub fn left_out(&self, stop: usize) -> impl Iterator<Item = Key>;             // what `restrict` took from it
        pub fn select(&self, stops: &[u32]) -> Stops;  pub fn restrict_to(&self, keys: &[Key]) -> Stops;
        /// Photos came, went, were edited or hashed: as good as `split` over the whole library, at the cost of the days they are in.
        pub fn replace(&mut self, changed: &[Key], facts: &dyn Fn(Key) -> Option<Shot>, alike: ..) -> Vec<Patch>;
    }
    /// `shots` in any order. `alike(a, b)` is Some(true) only when the pictures are known to look the same.
    pub fn split(shots: &[Shot], rules: &Rules, alike: &dyn Fn(Key, Key) -> Option<bool>) -> Stops;
    /// The stops of a subset, keeping the library's partition: a stop with some frames left out keeps the rest together.
    pub fn restrict(stops: &Stops, keep: &dyn Fn(Key) -> bool) -> Stops;
    pub fn looks_alike(a: u64, b: u64) -> bool;                // two look-alike hashes
}

pub mod run {
    pub enum Mark { None, Pick, Reject }                       // the person's decision, nothing else
    pub enum Scope { All, Undecided, Picks, Rejects, Skipped, NeverSeen }
    pub struct Place { pub stop: u32, pub frame: u32 }
    pub struct Counts { pub photos, pub stops, pub picked, pub rejected, pub undecided, pub skipped, pub never_seen }   // disjoint
    pub struct Run { .. }                                      // stops, place, marks, seen, skipped, scope, auto_advance, land_on_best
    pub enum Moved { To(Place), Edge, Finished }               // Edge: clamped, say so; Finished: show the end card
    impl Run {
        pub fn new(stops: Stops, marks: impl Fn(Key) -> Mark) -> Run;
        pub fn set_best(&mut self, stop: u32, best: Option<Key>);   // from verdicts; only affects where a stop is entered
        pub fn next_stop / prev_stop / next_frame / prev_frame / go(Place) / go_to(Key) / go_to_stop(u32) (&mut self, ..) -> Moved;
        pub fn set_scope(&mut self, scope: Scope) -> Moved;     // stays near;  review(scope) begins it from the start
        pub fn skip(&mut self) -> Moved;                        // never decides
        /// What Return means here. Does not change the run: the caller applies it to the catalog, then calls `committed`.
        pub fn plan_commit(&self) -> Option<Commit>;            // Commit { stop, keep, was_rejected, also_kept, exposures, reject, left_out, single }
        pub fn committed(&mut self) -> Moved;
        pub fn decided(&mut self, key: Key, mark: Mark, advance: bool) -> Moved;
        pub fn sync(&mut self, changed: &[Key], marks: impl Fn(Key) -> Mark);   // decisions made elsewhere, undo, redo
        pub fn marked_on_board(&mut self, marks: impl IntoIterator<Item = (Key, Mark)>) -> bool;   // true: show the end card
        pub fn see(&mut self, photos: &[Key]);                  // on screen without the walk landing on them
        pub fn drop_photos(&mut self, gone: &dyn Fn(Key) -> bool);  pub fn restack(&mut self, stops: Stops);
        pub fn counts(&self) -> &Counts;  pub fn position(&self) -> Position;   // both O(1) or nearly
        pub fn warm(&self, stops_ahead: usize) -> Vec<Key>;     // what to have ready, nearest need first
        pub fn save(&self) -> Saved;  pub fn restore(stops: Stops, saved: &Saved, marks: ..) -> Run;
    }
    pub struct Arm { .. }                                      // Return pressed early: press, landed, staged, disarm
}
pub mod board;    // pages of stacks for the review board: rows, proposals, what a page commit would do
pub mod backlog;  // shoots, their value, sittings, time left from the person's own pace
pub mod taste;    // learns from committed stacks, on this machine; reports how often it agreed; breaks ties only
```

Behaviour, exactly:

- **Entering a stop** lands on its recommended frame when `land_on_best` and it is in scope, else its first frame in scope.
- **Frames** (up/down) clamp inside a stack; on a photo standing alone they walk to the next/previous photo, so no key is dead.
- **Deciding** (P/X) with auto-advance goes to the next undecided frame after this one in the stack, then wraps to earlier
  undecided ones, then to the next stop. Clearing (U) never advances. Without auto-advance nothing moves.
- **Commit** (Return): the staged frame becomes a pick even if it was rejected; frames already picked stay picked; undecided
  siblings become rejects; then the next stop. On a photo standing alone it is pick and advance.
- **A bracket is one picture**: Return keeps all its exposures that were not turned down (`Commit::exposures`), and the key hint says so
  ("keep all 5 exposures"). A row of the review board starts with all of them kept. Nothing is recommended in a bracket or learned from it.
- **Return never rejects what is hidden**: a sibling outside the scope, or left out of the run, keeps the state it has; `Commit::left_out` lists them.
- **Skip** (Space) marks an undecided frame skipped and goes to the next frame in scope, then the next stop.
- **Finishing** is walking past the last stop in scope, or having decided or skipped every photo of the run. The second is said once,
  unless the first already showed it, and once more when the skipped photos are decided too. It never cuts short a second look at the
  picks, the rejects or the skipped photos.
- **Changing the scope** stays on the staged photo when it is still shown, else enters the same stop, else the next one that shows
  anything, else the one before. The same finds a stand-in when the staged photo has gone from the library.
- **What was never seen** is a scope a photo stays in once it is seen, until it is decided or the scope is chosen again.
- **Counts** are disjoint and add up to the total, in this precedence: picked, rejected, never seen, skipped, undecided.
- **Warm order**: the staged frame; the rest of its stack forward; then backward, nearest first; the landing frames of the next
  three stops; the previous stop's landing frame; the siblings of the next stop.

## 6. `lightcraft-reads` (L1, pure)

Input is an upright sRGB picture at 2048 px long edge (camera preview, JPEG or render) plus face boxes and a focus point when
known. Everything is compared **within a stack**, between frames of the same size and the same kind of source; absolute
words are used only at the extremes.

```rust
pub const VERSION: u16;                                       // numbers of another version are measured again, never compared
pub struct Input<'a> { pub rgb: &'a [u8], pub width: usize, pub height: usize, pub faces: &'a [FaceIn],
                       pub focus_point: Option<Rect>, pub source: Source, pub bias_thirds: Option<i8> }
pub struct FaceIn { pub rect: Rect, pub landmarks: Option<[(f32, f32); 5]>, pub who: Option<u64> }
pub fn measure(input: &Input) -> Frame;                       // tiles, noise, clipping, tone, hash, faces: ~0.6 MB, for the stack at hand
impl Frame { pub fn summary(&self) -> &Summary; }
pub struct Summary { .. }                                     // what is stored: 92 bytes (v2), and 18 for each face
impl Summary { pub fn write(&self, out: &mut Vec<u8>); pub fn read(bytes: &mut &[u8]) -> Result<Option<Self>, Damaged>;
               pub fn is_current(&self) -> bool; pub fn look(&self) -> Option<u64>; pub fn faces(&self) -> &[FaceSummary]; .. }
pub const LOOK_ALIKE: u32; pub fn apart(a: u64, b: u64) -> u32;   // fingerprints of `look`: this many bits apart look alike

pub enum Reading<'a> { Missing, Stored(&'a Summary), Full(&'a Frame) }
pub fn judge(readings: &[Reading]) -> Verdict;                // the one way to a verdict; the next two are short for it
pub fn verdict(frames: &[&Frame]) -> Verdict;
pub fn verdict_stored(frames: &[Option<&Summary>]) -> Verdict;    // weaker, and says so: `early`
pub struct Verdict { pub best: Best, pub reason: Reason, pub frames: Vec<FrameVerdict>, pub people: Vec<Person>, pub early: bool }
pub enum Best { Clear(usize), Tied(Vec<usize>), Unread }      // only Clear earns the ✦
pub struct FrameVerdict { pub standing: Option<f32> /* 1 best .. 0 worst */, pub issues: Vec<Issue>, pub region: Option<Region>,
                          pub focus: Cue, pub motion: Cue, pub light: Cue, pub faces: Vec<FaceCard> }
pub enum Issue { SoftSubject, SoftFrame, CameraShake, SubjectMotion, BlownFace, BlownArea, TooDark, TooBright, EyesClosed /* tentative */ }
pub struct Cue { pub level: Option<Level>, pub gap: Option<Gap> }     // Poor, Fair or Good, or why there is none
pub struct FaceCard { pub person: Option<usize>, pub prominent: bool, pub version: Version, pub eyes: Cue, pub sharpness: Cue,
                      pub facing: Cue, pub light: Cue, pub bigger_smile: bool }
pub struct Person { pub faces: Vec<Option<usize>>, pub prominent: bool, pub best: Option<usize> }
pub mod words;                                                // all of it in English templates: verdict, standing, issue, cue, gap, ..

pub fn align(a: &Frame, b: &Frame) -> Option<Shift>;          // phase correlation on a small luma plane
pub fn compare(a: &Frame, b: &Frame) -> Option<Delta>;        // paired tiles, noise floor
```

- Focus is pooled two-scale gradient energy per tile, noise-corrected, so contrast and exposure cancel out.
- The region judged: eyes, face, focus point, sharpest connected area, whole frame, in that order. The one used is recorded and shown.
- A frame beats another only if the median paired difference exceeds a fixed floor, what grain and light can add to it, and 2.5
  standard errors.
- A lead does not count when something in one piece (three tiles, about 200 px, or two adjacent tiles with a much stronger paired difference) is clearly sharper in the other frame, or when the
  subject is known and the other frame is the sharper one there: sharp in different places is a tie, whatever the background says.
  Stored reads keep a compact local-detail map, so regional uncertainty also vetoes an early winner. A coarse luminance map corroborates
  moderate changes in the look-alike fingerprint; a fingerprint alone cannot represent all changes due to blur and slight panning.
- Issues come first, then focus. No weighted sum: a sum hides which read decided.
- Light is held against the other frames of the same scene, and only what is well clear of the threshold in the other frame
  decides. Absolute words need a picture with next to nothing lit, or nearly all of it blown.
- A bracket (three frames or more, each with another exposure step than the one before) has no winner and no issues of light.
- A guess is `EyesClosed`: it narrows a tie down (`Tied` with the open-eyed ones) and never earns the ✦. A face too soft to read
  has no guess about its eyes. The comparison uses upper-ranked visible eye openness, so a short burst with mostly closed eyes does not define closed eyes as normal.
- Movement is named only when one direction clearly lost more than the other in the whole area and in both halves of it. The
  camera is blamed only when the whole picture shows it.
- The reason is data (`Sharper { percent, over }`, `OthersHaveIssues { issue, over }`, `TooClose { tied }`, `FocusMoved { tied }`,
  `NotAlike { tied }`, `NoDetail`, `Bracket`, `StillReading { read, of }`, `OnlyOneRead`), turned into words in one place.
- `Missing` means not read yet, and there is no verdict while one is: a file that cannot be read has to be left out.

## 7. Engine

### 7.1 Run commands

`cull.start {ids?, name?, source?, order?: capture|backlog}`, `cull.state`, `cull.runs`, `cull.resume {run?}`, `cull.close`, `cull.discard {run}`,
`cull.nextStop`, `cull.previousStop`, `cull.nextFrame`, `cull.previousFrame`, `cull.go {photo|stop, frame?}`, `cull.skip`,
`cull.pick`, `cull.reject`, `cull.clear`, `cull.rate {rating}`, `cull.label {label}`, `cull.commit {photo?}`,
`cull.scope {scope?}`, `cull.option {autoAdvance?, landOnBest?, plain?}`, `cull.summary`, `cull.keep {left|right}` (A/B),
`cull.board {page?, rows?}`, `cull.boardCommit {rows: [{stop, keep: [ids]}]}`, `cull.splitStack {photo}`, `cull.joinStack {photo}`,
`backlog.shoots {by?, order?}`, `backlog.summary`, `backlog.sitting {minutes?, order?}` (starts a run).

A run lives beside the library in `cull-runs/`: its membership once, its place often. Decisions are ordinary flags in the
catalog, so losing a run file loses only the place.

### 7.2 Reads

A background worker reads the photos that matter first: the staged stack, the rest of the run, new imports, then the library.
One decode makes everything: the cull preview, the thumbnail, the face boxes and the reads. 256 px thumbnails are kept for
the whole library; 2048 px cull previews for runs, recent imports and undecided photos, within a budget the person can see and change. Results go to `reads/` beside the library, keyed by
photo and content and versioned; never to the catalog, its log or the undo history. `reads.state`, `reads.scan {ids?, wait?}`,
`reads.of {id}`, `reads.pause {on}`.

### 7.3 Archive

- **Adding an archive in place** reads headers only, streams, survives a hung drive, has no entry limit, skips system folders,
  resumes, and accounts for files: found = added + already here + refused (with reasons) + waiting while an import runs.
  `ingest.start {paths, exclude?, keywords?, album?, wait?}`, `ingest.state`, `ingest.pump {budgetMs?}`, `ingest.pause`,
  `ingest.resume {id?, wait?}`, `ingest.cancel`, `ingest.sessions`, `ingest.report {id, format?}`, `ingest.retry {id, wait?}`.
  The append-only `ingests/<id>.jsonl` ledger records root identities, completed folders, incomplete folder counts, refusals,
  and state transitions. Resume revisits incomplete folders; retry handles refusals of finished imports. A history step
  removes only photos added since that step began, so a reopened library's existing photos survive undoing a later retry.
- **An older Teststrip library** (the Mac app's SQLite file) and its sidecars (`ts:Pick`, `ts:Rotation`) bring their picks, rejects, stars, labels,
  keywords and people with them: `library.importTeststrip`. Its unconfirmed machine labels are left behind.
- **Volumes** have an identity. A photo on an unplugged drive is offline, not missing; browsing, searching and culling keep working.
- **Integrity**: a full checksum per file, re-verified slowly and resumably; a changed file whose date did not change is reported as damage.
- **Duplicates** across the whole library: same bytes, and same picture re-saved. Never auto-rejected.
- **Cleanup**: a ceremony over photos the person rejected. Exact list, bytes per drive, warnings (last copy, rated, edited, the only
  photo of a person), move to Trash or a folder, manifest written before anything moves, put back later, across restarts.
- **Library backups**: rolling, verified, incremental copies of the catalog.

`archive.volumes`, `archive.storage {by}`, `archive.verify {scope?}`, `archive.duplicates {kind}`, `archive.cleanupPlan {ids?}`,
`archive.cleanup {plan, to}`, `archive.putBack {receipt}`, `archive.receipts`, `library.backupNow {directory}`.

Catalog-only backup and recovery commands (native): `library.backupPoints {path?}` lists on-drive earlier states
without opening a damaged library; `library.previewPoint {point}` reports its photo count; `library.restorePoint {point, confirm:true}`
retains the current catalog first and reloads the session. `library.openMended {path, confirm:true}` opens a damaged
library from surviving files and reports loss. `library.backupNow {directory}` copies the catalog to a dedicated
non-overlapping backup folder, keeping rolling points and independently copied immutable segments; `library.backups {directory}`
lists points, `library.verifyBackup {directory, point?}` reads a chosen backup (newest if omitted), and
`library.restoreBackup {directory, point?, confirm:true}` restores it while preserving the current catalog. These are catalog-only,
not backups of originals, sidecars, preferences, culling run state or previews, and require exclusive native locks.
Backups are currently run by an explicit command; scheduled automatic backup and a nonblocking progress UI are separate work.
Restoring from a backup with a different destination library is an explicit replacement of that library's catalog only.

## 8. Interface

### 8.1 Sources and lenses

Pick **what** in the sidebar (all photos, the backlog, imports, folders, albums, dates, a search) and **how** at the top (Cull, Grid,
Loupe, Compare, Map, People). Changing one never changes the other; filters stay on. A line under the search box always accounts for
the current source: `854 photos · 326 stacks · 15 picked · 5 rejected · 12 skipped · 834 to go · 11 hidden by filters`.

### 8.2 The Cull view

```
+---------+-------------------------------------------+------------+
| STACK   |                                           | FACES      |
| rail    |                  STAGE                    | cards      |
| current |             the photo, nothing else       +------------+
| stack   |                                           | WHOLE PHOTO|
+---------+-------------------------------------------+------------+
| RUN STRIP: one item per stop                                     |
| 47 of 211 · stack 12 of 63 · frame 3 of 17 · name  [progress]    |
| key hints                                                        |
+------------------------------------------------------------------+
```

- Left: only the stack being worked on, in capture order; standing as a tint on the bottom edge; ✦ on the recommendation; decisions as
  letter and tint. Header is machine facts: `IMG_0412–0417 · 6 · 14:02`.
- Right: machine reads and nothing else. Space is reserved, so nothing moves between frames.
- Bottom: where you are in the run. Progress counts decisions the person made.
- It starts with a card (what is in the batch, what to show, two switches) and ends with a card (what was picked, rejected, left, skipped,
  never seen; each a key away; what to do with picks and rejects).

### 8.3 Keys in the Cull view

Right/L, Left/H stops · Down/J, Up/K frames · Space skip · P pick · X reject · U clear · Return keep this, reject the rest, next ·
1-5/0 stars · 6-9/V colour labels, `-` clears · Z 100 %, locked across the stack · Shift+Z next face · I photo details · / reads panel ·
F background faces · A auto-advance · S what to show · G stack as a grid · C compare · B side by side, `,` keep left `.` keep right ·
R review board · Backspace or Ctrl/Cmd+Z undo · ? all keys · Esc back. All can be changed. Everything also has a pointer target.

### 8.4 The review board

Many stacks on a page, one row each. A row with a clear recommendation has it outlined as the proposed keep; a row that is too close to
call has none and must be chosen. Arrow keys move, Space toggles a keep, Return commits the page: only rows that were on screen, and only
rows with a keep, as one undo step. Rows without a keep are left alone and stay in the backlog.

A row says how many photos of its stack it does not show; they are never rejected from here. When a photo of a row was decided elsewhere
since the row was shown, or its recommendation changed, Return leaves the row alone until it has been on screen as it is now, unless the
person chose its keeps: those stay as chosen.

### 8.5 The backlog

A calendar of the library, one cell per day, coloured by how much is undecided. Click a day to cull it. Beside it: the next sitting
("10 minutes: 38 stacks from March 2016"), hours left at the person's own pace, and gigabytes held by rejects.

## 9. What stays LightCraft

Developing, export, maps, people, albums, keywords, Lightroom import and MCP are inherited. Crates keep their `lightcraft-` names so
upstream fixes merge. Upstream's commands, tests and file formats keep working; a LightCraft library opens here (it is upgraded, and the
old files are kept). The product identity is in `crates/product`; the engine re-exports it as `lightcraft_engine::product`.
