# packs: reviewed

**Preview packs review.** `worktree packs`, branch `wip/packs`, 3 commits on the author's bcd634871 (d7187d4ae, 0098731cf, bb2e59280). Status is clean. I changed `crates/preview/src/pack.rs`, `pack/{open,read,write,tests}.rs` and `docs/design.md`.

No path found gives a reader another photo's picture. If the key check in `read.rs` is removed, a test now fails; before, all tests passed without it.

**Fixed**
- A power cut lost pictures being moved: the index was written, or the old pack deleted, before the copies were synced.
- Half a record at a pack's end hid everything written after it. A pack is now continued only if its records reach its end.
- Rubbish at a pack's end was re-read, and the index rewritten, at every start.
- Pictures of a deleted pack stayed `contains == true`, and new ones could go into the deleted file.
- An old pack that came back (backup) restored removed pictures.
- With the gate closed or the drive away, good pictures were dropped as damaged.
- A failed put still evicted. Replacing a picture evicted too much, including higher classes.
- One wrong clock reading protected pictures from eviction forever; a new day was only noticed on a write.
- A 60 MB write buffer was kept for good.
- `tidy` reported bytes freed for a pack it could not delete.
- A second pack with the same number stayed in the folder forever.

**Checks run on the final code**
- `cq test -p lightcraft-preview`: 69 passed, 27 of them pack tests (14 before).
- fmt, clippy `-D warnings --all-targets`, xtask layers and roots are clean.
- The wasm check passes with one dead-code warning in `pool.rs`, which I did not touch.
- 9 of the new tests and one changed test failed on the author's code, but `a_put_that_fails_drops_nothing` failed there only on its own setup. I also broke about 45 lines one at a time. Four breaks still pass:
  - keeping the large buffer
  - syncing a whole index file
  - a disk read error while opening
  - the no-op control

**Existing tests changed on purpose**
- The closed-gate test reads everything once before closing the gate.
- The "longest unused" test learns the new day from `tidy`.

**Measured (release build, load average about 17)**

| What | Result |
|---|---|
| SIGKILL | 845 in 60 s, 169 also without the index file: nothing lost or wrong |
| 8 readers, 3 writers, 1 tidier, 65 s | 17.9 M reads, 139,048 puts, 106,062 evicted, 0 damaged or wrong; worst read 78 ms |
| 40 MB tmpfs, filled | 419 pictures, all readable; recovers after a smaller budget, `resume` and `tidy` |
| 30 puts of 60 MB | 2 MB resident afterwards |
| Open 1M pictures | 97–114 ms; 561 ms without the index file |
| Memory and index file | 35 bytes per picture; 36 MB |
| 12 KB thumbs | put 657 MB/s; get p50 7 µs, p99 16 µs; 60 per screen 0.39 ms |
| 400 KB culls with upkeep | 339 MB/s (225 before); reader p99 4.2 ms |
| Tidy, 4 MB steps | worst 149 ms |

**Left as is**
- One put that evicts 152,345 of a million took 452 ms (measured before the last two commits). Call it from a worker.
- Within a day, eviction follows write order, not use.
- Each removed key keeps a 56-byte record forever.
- On a full disk `remove` is refused until `resume` or a smaller budget.
- `clear` returns Ok even if a pack can't be deleted; it goes at the next start.
- Deleting the whole folder under a running app counts as an unplugged drive until restart.
- File systems without locks don't stop a second writer.
- A damaged picture is `contains == true` until first read.
- Power cuts were only modelled (unsynced bytes truncated or zeroed), and only on Linux.

**API** (`lightcraft_preview::pack`, not on wasm32; rules in design.md 4.5, which I wrote)
```rust
pub const MAX_PICTURE: usize = 64 << 20;   // empty or larger: BadPicture
pub enum Kind { Thumb, Cull }              // Kind::ALL
pub enum Class { Rest, Recent, Keep, Run } // lowest goes first; Default = Rest; Class::ALL
pub struct KindOptions { pub version: u16, pub budget: u64 }
pub struct Options { pub thumbs: KindOptions, pub culls: KindOptions, pub pack_bytes: u32 }
    // Default: thumbs v1 no limit, culls v1 32 GiB, packs 256 MiB
pub enum Why { InUse, DiskFull, Closed, Retired, Failed(String) }
pub enum Access { ReadWrite, ReadOnly(Why) }
pub enum PackError { ReadOnly(Why), NoRoom, BadPicture, TooMany }
pub enum OpenError { Newer, Io(io::Error) }
pub struct Info { pub width: u32, pub height: u32, pub bytes: u32, pub class: Class }
pub struct Room { pub free: u64, pub lower: u64 }
pub struct KindStats { pub pictures: usize, pub bytes: u64, pub on_disk: u64, pub packs: usize, pub budget: u64, pub by_class: [(usize, u64); 4] }
pub struct Counters { pub hits: u64, pub misses: u64, pub damaged: u64, pub evicted: u64 }
pub struct Tidied { pub moved: u64, pub freed: u64, pub more: bool }
pub struct Picture { pub width: u32, pub height: u32, .. }  // fn bytes(&self) -> &[u8]

impl PackStore {
  pub fn open(dir: &Path, options: &Options) -> Result<PackStore, OpenError>;
  pub fn dir(&self) -> &Path;
  pub fn access(&self) -> Access;
  pub fn set_gate(&self, gate: WriteGate);   // closed: no pack file is opened, made or deleted
  pub fn contains(&self, kind: Kind, key: Hash128) -> bool;
  pub fn info(&self, kind: Kind, key: Hash128) -> Option<Info>;
  pub fn visit(&self, kind: Kind, each: impl FnMut(Hash128, Info));
  pub fn set_class(&self, kind: Kind, keys: &[Hash128], class: Class) -> usize;
  pub fn budget(&self, kind: Kind) -> u64;
  pub fn set_budget(&self, kind: Kind, bytes: u64);
  pub fn room(&self, kind: Kind, class: Class) -> Room;
  pub fn stats(&self, kind: Kind) -> KindStats;
  pub fn counters(&self) -> Counters;
  pub fn index_memory(&self) -> usize;
  pub fn get(&self, kind: Kind, key: Hash128) -> Option<Picture>;
  pub fn get_many(&self, kind: Kind, keys: &[Hash128], each: impl FnMut(usize, Option<Picture>));
  pub fn put(&self, kind: Kind, key: Hash128, size: (u32, u32), bytes: &[u8], class: Class) -> Result<(), PackError>;
  pub fn remove(&self, kind: Kind, keys: &[Hash128]) -> Result<usize, PackError>;
  pub fn clear(&self, kind: Kind) -> Result<(), PackError>;
  pub fn flush(&self) -> Result<(), PackError>;
  pub fn tidy(&self, bytes: usize) -> Result<Tidied, PackError>;   // worker: repeat until !more
  pub fn resume(&self);   // after DiskFull or Failed
  pub fn close(&self);
}
```
