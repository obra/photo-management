//! A large library's photos on disk: compressed files of [`SPAN`] photos that are never changed
//! once written, and the small manifest that says which of them make up the catalog.
//!
//! ```text
//! catalog.snap                 the manifest, replaced atomically: the only commit point
//! catalog.segments/
//!   000012-81734.seg           the photos numbered 12 × 4096 and up, as change 81734 left them
//!   tables-81734.seg           everything else: albums, stacks, keywords, label names, …
//!   point-81734.seg            a copy of the manifest: the library as it was at that change
//!   kept-81734.seg             the same, set aside before the library was put back to an earlier point
//! ```
//!
//! **Why.** One file holding a million photos has to be read and written whole: 3.5 GB of JSON on
//! one thread. Here a snapshot writes the segments that changed since the last one, opening reads
//! them on every core, and earlier states of the library cost only what changed since.
//!
//! **A segment** is a header ([`Header`]) and a deflated text of JSON lines: a settings table
//! ([`crate::shared::Table`]), then one photo per line, in the order of their numbers. Its checksum
//! is in the header and again in the manifest, with its length and how many photos it holds.
//!
//! **Order of a snapshot** ([`write`]). Every step leaves a library that opens as it was before or
//! as it is after:
//! 1. new files are written and synced under names nothing refers to;
//! 2. what is taken over from the last snapshot is checked to be there still;
//! 3. a copy of the new manifest is written beside them, and the folder is synced;
//! 4. `catalog.snap` is replaced (the journal then empties the log, whose records are stale by
//!    their numbers if that doesn't happen);
//! 5. files that neither the manifest nor a point refers to are removed. Whatever an interrupted
//!    snapshot left goes here too.
//!
//! **What changed** ([`Stamps`]). A catalog marks the segment of every photo it changes with a
//! number no other change ever gets. A segment is taken over as it is on disk only when its mark
//! is the very one it was written with, so a catalog that was copied and changed, or built
//! separately, can never pass off its photos as those on disk.
//!
//! **Points** are kept by age ([`thin`]): the newest five, then one a day for a week, then one a
//! week for a month, within a budget of disk space.
//!
//! **A file that is missing, short or damaged** fails the open with [`Damaged`], which names it and
//! the photos in it. Nothing is written then: what is left stays as it is, to be repaired or
//! opened at an earlier point.
//!
//! The folder is not called `segments`: that name is how LightCraft's own next layout is told
//! ([`crate::journal`]), and an upgrade that was cut short must leave a library LightCraft still
//! opens.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use lightcraft_develop::DevelopSettings;
use serde::{Deserialize, Serialize};

use crate::store::Store;
use crate::{Catalog, CatalogError, Photo, PhotoId, Result, shared};

/// The folder of the segments, in the library's folder.
pub const FOLDER: &str = "catalog.segments";
/// How many photo numbers one segment covers.
pub(crate) const SPAN: u64 = 4096;
/// The end of every file name here.
const SUFFIX: &str = ".seg";
const POINT: &str = "point-";
const KEPT: &str = "kept-";
/// Most threads that read or write segments at once.
const MAX_READERS: usize = 8;
const MAX_WRITERS: usize = 4;

fn segment_of(id: PhotoId) -> u64 {
    id.0 / SPAN
}

/// The photo numbers segment `index` covers.
fn numbers(index: u64) -> std::ops::RangeInclusive<PhotoId> {
    let first = index.saturating_mul(SPAN);
    PhotoId(first)..=PhotoId(first.saturating_add(SPAN - 1))
}

/// How far opening a library has come, for the window that shows it. Read from any thread.
#[derive(Debug, Default)]
pub struct LoadProgress {
    loaded: AtomicU64,
    total: AtomicU64,
    upgrading: AtomicBool,
}

impl LoadProgress {
    /// Photos read so far.
    pub fn loaded(&self) -> u64 {
        self.loaded.load(Ordering::Relaxed)
    }

    /// How many there are. `None` until that is known, and for a library in one file, which has to be read to say.
    pub fn total(&self) -> Option<u64> {
        Some(self.total.load(Ordering::Relaxed)).filter(|n| *n > 0)
    }

    /// Whether they are all read and an older library is being written in this build's format, which takes a while too.
    pub fn upgrading(&self) -> bool {
        self.upgrading.load(Ordering::Relaxed)
    }

    pub(crate) fn upgrade(&self) {
        self.upgrading.store(true, Ordering::Relaxed);
    }

    pub(crate) fn add(&self, photos: u64) {
        self.loaded.fetch_add(photos, Ordering::Relaxed);
    }

    fn start(&self, total: u64) {
        self.loaded.store(0, Ordering::Relaxed);
        self.total.store(total, Ordering::Relaxed);
    }
}

/// When each segment of a catalog last changed, as numbers that are never given twice in a run of the program: equal
/// numbers mean equal photos.
#[derive(Clone, Debug)]
pub(crate) struct Stamps {
    /// The number of every segment that isn't in `changed`.
    all: u64,
    changed: BTreeMap<u64, u64>,
}

fn stamp() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl Default for Stamps {
    fn default() -> Self {
        Stamps { all: stamp(), changed: BTreeMap::new() }
    }
}

/// (what a catalog is doesn't depend on when it changed)
impl PartialEq for Stamps {
    fn eq(&self, _: &Stamps) -> bool {
        true
    }
}

impl Stamps {
    /// Photo `id` is about to change, or to be added or removed.
    pub(crate) fn mark(&mut self, id: PhotoId) {
        self.changed.insert(segment_of(id), stamp());
    }

    fn of(&self, segment: u64) -> u64 {
        self.changed.get(&segment).copied().unwrap_or(self.all)
    }
}

/// A file the library can't be read without that is missing, short or damaged.
#[derive(Clone, Debug, PartialEq)]
pub struct Damaged {
    /// Its name in the library's folder.
    pub file: String,
    /// The numbers of the photos it holds (`None`: it holds the albums, stacks and keywords, or the manifest).
    pub photos: Option<(u64, u64)>,
    /// What is wrong with it, after "is": `missing`, `damaged (…)`.
    pub why: String,
    /// How many earlier states of the library are there to go back to ([`crate::Journal::points`]).
    pub points: usize,
}

impl std::fmt::Display for Damaged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} is {}", self.file, self.why)?;
        match self.photos {
            Some((first, last)) => write!(f, ", so photos {first} to {last} can't be read")?,
            None => write!(f, ", so the library can't be read")?,
        }
        write!(f, ". Nothing was changed.")?;
        match self.points {
            0 => Ok(()),
            1 => write!(f, " The library keeps 1 earlier state of itself to go back to."),
            n => write!(f, " The library keeps {n} earlier states of itself to go back to."),
        }
    }
}

fn damaged(file: &str, photos: Option<(u64, u64)>, why: impl Into<String>) -> CatalogError {
    CatalogError::Damaged(Box::new(Damaged { file: format!("{FOLDER}/{file}"), photos, why: why.into(), points: 0 }))
}

/// `e`, with how many earlier states of the library there are to go back to when a file of it is damaged: those that
/// are whole and don't need that file.
pub(crate) fn with_points(store: &mut dyn Store, e: CatalogError) -> CatalogError {
    let CatalogError::Damaged(mut d) = e else { return e };
    let found = listed(store).and_then(|there| find_points(store, &there)).unwrap_or_default();
    let needs_it = |f: &Found| f.files.iter().any(|f| d.file == format!("{FOLDER}/{}", f.file));
    d.points = found.iter().filter(|f| f.point.missing == 0 && !needs_it(f)).count();
    CatalogError::Damaged(d)
}

// ---- one file

/// What a file here holds.
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(u8)]
enum Kind {
    Photos = 1,
    Tables = 2,
    /// A copy of a manifest.
    Point = 3,
    /// A copy of the `catalog.snap` of a small library, which holds the catalog itself.
    WholePoint = 4,
}

/// The first bytes of a file, all numbers little-endian:
///
/// | bytes | |
/// |---|---|
/// | 0..4 | `TSEG` |
/// | 4..6 | version of this layout: 1 |
/// | 6 | what it holds ([`Kind`]) |
/// | 7 | how it is packed: 1 = deflate |
/// | 8..16 | the segment's index, or when a point was made (Unix seconds) |
/// | 16..24 | the last change it holds |
/// | 24..32 | how many photos |
/// | 32..40 | unpacked length |
/// | 40..44 | CRC-32 of the packed bytes that follow the header |
/// | 44..48 | CRC-32 of bytes 0..44 |
#[derive(Clone, Copy, Debug, PartialEq)]
struct Header {
    kind: Kind,
    index: u64,
    seq: u64,
    photos: u64,
    raw_len: u64,
    crc: u32,
}

const MAGIC: [u8; 4] = *b"TSEG";
const HEADER: usize = 48;
const LAYOUT: u16 = 1;
const DEFLATE: u8 = 1;
/// Deflate can't make more than this of one byte, so a header that claims more is wrong.
const MAX_RATIO: u64 = 1032;

impl Header {
    fn bytes(&self) -> Vec<u8> {
        let mut b = Vec::with_capacity(HEADER);
        b.extend_from_slice(&MAGIC);
        b.extend_from_slice(&LAYOUT.to_le_bytes());
        b.extend_from_slice(&[self.kind as u8, DEFLATE]);
        for n in [self.index, self.seq, self.photos, self.raw_len] {
            b.extend_from_slice(&n.to_le_bytes());
        }
        b.extend_from_slice(&self.crc.to_le_bytes());
        b.extend_from_slice(&crc32fast::hash(&b).to_le_bytes());
        b
    }

    fn read(file: &[u8]) -> std::result::Result<Header, String> {
        let b = file.get(..HEADER).ok_or("cut off in its header")?;
        let number = |at: usize| b.get(at..at + 8).and_then(|n| n.try_into().ok()).map(u64::from_le_bytes).unwrap_or(0);
        let short = |at: usize| b.get(at..at + 4).and_then(|n| n.try_into().ok()).map(u32::from_le_bytes).unwrap_or(0);
        if b.get(..4) != Some(&MAGIC) || short(44) != crc32fast::hash(b.get(..44).unwrap_or_default()) {
            return Err("damaged (its header doesn't check out)".into());
        }
        let kind = match b.get(6).copied() {
            Some(1) => Kind::Photos,
            Some(2) => Kind::Tables,
            Some(3) => Kind::Point,
            Some(4) => Kind::WholePoint,
            _ => return Err("of a kind this version doesn't know".into()),
        };
        if b.get(4..6) != Some(&LAYOUT.to_le_bytes()) || b.get(7) != Some(&DEFLATE) {
            return Err("packed in a way this version doesn't know".into());
        }
        Ok(Header { kind, index: number(8), seq: number(16), photos: number(24), raw_len: number(32), crc: short(40) })
    }
}

fn pack(kind: Kind, index: u64, seq: u64, photos: u64, raw: &[u8]) -> io::Result<Vec<u8>> {
    use flate2::{Compress, Compression, FlushCompress, Status};
    let mut packed = Vec::with_capacity(raw.len() / 3 + 1024);
    let mut c = Compress::new(Compression::fast(), false);
    loop {
        let done = usize::try_from(c.total_in()).unwrap_or(usize::MAX);
        let status = c.compress_vec(raw.get(done..).unwrap_or_default(), &mut packed, FlushCompress::Finish).map_err(io::Error::other)?;
        if status == Status::StreamEnd {
            break;
        }
        packed.reserve(packed.len() / 2 + 1024);
    }
    let mut file = Header { kind, index, seq, photos, raw_len: raw.len() as u64, crc: crc32fast::hash(&packed) }.bytes();
    file.append(&mut packed);
    Ok(file)
}

/// The header of `file` and the packed bytes after it, when they are as they were written.
fn check(file: &[u8]) -> std::result::Result<(Header, &[u8]), String> {
    let h = Header::read(file)?;
    let packed = file.get(HEADER..).unwrap_or_default();
    if crc32fast::hash(packed) != h.crc {
        return Err("damaged (its checksum doesn't match)".into());
    }
    Ok((h, packed))
}

/// The header of `file` and what it holds, when it is as it was written.
fn unpack(file: &[u8]) -> std::result::Result<(Header, Vec<u8>), String> {
    use flate2::{Decompress, FlushDecompress, Status};
    let (h, packed) = check(file)?;
    let len = usize::try_from(h.raw_len).ok().filter(|n| *n as u64 <= (packed.len() as u64).saturating_mul(MAX_RATIO));
    let mut raw = Vec::with_capacity(len.ok_or("damaged (its length can't be right)")?.max(1));
    let done = Decompress::new(false).decompress_vec(packed, &mut raw, FlushDecompress::Finish);
    if !matches!(done, Ok(Status::StreamEnd)) || raw.len() as u64 != h.raw_len {
        return Err("damaged (it doesn't unpack)".into());
    }
    Ok((h, raw))
}

// ---- a segment's text

fn encode(photos: &[Arc<Photo>]) -> io::Result<Vec<u8>> {
    let table = shared::Table::of(photos.iter().flat_map(|p| p.settings_holders()))?;
    let head = table.head()?;
    table.write(|| lines(head, photos))
}

/// The text of a segment after its table, `head`.
fn lines(head: String, photos: &[Arc<Photo>]) -> io::Result<Vec<u8>> {
    let mut raw = head.into_bytes();
    raw.push(b'\n');
    for p in photos {
        serde_json::to_writer(&mut raw, &**p)?;
        raw.push(b'\n');
    }
    Ok(raw)
}

#[derive(Deserialize)]
struct TableLine {
    #[serde(default)]
    grids: Vec<Arc<str>>,
    settings: Vec<DevelopSettings>,
}

/// The photos of a segment's text, in the order of their numbers, all of them in segment `index`.
fn decode(raw: &[u8], index: u64) -> std::result::Result<Vec<Arc<Photo>>, String> {
    let wrong = |e: serde_json::Error| format!("damaged ({e})");
    // (checked once as a whole: string by string takes a tenth of the time to open)
    let text = std::str::from_utf8(raw).map_err(|e| format!("damaged ({e})"))?;
    let mut lines = text.split('\n').filter(|l| !l.is_empty());
    let head: TableLine = serde_json::from_str(lines.next().ok_or("damaged (it is empty)")?).map_err(wrong)?;
    let table = shared::entries(&head.grids, head.settings)?;
    let numbers = numbers(index);
    shared::reading(table, || {
        let mut photos: Vec<Arc<Photo>> = Vec::with_capacity(SPAN as usize);
        for line in lines {
            let p: Photo = serde_json::from_str(line).map_err(wrong)?;
            if !numbers.contains(&p.id) || photos.last().is_some_and(|last| last.id >= p.id) {
                return Err(format!("damaged (photo {} is out of place)", p.id.0));
            }
            photos.push(Arc::new(p));
        }
        Ok(photos)
    })
}

// ---- the manifest

/// A file of the library, as the manifest names it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    /// Which segment (0 for the tables).
    #[serde(default)]
    i: u64,
    file: String,
    #[serde(default)]
    photos: u64,
    bytes: u64,
    crc: u32,
}

impl File {
    /// A name of ours and nothing else: a manifest can't reach outside the folder.
    fn named_well(&self) -> bool {
        self.file.ends_with(SUFFIX) && self.file.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.')) && !self.file.starts_with('.')
    }

    fn holds(&self, other: &File) -> bool {
        (self.i, self.photos, self.bytes, self.crc) == (other.i, other.photos, other.bytes, other.crc)
    }
}

/// `catalog.snap` of a library in segments.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Manifest {
    format: String,
    version: u32,
    pub(crate) seq: u64,
    /// When it was written (Unix seconds).
    at: i64,
    photos: u64,
    tables: File,
    files: Vec<File>,
}

/// The top-level keys of a manifest. `files` is the one that tells it from a snapshot holding the catalog itself.
pub(crate) const MANIFEST_KEYS: [&str; 8] = ["format", "version", "seq", "at", "photos", "tables", "files", "sum"];
pub(crate) const FILES_KEY: &str = "files";
const SUM: &str = ",\"sum\":";

impl Manifest {
    /// The text ends with a checksum of all of it before: a wrong `seq` would pass over changes in the log.
    fn text(&self) -> io::Result<String> {
        let mut s = serde_json::to_string(self)?;
        s.pop();
        let sum = crc32fast::hash(s.as_bytes());
        s.push_str(&format!("{SUM}{sum}}}\n"));
        Ok(s)
    }

    /// Read a manifest whose stamp and keys were checked.
    pub(crate) fn read(bytes: &[u8]) -> std::result::Result<Manifest, String> {
        let text = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
        let (body, sum) = text.rsplit_once(SUM).ok_or("its checksum is missing")?;
        if sum.trim_end().strip_suffix('}').and_then(|n| n.parse::<u32>().ok()) != Some(crc32fast::hash(body.as_bytes())) {
            return Err("its checksum doesn't match".into());
        }
        let m: Manifest = serde_json::from_str(&format!("{body}}}")).map_err(|e| e.to_string())?;
        let ordered = m.files.windows(2).all(|w| matches!(w, [a, b] if a.i < b.i));
        let photos = m.files.iter().try_fold(0u64, |n, f| n.checked_add(f.photos));
        if !ordered || photos != Some(m.photos) || !m.all_files().all(File::named_well) {
            return Err("it doesn't add up".into());
        }
        Ok(m)
    }

    fn all_files(&self) -> impl Iterator<Item = &File> {
        std::iter::once(&self.tables).chain(&self.files)
    }

    /// The bytes of the library's files.
    pub(crate) fn bytes(&self) -> u64 {
        self.all_files().map(|f| f.bytes).sum()
    }
}

// ---- several at once

/// Do `work` for `0..items`, on as many threads as the store has handles for (at most `threads`): the results in order,
/// or the first failure.
fn parallel<R: Send, E: Send>(
    store: &mut dyn Store,
    items: usize,
    threads: usize,
    work: impl Fn(&mut dyn Store, usize) -> std::result::Result<R, E> + Sync,
) -> std::result::Result<Vec<R>, E> {
    let (next, failed) = (AtomicUsize::new(0), AtomicBool::new(false));
    let run = |store: &mut dyn Store| {
        let mut done = Vec::new();
        while !failed.load(Ordering::Relaxed) {
            let i = next.fetch_add(1, Ordering::Relaxed);
            if i >= items {
                break;
            }
            let r = work(store, i);
            failed.fetch_or(r.is_err(), Ordering::Relaxed);
            done.push((i, r));
        }
        done
    };
    let threads = std::thread::available_parallelism().map_or(1, usize::from).min(threads).min(items);
    let mut helpers: Vec<Box<dyn Store>> = (1..threads).map_while(|_| store.background_writer()).collect();
    let mut done = std::thread::scope(|s| {
        let run = &run;
        let started: Vec<_> = helpers
            .iter_mut()
            // (one that can't be started leaves its share to the others)
            .map_while(|h| std::thread::Builder::new().name("catalog-segments".into()).spawn_scoped(s, move || run(h.as_mut())).ok())
            .collect();
        let mut done = run(store);
        for t in started {
            match t.join() {
                Ok(more) => done.extend(more),
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
        done
    });
    done.sort_unstable_by_key(|(i, _)| *i);
    done.into_iter().map(|(_, r)| r).collect()
}

// ---- reading

/// What is on disk: each segment's file and the mark its photos had when they were written or read.
#[derive(Clone, Debug, Default)]
pub(crate) struct Saved {
    tables: Option<File>,
    segments: BTreeMap<u64, (u64, File)>,
}

impl Saved {
    /// The bytes a snapshot writes when `changed` are the segments that changed (what is new isn't known here).
    pub(crate) fn cost(&self, changed: &BTreeSet<u64>) -> u64 {
        let segments = changed.iter().filter_map(|i| self.segments.get(i)).map(|(_, f)| f.bytes).sum::<u64>();
        segments + self.tables.as_ref().map_or(0, |f| f.bytes)
    }

    /// The segments of `catalog` that aren't on disk as they are.
    pub(crate) fn changed(&self, catalog: &Catalog) -> BTreeSet<u64> {
        // (a segment on disk that has no photos any more is among the marked ones, as the removal marked it)
        let marked = catalog.stamps.changed.keys().copied();
        marked.filter(|i| self.segments.get(i).is_none_or(|(s, _)| *s != catalog.stamps.of(*i))).collect()
    }
}

/// The segments of the photos an op changes.
pub(crate) fn segments_changed(op: &crate::Op, out: &mut BTreeSet<u64>) {
    use crate::Op;
    match op {
        Op::Batch { ops } => ops.iter().for_each(|o| segments_changed(o, out)),
        // (these name photos and change none)
        Op::AddAlbum { .. }
        | Op::SetAlbumPhotos { .. }
        | Op::ChangeAlbumPhotos { .. }
        | Op::SetAlbumPhotoOrder { .. }
        | Op::SetAlbumCover { .. }
        | Op::AddStack { .. }
        | Op::SetStack { .. } => {}
        _ => op.photo_ids(&mut |id| {
            out.insert(segment_of(id));
        }),
    }
}

/// `file` of the library, read and checked against what the manifest says of it.
fn read_file(store: &mut dyn Store, f: &File, kind: Kind, photos: Option<(u64, u64)>) -> Result<Vec<u8>> {
    let name = format!("{FOLDER}/{}", f.file);
    let bytes = store.read(&name).map_err(|e| CatalogError::Io(format!("can't read {name}: {e}. Nothing was changed.")))?;
    let bytes = bytes.ok_or_else(|| damaged(&f.file, photos, "missing"))?;
    if bytes.len() as u64 != f.bytes {
        return Err(damaged(&f.file, photos, format!("not as long as it was written ({} of {} bytes)", bytes.len(), f.bytes)));
    }
    let (h, raw) = unpack(&bytes).map_err(|why| damaged(&f.file, photos, why))?;
    if (h.kind, h.crc, h.photos) != (kind, f.crc, f.photos) || (kind == Kind::Photos && h.index != f.i) {
        return Err(damaged(&f.file, photos, "another file than the one that was written there"));
    }
    Ok(raw)
}

/// The catalog a manifest describes, and what a later snapshot can take over.
pub(crate) fn load(store: &mut dyn Store, m: &Manifest, progress: &LoadProgress) -> Result<(Catalog, Saved)> {
    progress.start(m.photos);
    let tables = read_file(store, &m.tables, Kind::Tables, None)?;
    let mut catalog: Catalog = serde_json::from_slice(&tables).map_err(|e| damaged(&m.tables.file, None, format!("damaged ({e})")))?;
    drop(tables);
    let read = |store: &mut dyn Store, i: usize| -> Result<Vec<Arc<Photo>>> {
        let Some(f) = m.files.get(i) else { return Ok(Vec::new()) };
        let ids = numbers(f.i);
        let ids = Some((ids.start().0, ids.end().0));
        let raw = read_file(store, f, Kind::Photos, ids)?;
        let photos = decode(&raw, f.i).map_err(|why| damaged(&f.file, ids, why))?;
        if photos.len() as u64 != f.photos {
            return Err(damaged(&f.file, ids, format!("damaged (it holds {} of {} photos)", photos.len(), f.photos)));
        }
        progress.add(f.photos);
        Ok(photos)
    };
    let segments = parallel(store, m.files.len(), MAX_READERS, read)?;
    catalog.photos = segments.into_iter().flatten().map(|p| (p.id, p)).collect();
    let segments = m.files.iter().map(|f| (f.i, (catalog.stamps.of(f.i), f.clone()))).collect();
    Ok((catalog, Saved { tables: Some(m.tables.clone()), segments }))
}

// ---- writing

/// Whether `catalog` is small enough to be written whole into `catalog.snap`: at most `most` settings to write (one a
/// photo, one a version and one a History step).
pub(crate) fn fits_in_one(catalog: &Catalog, most: usize) -> bool {
    let mut settings = 0usize;
    catalog.photos.values().all(|p| {
        settings += p.settings_holders().count();
        settings <= most
    })
}

/// What a snapshot writes, gathered on the thread that owns the catalog: the photos that changed (their pointers) and
/// the small tables.
pub(crate) struct Draft {
    seq: u64,
    photos: u64,
    tables: Catalog,
    last_tables: Option<File>,
    segments: Vec<Piece>,
}

struct Piece {
    index: u64,
    stamp: u64,
    /// Its file at the last snapshot.
    last: Option<File>,
    /// The photos, when they may differ from that file.
    photos: Option<Vec<Arc<Photo>>>,
}

/// Everything of a catalog but its photos.
fn tables_of(catalog: &Catalog) -> Catalog {
    // (field by field, so that a new one has to be put on one side)
    let Catalog {
        photos: _,
        albums,
        next_photo,
        next_album,
        stacks,
        next_stack,
        label_names,
        browsed,
        keyword_list,
        folder_records,
        grids: _,
        revision: _,
        changes: _,
        index: _,
        plans: _,
        stamps: _,
    } = catalog;
    Catalog {
        albums: albums.clone(),
        next_photo: *next_photo,
        next_album: *next_album,
        stacks: stacks.clone(),
        next_stack: *next_stack,
        label_names: label_names.clone(),
        browsed: browsed.clone(),
        keyword_list: keyword_list.clone(),
        folder_records: folder_records.clone(),
        ..Catalog::default()
    }
}

impl Draft {
    /// `saved`: what is on disk, when that is known.
    pub(crate) fn of(catalog: &Catalog, seq: u64, saved: Option<&Saved>) -> Draft {
        let nothing = Saved::default();
        let saved = saved.unwrap_or(&nothing);
        let mut segments = Vec::new();
        let mut from = Some(PhotoId(0));
        while let Some((id, _)) = from.and_then(|from| catalog.photos.range(from..).next()) {
            let index = segment_of(*id);
            let (stamp, last) = (catalog.stamps.of(index), saved.segments.get(&index));
            let photos = last.is_none_or(|(s, _)| *s != stamp).then(|| catalog.photos.range(numbers(index)).map(|(_, p)| p.clone()).collect());
            segments.push(Piece { index, stamp, last: last.map(|(_, f)| f.clone()), photos });
            from = index.checked_add(1).and_then(|next| next.checked_mul(SPAN)).map(PhotoId);
        }
        Draft { seq, photos: catalog.photos.len() as u64, tables: tables_of(catalog), last_tables: saved.tables.clone(), segments }
    }
}

/// Why a snapshot wasn't written.
#[derive(Debug)]
pub(crate) struct Failed {
    pub(crate) error: io::Error,
    /// A file it would have taken over is gone from the disk: what is known of the disk is wrong, and the next snapshot
    /// has to write everything again.
    pub(crate) lost: bool,
}

impl From<io::Error> for Failed {
    fn from(error: io::Error) -> Failed {
        Failed { error, lost: false }
    }
}

/// A snapshot that is on disk.
pub(crate) struct Written {
    pub(crate) saved: Saved,
    /// The bytes of the library's files.
    pub(crate) bytes: u64,
    /// How long the segments took to write.
    pub(crate) files_ms: f64,
}

/// Names in the folder, with each file's length.
type Listed = BTreeMap<String, u64>;

fn listed(store: &mut dyn Store) -> io::Result<Listed> {
    Ok(store.list(FOLDER)?.into_iter().collect())
}

/// Write a new file named `<stem>.seg`, or `<stem>-2.seg`, … where an interrupted snapshot left that name taken.
fn write_new(store: &mut dyn Store, stem: &str, bytes: &[u8], taken: &Listed) -> io::Result<String> {
    for copy in 1u32.. {
        let name = if copy == 1 { format!("{stem}{SUFFIX}") } else { format!("{stem}-{copy}{SUFFIX}") };
        if taken.contains_key(&name) {
            continue;
        }
        match store.write_new_file(&format!("{FOLDER}/{name}"), bytes) {
            Ok(()) => return Ok(name),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other(format!("no name is free for {stem}{SUFFIX}")))
}

/// Pack `raw` and write it, unless the last snapshot's file (`last`) holds the very same.
fn write_file(
    store: &mut dyn Store,
    kind: Kind,
    stem: &str,
    at: (u64, u64, u64),
    raw: &[u8],
    last: Option<&File>,
    taken: &Listed,
) -> io::Result<File> {
    let (index, seq, photos) = at;
    let bytes = pack(kind, index, seq, photos, raw)?;
    let crc = Header::read(&bytes).map_err(io::Error::other)?.crc;
    let mut file = File { i: index, file: String::new(), photos, bytes: bytes.len() as u64, crc };
    if let Some(last) = last.filter(|last| last.holds(&file)) {
        return Ok(last.clone());
    }
    file.file = write_new(store, stem, &bytes, taken)?;
    Ok(file)
}

/// The text of `photos`, which are a segment's. It is read back before it takes the place of a file that can be read:
/// where the photos don't come back as they are, they are written in full, as a library in one file has them.
fn readable_text(index: u64, photos: &[Arc<Photo>]) -> io::Result<Vec<u8>> {
    let raw = encode(photos)?;
    if decode(&raw, index).is_ok_and(|back| back == photos) {
        return Ok(raw);
    }
    log::warn!("catalog: the photos of segment {index} are written in full");
    let raw = lines(shared::Table::default().head()?, photos)?;
    decode(&raw, index).map_err(|why| io::Error::other(format!("segment {index} doesn't read back: {why}")))?;
    Ok(raw)
}

/// Write the photos of a changed segment.
fn write_segment(store: &mut dyn Store, seq: u64, piece: &Piece, photos: &[Arc<Photo>], taken: &Listed) -> io::Result<File> {
    let raw = readable_text(piece.index, photos)?;
    let stem = format!("{:06}-{seq}", piece.index);
    write_file(store, Kind::Photos, &stem, (piece.index, seq, photos.len() as u64), &raw, piece.last.as_ref(), taken)
}

/// Write a snapshot of a library in segments (see the module docs for the order and why it is safe). `hold` is a point
/// that stays, whatever its age.
pub(crate) fn write(store: &mut dyn Store, draft: Draft, now: i64, hold: &str) -> std::result::Result<Written, Failed> {
    let t0 = web_time::Instant::now();
    let Draft { seq, photos, tables, last_tables, segments } = draft;
    store.create_folder(FOLDER)?;
    let taken = listed(store)?;
    let files = parallel(store, segments.len(), MAX_WRITERS, |store, i| match segments.get(i) {
        Some(piece) => match (&piece.photos, &piece.last) {
            (None, Some(last)) => Ok(last.clone()),
            (photos, _) => write_segment(store, seq, piece, photos.as_deref().unwrap_or_default(), &taken),
        },
        None => Err(io::Error::other("no such segment")),
    })?;
    let raw = serde_json::to_vec(&tables).map_err(io::Error::from)?;
    let tables = write_file(store, Kind::Tables, &format!("tables-{seq}"), (0, seq, 0), &raw, last_tables.as_ref(), &taken)?;
    let there = listed(store)?;
    let m = Manifest { format: crate::journal::FORMAT.into(), version: crate::journal::VERSION, seq, at: now, photos, tables, files };
    if let Some(gone) = m.all_files().find(|f| there.get(&f.file) != Some(&f.bytes)) {
        let error = io::Error::other(format!("{FOLDER}/{} is gone or was changed", gone.file));
        return Err(Failed { error, lost: true });
    }
    let files_ms = t0.elapsed().as_secs_f64() * 1e3;
    let text = m.text()?;
    let point = pack(Kind::Point, now as u64, seq, photos, text.as_bytes())?;
    let point = commit(store, text.as_bytes(), &point, seq, &there)?;
    collect(store, m.all_files().map(|f| f.file.clone()).collect(), m.bytes(), now, &[&point, hold]);
    let bytes = m.bytes() + text.len() as u64;
    let segments = m.files.into_iter().zip(segments).map(|(f, piece)| (f.i, (piece.stamp, f))).collect();
    Ok(Written { saved: Saved { tables: Some(m.tables), segments }, bytes, files_ms })
}

/// Write `snapshot`, the whole catalog of a small library with its last change and how many photos it holds, and a point
/// beside it (none for a library with no photos).
pub(crate) fn write_whole(store: &mut dyn Store, snapshot: &[u8], (seq, photos): (u64, u64), now: i64, hold: &str) -> io::Result<()> {
    if photos == 0 {
        return store.write_atomic(crate::journal::SNAPSHOT, snapshot);
    }
    store.create_folder(FOLDER)?;
    let there = listed(store)?;
    let point = pack(Kind::WholePoint, now as u64, seq, photos, snapshot)?;
    let point = commit(store, snapshot, &point, seq, &there)?;
    collect(store, HashSet::new(), snapshot.len() as u64, now, &[&point, hold]);
    Ok(())
}

/// Make `snapshot` the library, its point first. Returns the point's name.
fn commit(store: &mut dyn Store, snapshot: &[u8], point: &[u8], seq: u64, there: &Listed) -> io::Result<String> {
    let name = write_new(store, &format!("{POINT}{seq}"), point, there)?;
    store.sync_folder(FOLDER)?;
    store.write_atomic(crate::journal::SNAPSHOT, snapshot)?;
    Ok(name)
}

// ---- points

/// The library as it was at one snapshot.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Point {
    /// What to ask for it by.
    pub name: String,
    /// When it was made (Unix seconds).
    pub at: i64,
    /// The last change it holds.
    pub seq: u64,
    pub photos: u64,
    /// The bytes of the files it is made of. Most are shared with the library as it is and with other points.
    pub bytes: u64,
    /// Files it is made of that are gone: it can't be opened when there are any.
    pub missing: usize,
    /// Set aside when the library was put back to an earlier point.
    pub kept: bool,
}

struct Found {
    point: Point,
    files: Vec<File>,
}

pub(crate) fn is_point(name: &str) -> bool {
    name.ends_with(SUFFIX) && (name.starts_with(POINT) || name.starts_with(KEPT))
}

/// The points among the files in the folder, newest first.
fn find_points(store: &mut dyn Store, there: &Listed) -> io::Result<Vec<Found>> {
    let mut found = Vec::new();
    for (name, bytes) in there.iter().filter(|(name, _)| is_point(name)) {
        // (one that isn't whole is none)
        let Some(file) = store.read(&format!("{FOLDER}/{name}"))? else { continue };
        let Ok((h, _)) = check(&file) else { continue };
        let files = match h.kind {
            Kind::Point => match unpack(&file).and_then(|(_, raw)| Manifest::read(&raw)) {
                Ok(m) => m.all_files().cloned().collect(),
                Err(_) => continue,
            },
            Kind::WholePoint => Vec::new(),
            Kind::Photos | Kind::Tables => continue,
        };
        let point = Point {
            name: name.clone(),
            at: h.index as i64,
            seq: h.seq,
            photos: h.photos,
            bytes: bytes + files.iter().map(|f| f.bytes).sum::<u64>(),
            missing: files.iter().filter(|f| there.get(&f.file) != Some(&f.bytes)).count(),
            kept: name.starts_with(KEPT),
        };
        found.push(Found { point, files });
    }
    found.sort_by_key(|f| std::cmp::Reverse((f.point.at, f.point.seq, f.point.name.len(), f.point.name.clone())));
    Ok(found)
}

/// The points of the library in `store`, newest first.
pub(crate) fn points(store: &mut dyn Store) -> io::Result<Vec<Point>> {
    if !store.supports_folders() {
        return Ok(Vec::new());
    }
    let there = listed(store)?;
    Ok(find_points(store, &there)?.into_iter().map(|f| f.point).collect())
}

/// What a point holds.
pub(crate) enum Held {
    Segments(Manifest),
    /// The whole `catalog.snap` of a small library.
    Whole(Vec<u8>),
}

pub(crate) fn open_point(store: &mut dyn Store, name: &str) -> Result<Held> {
    let read = if is_point(name) && !name.contains(['/', '\\']) { store.read(&format!("{FOLDER}/{name}")) } else { Ok(None) };
    let file = read
        .map_err(|e| CatalogError::Io(format!("can't read {FOLDER}/{name}: {e}")))?
        .ok_or_else(|| CatalogError::Invalid(format!("there is no point {name}")))?;
    let broken = |why: String| damaged(name, None, why);
    match unpack(&file).map_err(broken)? {
        (Header { kind: Kind::Point, .. }, raw) => Manifest::read(&raw).map(Held::Segments).map_err(|why| broken(format!("damaged ({why})"))),
        (Header { kind: Kind::WholePoint, .. }, raw) => Ok(Held::Whole(raw)),
        _ => Err(broken("not a point".into())),
    }
}

/// Set the library as `snapshot` has it aside, beyond the thinning of the other points for a month.
pub(crate) fn set_aside(store: &mut dyn Store, snapshot: &[u8], seq: u64, photos: Option<u64>, now: i64) -> io::Result<String> {
    store.create_folder(FOLDER)?;
    let there = listed(store)?;
    let (kind, photos) = match photos {
        Some(photos) => (Kind::WholePoint, photos),
        None => (Kind::Point, Manifest::read(snapshot).map_err(io::Error::other)?.photos),
    };
    let point = pack(kind, now as u64, seq, photos, snapshot)?;
    let name = write_new(store, &format!("{KEPT}{seq}"), &point, &there)?;
    store.sync_folder(FOLDER)?;
    Ok(name)
}

const DAY: i64 = 86_400;
/// How many points stay whatever their age.
const NEWEST: usize = 5;
const DAILY: i64 = 7;
/// Days that weekly points, and those set aside, go back.
const MONTH: i64 = 31;
/// The points may take this many times the library's own size on disk, and this much more.
const POINTS_SHARE: u64 = 2;
const POINTS_FLOOR: u64 = 256 << 20;
/// Points that stay even over that.
const ALWAYS: usize = 2;

/// Which of `points` (newest first; when each was made, whether it was set aside) stay at time `now`.
pub(crate) fn thin(points: &[(i64, bool)], now: i64) -> Vec<bool> {
    let (mut days, mut weeks) = (HashSet::new(), HashSet::new());
    points
        .iter()
        .enumerate()
        .map(|(i, (at, kept))| {
            let age = now.saturating_sub(*at);
            let day = at.div_euclid(DAY);
            let first_of_day = age < DAILY * DAY && days.insert(day);
            let first_of_week = age < MONTH * DAY && weeks.insert(day.div_euclid(7));
            i < NEWEST || first_of_day || first_of_week || (*kept && age < MONTH * DAY)
        })
        .collect()
}

/// Remove the points that are past their time and every file nothing refers to. `live`: the files of the library as it
/// is now, `bytes` long together; `hold`: points that stay. A failure leaves files behind, no more: the next snapshot
/// tries again.
fn collect(store: &mut dyn Store, live: HashSet<String>, bytes: u64, now: i64, hold: &[&str]) {
    let sweep = || -> io::Result<()> {
        let there = listed(store)?;
        // (one that has lost a file can't be opened any more)
        let found: Vec<Found> = find_points(store, &there)?.into_iter().filter(|f| f.point.missing == 0).collect();
        let ages: Vec<_> = found.iter().map(|f| (f.point.at, f.point.kept)).collect();
        let budget = bytes.saturating_mul(POINTS_SHARE).saturating_add(POINTS_FLOOR);
        let (mut needed, mut extra) = (live, 0u64);
        for (i, (f, stays)) in found.iter().zip(thin(&ages, now)).enumerate() {
            let own = f.files.iter().filter(|f| !needed.contains(&f.file)).map(|f| f.bytes).sum::<u64>();
            let held = hold.contains(&f.point.name.as_str());
            if held || (stays && (i < ALWAYS || extra.saturating_add(own) <= budget)) {
                extra = extra.saturating_add(own);
                needed.insert(f.point.name.clone());
                needed.extend(f.files.iter().map(|f| f.file.clone()));
            }
        }
        // (a point goes before the files it is made of)
        let mut gone: Vec<&String> = there.keys().filter(|name| name.ends_with(SUFFIX) && !needed.contains(*name)).collect();
        gone.sort_by_key(|name| !is_point(name));
        gone.into_iter().try_for_each(|name| store.remove(&format!("{FOLDER}/{name}")))
    };
    if let Err(e) = sweep() {
        log::warn!("catalog: can't tidy {FOLDER}: {e}");
    }
}

/// The files a manifest, or a point that holds one, is made of.
#[cfg(test)]
pub(crate) fn names_in(file: &[u8]) -> Vec<String> {
    let unpacked = unpack(file).ok().filter(|(h, _)| h.kind == Kind::Point).map(|(_, raw)| raw);
    let m = Manifest::read(unpacked.as_deref().unwrap_or(file));
    m.map(|m| m.all_files().map(|f| f.file.clone()).collect()).unwrap_or_default()
}
