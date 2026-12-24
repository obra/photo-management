//! Opening a store: take the lock, read the index file, and look through what the packs hold beyond it.

use std::collections::{BTreeSet, VecDeque};
use std::fs::{File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use super::files::{Files, RealFiles, read_at};
use super::format::{
    FORMAT, Frame, INDEX_HEADER, Next, PACK_HEADER, PackName, PackRow, Part, RECORD, ROW, Record, Row, What, pack_format, parse_index_header,
    parse_index_name,
};
use super::read::Walk;
use super::table::{Held, SHARDS, Table, shard_of};
use super::write::{Log, Open, Writer};
use super::{Access, Clock, Kind, OpenError, Options, Pack, PackStore, Why};

pub(super) const LOCK: &str = "packs.lock";

/// Marks the folder as a cache for backup programs (the Cache Directory Tagging Specification).
const TAG_TEXT: &str = "Signature: 8a477f597d28d172789f06886806bc55\n\
# This folder holds previews of photos. It is safe to delete: they are made again when they are needed.\n\
# See https://bford.info/cachedir/\n";

/// Largest pack: positions in it are 32-bit, with room for a last write past the limit.
const MAX_PACK: u32 = 2 << 30;
/// Bytes read at a time when looking for records.
const SCAN_READ: usize = 64 << 10;
/// From this many bytes of packs, or of index, more than one thread reads.
const MANY_BYTES: u64 = 8 << 20;
const THREADS: usize = 8;
/// How often a store that only reads looks again when the files change under it.
const TRIES: usize = 3;

/// What the outside world is for a store (tests bring their own).
#[derive(Clone)]
pub(super) struct World {
    pub files: Arc<dyn Files>,
    pub clock: Clock,
}

impl World {
    fn real() -> World {
        let days = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() / 86_400);
        World { files: Arc::new(RealFiles), clock: Arc::new(move || u16::try_from(days()).unwrap_or(u16::MAX)) }
    }
}

/// The store's files in a folder.
#[derive(Default)]
struct Listing {
    packs: Vec<(PackName, PathBuf, u32)>,
    /// Newest first.
    indexes: Vec<(u32, PathBuf)>,
    /// Index files that were never finished.
    drafts: Vec<PathBuf>,
}

impl Listing {
    fn of(dir: &Path) -> io::Result<Listing> {
        let mut list = Listing::default();
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            // (not following links: only files the store made are its own. One may go while they are listed.)
            let Ok(meta) = entry.metadata() else { continue };
            if !meta.is_file() {
                continue;
            }
            if let Some(pack) = PackName::parse(name) {
                list.packs.push((pack, entry.path(), u32::try_from(meta.len()).unwrap_or(u32::MAX)));
            } else if let Some(number) = parse_index_name(name) {
                list.indexes.push((number, entry.path()));
            } else if name.strip_suffix(".tmp").is_some_and(|n| parse_index_name(&format!("{n}.lcidx")).is_some()) {
                list.drafts.push(entry.path());
            }
        }
        list.packs.sort_unstable_by_key(|p| p.0);
        list.indexes.sort_unstable_by_key(|i| std::cmp::Reverse(i.0));
        Ok(list)
    }
}

/// The packs by slot, which here is the order of their numbers.
struct Packs(Vec<Arc<Pack>>);

impl Packs {
    fn slot(&self, seq: u32) -> Option<u16> {
        self.0.binary_search_by_key(&seq, |p| p.name.seq).ok().map(|slot| slot as u16)
    }

    /// The pack an index row speaks of, if the row can be true.
    fn place(&self, row: &Row) -> Option<Held> {
        let slot = self.slot(row.seq)?;
        let pack = self.0.get(slot as usize)?;
        let held = Held { slot, ..row.held };
        (!pack.stale && pack.name.kind == row.kind && held.end() <= pack.len()).then_some(held)
    }
}

/// What an index file told.
struct Index {
    tables: [Table; 2],
    packs: Vec<PackRow>,
    next: Next,
    day: u16,
    changes: u64,
    /// Where the next frame goes.
    end: u64,
}

fn new_tables() -> [Table; 2] {
    [Table::new(), Table::new()]
}

/// The frames of an index file that belong to a whole index, those that changed it since, and where they end. `None` when
/// the whole index is not all there.
fn frames(bytes: &[u8]) -> Option<(Vec<Frame<'_>>, Vec<Frame<'_>>, usize)> {
    let mut at = INDEX_HEADER;
    let (mut whole, mut changes) = (Vec::new(), Vec::new());
    let mut ended = false;
    while let Some(frame) = bytes.get(at..).and_then(Frame::read) {
        match (frame.part, ended) {
            (Part::Whole, false) => whole.push(frame),
            (Part::End, false) => {
                whole.push(frame);
                ended = true;
            }
            // (changes are few; the parts of the whole are checked where they are put in)
            (Part::Change, true) if frame.is_whole() => changes.push(frame),
            _ => break,
        }
        at += frame.len();
    }
    ended.then_some((whole, changes, at))
}

/// Run `work` on every item, on a few threads when `many`.
fn on_threads<T: Sync, R: Send>(items: &[T], many: bool, work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let threads = if many { std::thread::available_parallelism().map_or(1, |n| n.get().min(THREADS)) } else { 1 };
    if threads < 2 || items.len() < 2 {
        return items.iter().map(work).collect();
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results = Mutex::new(Vec::with_capacity(items.len()));
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    let Some(item) = items.get(at) else { break };
                    let result = work(item);
                    results.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push((at, result));
                }
            });
        }
    });
    let mut results = results.into_inner().unwrap_or_else(std::sync::PoisonError::into_inner);
    results.sort_unstable_by_key(|r| r.0);
    results.into_iter().map(|r| r.1).collect()
}

impl Index {
    /// `None`: it is damaged, or was not written by this format.
    fn read(bytes: &[u8], day: u16, packs: &Packs) -> Option<Index> {
        let (whole, changes, end) = frames(bytes)?;
        let tables = new_tables();
        let many = bytes.len() as u64 > MANY_BYTES;
        // The changes, sorted (and copied) by part of the table they are about: that keeps the rows of one key in order, and
        // it goes four times faster than jumping about in both.
        let mut parts = vec![Vec::new(); 2 * SHARDS];
        for row in changes.iter().flat_map(Frame::rows) {
            parts[part_of(row)].push(*row);
        }
        let good = on_threads(&whole, many, |frame| {
            let good = frame.is_whole();
            // (each of these holds one part of the table of one kind, but nothing breaks if it doesn't)
            for rows in frame.rows().chunk_by(|a, b| part_of(a) == part_of(b)).filter(|_| good) {
                replay(&tables, rows, rows.first().map_or(0, |r| parts[part_of(r)].len()), packs);
            }
            good
        });
        if good.contains(&false) {
            return None;
        }
        let changed = parts.iter().map(Vec::len).sum::<usize>() as u64;
        let mut index = Index { tables, packs: Vec::new(), next: Next::default(), day, changes: changed, end: end as u64 };
        for frame in whole.iter().chain(&changes) {
            index.packs.extend(frame.packs());
            // (they only go up)
            index.next = frame.next;
        }
        on_threads(&parts, many, |rows| replay(&index.tables, rows, 0, packs));
        Some(index)
    }
}

/// Which part of which table a row is about.
fn part_of(row: &[u8; ROW]) -> usize {
    Row::kind(row).index() * SHARDS + shard_of(Row::key(row))
}

/// Do what `rows` say, which are all about one part of one table. `more` are to follow for that part, and get room at once:
/// making it for them later would leave the memory in pieces.
fn replay(tables: &[Table; 2], rows: &[[u8; ROW]], more: usize, packs: &Packs) {
    let Some(part) = rows.first().map(part_of) else { return };
    tables[part / SHARDS].edit(part % SHARDS, |shard| {
        shard.reserve(rows.len() + more);
        for row in rows {
            let row = Row::decode(row);
            // the row's place, if there is still such a place
            match (row.what, packs.place(&row)) {
                // (a file that holds more than fits was not written by this store: the rest is left out)
                (What::Put, Some(held)) => drop(shard.put(row.key, held)),
                // (its pack has gone: so has the picture, unless the pack's successor is found to hold it)
                (What::Put, None) => drop(shard.take(row.key, |_| true)),
                (What::Drop, Some(held)) => drop(shard.take(row.key, |h| h.place() == held.place())),
                (What::Class, Some(held)) => {
                    shard.change(row.key, |h| (h.place() == held.place()).then_some(Held { class: held.class, ..*h }));
                }
                (What::Drop | What::Class, None) => {}
            }
        }
        if more == 0 {
            shard.trim();
        }
    });
}

/// A record found in a pack.
struct Found {
    at: u32,
    record: Record,
}

/// What a pack holds from some point on.
struct Tail {
    found: Vec<Found>,
    /// Where the last good record ends.
    end: u32,
    /// The pack could not be read any further than that. What is there may be good.
    cut_off: bool,
}

/// Look through `pack` from byte `from` on.
fn scan(pack: &Pack, from: u32) -> Result<Tail, OpenError> {
    let mut tail = Tail { found: Vec::new(), end: from.max(PACK_HEADER as u32), cut_off: false };
    let read = File::open(&pack.path).and_then(|file| {
        let mut header = Vec::new();
        read_at(&file, &mut header, 0, PACK_HEADER)?;
        Ok((Arc::new(file), pack_format(&header)))
    });
    let (file, format) = match read {
        Ok(read) => read,
        Err(e) => {
            log::warn!("preview packs: can't read {}: {e}", pack.path.display());
            tail.cut_off = true;
            return Ok(tail);
        }
    };
    if format.is_some_and(|f| f > FORMAT) {
        return Err(OpenError::Newer);
    }
    let mut walk = Walk::new(file, from.max(PACK_HEADER as u32).into(), pack.len(), SCAN_READ);
    loop {
        match walk.next() {
            Ok(Some((at, record))) => tail.found.push(Found { at, record }),
            Ok(None) => break,
            Err(e) => {
                log::warn!("preview packs: can't read all of {}: {e}", pack.path.display());
                tail.cut_off = true;
                break;
            }
        }
    }
    // The last write may have been cut short with its length already set (after a power cut, for one).
    while let Some(last) = tail.found.last() {
        match walk.payload(last.at, &last.record).map(|whole| whole.is_some()) {
            Ok(true) => tail.end = last.at + last.record.size() as u32,
            Ok(false) => {
                tail.found.pop();
                continue;
            }
            Err(e) => {
                log::warn!("preview packs: can't read all of {}: {e}", pack.path.display());
                tail.cut_off = true;
                tail.end = last.at;
            }
        }
        break;
    }
    Ok(tail)
}

/// Everything read from a folder.
struct Contents {
    tables: [Table; 2],
    packs: Packs,
    /// The index file, when changes can be added to it: (path, day, changes, end).
    log: Option<(PathBuf, u16, u64, u64)>,
    /// Slots of packs that can be written to, the newest first.
    unfinished: Vec<u16>,
    /// Slots of packs with something at the end that is no record.
    torn: Vec<u16>,
    /// Slots of packs that the index file does not mention.
    unlisted: BTreeSet<u16>,
    next: Next,
    next_index: u32,
}

/// Read the newest index file that is all there. The flag says whether it is the newest one there is.
fn read_index(list: &Listing, packs: &Packs) -> Result<Option<(Index, PathBuf, bool)>, OpenError> {
    for (nth, (_, path)) in list.indexes.iter().enumerate() {
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            // (another process has just put a newer one in its place: the folder is looked at again)
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(e.into()),
            Err(e) => {
                log::warn!("preview packs: can't read {}: {e}", path.display());
                continue;
            }
        };
        let header = parse_index_header(&bytes);
        if header.is_some_and(|(format, _)| format > FORMAT) {
            return Err(OpenError::Newer);
        }
        let index = header.filter(|h| h.0 == FORMAT).and_then(|(_, day)| Index::read(&bytes, day, packs));
        match index {
            Some(index) => return Ok(Some((index, path.clone(), nth == 0))),
            None => log::warn!("preview packs: {} is damaged", path.display()),
        }
    }
    Ok(None)
}

impl Contents {
    fn read(list: Listing, versions: [u16; 2], today: u16) -> Result<Contents, OpenError> {
        let next_index = list.indexes.first().map_or(1, |i| i.0.saturating_add(1));
        let pack = |(name, path, len): &(PackName, PathBuf, u32)| {
            Arc::new(Pack::new(*name, path.clone(), name.version != versions[name.kind.index()], *len))
        };
        // (two packs with one number can't both be this store's: the first is as good as the other)
        let mut packs = Packs(list.packs.iter().map(pack).collect());
        packs.0.dedup_by_key(|p| p.name.seq);
        packs.0.truncate(u16::MAX as usize);

        let index = read_index(&list, &packs)?;
        if index.is_none() && !packs.0.is_empty() {
            log::warn!("preview packs: no index file can be used; it is made again from the packs");
        }
        let (tables, known, log, mut next) = match index {
            Some((i, path, newest)) => (i.tables, i.packs, newest.then_some((path, i.day, i.changes, i.end)), i.next),
            None => (new_tables(), Vec::new(), None, Next::default()),
        };
        let mut covered = vec![0; packs.0.len()];
        for row in known {
            let Some(slot) = packs.slot(row.seq) else { continue };
            covered[slot as usize] = row.covered;
            packs.0[slot as usize].tombs.store(row.tombs, Ordering::Relaxed);
        }
        let mut unlisted = BTreeSet::new();
        for (slot, pack) in packs.0.iter_mut().enumerate().filter(|(slot, p)| covered[*slot] == 0 && !p.stale) {
            if pack.name.seq >= next.seq {
                unlisted.insert(slot as u16);
            } else if let Some(pack) = Arc::get_mut(pack) {
                // The index file would know it if it had been there: it was deleted before that was written, and has come
                // back since (from a backup, for one). What it holds is out of date.
                pack.stale = true;
            }
        }
        next.seq = next.seq.max(packs.0.last().map_or(0, |p| p.name.seq).saturating_add(1));
        let mut contents = Contents { tables, packs, log, unfinished: Vec::new(), torn: Vec::new(), unlisted, next, next_index };
        contents.look_beyond(&covered, today)?;
        let mut live = vec![0; contents.packs.0.len()];
        for table in &contents.tables {
            table.recount(|held| {
                if let Some(live) = live.get_mut(held.slot as usize) {
                    *live += held.size();
                }
            });
        }
        for (pack, live) in contents.packs.0.iter().zip(live) {
            pack.live.store(live, Ordering::Relaxed);
            // (one that lost its end holds no more than that)
            let rest = pack.len().saturating_sub(PACK_HEADER as u64 + live);
            pack.tombs.fetch_min(u32::try_from(rest).unwrap_or(u32::MAX), Ordering::Relaxed);
        }
        Ok(contents)
    }

    /// Where to look for records in a pack, if there is anything to look for: from the bytes on that the index doesn't cover.
    fn unknown_from(&self, slot: usize, covered: u32) -> Option<u32> {
        let pack = self.packs.0.get(slot).filter(|p| !p.stale)?;
        match pack.len().cmp(&covered.into()) {
            std::cmp::Ordering::Equal => None,
            std::cmp::Ordering::Greater => Some(covered),
            // One that lost its end (a power cut again) may have half a record there, which would hide what is written
            // after it. Anything after the last picture the index has in it is only looked through for that.
            std::cmp::Ordering::Less => {
                let mut end = PACK_HEADER as u64;
                self.tables[pack.name.kind.index()].visit(|_, held| {
                    if held.slot as usize == slot {
                        end = end.max(held.end());
                    }
                });
                u32::try_from(end).ok()
            }
        }
    }

    /// Add what the packs hold beyond the bytes `covered` by the index, and find out where the records in them end.
    fn look_beyond(&mut self, covered: &[u32], today: u16) -> Result<(), OpenError> {
        let packs = &self.packs.0;
        let tails: Vec<(usize, u32)> =
            covered.iter().enumerate().filter_map(|(slot, covered)| Some((slot, self.unknown_from(slot, *covered)?))).collect();
        let bytes: u64 = tails.iter().map(|(slot, from)| packs[*slot].len().saturating_sub((*from).into())).sum();
        let scanned = on_threads(&tails, bytes > MANY_BYTES, |(slot, from)| scan(&packs[*slot], *from));
        let mut found = Vec::new();
        for ((slot, _), tail) in tails.iter().zip(scanned) {
            let (slot, tail) = (*slot, tail?);
            if packs[slot].len() > u64::from(covered[slot]) {
                found.extend(tail.found.into_iter().map(|f| (slot as u16, f)));
            }
            // (of one that could not be read, the rest is looked at when the store is opened the next time)
            packs[slot].stuck.store(tail.cut_off, Ordering::Relaxed);
            if u64::from(tail.end) < packs[slot].len() {
                packs[slot].len.store(tail.end, Ordering::Relaxed);
                if !tail.cut_off {
                    self.torn.push(slot as u16);
                }
            }
        }
        if !found.is_empty() || !self.torn.is_empty() {
            // (the index file does not know these, and would be believed about them once more is added to it)
            self.log = None;
        }
        // in the order they were written, wherever they are now
        found.sort_unstable_by_key(|(slot, f)| (f.record.stamp, *slot, f.at));
        for (slot, Found { at, record }) in found {
            let pack = &packs[slot as usize];
            let table = &self.tables[pack.name.kind.index()];
            self.next.stamp = self.next.stamp.max(record.stamp.saturating_add(1));
            if record.removed {
                pack.tombs.fetch_add(RECORD as u32, Ordering::Relaxed);
                table.take(record.key, |_| true);
                continue;
            }
            let Record { len, width, height, class, .. } = record;
            // (one more than the index can hold is left out)
            let _ = table.put(record.key, Held { offset: at, len, width, height, slot, used: today, class });
        }
        let whole = |slot: &usize| {
            let p = &packs[*slot];
            !p.stale && !p.stuck.load(Ordering::Relaxed) && p.len() >= PACK_HEADER as u64
        };
        self.unfinished = (0..packs.len()).rev().filter(whole).map(|slot| slot as u16).collect();
        Ok(())
    }
}

/// The lock on the folder: (file, whether this store may write).
fn lock(dir: &Path) -> (Option<File>, Access) {
    let path = dir.join(LOCK);
    // (never through a link at the name)
    if std::fs::symlink_metadata(&path).is_ok_and(|m| !m.is_file()) {
        log::warn!("preview packs: {} is not a file; the folder is used without a lock", path.display());
        return (None, Access::ReadWrite);
    }
    let file = match File::options().read(true).write(true).create(true).truncate(false).open(&path) {
        Ok(file) => file,
        Err(e) => return (None, Access::ReadOnly(Why::Failed(e.to_string()))),
    };
    match file.try_lock() {
        Ok(()) => (Some(file), Access::ReadWrite),
        Err(TryLockError::WouldBlock) => (None, Access::ReadOnly(Why::InUse)),
        // Some network drives have no locks. The library's own lock has the same gap, and says so.
        Err(TryLockError::Error(e)) => {
            log::warn!("preview packs: can't lock {} ({e}); it is used without protection against a second program", path.display());
            (None, Access::ReadWrite)
        }
    }
}

impl PackStore {
    /// Open the store in `dir`, which is made if it isn't there. When another process has it open, this one can read from it
    /// ([`Self::access`]) and sees what was there now: what that process moves or drops later is a miss.
    ///
    /// Reads the index file (a few dozen MB for a million pictures). Without a usable one it goes through all packs, which
    /// takes a disk some seconds to a minute for a million pictures.
    pub fn open(dir: &Path, options: &Options) -> Result<PackStore, OpenError> {
        Self::open_in(World::real(), dir, options)
    }

    pub(super) fn open_in(world: World, dir: &Path, options: &Options) -> Result<PackStore, OpenError> {
        if !dir.is_dir() {
            std::fs::create_dir_all(dir)?;
            // (a folder that was there may hold other things, and is not declared a cache)
            let _ = std::fs::write(dir.join(crate::disk::TAG), TAG_TEXT);
        }
        let (lock, access) = lock(dir);
        let versions = [options.thumbs.version, options.culls.version];
        let today = (world.clock)();
        let mut tries = 0;
        let (contents, drafts, old) = loop {
            let list = Listing::of(dir)?;
            let (drafts, old) = (list.drafts.clone(), list.indexes.clone());
            match Contents::read(list, versions, today) {
                Err(OpenError::Io(e)) if e.kind() == io::ErrorKind::NotFound && tries < TRIES => tries += 1,
                contents => break (contents?, drafts, old),
            }
        };
        let mut writer = Writer::new(lock, contents.next, contents.next_index);
        writer.grown = contents.unlisted;
        let on_disk = Kind::ALL.map(|kind| AtomicU64::new(contents.packs.0.iter().filter(|p| p.name.kind == kind).map(|p| p.len()).sum()));
        let store = PackStore {
            dir: dir.to_path_buf(),
            versions,
            pack_bytes: options.pack_bytes.min(MAX_PACK),
            budgets: [AtomicU64::new(options.thumbs.budget), AtomicU64::new(options.culls.budget)],
            tables: contents.tables,
            packs: RwLock::new(contents.packs.0.into_iter().map(Some).collect()),
            on_disk,
            opened: Mutex::new(VecDeque::new()),
            access: RwLock::new(access.clone()),
            gate: OnceLock::new(),
            late: Mutex::default(),
            writer: Mutex::new(writer),
            files: world.files,
            clock: world.clock,
            today: AtomicU16::new(today),
            touched: AtomicBool::new(false),
            hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
            damaged: AtomicU64::new(0),
            evicted: AtomicU64::new(0),
        };
        if access == Access::ReadWrite {
            store.make_ready(contents.log, &contents.unfinished, &contents.torn);
            let keep = store.writer().log.as_ref().map(|log| log.path.clone());
            let unused = old.into_iter().map(|i| i.1).filter(|path| keep.is_some() && keep.as_ref() != Some(path));
            for path in drafts.into_iter().chain(unused) {
                let _ = store.files.remove(&path);
            }
        }
        Ok(store)
    }

    /// Get ready to write: cut off what a crash left behind, and open the files that go on growing. Trouble makes the store
    /// one that only reads, and says why.
    fn make_ready(&self, log: Option<(PathBuf, u16, u64, u64)>, unfinished: &[u16], torn: &[u16]) {
        let mut w = self.writer();
        w.ready = true;
        let writable = |path: &Path| File::options().read(true).write(true).open(path);
        let cut = |file: &File, len: u64| if file.metadata()?.len() > len { self.files.set_len(file, len) } else { Ok(()) };
        for slot in unfinished {
            let Some(pack) = self.pack(*slot) else { continue };
            let [new, moved] = &mut w.open[pack.name.kind.index()];
            let place = if new.is_none() { new } else { moved };
            let wanted = place.is_none() && pack.len() < self.pack_limit(pack.name.kind);
            if !wanted && !torn.contains(slot) {
                continue;
            }
            if let Ok(file) = writable(&pack.path).and_then(|file| cut(&file, pack.len()).map(|()| file))
                && wanted
            {
                *place = Some(Open { slot: *slot, pack, file: Arc::new(file), fresh: false });
            }
        }
        if let Some((path, day, changes, end)) = log {
            w.log = writable(&path).and_then(|file| cut(&file, end).map(|()| file)).ok().map(|file| Log { path, file, len: end, changes, day });
        }
        // Without an index file to add to, what was just gathered from the packs is written down before anything else.
        if w.log.is_none() && !unfinished.is_empty() {
            let _ = self.write_index(&mut w);
        }
    }
}
