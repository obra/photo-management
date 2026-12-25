# packs: built

**Preview packs are built** on `wip/packs` (7 commits, tree clean): `crates/preview/src/pack.rs`, `src/pack/` and `examples/pack_bench.rs`. The only existing file changed is `src/lib.rs` (doc line and `pub mod pack`, not on wasm). The engine is untouched.

**Checks**
- On HEAD, `cq test -p lightcraft-preview` passes: 56 tests, 14 of them for packs. They cover a failure at every write, random operations against a map, damaged files, and readers during eviction and compaction.
- On HEAD, clippy `-D warnings`, rustfmt, `xtask layers` and `xtask roots` are clean.
- The wasm check compiles, with one dead-code warning in `pool.rs`, which I did not touch.
- Windows: only a stand-alone copy was type-checked, never run.
- Breaking the code on purpose made tests fail in 10 of 11 tries. Not caught: `clear` discarding the other kind's waiting index changes (fixed, untested).

**Measured** (`cargo run --release -p lightcraft-preview --example pack_bench`; machine load ~13 on 4 cores, reads mostly from the page cache, so not cold-disk numbers)

| | |
|---|---|
| Open, 1M entries | 108–150 ms (first version 275–457) |
| Open without index file | 946 ms |
| Index | 35 B/entry in memory, 36 MB on disk |
| `contains` | 268 ns |
| 50,000 × 12 KB: put | 526 MB/s |
| Random get | p50 7 µs, p99 17 µs |
| 60 thumbnails, `get_many` | 0.68 ms |
| Tidy, 4 MB step | p50 8 ms, worst 166 ms |
| 400 KB get while evicting | p50 188 µs, p99 8.3 ms (alone: 177 µs, 4.2 ms) |

Small files are about as fast to write and read here. The gain is file count: 5 files instead of 50,000. Deleting 50,000 small files once took 144 s.

**For the engine**
- `PackStore::open(dir, &Options)`; `Kind::{Thumb, Cull}`; `Class::{Rest, Recent, Keep, Run}`. Defaults: thumbnails unlimited, culls 32 GB, 256 MB packs.
- `put(kind, key, (w, h), bytes, class)`, `get`, `get_many(kind, &keys, |index, Option<Picture>|)`, `contains`, `info`, `visit`, `set_class`, `remove`, `clear`, `room`, `set_budget`, `flush`, `close`, `stats`.
- A worker must call `tidy(bytes)` until `more` is false. Puts wait during a step; readers don't.
- `put` never evicts a higher class; it returns `NoRoom`. Live pictures are capped at 7/8 of the budget.
- Disk full: `access()` returns `ReadOnly(DiskFull)`. `tidy` or `clear` may free space; otherwise call `resume()`. After an unplugged drive, open the store again.
- `set_gate` works as in `DiskCache`.
- Files: `<kind>-v<version>-<seq>.lcpack`, `index-<n>.lcidx`, `packs.lock`; format 1001. Changing a kind's version drops only that kind's pictures.

**Limits**
- Evicted pictures can return after an index rebuild; removed ones don't.
- Puts are not synced one by one: a power cut can lose the latest.
- A second process is read-only and sees the store as it was when opened. File systems without locks give no protection between machines.
- Each removal leaves a 56-byte marker that is never cleaned up.
- About 16.7M entries per kind at most.
- There is no pack store on wasm.

**Outside the worktree:** I installed the rustup target `x86_64-pc-windows-gnu` in the shared toolchain. My temporary data is deleted; logs remain in `logs/packs-*.log`.
