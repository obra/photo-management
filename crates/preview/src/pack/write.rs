//! Writing: appending pictures, dropping the least wanted ones, moving what is left out of packs with much waste, and
//! keeping the index file up with it. One call at a time; readers don't wait for any of it.

use std::collections::{BTreeSet, BinaryHeap};
use std::fs::File;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};

use super::format::{Next, PACK_HEADER, PackName, PackRow, Part, RECORD, ROW, Record, Row, What, checksum, frame, index_header, index_name};
use super::read::Walk;
use super::table::{Held, Place, SHARDS};
use super::{Access, Class, Kind, MAX_PICTURE, Pack, PackError, PackStore, Tidied, Why};
use crate::Hash128;

/// Rows that wait in memory before they are added to the index file. After a crash that many are read from the packs.
const WAITING_ROWS: usize = 512;
/// The index file is written anew when a quarter of it, and at least this many rows, are changes.
const CHANGES: u64 = 16 << 10;
/// Bytes of the index file written at a time.
const INDEX_PIECE: usize = 4 << 20;
/// The smallest pack a small budget leads to (unless the options ask for smaller ones).
const SMALL_PACK: u64 = 1 << 20;
/// Bytes a move reads at once, and most that it holds in memory (give or take a picture).
const MOVE_READ: usize = 1 << 20;
const MOVE_MOST: usize = 64 << 20;
/// Most memory that stays with the store for the next write.
const BUFFER_KEPT: usize = 8 << 20;
/// Records one tidy step looks at.
const MOVE_RECORDS: usize = 4096;

/// Which of a kind's two open packs a record goes to. What was moved once has outlived its neighbours and mostly stays, so
/// it is kept apart from what is new; and it keeps its order.
#[derive(Clone, Copy)]
pub(super) enum Role {
    New,
    Moved,
}

/// A pack that is written to.
pub(super) struct Open {
    pub slot: u16,
    pub pack: Arc<Pack>,
    pub file: Arc<File>,
    /// Something was written since it was last synced.
    pub fresh: bool,
}

/// The index file that changes are added to.
pub(super) struct Log {
    pub path: PathBuf,
    pub file: File,
    pub len: u64,
    /// Rows added since the whole index was written, which was on `day`.
    pub changes: u64,
    pub day: u16,
}

/// A pack whose pictures are being moved out.
struct Moving {
    slot: u16,
    pack: Arc<Pack>,
    walk: Walk,
}

#[derive(Default)]
pub(super) struct Writer {
    /// The lock on the folder (`None`: the file system has none, or the store only reads).
    lock: Option<File>,
    /// The store could be written to when it was opened.
    pub ready: bool,
    /// By kind and [`Role`].
    pub open: [[Option<Open>; 2]; 2],
    next: Next,
    next_index: u32,
    pub log: Option<Log>,
    /// Encoded rows that are not in the index file yet, and the packs that grew since it was written to.
    waiting: Vec<u8>,
    pub grown: BTreeSet<u16>,
    moving: Option<Moving>,
    /// Records on their way to a pack (kept for its memory).
    buffer: Vec<u8>,
}

impl Writer {
    pub fn new(lock: Option<File>, next: Next, next_index: u32) -> Writer {
        Writer { lock, next, next_index, ..Writer::default() }
    }

    fn stamp(&mut self) -> u64 {
        let stamp = self.next.stamp;
        self.next.stamp += 1;
        stamp
    }

    fn is_open(&self, slot: u16) -> bool {
        self.open.iter().flatten().flatten().any(|o| o.slot == slot)
    }

    /// Keep the memory of a buffer for the next one, unless it is unusually large.
    fn keep_buffer(&mut self, buffer: Vec<u8>) {
        if buffer.capacity() <= BUFFER_KEPT {
            self.buffer = buffer;
        }
    }

    fn forget_pack(&mut self, slot: u16) {
        self.open.iter_mut().flatten().filter(|o| o.as_ref().is_some_and(|o| o.slot == slot)).for_each(|o| *o = None);
        self.grown.remove(&slot);
        self.moving.take_if(|m| m.slot == slot);
    }
}

/// A picture that may have to go, the least wanted one lowest.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Candidate {
    class: Class,
    used: u16,
    seq: u32,
    offset: u32,
    size: u64,
    slot: u16,
    key: u128,
}

/// Records gathered for one write, with where each came from.
#[derive(Default)]
struct Batch {
    pictures: Vec<(u128, Place, u32)>,
    tombs: u32,
}

impl PackStore {
    /// Keep `bytes` (a JPEG, or whatever the caller makes) as the picture of `key`, in place of the one there was. It may be
    /// read as soon as this returns. When the budget is reached, pictures of `class` and below make way.
    pub fn put(&self, kind: Kind, key: Hash128, size: (u32, u32), bytes: &[u8], class: Class) -> Result<(), PackError> {
        self.put_inner(kind, key, size, bytes, class, false).map(drop)
    }

    /// Return the exact resident location while the writer is still held.
    /// None means no safe receipt (failed bookkeeping or no resident record).
    pub fn put_with_witness(
        &self,
        kind: Kind,
        key: Hash128,
        size: (u32, u32),
        bytes: &[u8],
        class: Class,
    ) -> Result<Option<super::ResidentWitness>, PackError> {
        self.put_inner(kind, key, size, bytes, class, true)
    }

    fn put_inner(
        &self,
        kind: Kind,
        key: Hash128,
        (width, height): (u32, u32),
        bytes: &[u8],
        class: Class,
        witness: bool,
    ) -> Result<Option<super::ResidentWitness>, PackError> {
        let (Ok(width), Ok(height)) = (u16::try_from(width), u16::try_from(height)) else { return Err(PackError::BadPicture) };
        if bytes.is_empty() || bytes.len() > MAX_PICTURE {
            return Err(PackError::BadPicture);
        }
        let sum = checksum(bytes);
        let mut w = self.writer();
        self.may_write()?;
        let mut record = Record { removed: false, class, key: key.0, stamp: 0, len: bytes.len() as u32, width, height, sum };
        self.has_room(kind, &record)?;
        record.stamp = w.stamp();
        let mut buffer = std::mem::take(&mut w.buffer);
        buffer.clear();
        record.encode(&mut buffer);
        buffer.extend_from_slice(bytes);
        let place = self.append(&mut w, kind, Role::New, &buffer);
        w.keep_buffer(buffer);
        let place = place?;
        let used = self.today();
        let held = Held { offset: place.offset, len: record.len, width, height, slot: place.slot, used, class };
        self.enter(kind, key.0, held)?;
        self.note(&mut w, What::Put, kind, key.0, held);
        self.make_room(&mut w, kind, key.0, &held);
        // (the picture is kept; if there is trouble with the index file, the store says so from now on)
        let bookkeeping_ok = self.keep_up(&mut w, kind, record.size()).is_ok();
        // A competing writer cannot substitute the record before this receipt.
        // A legacy successful put may have failed subsequent index upkeep.
        // Such a resident record is not joint semantic publication authority.
        Ok(if witness && bookkeeping_ok { self.resident_witness(kind, key) } else { None })
    }

    /// Drop the pictures kept under `keys`, for good: they don't come back if the index is lost. Returns how many there
    /// were. After an error, none or some of them are gone.
    pub fn remove(&self, kind: Kind, keys: &[Hash128]) -> Result<usize, PackError> {
        let mut w = self.writer();
        let mut count = 0;
        for keys in keys.chunks(MOVE_RECORDS) {
            let there: BTreeSet<u128> = keys.iter().map(|k| k.0).filter(|k| self.table(kind).get(*k).is_some()).collect();
            if there.is_empty() {
                continue;
            }
            self.may_write()?;
            let mut buffer = Vec::with_capacity(there.len() * RECORD);
            for key in &there {
                let stamp = w.stamp();
                Record { removed: true, class: Class::Rest, key: *key, stamp, len: 0, width: 0, height: 0, sum: checksum(&[]) }.encode(&mut buffer);
            }
            let place = self.append(&mut w, kind, Role::New, &buffer)?;
            self.add_tombs(place.slot, buffer.len() as u32);
            for key in there {
                if let Some(gone) = self.leave(kind, key, |_| true) {
                    self.note(&mut w, What::Drop, kind, key, gone);
                    count += 1;
                }
            }
        }
        let _ = self.keep_up(&mut w, kind, 0);
        Ok(count)
    }

    /// Drop every picture of a kind and give the space back at once.
    pub fn clear(&self, kind: Kind) -> Result<(), PackError> {
        let mut w = self.writer();
        if self.access() != Access::ReadOnly(Why::DiskFull) {
            self.may_write()?;
        }
        self.may_change_files()?;
        self.table(kind).clear();
        for (slot, pack) in self.packs_of(kind) {
            pack.live.store(0, Ordering::Relaxed);
            pack.tombs.store(0, Ordering::Relaxed);
            w.forget_pack(slot);
            self.delete(&mut w, slot, &pack);
        }
        self.set_access(Access::ReadWrite);
        self.write_index(&mut w)
    }

    /// Write what the index file doesn't know yet. (Nothing is lost without it: after a crash the packs are looked through.)
    pub fn flush(&self) -> Result<(), PackError> {
        let mut w = self.writer();
        self.may_write()?;
        self.write_rows(&mut w)
    }

    /// Bring the index file up to date and let go of the folder, so that it can be opened for writing again. This object
    /// can still be read from.
    pub fn close(&self) {
        let mut w = self.writer();
        if self.access() == Access::ReadWrite {
            let _ = self.write_rows(&mut w);
        }
        self.set_access(Access::ReadOnly(Why::Retired));
        w.open = Default::default();
        w.moving = None;
        w.log = None;
        if let Some(lock) = w.lock.take() {
            // (closing the file is not enough: a process being started may hold a copy of it)
            let _ = lock.unlock();
        }
    }

    /// Try to write again after a failure, such as a full disk that has room now. The next write shows whether it works.
    /// (A store that could not be written to from the start has to be opened again, as after a drive was unplugged.)
    pub fn resume(&self) {
        let w = self.writer();
        if w.ready && matches!(self.access(), Access::ReadOnly(Why::DiskFull | Why::Failed(_))) {
            self.set_access(Access::ReadWrite);
        }
    }

    /// Do a small piece of the upkeep: bring a kind down to its budget, delete packs nobody needs, move some `bytes` (a few
    /// MB, say) of pictures out of packs with much waste, or write the index file anew. For a worker with nothing better to
    /// do; call it until [`Tidied::more`] is false. Puts wait for the step to end, readers for nothing.
    pub fn tidy(&self, bytes: usize) -> Result<Tidied, PackError> {
        let mut w = self.writer();
        let full = self.access() == Access::ReadOnly(Why::DiskFull);
        if !full {
            self.may_write()?;
        }
        self.may_change_files()?;
        self.today();
        let mut done = Tidied::default();
        for kind in Kind::ALL {
            let over = self.table(kind).bytes().saturating_sub(self.cap(kind));
            if over > 0 {
                self.evict(&mut w, kind, over, Class::Run, None);
            }
            self.let_go(&mut w, kind)?;
        }
        if let Some(freed) = self.delete_dead(&mut w)? {
            if freed > 0 && full {
                self.set_access(Access::ReadWrite);
            }
            done.freed = freed;
            done.more = true;
            return Ok(done);
        }
        // (moving needs room before it makes any)
        self.may_write()?;
        if w.moving.is_none() {
            w.moving = Kind::ALL.iter().find_map(|kind| self.wasteful_pack(&w, *kind));
        }
        if w.moving.is_some() {
            self.move_some(&mut w, bytes.max(1), &mut done)?;
            done.more = true;
            return Ok(done);
        }
        self.write_rows(&mut w)?;
        if self.index_is_old(&w) {
            self.write_index(&mut w)?;
        }
        Ok(done)
    }

    fn today(&self) -> u16 {
        let day = (self.clock)();
        self.today.store(day, Ordering::Relaxed);
        day
    }

    fn may_write(&self) -> Result<(), PackError> {
        match self.access() {
            Access::ReadWrite => Ok(()),
            Access::ReadOnly(why) => Err(PackError::ReadOnly(why)),
        }
    }

    /// Asked before files are made, renamed or deleted by name.
    fn may_change_files(&self) -> Result<(), PackError> {
        if self.is_reachable() { Ok(()) } else { Err(PackError::ReadOnly(Why::Closed)) }
    }

    /// A write failed: the store only reads from now on, and says why.
    fn failed(&self, e: &io::Error) -> PackError {
        let why = match e.kind() {
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => Why::DiskFull,
            // (a name that was free a moment ago: somebody else writes here)
            io::ErrorKind::AlreadyExists => Why::InUse,
            _ => Why::Failed(e.to_string()),
        };
        log::warn!("preview packs in {}: {why}; nothing more is kept until that is over", self.dir.display());
        self.set_access(Access::ReadOnly(why.clone()));
        PackError::ReadOnly(why)
    }

    fn add_tombs(&self, slot: u16, bytes: u32) {
        if let Some(pack) = self.pack(slot) {
            pack.tombs.fetch_add(bytes, Ordering::Relaxed);
        }
    }

    /// How large the packs of a kind get.
    pub(super) fn pack_limit(&self, kind: Kind) -> u64 {
        u64::from(self.pack_bytes).min((self.budget(kind) / 16).max(SMALL_PACK))
    }

    /// Append records to one of the kind's open packs. When that fails, the pack is as it was.
    fn append(&self, w: &mut Writer, kind: Kind, role: Role, records: &[u8]) -> Result<Place, PackError> {
        self.let_go(w, kind)?;
        let open = &mut w.open[kind.index()][role as usize];
        if open.is_none() {
            let made = self.new_pack(w.next.seq, kind);
            w.next.seq += 1;
            let made = made?;
            // (from now on the index file counts it among the packs there are, see `Contents::read`)
            w.grown.insert(made.slot);
            *open = Some(made);
        }
        let Some(o) = open.as_mut() else { return Err(PackError::ReadOnly(Why::Closed)) };
        let at = o.pack.len();
        o.fresh = true;
        if let Err(e) = self.files.write_at(&o.file, records, at) {
            if self.files.set_len(&o.file, at).is_err() {
                // (half a record stays at its end: it is cut off when the store is opened again)
                *open = None;
            }
            return Err(self.failed(&e));
        }
        let place = Place { slot: o.slot, offset: at as u32 };
        o.pack.len.store((at + records.len() as u64) as u32, Ordering::Relaxed);
        self.on_disk[kind.index()].fetch_add(records.len() as u64, Ordering::Relaxed);
        w.grown.insert(place.slot);
        Ok(place)
    }

    fn new_pack(&self, seq: u32, kind: Kind) -> Result<Open, PackError> {
        self.may_change_files()?;
        let slot = self.free_slot().ok_or(PackError::TooMany)?;
        let name = PackName { seq, kind, version: self.versions[kind.index()] };
        let path = self.dir.join(name.file_name());
        let file = self.files.create(&path).map_err(|e| self.failed(&e))?;
        if let Err(e) = self.files.write_at(&file, &name.header(), 0) {
            drop(file);
            let _ = self.files.remove(&path);
            return Err(self.failed(&e));
        }
        let pack = Arc::new(Pack::new(name, path, false, PACK_HEADER as u32));
        self.on_disk[kind.index()].fetch_add(PACK_HEADER as u64, Ordering::Relaxed);
        let mut packs = self.packs.write().unwrap_or_else(PoisonError::into_inner);
        if let Some(place) = packs.get_mut(slot as usize) {
            *place = Some(pack.clone());
        } else {
            packs.push(Some(pack.clone()));
        }
        Ok(Open { slot, pack, file: Arc::new(file), fresh: true })
    }

    /// A slot for a new pack: a fresh one, so that nobody mistakes the new pack for an old one, while there are any.
    fn free_slot(&self) -> Option<u16> {
        let packs = self.packs.read().unwrap_or_else(PoisonError::into_inner);
        match u16::try_from(packs.len()) {
            Ok(slot) => Some(slot),
            Err(_) => packs.iter().position(Option::is_none).map(|slot| slot as u16),
        }
    }

    /// Delete a pack nobody needs. Whether it is gone.
    fn delete(&self, w: &mut Writer, slot: u16, pack: &Pack) -> bool {
        w.forget_pack(slot);
        let removed = self.files.remove(&pack.path);
        // (after that nobody can open it any more, and its space comes back once it is closed)
        pack.file.lock().unwrap_or_else(PoisonError::into_inner).take();
        match removed {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                log::warn!("preview packs: can't delete {}: {e}", pack.path.display());
                pack.stuck.store(true, Ordering::Relaxed);
                false
            }
            _ => {
                if let Some(place) = self.packs.write().unwrap_or_else(PoisonError::into_inner).get_mut(slot as usize) {
                    *place = None;
                }
                self.on_disk[pack.name.kind.index()].fetch_sub(pack.len(), Ordering::Relaxed);
                true
            }
        }
    }

    /// Note a change for the index file.
    fn note(&self, w: &mut Writer, what: What, kind: Kind, key: u128, held: Held) {
        if let Some(row) = self.row(what, kind, key, held) {
            row.encode(&mut w.waiting);
        }
    }

    /// After a change: write to the index file when enough is waiting, and hold the packs within reason for a caller that
    /// never tidies.
    fn keep_up(&self, w: &mut Writer, kind: Kind, added: u64) -> Result<(), PackError> {
        if w.waiting.len() >= WAITING_ROWS * ROW {
            self.write_rows(w)?;
            if w.log.as_ref().is_some_and(|log| log.changes > self.many_changes()) {
                self.write_index(w)?;
            }
        }
        let reach = self.budget(kind).saturating_add(2 * self.pack_limit(kind));
        if added > 0 && self.on_disk[kind.index()].load(Ordering::Relaxed) > reach {
            self.may_change_files()?;
            if self.delete_dead(w)?.is_some() {
                return Ok(());
            }
            if w.moving.is_none() {
                w.moving = self.wasteful_pack(w, kind);
            }
            self.move_some(w, (added * 4) as usize, &mut Tidied::default())?;
        }
        Ok(())
    }

    /// Whether a picture fits beside the ones that matter more, not counting the one it replaces.
    fn has_room(&self, kind: Kind, record: &Record) -> Result<(), PackError> {
        let table = self.table(kind);
        let above: u64 = Class::ALL.iter().filter(|c| **c > record.class).map(|c| table.of_class(*c).1).sum();
        let replaced = table.get(record.key).filter(|h| h.class > record.class).map_or(0, |h| h.size());
        if above.saturating_sub(replaced) + record.size() > self.cap(kind) { Err(PackError::NoRoom) } else { Ok(()) }
    }

    /// Bring a kind down to its budget after `key` was put in, by dropping others that matter no more.
    fn make_room(&self, w: &mut Writer, kind: Kind, key: u128, new: &Held) {
        let (table, cap) = (self.table(kind), self.cap(kind));
        let over = table.bytes().saturating_sub(cap);
        if over == 0 {
            return;
        }
        let mut below = 0;
        let enough = |class: &Class| {
            below += table.of_class(*class).1.saturating_sub(if *class == new.class { new.size() } else { 0 });
            below >= over
        };
        let highest = Class::ALL.into_iter().filter(|c| *c <= new.class).find(enough).unwrap_or(new.class);
        // (a little more than needed, so that the next puts don't look through the whole index again; but for that no
        // picture of a higher class goes)
        self.evict(w, kind, over + cap / 32, highest, Some(key));
    }

    /// Drop pictures up to `highest` until `bytes` of them are gone, all but `spared`: the lowest class first, then those
    /// not used for longest, then those written first (whose packs are then gone as a whole).
    fn evict(&self, w: &mut Writer, kind: Kind, bytes: u64, highest: Class, spared: Option<u128>) {
        let today = self.today();
        let seqs: Vec<u32> = self.packs.read().unwrap_or_else(PoisonError::into_inner).iter().map(|p| p.as_ref().map_or(0, |p| p.name.seq)).collect();
        // the most wanted of those that go is on top, and leaves again when the others are enough
        let mut going: BinaryHeap<Candidate> = BinaryHeap::new();
        let mut total = 0;
        self.table(kind).visit(|key, h| {
            if h.class > highest || spared == Some(key) {
                return;
            }
            let seq = seqs.get(h.slot as usize).copied().unwrap_or(0);
            // (nothing was used after today, whatever the clock said then)
            let used = h.used.min(today);
            let one = Candidate { class: h.class, used, seq, offset: h.offset, size: h.size(), slot: h.slot, key };
            if total >= bytes && going.peek().is_some_and(|top| *top <= one) {
                return;
            }
            total += one.size;
            going.push(one);
            while let Some(top) = going.peek().filter(|top| total - top.size >= bytes) {
                total -= top.size;
                going.pop();
            }
        });
        for one in going {
            // (one that was given a higher class meanwhile stays)
            let same = |h: &Held| (h.class, h.slot, h.offset) == (one.class, one.slot, one.offset);
            if let Some(gone) = self.leave(kind, one.key, same) {
                self.note(w, What::Drop, kind, one.key, gone);
                self.evicted.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    /// Stop adding to packs that are full, and to those that are worth tidying themselves: mostly waste, too large since the
    /// budget became smaller, or with nothing left in them (somebody may have deleted the file). One that is done is safe
    /// from a power cut: it may be all that is left of the ones it was made from.
    fn let_go(&self, w: &mut Writer, kind: Kind) -> Result<(), PackError> {
        let limit = self.pack_limit(kind);
        let done = |open: &mut Open| {
            let (pack, len) = (&open.pack, open.pack.len());
            len >= limit || (len >= limit / 4 && pack.waste() * 2 > len) || (len > PACK_HEADER as u64 && pack.is_dead())
        };
        for open in &mut w.open[kind.index()] {
            if let Some(done) = open.take_if(done) {
                self.files.sync(&done.file).map_err(|e| self.failed(&e))?;
            }
        }
        Ok(())
    }

    /// Delete a pack that nothing in is needed of, if there is one. Returns the bytes that gives back.
    fn delete_dead(&self, w: &mut Writer) -> Result<Option<u64>, PackError> {
        let of = |kind| self.packs_of(kind).into_iter().find(|(slot, p)| p.is_dead() && !p.stuck.load(Ordering::Relaxed) && !w.is_open(*slot));
        let Some((slot, pack)) = Kind::ALL.into_iter().find_map(of) else { return Ok(None) };
        // (it may be dead because the last of its pictures has just been moved)
        self.settle(w)?;
        Ok(Some(if self.delete(w, slot, &pack) { pack.len() } else { 0 }))
    }

    /// The pack that gives back most, if it is worth it: a third of it is waste, or the kind is over its budget.
    fn wasteful_pack(&self, w: &Writer, kind: Kind) -> Option<Moving> {
        let over = self.on_disk[kind.index()].load(Ordering::Relaxed) > self.budget(kind);
        let share = |p: &Pack| p.waste() * 1000 / p.len().max(1);
        let fit = |slot: u16, p: &Pack| !p.stuck.load(Ordering::Relaxed) && !w.is_open(slot) && share(p) > if over { 60 } else { 333 };
        let (slot, pack) = self.packs_of(kind).into_iter().filter(|(slot, p)| fit(*slot, p)).max_by_key(|(_, p)| share(p))?;
        match self.file_of(&pack) {
            Ok(file) => Some(Moving { slot, walk: Walk::new(file, PACK_HEADER as u64, pack.len(), MOVE_READ), pack }),
            Err(e) => {
                pack.stuck.store(!self.cannot_read(slot, &pack, &e), Ordering::Relaxed);
                None
            }
        }
    }

    /// Move some of what is still wanted out of the pack being emptied, and delete it when that was all.
    fn move_some(&self, w: &mut Writer, bytes: usize, done: &mut Tidied) -> Result<(), PackError> {
        let Some(mut moving) = w.moving.take() else { return Ok(()) };
        let mut records = std::mem::take(&mut w.buffer);
        records.clear();
        let gathered = self.gather(&mut moving, bytes.min(MOVE_MOST), &mut records);
        let result = match gathered {
            Ok((batch, at_end)) => self.move_batch(w, &moving, &batch, &records, at_end, done).map(|()| !at_end),
            Err(e) => {
                // (what can still be read from it stays where it is)
                log::warn!("preview packs: can't read {}: {e}", moving.pack.path.display());
                moving.pack.stuck.store(true, Ordering::Relaxed);
                Ok(false)
            }
        };
        w.keep_buffer(records);
        if let Ok(true) = result {
            w.moving = Some(moving);
        }
        // (after a failed write the pack is begun again some time: what was moved already is not wanted there any more)
        result.map(|_| ())
    }

    /// Collect the next `bytes` of records that are still wanted. Whether the pack has no more.
    fn gather(&self, moving: &mut Moving, bytes: usize, records: &mut Vec<u8>) -> io::Result<(Batch, bool)> {
        let table = self.table(moving.pack.name.kind);
        let mut batch = Batch::default();
        for _ in 0..MOVE_RECORDS {
            if records.len() >= bytes {
                return Ok((batch, false));
            }
            let Some((at, mut record)) = moving.walk.next()? else { return Ok((batch, true)) };
            let held = table.get(record.key);
            if record.removed {
                // (while the key has a picture, its stamp is higher than that of every dead one)
                if held.is_none() {
                    record.encode(records);
                    batch.tombs += RECORD as u32;
                }
                continue;
            }
            let place = Place { slot: moving.slot, offset: at };
            let Some(held) = held.filter(|h| h.place() == place) else { continue };
            // (a damaged one is left behind, and dropped with the pack)
            if let Some(picture) = moving.walk.payload(at, &record)? {
                record.class = held.class;
                batch.pictures.push((record.key, place, records.len() as u32));
                record.encode(records);
                records.extend_from_slice(picture);
            }
        }
        Ok((batch, false))
    }

    fn move_batch(&self, w: &mut Writer, moving: &Moving, batch: &Batch, records: &[u8], at_end: bool, done: &mut Tidied) -> Result<(), PackError> {
        let kind = moving.pack.name.kind;
        if !records.is_empty() {
            let to = self.append(w, kind, Role::Moved, records)?;
            self.add_tombs(to.slot, batch.tombs);
            let new_home = self.pack(to.slot);
            for (key, from, offset) in &batch.pictures {
                let there = |h: &Held| (h.place() == *from).then_some(Held { slot: to.slot, offset: to.offset + offset, ..*h });
                if let Some((before, after)) = self.table(kind).change(*key, there) {
                    if let Some(pack) = &new_home {
                        pack.live.fetch_add(after.size(), Ordering::Relaxed);
                    }
                    self.release(&before);
                    self.note(w, What::Put, kind, *key, after);
                }
            }
            done.moved += records.len() as u64;
        }
        if at_end { self.finish_move(w, moving, done) } else { Ok(()) }
    }

    /// Everything wanted has left the pack: delete it, once the index file says so (which waits for the copies to last).
    fn finish_move(&self, w: &mut Writer, moving: &Moving, done: &mut Tidied) -> Result<(), PackError> {
        let kind = moving.pack.name.kind;
        self.may_change_files()?;
        if moving.pack.live.load(Ordering::Relaxed) > 0 {
            // (what could not be found in the pack any more, or was damaged)
            self.drop_all_in(kind, moving.slot);
        }
        self.write_rows(w)?;
        if self.delete(w, moving.slot, &moving.pack) {
            done.freed += moving.pack.len();
        }
        Ok(())
    }

    /// Changes that are worth writing the index file anew for.
    fn many_changes(&self) -> u64 {
        let pictures: usize = Kind::ALL.iter().map(|k| Class::ALL.iter().map(|c| self.table(*k).of_class(*c).0).sum::<usize>()).sum();
        (pictures as u64 / 4).max(CHANGES)
    }

    fn index_is_old(&self, w: &Writer) -> bool {
        let Some(log) = &w.log else { return false };
        // (when pictures were last used is only in a whole index: written once a day at most)
        log.changes > self.many_changes() || (self.touched.load(Ordering::Relaxed) && log.day != self.today())
    }

    /// Have the disk keep what was moved. After a power cut the index file may know more than the packs hold; the latest
    /// pictures are lost then, but one that was moved is not to be looked for in a place it never reached.
    fn settle(&self, w: &mut Writer) -> Result<(), PackError> {
        for open in w.open.iter_mut().filter_map(|roles| roles[Role::Moved as usize].as_mut()).filter(|o| o.fresh) {
            self.files.sync(&open.file).map_err(|e| self.failed(&e))?;
            open.fresh = false;
        }
        Ok(())
    }

    /// Add what is waiting to the index file.
    fn write_rows(&self, w: &mut Writer) -> Result<(), PackError> {
        self.settle(w)?;
        let late = std::mem::take(&mut *self.late.lock().unwrap_or_else(PoisonError::into_inner));
        late.iter().for_each(|row| row.encode(&mut w.waiting));
        if w.waiting.is_empty() && w.grown.is_empty() {
            return Ok(());
        }
        let packs = self.pack_rows(|slot| w.grown.contains(&slot));
        let Some(log) = &mut w.log else { return self.write_index(w) };
        let mut bytes = Vec::with_capacity(w.waiting.len() + 256);
        frame(&mut bytes, Part::Change, w.next, &w.waiting, &packs);
        // (where this fails the next frame goes to the same place, over whatever was written of this one)
        self.files.write_at(&log.file, &bytes, log.len).map_err(|e| self.failed(&e))?;
        log.len += bytes.len() as u64;
        log.changes += (w.waiting.len() / ROW) as u64;
        w.waiting.clear();
        w.grown.clear();
        Ok(())
    }

    fn pack_rows(&self, wanted: impl Fn(u16) -> bool) -> Vec<PackRow> {
        let packs = self.packs.read().unwrap_or_else(PoisonError::into_inner);
        let row = |p: &Pack| PackRow { seq: p.name.seq, covered: p.len.load(Ordering::Relaxed), tombs: p.tombs.load(Ordering::Relaxed) };
        packs.iter().enumerate().filter_map(|(slot, p)| p.as_ref().filter(|p| !p.stale && wanted(slot as u16)).map(|p| row(p))).collect()
    }

    /// Write the whole index to a new file, which takes the place of the old one once it is complete.
    pub(super) fn write_index(&self, w: &mut Writer) -> Result<(), PackError> {
        self.may_change_files()?;
        self.settle(w)?;
        // (what is waiting is in the tables already; what is changed from here on waits for the next write)
        let late = std::mem::take(&mut *self.late.lock().unwrap_or_else(PoisonError::into_inner));
        let path = self.dir.join(index_name(w.next_index));
        let draft = path.with_extension("tmp");
        let written = self.write_whole(w, &draft).and_then(|(file, len)| {
            self.files.rename(&draft, &path)?;
            Ok(Log { path, file, len, changes: 0, day: self.today() })
        });
        match written {
            Ok(log) => {
                w.next_index += 1;
                if let Some(old) = w.log.replace(log) {
                    // (one that stays is older, and goes when the store is opened)
                    let _ = self.files.remove(&old.path);
                }
                w.waiting.clear();
                w.grown.clear();
                self.touched.store(false, Ordering::Relaxed);
                Ok(())
            }
            Err(e) => {
                self.late.lock().unwrap_or_else(PoisonError::into_inner).splice(..0, late);
                let _ = self.files.remove(&draft);
                Err(self.failed(&e))
            }
        }
    }

    fn write_whole(&self, w: &Writer, draft: &std::path::Path) -> io::Result<(File, u64)> {
        // (left from a store that ended while it wrote one)
        let _ = std::fs::remove_file(draft);
        let file = self.files.create(draft)?;
        let mut bytes = index_header(w.next_index, self.today());
        let mut len = 0;
        frame(&mut bytes, Part::Whole, w.next, &[], &self.pack_rows(|_| true));
        let seqs: Vec<Option<u32>> =
            self.packs.read().unwrap_or_else(PoisonError::into_inner).iter().map(|p| p.as_ref().map(|p| p.name.seq)).collect();
        let (mut part, mut rows) = (Vec::new(), Vec::new());
        for (kind, shard) in Kind::ALL.iter().flat_map(|kind| (0..SHARDS).map(move |shard| (*kind, shard))) {
            self.table(kind).shard(shard, &mut part);
            rows.clear();
            for (key, held) in &part {
                if let Some(seq) = seqs.get(held.slot as usize).copied().flatten() {
                    Row { what: What::Put, kind, seq, key: *key, held: *held }.encode(&mut rows);
                }
            }
            if !rows.is_empty() {
                frame(&mut bytes, Part::Whole, w.next, &rows, &[]);
            }
            if bytes.len() >= INDEX_PIECE {
                self.files.write_at(&file, &bytes, len)?;
                len += bytes.len() as u64;
                bytes.clear();
            }
        }
        frame(&mut bytes, Part::End, w.next, &[], &[]);
        self.files.write_at(&file, &bytes, len)?;
        self.files.sync(&file)?;
        Ok((file, len + bytes.len() as u64))
    }
}
