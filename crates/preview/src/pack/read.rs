//! Reading pictures: one positioned read each, or one for a stretch of neighbours.

use std::fs::File;
use std::io;
use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError, Weak};

use super::files::read_at;
use super::format::{RECORD, RECORD_MAGIC, Record, Row, What, checksum};
use super::open::LOCK;
use super::table::Held;
use super::{Kind, MAX_OPEN, Pack, PackStore};
use crate::Hash128;

/// A batch reads over a gap of this many bytes rather than seek past it.
const GAP: u64 = 64 << 10;
/// Most bytes a batch reads at once.
const STRETCH: u64 = 2 << 20;

/// A picture as it was put in.
#[derive(Clone, PartialEq, Eq)]
pub struct Picture {
    /// The record, whose first [`RECORD`] bytes are the store's (kept, so that a read copies nothing).
    record: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

impl Picture {
    pub fn bytes(&self) -> &[u8] {
        self.record.get(RECORD..).unwrap_or_default()
    }

    /// `record` as the picture of `key`, if every byte is as it was written.
    fn check(record: Vec<u8>, key: u128, held: &Held) -> Option<Picture> {
        let head = Record::decode(&record)?;
        let bytes = record.get(RECORD..)?;
        let right = !head.removed && head.key == key && head.len == held.len && bytes.len() == held.len as usize && checksum(bytes) == head.sum;
        right.then_some(Picture { width: head.width.into(), height: head.height.into(), record })
    }
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Picture({} x {}, {} bytes)", self.width, self.height, self.bytes().len())
    }
}

/// Opaque identity of one resident derived record, captured from the index.
/// No content check or filesystem access. A Weak keeps allocation identity
/// without retaining an evicted pack or its open file handle.
pub struct ResidentWitness {
    pack: Weak<Pack>,
    kind: Kind,
    key: Hash128,
    held: Held,
}

impl ResidentWitness {
    pub fn dimensions(&self) -> (u32, u32) {
        (self.held.width.into(), self.held.height.into())
    }
    pub fn bytes(&self) -> u32 {
        self.held.len
    }
    /// Check that this specific record is still in the in-memory index.
    /// Snapshot equality alone does not prove a record survived eviction.
    pub fn is_current(&self, store: &PackStore) -> bool {
        store.resident_witness(self.kind, self.key).is_some_and(|current| self.same(&current))
    }
    /// Class and use-date updates leave the same pixels in the same record.
    pub fn same(&self, other: &Self) -> bool {
        Weak::ptr_eq(&self.pack, &other.pack)
            && self.pack.strong_count() > 0
            && self.kind == other.kind
            && self.key == other.key
            && self.held.place() == other.held.place()
            && self.held.len == other.held.len
            && self.dimensions() == other.dimensions()
    }
}

/// A picture that a batch is to read.
struct Wanted {
    pack: Arc<Pack>,
    held: Held,
    index: usize,
}

impl PackStore {
    /// Observe one exact resident location while its index entry is locked.
    /// A later reader must separately validate its receipt before publishing.
    pub fn resident_witness(&self, kind: Kind, key: Hash128) -> Option<ResidentWitness> {
        let (pack, held) = self.find(kind, key)?;
        Some(ResidentWitness { pack: Arc::downgrade(&pack), kind, key, held })
    }

    /// Read one witnessed resident record, never follow the key to a
    /// replacement. The existing pack reader's record validation applies
    /// once, as on an ordinary read; there is no second content comparison.
    /// No original, repair, relookup retry, or index mutation on failure.
    /// Consumers must still revalidate the larger owner receipt.
    pub fn read_exact_resident(&self, witness: &ResidentWitness) -> Option<Picture> {
        let (pack, held) = self.find(witness.kind, witness.key)?;
        let observed = ResidentWitness { pack: Arc::downgrade(&pack), kind: witness.kind, key: witness.key, held };
        if !witness.same(&observed) || held.len > 32 << 20 {
            return None;
        }
        let file = self.file_of(&pack).ok()?;
        let mut record = Vec::new();
        read_at(&file, &mut record, held.offset.into(), held.size() as usize).ok()?;
        let picture = Picture::check(record, witness.key.0, &held)?;
        if (picture.width, picture.height) != witness.dimensions() || !witness.is_current(self) {
            return None;
        }
        Some(picture)
    }

    /// The picture kept under `key`. `None` when there is none, when its drive can't be read, and when it was damaged or
    /// its pack was deleted: then it is dropped, so that [`Self::contains`] says so too and it can be made again.
    pub fn get(&self, kind: Kind, key: Hash128) -> Option<Picture> {
        let found = self.read(kind, key);
        if found.is_some() { &self.hits } else { &self.misses }.fetch_add(1, Ordering::Relaxed);
        found
    }

    fn read(&self, kind: Kind, key: Hash128) -> Option<Picture> {
        let mut seen = None;
        loop {
            let (pack, held) = self.find(kind, key)?;
            let mut record = Vec::new();
            let read = self.file_of(&pack).and_then(|file| read_at(&file, &mut record, held.offset.into(), held.size() as usize));
            match read {
                Ok(()) => {
                    let picture = Picture::check(record, key.0, &held);
                    match picture {
                        Some(_) => self.used(kind, key),
                        None => self.drop_damaged(kind, key, &held),
                    }
                    return picture;
                }
                // The pack was tidied away between the two steps: the picture is in another one now.
                Err(e) if e.kind() == io::ErrorKind::NotFound && seen != Some(held.place()) => seen = Some(held.place()),
                Err(e) => {
                    self.cannot_read(held.slot, &pack, &e);
                    return None;
                }
            }
        }
    }

    /// Where a picture is. The pack is looked up before the entry can move on, so the two belong together.
    fn find(&self, kind: Kind, key: Hash128) -> Option<(Arc<Pack>, Held)> {
        self.table(kind).with(key.0, |held| Some((self.pack(held.slot)?, *held)))
    }

    fn used(&self, kind: Kind, key: Hash128) {
        if self.table(kind).touch(key.0, self.today.load(Ordering::Relaxed)) && self.budget(kind) != u64::MAX {
            self.touched.store(true, Ordering::Relaxed);
        }
    }

    fn drop_damaged(&self, kind: Kind, key: Hash128, held: &Held) {
        let row = self.row(What::Drop, kind, key.0, *held);
        if self.leave(kind, key.0, |h| h.place() == held.place()).is_some() {
            log::warn!("preview packs: a {} was damaged on disk; it will be made again", kind.name());
            self.damaged.fetch_add(1, Ordering::Relaxed);
            self.remember(row.into_iter().collect());
        }
    }

    /// A pack can't be read. That says nothing about its pictures (the drive may be back in a moment), unless somebody
    /// deleted the file and not the folder: then they are dropped, so that [`Self::contains`] says so and they are made
    /// again. Whether that is so.
    pub(super) fn cannot_read(&self, slot: u16, pack: &Pack, e: &io::Error) -> bool {
        log::debug!("preview packs: can't read {}: {e}", pack.path.display());
        // (the folder first: the drive may have come back since)
        let deleted = e.kind() == io::ErrorKind::NotFound && self.dir.join(LOCK).is_file() && self.is_reachable() && !pack.path.exists();
        if deleted {
            pack.tombs.store(0, Ordering::Relaxed);
            let lost = self.drop_all_in(pack.name.kind, slot);
            log::warn!("preview packs: {} is gone, with {lost} previews", pack.path.display());
        }
        deleted
    }

    /// Drop every picture the index still has in a pack. Returns how many there were.
    pub(super) fn drop_all_in(&self, kind: Kind, slot: u16) -> usize {
        let mut lost = Vec::new();
        self.table(kind).visit(|key, held| {
            if held.slot == slot {
                lost.push((key, *held));
            }
        });
        let rows: Vec<Row> = lost
            .into_iter()
            .filter_map(|(key, held)| {
                let row = self.row(What::Drop, kind, key, held);
                self.leave(kind, key, |h| h.place() == held.place())?;
                row
            })
            .collect();
        let count = rows.len();
        self.damaged.fetch_add(count as u64, Ordering::Relaxed);
        self.remember(rows);
        count
    }

    /// The pack's file, opened if it is not. At most [`MAX_OPEN`] are kept; one that is let go stays open for those
    /// who are reading from it.
    pub(super) fn file_of(&self, pack: &Arc<Pack>) -> io::Result<Arc<File>> {
        let file = {
            let mut kept = pack.file.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(file) = kept.as_ref() {
                return Ok(file.clone());
            }
            // (the folder at this path may be another one now, with packs of the same names)
            if !self.is_reachable() {
                return Err(io::Error::other("the folder is not where it was"));
            }
            let file = Arc::new(File::open(&pack.path)?);
            *kept = Some(file.clone());
            file
        };
        let longest = {
            let mut opened = self.opened.lock().unwrap_or_else(PoisonError::into_inner);
            opened.push_back(pack.clone());
            if opened.len() > MAX_OPEN { opened.pop_front() } else { None }
        };
        if let Some(longest) = longest {
            longest.file.lock().unwrap_or_else(PoisonError::into_inner).take();
        }
        Ok(file)
    }

    /// Read many pictures in the order they lie on disk, neighbours in one read. `each` gets every index into `keys` once,
    /// with the picture kept under that key; the missing ones come first.
    pub fn get_many(&self, kind: Kind, keys: &[Hash128], mut each: impl FnMut(usize, Option<Picture>)) {
        let mut wanted = Vec::with_capacity(keys.len());
        for (index, key) in keys.iter().enumerate() {
            match self.find(kind, *key) {
                Some((pack, held)) => wanted.push(Wanted { pack, held, index }),
                None => {
                    self.misses.fetch_add(1, Ordering::Relaxed);
                    each(index, None);
                }
            }
        }
        wanted.sort_unstable_by_key(|w| (w.pack.name.seq, w.held.offset));
        let mut buffer = Vec::new();
        for stretch in wanted.chunk_by(|a, b| a.pack.name.seq == b.pack.name.seq && u64::from(b.held.offset) <= a.held.end() + GAP) {
            let mut rest = stretch;
            while let Some(first) = rest.first() {
                let start = u64::from(first.held.offset);
                let count = rest.iter().take_while(|w| w.held.end() <= start + STRETCH).count().max(1);
                let (now, later) = rest.split_at_checked(count).unwrap_or((rest, &[]));
                self.read_stretch(kind, keys, now, &mut buffer, &mut each);
                rest = later;
            }
        }
    }

    fn read_stretch(&self, kind: Kind, keys: &[Hash128], stretch: &[Wanted], buffer: &mut Vec<u8>, each: &mut impl FnMut(usize, Option<Picture>)) {
        let (Some(first), Some(last)) = (stretch.first(), stretch.last()) else { return };
        let start = u64::from(first.held.offset);
        buffer.clear();
        if stretch.len() > 1
            && let Ok(file) = self.file_of(&first.pack)
        {
            // (what this can't give is read one by one below, which also tells why)
            let _ = read_at(&file, buffer, start, (last.held.end() - start) as usize);
        }
        for w in stretch {
            let Some(key) = keys.get(w.index) else { continue };
            let from = (u64::from(w.held.offset) - start) as usize;
            let record = buffer.get(from..from + w.held.size() as usize);
            match record.and_then(|r| Picture::check(r.to_vec(), key.0, &w.held)) {
                Some(picture) => {
                    self.used(kind, *key);
                    self.hits.fetch_add(1, Ordering::Relaxed);
                    each(w.index, Some(picture));
                }
                None => each(w.index, self.get(kind, *key)),
            }
        }
    }
}

/// Goes through the records of a pack from front to back. Where there is none (something on the disk went bad, or a write
/// was cut short) it looks on for the next one.
pub(super) struct Walk {
    file: Arc<File>,
    at: u64,
    end: u64,
    window: Vec<u8>,
    /// Where `window` lies in the file, and how much is read at a time.
    base: u64,
    read: usize,
}

impl Walk {
    pub fn new(file: Arc<File>, from: u64, end: u64, read: usize) -> Walk {
        Walk { file, at: from, end, window: Vec::new(), base: from, read }
    }

    /// What the window holds from `at` on: at least `want` bytes, unless the pack ends before.
    fn have(&mut self, at: u64, want: usize) -> io::Result<&[u8]> {
        let held = self.base..self.base + self.window.len() as u64;
        if !held.contains(&at) || at + want as u64 > held.end {
            let len = (want.max(self.read) as u64).min(self.end.saturating_sub(at));
            read_at(&self.file, &mut self.window, at, len as usize)?;
            self.base = at;
        }
        Ok(self.window.get((at - self.base) as usize..).unwrap_or_default())
    }

    /// The next record and where it starts.
    pub fn next(&mut self) -> io::Result<Option<(u32, Record)>> {
        while self.at + RECORD as u64 <= self.end {
            let (at, end) = (self.at, self.end);
            let ahead = self.have(at, RECORD)?;
            if ahead.len() < RECORD {
                // (the file is shorter than it was)
                break;
            }
            if let Some(record) = Record::decode(ahead).filter(|r| at + r.size() <= end) {
                self.at += record.size();
                return Ok(Some((at as u32, record)));
            }
            let magic = ahead.windows(RECORD_MAGIC.len()).skip(1).position(|w| w == RECORD_MAGIC);
            self.at += match magic {
                Some(skipped) => skipped as u64 + 1,
                None => (ahead.len().saturating_sub(RECORD_MAGIC.len() - 1) as u64).max(1),
            };
        }
        Ok(None)
    }

    /// The bytes of the picture that follows `record` at `at`, if they are as they were written.
    pub fn payload(&mut self, at: u32, record: &Record) -> io::Result<Option<&[u8]>> {
        let whole = self.have(at.into(), record.size() as usize)?;
        Ok(whole.get(RECORD..record.size() as usize).filter(|bytes| checksum(bytes) == record.sum))
    }
}
