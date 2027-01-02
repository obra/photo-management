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
//! **A segment** is a header ([`Header`]) and a deflated text of lines, each a letter and JSON: `p`, a photo, in the
//! order of their numbers, with places in the settings table ([`crate::shared::Table`]) where it has settings; `s`, an
//! entry of that table, before the first photo that refers to it; and `g`, the grid of a mask, before the first settings
//! that refer to it. Entries and grids are numbered as they come. The segment's checksum is in the header and again in
//! the manifest, with its length and how many photos it holds.
//!
//! **Order of a snapshot** ([`write`]). Every step leaves a library that opens as it was before or
//! as it is after:
//! 1. new files are written and synced under names nothing refers to;
//! 2. a copy of the new manifest is written beside them;
//! 3. everything it names, taken over from the last snapshot or new, is checked to be there, and the folder is synced;
//! 4. `catalog.snap` is replaced (the journal then empties the log, whose records are stale by
//!    their numbers if that doesn't happen);
//! 5. files that neither `catalog.snap` nor a point refers to are removed. Whatever an interrupted
//!    snapshot left goes here too.
//!
//! One that fails before step 4 is done removes what it wrote: where the drive is full, the log needs that room.
//!
//! **Two programs** on a library whose drive has no locks: the last to save has its state in `catalog.snap`, as ever.
//! Neither may remove what the other's is made of. So a snapshot takes over no files once another program has replaced
//! `catalog.snap`; its copy of the manifest comes before the check in step 3; and step 5 goes by `catalog.snap` as it is on
//! the drive, leaves alone what came while the snapshot was written, and does nothing when there is a new point.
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
//! the photos in it, and nothing is written. [`mend`] puts the last whole one of an earlier point in its place, so that
//! one bad file never keeps the rest of the library out of reach.
//!
//! The folder is not called `segments`: that name is how LightCraft's own next layout is told
//! ([`crate::journal`]), and an upgrade that was cut short must leave a library LightCraft still
//! opens.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use serde::{Deserialize, Serialize};

use crate::journal::{FORMAT, SNAPSHOT, VERSION, keep_copy, newer, readable};
use crate::shared::Part;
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
const BACKUP_PIN: &str = "backup-pin-";
const PIN_SUFFIX: &str = ".hold";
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
}

impl std::fmt::Display for Damaged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} is {}", self.file, self.why)?;
        match self.photos {
            Some((first, last)) => write!(f, ", so photos {first} to {last} can't be read")?,
            None => write!(f, ", so the library can't be read")?,
        }
        write!(f, ". Nothing was changed.")
    }
}

fn damaged(file: &str, photos: Option<(u64, u64)>, why: impl Into<String>) -> CatalogError {
    CatalogError::Damaged(Box::new(Damaged { file: format!("{FOLDER}/{file}"), photos, why: why.into() }))
}

fn io_error(e: io::Error) -> CatalogError {
    CatalogError::Io(e.to_string())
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

/// A file that holds what `fill` writes. `at`: the header's index, the last change and how many photos.
fn pack(kind: Kind, at: (u64, u64, u64), fill: impl FnOnce(&mut dyn io::Write) -> io::Result<()>) -> io::Result<Vec<u8>> {
    let packer = flate2::write::DeflateEncoder::new(vec![0; HEADER], flate2::Compression::fast());
    // (serde_json writes in tiny pieces)
    let mut w = io::BufWriter::with_capacity(1 << 16, packer);
    fill(&mut w)?;
    let packer = w.into_inner().map_err(io::IntoInnerError::into_error)?;
    let raw_len = packer.total_in();
    let mut file = packer.finish()?;
    let (index, seq, photos) = at;
    let crc = crc32fast::hash(file.get(HEADER..).unwrap_or_default());
    let header = Header { kind, index, seq, photos, raw_len, crc }.bytes();
    file.iter_mut().zip(header).for_each(|(b, h)| *b = h);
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

/// What a line of a segment holds, by its first byte.
const GRID: u8 = b'g';
const SETTINGS: u8 = b's';
const PHOTO: u8 = b'p';

fn write_line(w: &mut dyn io::Write, what: u8, json: &str) -> io::Result<()> {
    w.write_all(&[what])?;
    w.write_all(json.as_bytes())?;
    w.write_all(b"\n")
}

/// Write photos and, before the first photo that has them, the settings and mask grids they refer to.
fn write_photos(w: &mut dyn io::Write, photos: &[Arc<Photo>]) -> io::Result<()> {
    let mut table = shared::Table::default();
    for p in photos {
        for s in p.settings_holders() {
            table.add(s, &mut |part| match part {
                Part::Grid(json) => write_line(w, GRID, json),
                Part::Settings(json) => write_line(w, SETTINGS, json),
            })?;
        }
        let json = table.write(|| serde_json::to_string(&**p))?;
        write_line(w, PHOTO, &json)?;
    }
    Ok(())
}

/// Hand the photos of a segment to `each`, all of them in the segment and in the order of their numbers. Line by line:
/// the text of photos with long histories is many times what they take in memory.
fn read_photos(h: &Header, packed: &[u8], each: &mut dyn FnMut(Photo) -> std::result::Result<(), String>) -> std::result::Result<(), String> {
    use std::io::{BufRead, Read};
    // (no more than one byte past the length it should have)
    let text = flate2::read::DeflateDecoder::new(packed).take(h.raw_len.saturating_add(1));
    let mut text = io::BufReader::with_capacity(1 << 16, text);
    let (numbers, mut last) = (numbers(h.index), None);
    let (mut line, mut len, mut grids) = (Vec::new(), 0, Vec::new());
    shared::reading(Vec::new(), || {
        loop {
            line.clear();
            len += text.read_until(b'\n', &mut line).map_err(|e| e.to_string())? as u64;
            let Some((what, json)) = line.split_first() else { break };
            let json = std::str::from_utf8(json).map_err(|e| e.to_string())?;
            match *what {
                GRID => grids.push(serde_json::from_str::<Arc<str>>(json).map_err(|e| e.to_string())?),
                SETTINGS => shared::learn(shared::entry(&grids, serde_json::from_str(json).map_err(|e| e.to_string())?)?),
                PHOTO => {
                    let p: Photo = serde_json::from_str(json).map_err(|e| e.to_string())?;
                    if !numbers.contains(&p.id) || last.replace(p.id).is_some_and(|last| last >= p.id) {
                        return Err(format!("photo {} is out of place", p.id.0));
                    }
                    each(p)?;
                }
                _ => return Err("a line of a kind that isn't known".into()),
            }
        }
        if len == h.raw_len { Ok(()) } else { Err(format!("{len} of {} bytes", h.raw_len)) }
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

    /// The format of this selected point, for field admission.
    pub(crate) fn version(&self) -> u32 {
        self.version
    }

    /// Refuse one of a newer version, named `what`: read as ours, it would lose what we don't know of.
    fn check_version(&self, what: &str) -> Result<()> {
        if readable(self.version) { Ok(()) } else { Err(newer(format!("{what} is catalog format v{}", self.version))) }
    }

    fn all_files(&self) -> impl Iterator<Item = &File> {
        std::iter::once(&self.tables).chain(&self.files)
    }

    /// The bytes of the library's files.
    pub(crate) fn bytes(&self) -> u64 {
        self.all_files().map(|f| f.bytes).sum()
    }

    /// The point this manifest, whose text is `text`, leaves.
    fn point(&self, text: &str) -> io::Result<Vec<u8>> {
        pack(Kind::Point, (self.at as u64, self.seq, self.photos), |w| w.write_all(text.as_bytes()))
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
    /// The checksum of `catalog.snap`, as long as nobody else saves the library.
    snap: u32,
    tables: Option<File>,
    segments: BTreeMap<u64, (u64, File)>,
}

impl Saved {
    /// The same files where `catalog.snap` is `snapshot`.
    pub(crate) fn beside(self, snapshot: &[u8]) -> Saved {
        Saved { snap: crc32fast::hash(snapshot), ..self }
    }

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
        | Op::SetLibrarySettings { .. }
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
    let (h, _) = check(&bytes).map_err(|why| damaged(&f.file, photos, why))?;
    if (h.kind, h.crc, h.photos) != (kind, f.crc, f.photos) || (kind == Kind::Photos && h.index != f.i) {
        return Err(damaged(&f.file, photos, "another file than the one that was written there"));
    }
    Ok(bytes)
}

/// The photos of a segment.
fn read_segment(store: &mut dyn Store, f: &File) -> Result<Vec<Arc<Photo>>> {
    let ids = numbers(f.i);
    let ids = Some((ids.start().0, ids.end().0));
    let bytes = read_file(store, f, Kind::Photos, ids)?;
    let mut photos = Vec::with_capacity(f.photos.min(SPAN) as usize);
    let read = check(&bytes).and_then(|(h, packed)| {
        read_photos(&h, packed, &mut |p| {
            photos.push(Arc::new(p));
            Ok(())
        })
    });
    read.map_err(|why| damaged(&f.file, ids, format!("damaged ({why})")))?;
    if photos.len() as u64 != f.photos {
        return Err(damaged(&f.file, ids, format!("damaged (it holds {} of {} photos)", photos.len(), f.photos)));
    }
    Ok(photos)
}

/// Everything of a catalog but its photos.
fn read_tables(store: &mut dyn Store, f: &File) -> Result<Catalog> {
    let bytes = read_file(store, f, Kind::Tables, None)?;
    let (_, tables) = unpack(&bytes).map_err(|why| damaged(&f.file, None, why))?;
    drop(bytes);
    serde_json::from_slice(&tables).map_err(|e| damaged(&f.file, None, format!("damaged ({e})")))
}

/// The catalog a manifest describes, and what a later snapshot can take over ([`Saved::beside`] the `catalog.snap` there
/// is).
pub(crate) fn load(store: &mut dyn Store, m: &Manifest, progress: &LoadProgress) -> Result<(Catalog, Saved)> {
    progress.start(m.photos);
    let mut catalog = read_tables(store, &m.tables)?;
    let segments = parallel(store, m.files.len(), MAX_READERS, |store, i| {
        let photos = m.files.get(i).map_or(Ok(Vec::new()), |f| read_segment(store, f))?;
        progress.add(photos.len() as u64);
        Ok::<_, CatalogError>(photos)
    })?;
    catalog.photos = segments.into_iter().flatten().map(|p| (p.id, p)).collect();
    let segments = m.files.iter().map(|f| (f.i, (catalog.stamps.of(f.i), f.clone()))).collect();
    Ok((catalog, Saved { snap: 0, tables: Some(m.tables.clone()), segments }))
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
    /// [`Saved::snap`], where files are taken over.
    snap: Option<u32>,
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
        xmp_intents,
        last_cull_receipt,
        lightroom_identity,
        next_album,
        stacks,
        next_stack,
        label_names,
        browsed,
        keyword_list,
        folder_records,
        grids: _,
        settings,
        revision: _,
        changes: _,
        index: _,
        plans: _,
        stamps: _,
        kept: _,
    } = catalog;
    Catalog {
        albums: albums.clone(),
        next_photo: *next_photo,
        xmp_intents: xmp_intents.clone(),
        last_cull_receipt: last_cull_receipt.clone(),
        lightroom_identity: lightroom_identity.clone(),
        next_album: *next_album,
        stacks: stacks.clone(),
        next_stack: *next_stack,
        label_names: label_names.clone(),
        browsed: browsed.clone(),
        keyword_list: keyword_list.clone(),
        folder_records: folder_records.clone(),
        settings: *settings,
        ..Catalog::default()
    }
}

impl Draft {
    /// `saved`: what is on disk, when that is known.
    pub(crate) fn of(catalog: &Catalog, seq: u64, saved: Option<&Saved>) -> Draft {
        let snap = saved.map(|saved| saved.snap);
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
        Draft { seq, photos: catalog.photos.len() as u64, tables: tables_of(catalog), last_tables: saved.tables.clone(), segments, snap }
    }
}

/// Why a snapshot wasn't written.
#[derive(Debug)]
pub(crate) struct Failed {
    pub(crate) error: io::Error,
    /// A file it would have taken over is gone from the disk, or may go at any time: what is known of the disk is wrong,
    /// and the next snapshot has to write everything again.
    pub(crate) lost: bool,
    /// `catalog.snap` may be the new one all the same: the drive doesn't say.
    unsure: bool,
}

impl From<io::Error> for Failed {
    fn from(error: io::Error) -> Failed {
        Failed { error, lost: false, unsure: false }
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

/// The files one snapshot writes.
struct New {
    /// What was in the folder when it began.
    before: Listed,
    names: Mutex<Vec<String>>,
}

impl New {
    fn in_folder(store: &mut dyn Store) -> io::Result<New> {
        store.create_folder(FOLDER)?;
        Ok(New { before: listed(store)?, names: Mutex::default() })
    }

    fn names(&self) -> std::sync::MutexGuard<'_, Vec<String>> {
        self.names.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Write a new file named `<stem>.seg`, or `<stem>-2.seg`, … where an interrupted snapshot left that name taken.
    fn write(&self, store: &mut dyn Store, stem: &str, bytes: &[u8]) -> io::Result<String> {
        for copy in 1u32.. {
            let name = if copy == 1 { format!("{stem}{SUFFIX}") } else { format!("{stem}-{copy}{SUFFIX}") };
            if self.before.contains_key(&name) {
                continue;
            }
            match store.write_new_file(&format!("{FOLDER}/{name}"), bytes) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                // (a write that failed may have left part of it)
                written => {
                    self.names().push(name.clone());
                    return written.map(|()| name);
                }
            }
        }
        Err(io::Error::other(format!("no name is free for {stem}{SUFFIX}")))
    }

    /// Write `bytes`, a packed file, unless the last snapshot's file (`last`) holds the very same.
    fn write_file(&self, store: &mut dyn Store, stem: &str, bytes: &[u8], last: Option<&File>) -> io::Result<File> {
        let h = Header::read(bytes).map_err(io::Error::other)?;
        let mut file = File { i: h.index, file: String::new(), photos: h.photos, bytes: bytes.len() as u64, crc: h.crc };
        if let Some(last) = last.filter(|last| last.holds(&file)) {
            return Ok(last.clone());
        }
        file.file = self.write(store, stem, bytes)?;
        Ok(file)
    }

    /// Make `snapshot` the library: its point first, then, when everything `m` names is there, `catalog.snap`. Returns
    /// the point's name.
    fn commit(&self, store: &mut dyn Store, snapshot: &[u8], point: &[u8], seq: u64, m: Option<&Manifest>) -> std::result::Result<String, Failed> {
        self.commit_checked(store, snapshot, point, seq, m, false)
    }

    /// A backup, unlike a normal snapshot, must read back both its point and manifest before
    /// it can be reported verified and before old backups are collected.
    fn commit_checked(
        &self,
        store: &mut dyn Store,
        snapshot: &[u8],
        point: &[u8],
        seq: u64,
        m: Option<&Manifest>,
        verify: bool,
    ) -> std::result::Result<String, Failed> {
        let name = self.write(store, &format!("{POINT}{seq}"), point)?;
        if verify && store.read(&format!("{FOLDER}/{name}"))?.as_deref() != Some(point) {
            return Err(io::Error::other("backup point did not read back correctly").into());
        }
        let there = listed(store)?;
        if let Some(gone) = m.and_then(|m| m.all_files().find(|f| there.get(&f.file) != Some(&f.bytes))) {
            let error = io::Error::other(format!("{FOLDER}/{} is gone or was changed", gone.file));
            return Err(Failed { lost: true, ..error.into() });
        }
        store.sync_folder(FOLDER)?;
        let written = store.write_atomic(SNAPSHOT, snapshot);
        if verify {
            return match store.read(SNAPSHOT) {
                Ok(Some(there)) if there == snapshot => Ok(name),
                _ => Err(Failed {
                    unsure: true,
                    ..written.err().unwrap_or_else(|| io::Error::other("backup manifest did not read back correctly")).into()
                }),
            };
        }
        let Err(e) = written else { return Ok(name) };
        // (a share can lose the answer to a write that was done)
        match store.read(SNAPSHOT) {
            Ok(Some(there)) if there == snapshot => {
                log::warn!("catalog: {SNAPSHOT} was written, but: {e}");
                Ok(name)
            }
            Ok(_) => Err(e.into()),
            Err(_) => Err(Failed { unsure: true, ..e.into() }),
        }
    }

    /// Remove what a snapshot that failed wrote. (What can't be removed now goes with the next snapshot.)
    fn take_back(&self, store: &mut dyn Store, failed: &Failed) {
        if failed.unsure {
            return;
        }
        for name in self.names().drain(..).rev() {
            if let Err(e) = store.remove(&format!("{FOLDER}/{name}")) {
                log::warn!("catalog: can't remove {FOLDER}/{name}: {e}");
            }
        }
    }
}

/// `photos`, packed as segment `index` at change `seq`. They are read back before they can take the place of a file that
/// is known to be good: where they don't come back as they are, they are written in full, as a library in one file has
/// them.
fn pack_segment(index: u64, seq: u64, photos: &[Arc<Photo>]) -> io::Result<Vec<u8>> {
    let at = (index, seq, photos.len() as u64);
    let read_back = |file: &[u8], each: &mut dyn FnMut(Photo) -> std::result::Result<(), String>| {
        check(file).and_then(|(h, packed)| read_photos(&h, packed, each))
    };
    let file = pack(Kind::Photos, at, |w| write_photos(w, photos))?;
    let mut expected = photos.iter();
    let same = read_back(&file, &mut |p| {
        let same = expected.next().is_some_and(|e| **e == p);
        if same { Ok(()) } else { Err(format!("photo {} isn't what was written", p.id.0)) }
    });
    match same {
        Ok(()) if expected.next().is_none() => return Ok(file),
        Ok(()) => log::warn!("catalog: segment {index} is written in full: photos are missing from it"),
        Err(why) => log::warn!("catalog: segment {index} is written in full: {why}"),
    }
    let in_full = |w: &mut dyn io::Write| photos.iter().try_for_each(|p| write_line(w, PHOTO, &serde_json::to_string(&**p)?));
    let file = pack(Kind::Photos, at, in_full)?;
    read_back(&file, &mut |_| Ok(())).map_err(|why| io::Error::other(format!("segment {index} doesn't read back: {why}")))?;
    Ok(file)
}

/// Write a snapshot of a library in segments (see the module docs for the order and why it is safe). `hold` is a point
/// that stays, whatever its age.
pub(crate) fn write(store: &mut dyn Store, draft: Draft, now: i64, hold: &str) -> std::result::Result<Written, Failed> {
    let new = New::in_folder(store)?;
    write_draft(store, draft, now, hold, &new).inspect_err(|e| new.take_back(store, e))
}

fn write_draft(store: &mut dyn Store, draft: Draft, now: i64, hold: &str, new: &New) -> std::result::Result<Written, Failed> {
    let t0 = web_time::Instant::now();
    let Draft { seq, photos, tables, last_tables, segments, snap } = draft;
    if snap.is_some() && store.read(SNAPSHOT)?.map(|text| crc32fast::hash(&text)) != snap {
        // (it doesn't know of the files we would take over, and may remove them)
        return Err(Failed { lost: true, ..io::Error::other(format!("another program wrote {SNAPSHOT}")).into() });
    }
    let files = parallel(store, segments.len(), MAX_WRITERS, |store, i| match segments.get(i) {
        Some(piece) => match (&piece.photos, &piece.last) {
            (None, Some(last)) => Ok(last.clone()),
            (photos, last) => {
                let bytes = pack_segment(piece.index, seq, photos.as_deref().unwrap_or_default())?;
                new.write_file(store, &format!("{:06}-{seq}", piece.index), &bytes, last.as_ref())
            }
        },
        None => Err(io::Error::other("no such segment")),
    })?;
    let tables = new.write_file(store, &format!("tables-{seq}"), &pack_tables(seq, &tables)?, last_tables.as_ref())?;
    let m = Manifest { format: FORMAT.into(), version: VERSION, seq, at: now, photos, tables, files };
    let files_ms = t0.elapsed().as_secs_f64() * 1e3;
    let text = m.text()?;
    let point = new.commit(store, text.as_bytes(), &m.point(&text)?, seq, Some(&m))?;
    collect(store, m.bytes(), now, &[&point, hold], new);
    let bytes = m.bytes() + text.len() as u64;
    let segments = m.files.into_iter().zip(segments).map(|(f, piece)| (f.i, (piece.stamp, f))).collect();
    Ok(Written { saved: Saved { snap: crc32fast::hash(text.as_bytes()), tables: Some(m.tables), segments }, bytes, files_ms })
}

/// Everything of a catalog but its photos, packed.
fn pack_tables(seq: u64, tables: &Catalog) -> io::Result<Vec<u8>> {
    pack(Kind::Tables, (0, seq, 0), |w| Ok(serde_json::to_writer(w, tables)?))
}

/// Write `snapshot`, the whole catalog of a small library with its last change and how many photos it holds, and a point
/// beside it (none for a library with no photos).
pub(crate) fn write_whole(
    store: &mut dyn Store,
    snapshot: &[u8],
    (seq, photos): (u64, u64),
    now: i64,
    hold: &str,
) -> std::result::Result<(), Failed> {
    if photos == 0 {
        return Ok(store.write_atomic(SNAPSHOT, snapshot)?);
    }
    let new = New::in_folder(store)?;
    let point = pack(Kind::WholePoint, (now as u64, seq, photos), |w| w.write_all(snapshot))?;
    let point = new.commit(store, snapshot, &point, seq, None).inspect_err(|e| new.take_back(store, e))?;
    collect(store, snapshot.len() as u64, now, &[&point, hold], &new);
    Ok(())
}

/// Result of a complete, verified backup point. Existing immutable segment files are reused only
/// after reading and validating them against the manifest. The destination is an independent copy.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupReport {
    pub point: String,
    pub photos: u64,
    pub seq: u64,
    pub copied_segments: usize,
    pub reused_segments: usize,
    /// A successful copy whose source pin could not be durably released may retain
    /// extra source storage until the person inspects and explicitly releases it.
    pub source_pin_release_uncertain: bool,
}

/// Publish a backup from a validated snapshot. Callers must hold exclusive access to both stores.
/// Existing mismatching segment files cause an error, never an overwrite.
pub(crate) fn copy_backup(source: &mut dyn Store, target: &mut dyn Store, snapshot: &[u8], seq: u64, photos: u64, at: i64) -> Result<BackupReport> {
    let new = New::in_folder(target).map_err(io_error)?;
    let mut copied = 0;
    let mut reused = 0;
    let done = (|| -> std::result::Result<String, Failed> {
        if let Ok(mut m) = Manifest::read(snapshot) {
            m.at = at;
            for (file, kind) in std::iter::once((&m.tables, Kind::Tables)).chain(m.files.iter().map(|f| (f, Kind::Photos))) {
                let name = format!("{FOLDER}/{}", file.file);
                let range = (kind == Kind::Photos).then(|| (numbers(file.i).start().0, numbers(file.i).end().0));
                let invalid = |e: CatalogError| io::Error::other(e.to_string());
                if target.len(&name)?.is_some() {
                    read_file(target, file, kind, range).map_err(invalid)?;
                    reused += 1;
                } else {
                    let bytes = read_file(source, file, kind, range).map_err(invalid)?;
                    // Atomically create a file under its final name; source and backup never
                    // share an inode. An answer lost here can leave an unreferenced file.
                    match target.write_new_with(&name, &mut |w| w.write_all(&bytes)) {
                        Ok(_) => new.names().push(file.file.clone()),
                        Err(e) => return Err(Failed { unsure: true, ..e.into() }),
                    }
                    read_file(target, file, kind, range).map_err(invalid)?;
                    copied += 1;
                }
            }
            let text = m.text()?;
            let point = new.commit_checked(target, text.as_bytes(), &m.point(&text)?, m.seq, Some(&m), true)?;
            collect(target, m.bytes(), at, &[&point], &new);
            Ok(point)
        } else {
            let point = pack(Kind::WholePoint, (at as u64, seq, photos), |w| w.write_all(snapshot))?;
            let point = new.commit_checked(target, snapshot, &point, seq, None, true)?;
            collect(target, snapshot.len() as u64, at, &[&point], &new);
            Ok(point)
        }
    })();
    let point = done.inspect_err(|e| new.take_back(target, e)).map_err(|e| io_error(e.error))?;
    Ok(BackupReport { point, photos, seq, copied_segments: copied, reused_segments: reused, source_pin_release_uncertain: false })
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
    /// `None`: it is the whole `catalog.snap` of a small library.
    manifest: Option<Manifest>,
}

impl Found {
    fn files(&self) -> impl Iterator<Item = &File> {
        self.manifest.iter().flat_map(Manifest::all_files)
    }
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
        let manifest = match h.kind {
            Kind::Point => match unpack(&file).and_then(|(_, raw)| Manifest::read(&raw)) {
                Ok(m) => Some(m),
                Err(_) => continue,
            },
            Kind::WholePoint => None,
            Kind::Photos | Kind::Tables => continue,
        };
        let files = || manifest.iter().flat_map(Manifest::all_files);
        let point = Point {
            name: name.clone(),
            at: h.index as i64,
            seq: h.seq,
            photos: h.photos,
            bytes: bytes + files().map(|f| f.bytes).sum::<u64>(),
            missing: files().filter(|f| there.get(&f.file) != Some(&f.bytes)).count(),
            kept: name.starts_with(KEPT),
        };
        found.push(Found { point, manifest });
    }
    // (by their last change: a clock that was wrong for a while has no say in which is the newest)
    found.sort_by_key(|f| std::cmp::Reverse((f.point.seq, f.point.at, f.point.name.len(), f.point.name.clone())));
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

/// Whether the folder holds any file of ours.
pub(crate) fn any(store: &mut dyn Store) -> io::Result<bool> {
    Ok(store.supports_folders() && listed(store)?.keys().any(|name| name.ends_with(SUFFIX)))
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
        (Header { kind: Kind::Point, .. }, raw) => {
            let m = Manifest::read(&raw).map_err(|why| broken(format!("damaged ({why})")))?;
            m.check_version(name)?;
            Ok(Held::Segments(m))
        }
        (Header { kind: Kind::WholePoint, .. }, raw) => Ok(Held::Whole(raw)),
        _ => Err(broken("not a point".into())),
    }
}

/// Set the library as `snapshot` has it aside, beyond the thinning of the other points for a month.
pub(crate) fn set_aside(store: &mut dyn Store, snapshot: &[u8], seq: u64, photos: Option<u64>, now: i64) -> io::Result<String> {
    let new = New::in_folder(store)?;
    let (kind, photos) = match photos {
        Some(photos) => (Kind::WholePoint, photos),
        None => (Kind::Point, Manifest::read(snapshot).map_err(io::Error::other)?.photos),
    };
    let point = pack(kind, (now as u64, seq, photos), |w| w.write_all(snapshot))?;
    let name = new.write(store, &format!("{KEPT}{seq}"), &point)?;
    store.sync_folder(FOLDER)?;
    Ok(name)
}

/// A durable pin must exist before a worker can read a point's files. It is deliberately
/// not a segment suffix: normal thinning never removes a pin. A crash leaves a harmless
/// storage leak; never guess that an unreadable or unrecognized pin can be ignored.
pub(crate) fn pin_backup(store: &mut dyn Store, point: &str) -> io::Result<String> {
    if !is_point(point) || point.contains(['/', '\\']) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid backup point"));
    }
    let name = format!("{FOLDER}/{BACKUP_PIN}{point}{PIN_SUFFIX}");
    store.write_new_with(&name, &mut |w| w.write_all(b"Teststrip backup source pin\n"))?;
    store.sync_folder(FOLDER)?;
    Ok(name)
}

fn pinned_point(name: &str) -> Option<&str> {
    name.strip_prefix(BACKUP_PIN).and_then(|s| s.strip_suffix(PIN_SUFFIX)).filter(|s| is_point(s) && !s.contains(['/', '\\']))
}

/// A retained backup pin, including unresolved/corrupt pins. Such a pin can prevent
/// normal segment collection; never guess that it is safe to remove automatically.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupPin {
    pub name: String,
    pub point: Option<String>,
    pub available: bool,
}

pub(crate) fn backup_pins(store: &mut dyn Store) -> io::Result<Vec<BackupPin>> {
    if !store.supports_folders() {
        return Ok(Vec::new());
    }
    let there = listed(store)?;
    let found = find_points(store, &there)?;
    Ok(there
        .keys()
        .filter(|name| name.starts_with(BACKUP_PIN))
        .map(|name| {
            let point = pinned_point(name).map(str::to_owned);
            let available = point.as_ref().is_some_and(|point| found.iter().any(|f| f.point.name == *point && f.point.missing == 0));
            BackupPin { name: name.clone(), point, available }
        })
        .collect())
}

/// Explicit recovery of one pin. Caller proves no source reader can still be active
/// under the native source lock. This removes only the pin, not the point or a segment.
pub(crate) fn release_backup_pin(store: &mut dyn Store, name: &str) -> io::Result<()> {
    if !name.starts_with(BACKUP_PIN) || name.contains(['/', '\\']) || !listed(store)?.contains_key(name) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "unknown backup pin"));
    }
    store.remove(&format!("{FOLDER}/{name}"))?;
    store.sync_folder(FOLDER)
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

/// Tidy the folder after a snapshot ([`sweep`]). A failure leaves files behind, no more: the next snapshot tries again.
fn collect(store: &mut dyn Store, bytes: u64, now: i64, hold: &[&str], new: &New) {
    if let Err(e) = sweep(store, bytes, now, hold, new) {
        log::warn!("catalog: can't tidy {FOLDER}: {e}");
    }
}

/// Remove the points that are past their time and every file nothing refers to. The library is `bytes` long; `hold`:
/// points that stay.
fn sweep(store: &mut dyn Store, bytes: u64, now: i64, hold: &[&str], new: &New) -> io::Result<()> {
    let there = listed(store)?;
    let live = store.read(SNAPSHOT)?.and_then(|text| Manifest::read(&text).ok());
    // (one that has lost a file can't be opened any more; what was set aside is all that is left of a damaged library)
    let found: Vec<Found> = find_points(store, &there)?.into_iter().filter(|f| f.point.missing == 0 || f.point.kept).collect();
    let mut pins = HashSet::new();
    for name in there.keys().filter(|name| name.starts_with(BACKUP_PIN)) {
        let point = pinned_point(name).ok_or_else(|| io::Error::other("unrecognized backup source pin; not tidying segments"))?;
        if !found.iter().any(|f| f.point.name == point && f.point.missing == 0) {
            return Err(io::Error::other("backup source pin refers to an unavailable point; not tidying segments"));
        }
        pins.insert(point);
    }
    let ages: Vec<_> = found.iter().map(|f| (f.point.at, f.point.kept)).collect();
    let budget = bytes.saturating_mul(POINTS_SHARE).saturating_add(POINTS_FLOOR);
    let mut needed: HashSet<String> = live.iter().flat_map(Manifest::all_files).map(|f| f.file.clone()).collect();
    let mut extra = 0u64;
    for (i, (f, stays)) in found.iter().zip(thin(&ages, now)).enumerate() {
        let own = f.files().filter(|f| !needed.contains(&f.file)).map(|f| f.bytes).sum::<u64>();
        let held = hold.contains(&f.point.name.as_str()) || pins.contains(f.point.name.as_str());
        if held || (stays && (i < ALWAYS || extra.saturating_add(own) <= budget)) {
            extra = extra.saturating_add(own);
            needed.insert(f.point.name.clone());
            needed.extend(f.files().map(|f| f.file.clone()));
        }
    }
    let unneeded = |name: &&String| name.ends_with(SUFFIX) && !needed.contains(*name) && there.contains_key(*name);
    let mut gone: Vec<&String> = new.before.keys().filter(unneeded).collect();
    // (a point goes before the files it is made of)
    gone.sort_by_key(|name| !is_point(name));
    // another program may have saved the library meanwhile, with files that were left over a moment ago
    if listed(store)?.keys().any(|name| (is_point(name) || name.starts_with(BACKUP_PIN)) && !there.contains_key(name)) {
        return Ok(());
    }
    gone.into_iter().try_for_each(|name| store.remove(&format!("{FOLDER}/{name}")))
}

// ---- mending

/// A file of the library that couldn't be read, and what took its place ([`crate::Journal::open_mended`]).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Lost {
    /// Its name in the library's folder.
    pub file: String,
    /// The numbers of the photos it held (`None`: it held the albums, stacks and keywords, or the manifest).
    pub photos: Option<(u64, u64)>,
    /// When the library was saved that its replacement comes from (Unix seconds): what the file held is as it was then.
    /// `None`: there was none, and all it held is gone.
    pub as_of: Option<i64>,
    /// How many photos the library is short of since.
    pub gone: u64,
}

/// Make a damaged library one that opens: in the place of each file that can't be read comes the last whole one a point
/// has, or nothing. `snap`: what `catalog.snap` holds. What the library is stays, as a point or a copy beside it.
pub(crate) fn mend(store: &mut dyn Store, snap: Option<&[u8]>, now: i64) -> Result<Vec<Lost>> {
    let new = New::in_folder(store).map_err(io_error)?;
    let found = find_points(store, &new.before).map_err(io_error)?;
    let mut lost = Vec::new();
    let own = snap.and_then(|text| Manifest::read(text).ok());
    let is_manifest = own.is_some();
    let mut m = match own {
        Some(m) => m,
        None => {
            let last = found.first().ok_or_else(|| CatalogError::Corrupt(format!("{SNAPSHOT} can't be read, and there is no copy of it")))?;
            lost.push(Lost { file: SNAPSHOT.into(), photos: None, as_of: Some(last.point.at), gone: 0 });
            match open_point(store, &last.point.name)? {
                Held::Segments(m) => m,
                Held::Whole(text) => {
                    keep_damaged(store, snap, last.point.seq)?;
                    store.write_atomic(SNAPSHOT, &text).map_err(io_error)?;
                    return Ok(lost);
                }
            }
        }
    };
    m.check_version(SNAPSHOT)?;
    if !is_whole(store, &m.tables, false)? {
        let (l, other) = replacement(store, &found, &m.tables, false)?;
        lost.push(l);
        m.tables = match other {
            Some(f) => f,
            None => {
                let empty = pack_tables(m.seq, &Catalog::default()).map_err(io_error)?;
                new.write_file(store, &format!("tables-{}", m.seq), &empty, None).map_err(io_error)?
            }
        };
    }
    let whole = parallel(store, m.files.len(), MAX_READERS, |store, i| m.files.get(i).map_or(Ok(true), |f| is_whole(store, f, true)))?;
    let mut files = Vec::with_capacity(m.files.len());
    for (f, whole) in std::mem::take(&mut m.files).into_iter().zip(whole) {
        if whole {
            files.push(f);
        } else {
            let (l, other) = replacement(store, &found, &f, true)?;
            lost.push(l);
            files.extend(other);
        }
    }
    if lost.is_empty() {
        return Ok(lost);
    }
    match snap {
        Some(text) if is_manifest => drop(set_aside(store, text, m.seq, None, now).map_err(io_error)?),
        snap => keep_damaged(store, snap, m.seq)?,
    }
    (m.at, m.photos, m.files) = (now, files.iter().map(|f| f.photos).sum(), files);
    let text = m.text().map_err(io_error)?;
    let point = m.point(&text).map_err(io_error)?;
    let done = new.commit(store, text.as_bytes(), &point, m.seq, Some(&m));
    done.inspect_err(|e| new.take_back(store, e)).map_err(|e| io_error(e.error))?;
    Ok(lost)
}

/// Whether `f`, a file of photos or of the tables, can be read. (A drive that doesn't answer is an error: it has lost
/// nothing.)
fn is_whole(store: &mut dyn Store, f: &File, photos: bool) -> Result<bool> {
    match if photos { read_segment(store, f).map(drop) } else { read_tables(store, f).map(drop) } {
        Ok(()) => Ok(true),
        Err(CatalogError::Damaged(d)) => {
            log::warn!("catalog: {d}");
            Ok(false)
        }
        Err(e) => Err(e),
    }
}

/// The last file a point has that can be read, in the place of `f`.
fn replacement(store: &mut dyn Store, found: &[Found], f: &File, photos: bool) -> Result<(Lost, Option<File>)> {
    let mut whole = None;
    for (at, m) in found.iter().filter_map(|p| Some((p.point.at, p.manifest.as_ref()?))) {
        let other = if photos { m.files.iter().find(|o| o.i == f.i) } else { Some(&m.tables) };
        if let Some(other) = other
            && readable(m.version)
            && other.file != f.file
            && is_whole(store, other, photos)?
        {
            whole = Some((at, other.clone()));
            break;
        }
    }
    let lost = Lost {
        file: format!("{FOLDER}/{}", f.file),
        photos: photos.then(|| numbers(f.i)).map(|ids| (ids.start().0, ids.end().0)),
        as_of: whole.as_ref().map(|(at, _)| *at),
        gone: f.photos.saturating_sub(whole.as_ref().map_or(0, |(_, other)| other.photos)),
    };
    Ok((lost, whole.map(|(_, other)| other)))
}

/// Keep a `catalog.snap` that can't be read beside the library.
fn keep_damaged(store: &mut dyn Store, snap: Option<&[u8]>, seq: u64) -> Result<()> {
    let Some(text) = snap else { return Ok(()) };
    let name = format!("{SNAPSHOT}.damaged-{seq}");
    let kept = keep_copy(store, &name, text).map_err(io_error)?;
    kept.map(drop).ok_or_else(|| CatalogError::Io(format!("every name for a copy is taken, from {name} on")))
}

/// The files a manifest, or a point that holds one, is made of.
#[cfg(test)]
pub(crate) fn names_in(file: &[u8]) -> Vec<String> {
    let unpacked = unpack(file).ok().filter(|(h, _)| h.kind == Kind::Point).map(|(_, raw)| raw);
    let m = Manifest::read(unpacked.as_deref().unwrap_or(file));
    m.map(|m| m.all_files().map(|f| f.file.clone()).collect()).unwrap_or_default()
}

/// Rewrite the point `name` as one in a format after ours.
#[cfg(test)]
pub(crate) fn as_if_newer(store: &mut dyn Store, name: &str) {
    let path = format!("{FOLDER}/{name}");
    let (h, raw) = unpack(&store.read(&path).unwrap().unwrap()).unwrap();
    let m = Manifest { version: VERSION + 1, ..Manifest::read(&raw).unwrap() };
    let text = m.text().unwrap();
    let file = pack(h.kind, (h.index, h.seq, h.photos), |w| w.write_all(text.as_bytes())).unwrap();
    store.write_atomic(&path, &file).unwrap();
}

#[cfg(test)]
mod backup_pin_tests {
    use super::*;

    #[test]
    fn durable_backup_pin_protects_a_point_past_normal_retention() {
        let mut store = crate::MemStore { folders: true, ..Default::default() };
        let old = set_aside(&mut store, b"{}", 1, Some(1), 0).unwrap();
        let pin = pin_backup(&mut store, &old).unwrap();
        for seq in 2..=10 {
            set_aside(&mut store, b"{}", seq, Some(1), 0).unwrap();
        }
        let new = New::in_folder(&mut store).unwrap();
        sweep(&mut store, 100, 90 * DAY, &[], &new).unwrap();
        assert!(store.read(&format!("{FOLDER}/{old}")).unwrap().is_some());
        store.remove(&pin).unwrap();
        let new = New::in_folder(&mut store).unwrap();
        sweep(&mut store, 100, 90 * DAY, &[], &new).unwrap();
        assert!(store.read(&format!("{FOLDER}/{old}")).unwrap().is_none());
    }

    #[test]
    fn an_unrecognized_backup_pin_refuses_collection() {
        let mut store = crate::MemStore { folders: true, ..Default::default() };
        let old = set_aside(&mut store, b"{}", 1, Some(1), 0).unwrap();
        for seq in 2..=10 {
            set_aside(&mut store, b"{}", seq, Some(1), 0).unwrap();
        }
        store.write_new_with(&format!("{FOLDER}/{BACKUP_PIN}unknown"), &mut |w| w.write_all(b"pin")).unwrap();
        let new = New::in_folder(&mut store).unwrap();
        assert!(sweep(&mut store, 100, 90 * DAY, &[], &new).is_err());
        assert!(store.read(&format!("{FOLDER}/{old}")).unwrap().is_some());
    }
}
