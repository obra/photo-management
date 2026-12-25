# cull: built

`crates/cull` is complete: every module in section 5 plus `Arm`. It is committed on `wip/cull` (3 commits, head 5cef21c70), the tree is clean, and no file outside the crate changed.

**Checks on the final code**
- fmt, clippy `-D warnings`, wasm32 check and `cq test -p lightcraft-cull` (79 tests) all pass.
- To run the wasm check I added the wasm32 target to the machine's rustup.
- Longer release runs passed: 1,000,000 random cases of "replace equals a fresh split", and 100,000 cases of each other law.
- An earlier long run exposed an endless, memory-eating loop in `Stops::replace` (about 1 case in 15,000). It is fixed, with a test that hangs on the old code.

**1M photos** (`cq run --release -p lightcraft-cull --example cull_bench`). The machine was loaded, and I did not re-run this after the loop fix.

| Operation | Time |
|---|---|
| Split | 243 ms |
| Start a run | 11 ms |
| Next stop / pick / Return | 0.2 / 0.5 / 1.7 µs |
| Search with nothing to find | 7 µs |
| `replace`, 1 photo | 6 ms |
| `replace`, 200 scattered photos | 25 ms |
| Restore | 63 ms |
| Backlog build | 11 ms |

Single key presses peaked at 4 ms, probably scheduling; I did not check.

**For callers**
- **`Stops::replace(changed, facts, alike) -> Vec<Patch>`**
  - Empty means nothing changed, so no new generation.
  - It remembers its rules. Folder and body numbers must stay stable.
  - Use it only on the library partition, never on a restricted one.
- **Virtual copies** share time, body and number, so they would form bursts. Leave them out.
- **Brackets:** Return rejects the other exposures. You may want `Why::Bracket` treated differently.
- **Commit:** `Commit.left_out` lists undecided siblings that are hidden or outside the run. They are never rejected.
- **Undo:** call `sync`, then `go(place)`.
- **`decided(key, mark, advance)`** moves only for the staged photo with auto-advance on. `Finished` is reported once.
- **`Saved`** (serde) does not hold recommendations: call `set_best` again after restoring. `restack` and `drop_photos` cover changes under a live run.
- **Board**
  - Proposals come from `set_best`.
  - A row commits only after `on_screen`, again if its proposal changed.
  - Existing picks count as keeps.
  - `committed` returns `Turned::{To, Edge, Finished}`.
  - `board::plan` serves `cull.boardCommit`.
- **Backlog:** rebuild it after a partition change; `refresh` covers decisions. `Wish.minutes = INFINITY` gives the whole backlog.
- **Taste:** the last 12 lessons can be taken back and are not saved until `settle()`.

**My additions to the design**
- A burst runs on into the camera's next folder when file numbers continue on the same day.
- `Join` reaches back to the previous stop in the walk when the photo before it in the same camera and folder is too far away.
- Several equal pauses are cut nearest the middle.

**Uncertain**
- Thresholds for bracket pace, look-alikes (10 bits or fewer), shoot breaks, default pace and taste are my judgement, tested only on synthetic data.
- Taste goes quiet slowly after a change of habits. In simulation, 3 of 8 cases formally lost their say within 200 stacks; in the rest it named frames less often but stayed enabled.
