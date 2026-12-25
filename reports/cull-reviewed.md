# cull: reviewed

Second review of `lightcraft-cull`: 14 defects fixed, each listed below. Committed as 9d776cf02 on wip/cull, status clean, not pushed. Worktree: worktree cull. The only file touched outside the crate is docs/design.md (sections 4.3, 5, 8.4).

## Checks on the final code
- `cq fmt --check`, `cq clippy --all-targets -D warnings` and `cq check --target wasm32-unknown-unknown` pass.
- `cq test -p lightcraft-cull`: 92 passed (4 unit, 88 integration), 0 ignored.
- Stress, release build: 200,000 random key sequences against a slow model of the run, and 200,000 random edits of `replace` against a fresh `split`. No differences.
- Not run: any other crate. `catalog` and `engine` list this crate in Cargo.toml, but no Rust source outside it uses it yet.

## Defects fixed
Each has a test unless noted. I saw the tests fail on the unfixed code, except the one for 10 (it needs the new field).

Stops
1. `Hint::Join` next to a hand-made stack joined an older loose photo instead of the stack.
2. `replace` could disagree with `split` when a hand-made stack lost its first photo and a photo was joined to it.
3. Many photos with one identical time (typed dates on scans) became huge false bursts. New `Rules::max_at_once` is 120.
4. `restrict_to` was quadratic on large hand-made stacks (no timing test).

Run
5. Skipped photos held up the end card, and skipping the last open photo was not an end.
6. The end card could cut short a second look at picks or rejects.
7. After photos went, the stand-in on stage could be one the scope hides.
8. Redo lost which photos were decided on the board, although a comment claimed otherwise.
9. A missing saved record switched auto-advance and land-on-best off.

Board
10. Rows did not say how many photos they hide. New `Row::hidden`.
11. A page commit picked a proposed photo that had been rejected elsewhere meanwhile. Such rows are now left alone until shown again.
12. In scope NeverSeen, showing a row removed its photos from the scope, so the commit rejected nothing.

Other
13. Return in a one-million-photo hand-made stack took 177 s; now 0.23 s (no timing test).
14. docs/design.md did not match the API and gave 14 MB for 1M photos; it is about 25 MB.

My first fix for 5 was itself wrong: it showed the end card again during a second look at skipped photos. My model shared the mistake; the author's own test caught it. That test is unchanged and passes.

**Tests replaced:** `counts_always_match_a_recount` and `a_saved_run_comes_back_as_it_was` became `whatever_happens_the_run_is_as_the_design_says`. Four other run property tests now use the model, one of them renamed to `a_run_survives_what_happened_to_its_photos_while_it_was_closed`.

## Numbers I measured
The machine was busy; "worst" values near 4 ms also appear on trivial steps.

| 1M photos, 270k stops | Time |
|---|---|
| split | 126 and 208 ms (two runs) |
| next stop | 0.22 us |
| Return | 1.3 us |
| pick with auto-advance | 0.43 us |
| replace one photo | 3.9 ms, worst 12 ms |
| 200 new hashes | 19 ms, worst 32 ms |
| save / restore | 9 / 61 ms |
| open the board / commit a page | 2.1 ms / 1.7 us |
| whole backlog | 13.5 ms |

Extreme cases, measured before the last end-card change:

| Case | Split | Result |
|---|---|---|
| 1M at the same time | 266 ms | all single |
| 1M without times | 298 ms | all single |
| 1M from two bodies, milliseconds apart | 229 ms | 50,000 stacks of 20 |
| 50,000-frame time-lapse, 1 s apart | 7.6 ms | 256 stacks, longest 196 |

Runs of 0 and 1 photos are safe.

## Left, and why
- **Needs a product decision:** a time-lapse slower than 2 s per frame is one stop per frame until look-alike hashes exist (50,000 frames at 5 s gave 50,000 stops). This follows the design's burst rule.
- `replace` recomputes a whole continuous stretch: 0.2 to 0.6 s when 1M photos have no gap between them.
- `Backlog::refresh` recounts the whole shoot (about 10 ms for 1M photos in one).
- "Seen" means landed on the stage, not pixels shown. The UI must also guard against a verdict arriving just before Return on the board.
- Undoing a stage decision that replaced a board decision undercounts the board on the end card.
- `Shot` has no file name, so ties after the file number go by key, not path as in 4.3.
- Taste judges its own past advice with what it knew when it learned.
- `Saved.near` holds up to the staged photo's nearest neighbours, so it is small, but it is written on every save.

## For the engine
- Call `Board::refresh` after `sync` or `set_best`. Reopen the board after `restack` or `drop_photos`.
- Number undated folders in natural order; `Shot.folder` decides their order.
- Rebuild a saved sitting with `stops.select(&order).restrict_to(&keys)`.
- `Moved::Finished` and `marked_on_board() == true` mean: show the end card.

## Public API
`Key = u64`. `Keys`: is_empty, len, contains(Key), iter; FromIterator; serde.

**stops**
```
Shot{key,at_ms:Option<i64>,body:u32,folder:u32,number:Option<u32>,bias_thirds:Option<i8>,hint:Hint,hand:Option<u32>}
Hint{None,Break,Join}  Why{Single,Burst,Bracket,LookAlike,ByHand}  When{At(i64),Undated{folder:u32}}
Rules{gap_ms,max_gap_ms:i64,max_frames:usize,max_span_ms,reshoot_ms:i64,max_at_once:usize}  Patch{at,removed,added:usize}
split(&[Shot],&Rules,&dyn Fn(Key,Key)->Option<bool>)->Stops
restrict(&Stops,&dyn Fn(Key)->bool)->Stops   looks_alike(u64,u64)->bool
Stops: len/photos/stacks/photos_in_stacks()->usize  is_empty()->bool  rules()->&Rules
  range(usize)->Range<usize>  frames(usize)->&[Key]  all()->&[Key]  first(usize)->Option<Key>
  why(usize)->Why  is_stack(usize)->bool  when(usize)->Option<When>  from_time(i64)->usize
  stop_of(Key)->Option<usize>  locate(Key)->Option<(usize,usize)>  position(Key)->Option<usize>
  stop_at(usize)->usize  stacks_up_to(usize)->usize  left_out(usize)->impl Iterator<Item=Key>
  select(&[u32])->Stops  restrict_to(&[Key])->Stops
  replace(&mut self,&[Key],&dyn Fn(Key)->Option<Shot>,&dyn Fn(Key,Key)->Option<bool>)->Vec<Patch>
```
**run**
```
Mark{None,Pick,Reject}  Scope{All,Undecided,Picks,Rejects,Skipped,NeverSeen} (+next())
Place{stop,frame:u32}  Moved{To(Place),Edge,Finished}
Counts{photos,stops,picked,rejected,undecided,skipped,never_seen:usize} (+to_go())
Commit{stop:u32,keep:Key,was_rejected:bool,also_kept,reject,left_out:Vec<Key>,single:bool} (+marks()->(Key,Mark) iterator)
Position{photo,photos,stop,stops:usize,stack:Option<usize>,stacks,frame,frames:usize}
Run: new(Stops,impl Fn(Key)->Mark)  stops()->&Stops  place()->Place  staged()->Option<Key>  position()->Position
  counts()->&Counts  counts_of(usize)->Counts  decided_on_board()->usize  work_left()->&Work
  mark(Key)->Option<Mark>  is_seen/is_skipped/shows(Key)->bool  shown()->usize  how_many(Scope)->usize
  scope()->Scope  set_scope/review(Scope)->Moved
  auto_advance/land_on_best()->bool  set_auto_advance/set_land_on_best(bool)
  set_best(u32,Option<Key>)  best(u32)->Option<Key>
  next_stop/prev_stop/next_frame/prev_frame/skip()->Moved  go(Place)/go_to(Key)/go_to_stop(u32)->Moved
  plan_commit()->Option<Commit>  committed()->Moved  decided(Key,Mark,advance:bool)->Moved
  sync(&[Key],impl Fn(Key)->Mark)  marked_on_board(impl IntoIterator<Item=(Key,Mark)>)->bool  see(&[Key])
  warm(stops_ahead:usize)->Vec<Key>  save()->Saved  restore(Stops,&Saved,impl Fn(Key)->Mark)->Run
  drop_photos(&dyn Fn(Key)->bool)  restack(Stops)
Arm: press(Key,on_screen:bool)->Press{Fire,Armed}  landed(Key)->bool  disarm()->bool  staged(Option<Key>)->bool  waiting_for()->Option<Key>
```
**board**
```
Row{stop:u32,frames:Vec<Key>,hidden:usize,proposed:Option<Key>,keep:Vec<Key>,chosen,on_screen:bool}
Toggled{Kept,Dropped,StaysPicked}  Cursor{row,frame:usize}  Step{Up,Down,Left,Right}  Turned{To(usize),Edge,Finished}
Choice{stop:u32,keep:Vec<Key>}  RowCommit{stop:u32,pick,was_rejected,also_kept,reject,left_out:Vec<Key>}
PageCommit{page:usize,rows:Vec<RowCommit>,left_alone,not_seen:Vec<u32>,before:Vec<(Key,Mark)>} (+marks(),is_empty())
plan(&Run,&[Choice])->PageCommit
Board: open(&Run,rows_per_page:usize)  stacks/pages/page()->usize  rows()->&[Row]  cursor()->Cursor
  turn_to(&Run,usize)  next_open_page(&Run)->Option<usize>  set_rows_per_page(&Run,usize)  refresh(&Run)
  on_screen(&mut Run,stop:u32)  step(Step)->bool  point_at(Key)->bool
  toggle(&Run)->Option<Toggled>  keep_only(&Run)->Option<Key>
  plan_commit(&Run)->PageCommit  committed(&mut Run,&PageCommit)->Turned
```
**backlog**
```
Fact{mark:Mark,bytes:u64,worked_on,named:bool}  By{Day,Shoot}  Order{Newest,Oldest,MostStacks,MostSpace,LikelyToMatter}
Shoot{stops:Range<u32>,first:Key,from_ms,to_ms:Option<i64>,tally:Tally} (+day())
Tally{photos,stacks,photos_in_stacks,picked,rejected:u32,to_go:Work,bytes,rejected_bytes,spare_bytes:u64,worked_on,named:u32} (+undecided())
Ranked{shoot:u32,reasons:Vec<Reason>}  Reason{sign:Sign,weight:f32}  Sign{People,WorkedOn,Started,ManyTries,BigDay}
Sitting{stops:Vec<u32>,photos,stacks:usize,shoots:Vec<u32>,time:Left}  Wish{minutes:f64,only_stacks:bool}
Backlog: new(&Stops,By,&dyn Fn(Key)->Fact)  refresh(&Stops,&[Key],&dyn Fn(Key)->Fact)  shoots()->&[Shoot]
  total()->&Tally  to_go()->usize  shoot_of(usize)->Option<usize>  ranked(Order)->Vec<Ranked>
  sitting(&Stops,is_open:&dyn Fn(Key)->bool,&[Ranked],&Pace,Wish)->Sitting
Pace: stop_done(frames:usize,seconds:f64)  seconds(usize)->f64  left(&Work)->Left{seconds:f64,measured:usize,guess:bool}
Work: add(usize)  total()->usize  stacks()->usize
```
**taste**
```
Trait{SubjectFocus,FrameFocus,Stillness,Brightness,Highlights,OpenEyes,FacesTurned,FaceSize,Lateness}
Traits: with(Trait,f32)->Traits  get(Trait)->Option<f32>
Lesson{frames:Vec<Traits>,kept,tied:Vec<usize>,led,only_one_seen:bool}
Named{frame,over:usize,because:Vec<Because>}  Because{what:Trait,more:bool,share:f32}  Habit{what:Trait,more,less:u32}
Report{stacks:u32,asked,right:usize,plain_right:f32,speaks:bool}
Taste: committed(u64,Lesson)  take_back(u64)->bool  settle()  forget()
  name(&[Traits],tied:&[usize])->Option<Named>  report()->Report  habits()->Vec<Habit>
```
