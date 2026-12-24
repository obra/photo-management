//! The index in memory: where every picture lies, 32 bytes each, found through 2-byte slots. About 36 bytes per picture
//! all in, so a million pictures cost 36 MB and "is it there?" never touches the disk.
//!
//! It is in 256 parts with a lock each. No lock is held while anything is read from or written to disk, so a reader waits
//! for another thread's few hundred nanoseconds at most, also while the store evicts or tidies.

use std::sync::atomic::{AtomicU16, AtomicU64, AtomicUsize, Ordering};
use std::sync::{PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

use super::Class;
use super::format::RECORD;

pub(super) const SHARDS: usize = 256;
/// Slots hold a 2-byte position, so this is as many pictures as a part takes: 16.7 million of a kind in all.
const SHARD_MAX: usize = u16::MAX as usize;
const EMPTY: u16 = u16::MAX;

/// What the index knows about a picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Held {
    pub offset: u32,
    pub len: u32,
    pub width: u16,
    pub height: u16,
    /// Which pack, as a position in the store's list of packs.
    pub slot: u16,
    /// The day it was last read or written (days since 1970).
    pub used: u16,
    pub class: Class,
}

impl Held {
    /// Bytes it takes in its pack.
    pub fn size(&self) -> u64 {
        RECORD as u64 + u64::from(self.len)
    }

    pub fn end(&self) -> u64 {
        u64::from(self.offset) + self.size()
    }

    fn at(&self, place: Place) -> bool {
        (self.slot, self.offset) == (place.slot, place.offset)
    }

    pub fn place(&self) -> Place {
        Place { slot: self.slot, offset: self.offset }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Place {
    pub slot: u16,
    pub offset: u32,
}

/// The index can take no more pictures of this kind.
#[derive(Debug)]
pub(super) struct Full;

struct Entry {
    key: u128,
    offset: u32,
    /// The class in the top two bits, the length below.
    len_class: u32,
    width: u16,
    height: u16,
    slot: u16,
    used: AtomicU16,
}

const LEN_BITS: u32 = 30;

impl Entry {
    fn new(key: u128, h: Held) -> Entry {
        let len_class = h.len & ((1 << LEN_BITS) - 1) | (h.class as u32) << LEN_BITS;
        Entry { key, offset: h.offset, len_class, width: h.width, height: h.height, slot: h.slot, used: AtomicU16::new(h.used) }
    }

    fn held(&self) -> Held {
        Held {
            offset: self.offset,
            len: self.len_class & ((1 << LEN_BITS) - 1),
            width: self.width,
            height: self.height,
            slot: self.slot,
            used: self.used.load(Ordering::Relaxed),
            class: Class::from_bits((self.len_class >> LEN_BITS) as u8),
        }
    }
}

/// Keys are content hashes, but nothing breaks when a caller's are not: every bit of a key reaches the shard and the slot.
fn mix(key: u128) -> u64 {
    let x = (key as u64 ^ (key >> 64) as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add((key >> 64) as u64);
    let x = (x ^ (x >> 32)).wrapping_mul(0xD6E8_FEB8_6659_FD93);
    x ^ (x >> 32)
}

/// Which part of a table a key is in.
pub(super) fn shard_of(key: u128) -> usize {
    (mix(key) >> 56) as usize
}

/// One part of a table.
#[derive(Default)]
pub(super) struct Shard {
    entries: Vec<Entry>,
    /// Positions in `entries`, found by hash and then by looking on (open addressing); [`EMPTY`] where there is none.
    slots: Vec<u16>,
}

impl Shard {
    fn home(&self, key: u128) -> usize {
        (((mix(key) & 0xFFFF_FFFF) * self.slots.len() as u64) >> 32) as usize
    }

    fn next(&self, at: usize) -> usize {
        if at + 1 >= self.slots.len() { 0 } else { at + 1 }
    }

    /// (slot, position) of `key`, or the free slot it would take.
    fn find(&self, key: u128) -> Result<(usize, usize), usize> {
        let mut at = self.home(key);
        // (at least one slot in five is free, so this ends)
        while let Some(&p) = self.slots.get(at).filter(|p| **p != EMPTY) {
            if self.entries.get(p as usize).is_some_and(|e| e.key == key) {
                return Ok((at, p as usize));
            }
            at = self.next(at);
        }
        Err(at)
    }

    fn get(&self, key: u128) -> Option<&Entry> {
        self.find(key).ok().and_then(|(_, p)| self.entries.get(p))
    }

    /// Room for `more` pictures. The list grows by a sixteenth and the slots by half, not by doubling: the spare room
    /// would cost more than the copying does. Whether the slots are new ones.
    pub fn reserve(&mut self, more: usize) -> bool {
        let more = more.min(SHARD_MAX);
        let want = self.entries.len() + more;
        if want > self.entries.capacity() {
            self.entries.reserve_exact(more.max(self.entries.len() / 16).max(4));
        }
        if want * 5 < self.slots.len() * 4 {
            return false;
        }
        self.slots = vec![EMPTY; want * 3 / 2 + 8];
        for p in 0..self.entries.len() {
            // (each has one entry, so what is found is a free slot)
            if let Some(Err(at)) = self.entries.get(p).map(|e| self.find(e.key))
                && let Some(slot) = self.slots.get_mut(at)
            {
                *slot = p as u16;
            }
        }
        true
    }

    /// Returns what was there before.
    pub fn put(&mut self, key: u128, held: Held) -> Result<Option<Held>, Full> {
        let mut free = match self.find(key) {
            Ok((_, p)) => return Ok(self.entries.get_mut(p).map(|e| std::mem::replace(e, Entry::new(key, held)).held())),
            Err(free) => free,
        };
        if self.entries.len() >= SHARD_MAX {
            return Err(Full);
        }
        if self.reserve(1) {
            free = self.find(key).err().unwrap_or(free);
        }
        if let Some(slot) = self.slots.get_mut(free) {
            *slot = self.entries.len() as u16;
        }
        self.entries.push(Entry::new(key, held));
        Ok(None)
    }

    /// Drop `key`, if it is `at` that place (anywhere, without one).
    pub fn take(&mut self, key: u128, at: Option<Place>) -> Option<Held> {
        let (slot, position) = self.find(key).ok()?;
        if at.is_some_and(|place| !self.entries.get(position).is_some_and(|e| e.held().at(place))) {
            return None;
        }
        self.free(slot);
        // the last one moves into the gap
        let last = self.entries.len().checked_sub(1)?;
        if position != last
            && let Some((moved, _)) = self.entries.get(last).map(|e| e.key).and_then(|k| self.find(k).ok())
            && let Some(s) = self.slots.get_mut(moved)
        {
            *s = position as u16;
        }
        let gone = self.entries.swap_remove(position);
        if self.entries.capacity() > self.entries.len() * 2 + 64 {
            self.trim();
        }
        Some(gone.held())
    }

    /// Change `key`'s entry in place, if `change` returns another one. Returns (before, after).
    pub fn change(&mut self, key: u128, change: impl FnOnce(&Held) -> Option<Held>) -> Option<(Held, Held)> {
        let (_, position) = self.find(key).ok()?;
        let entry = self.entries.get_mut(position)?;
        let before = entry.held();
        let after = change(&before)?;
        *entry = Entry::new(key, after);
        Some((before, after))
    }

    /// Give back room that is not needed.
    pub fn trim(&mut self) {
        self.entries.shrink_to(self.entries.len() + self.entries.len() / 16);
    }

    /// Empty a slot, moving up what was pushed past it, so that every key is still found from its home on.
    fn free(&mut self, slot: usize) {
        let (mut gap, mut at) = (slot, slot);
        loop {
            at = self.next(at);
            let Some(&p) = self.slots.get(at).filter(|p| **p != EMPTY) else { break };
            let Some(home) = self.entries.get(p as usize).map(|e| self.home(e.key)) else { break };
            // it may fill the gap unless its home lies after the gap (going round)
            let stays = if gap <= at { gap < home && home <= at } else { gap < home || home <= at };
            if !stays {
                self.slots[gap] = p;
                gap = at;
            }
        }
        if let Some(s) = self.slots.get_mut(gap) {
            *s = EMPTY;
        }
    }
}

/// The pictures of one kind.
pub(super) struct Table {
    shards: Vec<RwLock<Shard>>,
    /// Pictures and their bytes in the packs, by class.
    count: [AtomicUsize; Class::COUNT],
    bytes: [AtomicU64; Class::COUNT],
}

impl Table {
    pub fn new() -> Table {
        Table { shards: (0..SHARDS).map(|_| RwLock::new(Shard::default())).collect(), count: Default::default(), bytes: Default::default() }
    }

    // (there are `SHARDS` shards and `shard_of` is below that)
    fn read(&self, shard: usize) -> RwLockReadGuard<'_, Shard> {
        self.shards[shard % SHARDS].read().unwrap_or_else(PoisonError::into_inner)
    }

    fn write(&self, shard: usize) -> RwLockWriteGuard<'_, Shard> {
        self.shards[shard % SHARDS].write().unwrap_or_else(PoisonError::into_inner)
    }

    fn tally(&self, gone: Option<&Held>, came: Option<&Held>) {
        if let Some(h) = gone {
            self.count[h.class as usize].fetch_sub(1, Ordering::Relaxed);
            self.bytes[h.class as usize].fetch_sub(h.size(), Ordering::Relaxed);
        }
        if let Some(h) = came {
            self.count[h.class as usize].fetch_add(1, Ordering::Relaxed);
            self.bytes[h.class as usize].fetch_add(h.size(), Ordering::Relaxed);
        }
    }

    /// (pictures, bytes) of a class.
    pub fn of_class(&self, class: Class) -> (usize, u64) {
        (self.count[class as usize].load(Ordering::Relaxed), self.bytes[class as usize].load(Ordering::Relaxed))
    }

    pub fn bytes(&self) -> u64 {
        self.bytes.iter().map(|b| b.load(Ordering::Relaxed)).sum()
    }

    pub fn get(&self, key: u128) -> Option<Held> {
        self.read(shard_of(key)).get(key).map(Entry::held)
    }

    /// What `then` makes of `key`'s entry, called while it can't be moved or dropped.
    pub fn with<T>(&self, key: u128, then: impl FnOnce(&Held) -> Option<T>) -> Option<T> {
        let shard = self.read(shard_of(key));
        then(&shard.get(key)?.held())
    }

    /// Remember that `key` was used on `day`. Whether that is news.
    pub fn touch(&self, key: u128, day: u16) -> bool {
        self.read(shard_of(key)).get(key).is_some_and(|e| e.used.load(Ordering::Relaxed) != day && e.used.swap(day, Ordering::Relaxed) != day)
    }

    /// Returns what was there before.
    pub fn put(&self, key: u128, held: Held) -> Result<Option<Held>, Full> {
        let mut shard = self.write(shard_of(key));
        let before = shard.put(key, held)?;
        self.tally(before.as_ref(), Some(&held));
        Ok(before)
    }

    /// Drop `key`, if it is `at` that place (anywhere, without one).
    pub fn take(&self, key: u128, at: Option<Place>) -> Option<Held> {
        let mut shard = self.write(shard_of(key));
        let gone = shard.take(key, at)?;
        self.tally(Some(&gone), None);
        Some(gone)
    }

    /// Change `key`'s entry in place, if `change` returns another one. Returns (before, after).
    pub fn change(&self, key: u128, change: impl FnOnce(&Held) -> Option<Held>) -> Option<(Held, Held)> {
        let mut shard = self.write(shard_of(key));
        let (before, after) = shard.change(key, change)?;
        self.tally(Some(&before), Some(&after));
        Some((before, after))
    }

    /// Every picture of one part, copied out so that no lock is held while they are looked at.
    pub fn shard(&self, shard: usize, into: &mut Vec<(u128, Held)>) {
        into.clear();
        into.extend(self.read(shard).entries.iter().map(|e| (e.key, e.held())));
    }

    /// Call `each` for every picture (a changing store may show some of its changes and not others).
    pub fn visit(&self, mut each: impl FnMut(u128, &Held)) {
        let mut part = Vec::new();
        for shard in 0..SHARDS {
            self.shard(shard, &mut part);
            part.iter().for_each(|(key, held)| each(*key, held));
        }
    }

    /// Work on one part directly, as when a store is opened. Nothing is counted until [`Self::recount`].
    pub fn edit(&self, shard: usize, work: impl FnOnce(&mut Shard)) {
        work(&mut self.write(shard));
    }

    /// Count everything again, and tell `each` about it.
    pub fn recount(&self, mut each: impl FnMut(&Held)) {
        let (mut count, mut bytes) = ([0; Class::COUNT], [0; Class::COUNT]);
        for shard in 0..SHARDS {
            for held in self.read(shard).entries.iter().map(Entry::held) {
                count[held.class as usize] += 1;
                bytes[held.class as usize] += held.size();
                each(&held);
            }
        }
        for class in 0..Class::COUNT {
            self.count[class].store(count[class], Ordering::Relaxed);
            self.bytes[class].store(bytes[class], Ordering::Relaxed);
        }
    }

    pub fn clear(&self) {
        for shard in 0..SHARDS {
            *self.write(shard) = Shard::default();
        }
        self.recount(|_| {});
    }

    /// Bytes of memory it takes.
    pub fn memory(&self) -> usize {
        let of = |s: &Shard| s.entries.capacity() * size_of::<Entry>() + s.slots.capacity() * size_of::<u16>();
        (0..SHARDS).map(|s| of(&self.read(s)) + size_of::<RwLock<Shard>>()).sum()
    }
}
