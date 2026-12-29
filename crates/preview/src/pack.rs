//! [`PackStore`]: millions of small pictures in a few large files.
//!
//! A million thumbnails as a million files make a folder that network drives, backups and file managers choke on. Here
//! they are appended to pack files of some 256 MB, with an index in memory that says where each one lies:
//!
//! - **Finding** one touches no disk, and **reading** one is one positioned read, checked against its checksum.
//! - **Two kinds** of picture ([`Kind`]) share the store, each with packs, a budget and a version of its own: a changed
//!   encoder drops the pictures it made and no others.
//! - **Full**: past a kind's budget the pictures of the lowest [`Class`] go first, and among those the ones not used for
//!   longest. A picture is never kept at the cost of one that matters more.
//! - **Space** that dropped pictures leave in the packs is taken back by [`PackStore::tidy`], a small step per call, from
//!   whatever thread the caller has for it. Readers go on meanwhile: no lock is held over a disk access they could wait for.
//! - **A crash** loses at most the picture being written. What the index file doesn't know yet is read from the ends of
//!   the packs, and the index can always be made again from the packs alone (which may bring back pictures that were
//!   dropped to make room, or an earlier one of the same key; never one of a key that was removed).
//! - **One process writes.** A second one that opens the folder reads what is there ([`Why::InUse`]).
//! - **When writing fails** (the disk is full, the drive is gone) the store goes on reading, refuses to write and says why
//!   ([`PackStore::access`]), until [`PackStore::resume`].
//!
//! The pictures can all be made again, so nothing waits for the disk on every write: a power cut may lose the latest ones,
//! and what it garbles is found by its checksum when it is read.

mod files;
mod format;
mod open;
mod read;
mod table;
mod write;

#[cfg(test)]
mod tests;

use std::collections::VecDeque;
use std::fmt;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, RwLock};

use crate::{Hash128, WriteGate};
use files::Files;
use format::{PACK_HEADER, PackName, Row};
use table::{Held, Table};
use write::Writer;

pub use read::{Picture, ResidentWitness};

/// Most bytes of one picture.
pub const MAX_PICTURE: usize = 64 << 20;

/// Packs kept open for reading at a time: a process may only have so many files open (256 on macOS).
const MAX_OPEN: usize = 48;

/// The two products kept for a photo.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    /// The grid's thumbnail (256 px, some 12 KB).
    Thumb,
    /// The picture photos are culled by (2048 px, some 400 KB).
    Cull,
}

impl Kind {
    pub const ALL: [Kind; 2] = [Kind::Thumb, Kind::Cull];

    const fn index(self) -> usize {
        self as usize
    }

    /// What its packs' names start with.
    const fn name(self) -> &'static str {
        match self {
            Kind::Thumb => "thumb",
            Kind::Cull => "cull",
        }
    }
}

/// How much it matters to keep a picture when room runs out, least first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Class {
    #[default]
    Rest,
    /// Recent imports and the like.
    Recent,
    /// Wanted at hand, as for photos nobody has decided about.
    Keep,
    /// Part of a run in progress.
    Run,
}

impl Class {
    pub const ALL: [Class; 4] = [Class::Rest, Class::Recent, Class::Keep, Class::Run];
    const COUNT: usize = Self::ALL.len();

    /// The class in the low two bits.
    const fn from_bits(bits: u8) -> Class {
        Self::ALL[(bits & 3) as usize]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KindOptions {
    /// Version of whatever makes the pictures: pictures of another version are not found and their packs are deleted.
    pub version: u16,
    /// Bytes on disk (`u64::MAX`: no limit).
    pub budget: u64,
}

#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub thumbs: KindOptions,
    pub culls: KindOptions,
    /// How large a pack gets. A kind with a small budget has smaller ones, so that room comes back in small pieces.
    pub pack_bytes: u32,
}

impl Default for Options {
    fn default() -> Options {
        Options { thumbs: KindOptions { version: 1, budget: u64::MAX }, culls: KindOptions { version: 1, budget: 32 << 30 }, pack_bytes: 256 << 20 }
    }
}

/// Why a store can't be written to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Why {
    /// Another process (or another store in this one) has the folder open for writing.
    InUse,
    DiskFull,
    /// The folder is closed for now by the store's gate ([`PackStore::set_gate`]): its path leads somewhere else.
    Closed,
    /// [`PackStore::close`] was called.
    Retired,
    /// Writing failed for another reason, which the system gave.
    Failed(String),
}

impl fmt::Display for Why {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Why::InUse => f.write_str("another program is using the preview folder"),
            Why::DiskFull => f.write_str("the disk with the preview folder is full"),
            Why::Closed => f.write_str("the preview folder is not where it was"),
            Why::Retired => f.write_str("the preview store was closed"),
            Why::Failed(e) => write!(f, "the preview folder can't be written to: {e}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Access {
    ReadWrite,
    ReadOnly(Why),
}

/// Why a picture was not kept, or a call did nothing. The store is as it was before.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PackError {
    ReadOnly(Why),
    /// The budget is taken up by pictures that matter more.
    NoRoom,
    /// Not a picture this store keeps: no bytes, more than [`MAX_PICTURE`], or a side above 65,535 px.
    BadPicture,
    /// The index holds as many pictures of this kind as it can (over 16 million).
    TooMany,
}

impl fmt::Display for PackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PackError::ReadOnly(why) => why.fmt(f),
            PackError::NoRoom => f.write_str("there is no room left for this preview"),
            PackError::BadPicture => f.write_str("this preview is empty or too large to keep"),
            PackError::TooMany => f.write_str("the preview store holds as many previews as it can"),
        }
    }
}

impl std::error::Error for PackError {}

/// Why a folder can't be opened, not even for reading.
#[derive(Debug)]
pub enum OpenError {
    /// A later version of the app wrote it. Nothing was changed.
    Newer,
    Io(io::Error),
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OpenError::Newer => f.write_str("the preview folder was written by a later version of this program"),
            OpenError::Io(e) => write!(f, "the preview folder can't be opened: {e}"),
        }
    }
}

impl std::error::Error for OpenError {}

impl From<io::Error> for OpenError {
    fn from(e: io::Error) -> OpenError {
        OpenError::Io(e)
    }
}

/// What the store knows about a picture without reading it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Info {
    pub width: u32,
    pub height: u32,
    pub bytes: u32,
    pub class: Class,
}

impl From<&Held> for Info {
    fn from(h: &Held) -> Info {
        Info { width: h.width.into(), height: h.height.into(), bytes: h.len, class: h.class }
    }
}

/// How much more fits into a kind's budget.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Room {
    /// Bytes that fit without dropping anything.
    pub free: u64,
    /// Bytes held by lower classes, which would make way.
    pub lower: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KindStats {
    pub pictures: usize,
    /// Bytes of the pictures.
    pub bytes: u64,
    /// Bytes of the packs, with what dropped pictures left behind.
    pub on_disk: u64,
    pub packs: usize,
    pub budget: u64,
    /// (pictures, bytes) in the order of [`Class::ALL`].
    pub by_class: [(usize, u64); Class::COUNT],
}

/// What happened since the store was opened.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counters {
    pub hits: u64,
    pub misses: u64,
    /// Pictures that were dropped because they did not match their checksum, or their pack was gone.
    pub damaged: u64,
    /// Pictures dropped to make room.
    pub evicted: u64,
}

/// What a [`PackStore::tidy`] step did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tidied {
    /// Bytes of pictures moved out of packs with much waste.
    pub moved: u64,
    /// Bytes given back to the disk.
    pub freed: u64,
    /// Something is left to do now.
    pub more: bool,
}

/// One pack file.
struct Pack {
    name: PackName,
    path: PathBuf,
    /// Made by another version, or out of date: nothing in it is known, it only waits to be deleted.
    stale: bool,
    len: AtomicU32,
    /// Bytes of the pictures in it that the index knows.
    live: AtomicU64,
    /// Bytes of its "this key was removed" records, which have to be kept.
    tombs: AtomicU32,
    /// It could not be deleted or read through: left alone until the store is opened again.
    stuck: AtomicBool,
    /// Open for reading, while it is among the [`MAX_OPEN`].
    file: Mutex<Option<Arc<File>>>,
}

impl Pack {
    fn new(name: PackName, path: PathBuf, stale: bool, len: u32) -> Pack {
        Pack {
            name,
            path,
            stale,
            len: AtomicU32::new(len),
            live: AtomicU64::new(0),
            tombs: AtomicU32::new(0),
            stuck: AtomicBool::new(false),
            file: Mutex::new(None),
        }
    }

    fn len(&self) -> u64 {
        self.len.load(Ordering::Relaxed).into()
    }

    /// Bytes a move would give back.
    fn waste(&self) -> u64 {
        let used = PACK_HEADER as u64 + self.live.load(Ordering::Relaxed) + u64::from(self.tombs.load(Ordering::Relaxed));
        self.len().saturating_sub(used)
    }

    /// Nothing in it is needed any more.
    fn is_dead(&self) -> bool {
        self.stale || (self.live.load(Ordering::Relaxed) == 0 && self.tombs.load(Ordering::Relaxed) == 0)
    }
}

/// The day, counted from 1970 (tests set their own).
type Clock = Arc<dyn Fn() -> u16 + Send + Sync>;

/// The pictures of a library in pack files. See the [module](self).
///
/// All methods take `&self`; reading works from any number of threads, and writing calls take turns.
pub struct PackStore {
    dir: PathBuf,
    versions: [u16; 2],
    pack_bytes: u32,
    budgets: [AtomicU64; 2],
    tables: [Table; 2],
    /// By slot; an entry's slot stays valid while the entry's part of the table is locked.
    packs: RwLock<Vec<Option<Arc<Pack>>>>,
    /// Bytes of the packs of each kind.
    on_disk: [AtomicU64; 2],
    /// The packs that are open for reading, the first one opened first.
    opened: Mutex<VecDeque<Arc<Pack>>>,
    access: RwLock<Access>,
    gate: OnceLock<WriteGate>,
    /// Index rows of changes made without the writer.
    late: Mutex<Vec<Row>>,
    writer: Mutex<Writer>,
    files: Arc<dyn Files>,
    clock: Clock,
    today: AtomicU16,
    /// Pictures of a kind with a budget were used on another day than the index file says.
    touched: AtomicBool,
    hits: AtomicU64,
    misses: AtomicU64,
    damaged: AtomicU64,
    evicted: AtomicU64,
}

impl PackStore {
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Whether the store can be written to, and if not, why.
    pub fn access(&self) -> Access {
        self.access.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn set_access(&self, access: Access) {
        *self.access.write().unwrap_or_else(PoisonError::into_inner) = access;
    }

    /// Asked before a file in the folder is made, opened, renamed or deleted: `false` leaves the folder as it is. For a
    /// library whose path may come to lead to another folder (see [`crate::DiskCache::set_gate`]; here reading asks too, as
    /// another folder has other packs under the same names). Set once, right after opening.
    pub fn set_gate(&self, gate: WriteGate) {
        let _ = self.gate.set(gate);
    }

    /// Whether the store's path leads to its folder, as far as the gate knows.
    fn is_reachable(&self) -> bool {
        self.gate.get().is_none_or(|open| open())
    }

    fn table(&self, kind: Kind) -> &Table {
        &self.tables[kind.index()]
    }

    fn pack(&self, slot: u16) -> Option<Arc<Pack>> {
        self.packs.read().unwrap_or_else(PoisonError::into_inner).get(slot as usize)?.clone()
    }

    /// The packs of a kind, with their slots.
    fn packs_of(&self, kind: Kind) -> Vec<(u16, Arc<Pack>)> {
        let packs = self.packs.read().unwrap_or_else(PoisonError::into_inner);
        packs.iter().enumerate().filter_map(|(slot, p)| p.as_ref().filter(|p| p.name.kind == kind).map(|p| (slot as u16, p.clone()))).collect()
    }

    /// Whether a picture is kept (no disk access).
    pub fn contains(&self, kind: Kind, key: Hash128) -> bool {
        self.info(kind, key).is_some()
    }

    /// The size and class of a picture that is kept (no disk access).
    pub fn info(&self, kind: Kind, key: Hash128) -> Option<Info> {
        self.table(kind).get(key.0).as_ref().map(Info::from)
    }

    /// Call `each` for every picture of a kind, in no order: to find those whose photo is gone, or whose class is out of
    /// date. `each` may use the store.
    pub fn visit(&self, kind: Kind, mut each: impl FnMut(Hash128, Info)) {
        self.table(kind).visit(|key, held| each(Hash128(key), held.into()));
    }

    /// Give the pictures that are kept under `keys` a class. Returns how many it changed. Waits for no disk access.
    pub fn set_class(&self, kind: Kind, keys: &[Hash128], class: Class) -> usize {
        let changed: Vec<Row> = keys
            .iter()
            .filter_map(|key| {
                let (_, held) = self.table(kind).change(key.0, |h| (h.class != class).then_some(Held { class, ..*h }))?;
                self.row(format::What::Class, kind, key.0, held)
            })
            .collect();
        let count = changed.len();
        self.remember(changed);
        count
    }

    /// The index row for an entry, unless its pack has gone since.
    fn row(&self, what: format::What, kind: Kind, key: u128, held: Held) -> Option<Row> {
        Some(Row { what, kind, seq: self.pack(held.slot)?.name.seq, key, held })
    }

    /// Have the writer add `rows` to the index file when it next writes to it.
    fn remember(&self, rows: Vec<Row>) {
        if !matches!(self.access(), Access::ReadOnly(Why::InUse | Why::Retired)) {
            self.late.lock().unwrap_or_else(PoisonError::into_inner).extend(rows);
        }
    }

    /// Put an entry into the table and the packs' accounts.
    fn enter(&self, kind: Kind, key: u128, held: Held) -> Result<(), PackError> {
        let before = self.table(kind).put(key, held).map_err(|table::Full| PackError::TooMany)?;
        if let Some(pack) = self.pack(held.slot) {
            pack.live.fetch_add(held.size(), Ordering::Relaxed);
        }
        if let Some(before) = before {
            self.release(&before);
        }
        Ok(())
    }

    /// Take an entry out, if it is `right`.
    fn leave(&self, kind: Kind, key: u128, right: impl FnOnce(&Held) -> bool) -> Option<Held> {
        let gone = self.table(kind).take(key, right)?;
        self.release(&gone);
        Some(gone)
    }

    /// An entry no longer uses its place.
    fn release(&self, held: &Held) {
        if let Some(pack) = self.pack(held.slot) {
            pack.live.fetch_sub(held.size(), Ordering::Relaxed);
        }
    }

    pub fn budget(&self, kind: Kind) -> u64 {
        self.budgets[kind.index()].load(Ordering::Relaxed)
    }

    /// Change a kind's budget. The next [`Self::tidy`] steps (or puts) bring the store down to it.
    pub fn set_budget(&self, kind: Kind, bytes: u64) {
        self.budgets[kind.index()].store(bytes, Ordering::Relaxed);
    }

    /// Bytes of pictures a kind may hold: an eighth of its budget is left for what dropped ones leave in the packs.
    fn cap(&self, kind: Kind) -> u64 {
        let budget = self.budget(kind);
        budget - budget / 8
    }

    /// How much more of `class` fits: a worker that makes pictures ahead of need stops when `free` runs out, and one that
    /// makes needed ones goes on while there is a lower class to make way.
    pub fn room(&self, kind: Kind, class: Class) -> Room {
        let table = self.table(kind);
        let lower = Class::ALL.iter().filter(|c| **c < class).map(|c| table.of_class(*c).1).sum();
        Room { free: self.cap(kind).saturating_sub(table.bytes()), lower }
    }

    pub fn stats(&self, kind: Kind) -> KindStats {
        let by_class = Class::ALL.map(|c| self.table(kind).of_class(c));
        KindStats {
            pictures: by_class.iter().map(|c| c.0).sum(),
            bytes: by_class.iter().map(|c| c.1).sum(),
            on_disk: self.on_disk[kind.index()].load(Ordering::Relaxed),
            packs: self.packs_of(kind).len(),
            budget: self.budget(kind),
            by_class,
        }
    }

    pub fn counters(&self) -> Counters {
        Counters {
            hits: self.hits.load(Ordering::Relaxed),
            misses: self.misses.load(Ordering::Relaxed),
            damaged: self.damaged.load(Ordering::Relaxed),
            evicted: self.evicted.load(Ordering::Relaxed),
        }
    }

    /// Bytes of memory the index takes.
    pub fn index_memory(&self) -> usize {
        self.tables.iter().map(Table::memory).sum()
    }

    fn writer(&self) -> MutexGuard<'_, Writer> {
        self.writer.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for PackStore {
    fn drop(&mut self) {
        self.close();
    }
}
