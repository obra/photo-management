//! Describing a photo from the few parts of its file that say what it is. Adding an archive in place reads every file
//! of it once, often over a network or from a disk that seeks: a 60 MB raw then costs a few small reads instead of
//! 60 MB, and its pixels are read when somebody looks at it.
//!
//! What comes back is what [`probe_bytes`](super::probe_bytes) says of the whole file, without its content hash:
//!
//! - raws are read where [`lightcraft_raw::sparse`] says their headers are. The formats it leaves alone because their
//!   header readers look at samples (a NEF's masked columns) are read with the start of the picture and
//!   *checked*: described twice, with the bytes not read zero and then 0xFF. Two equal answers did not depend on them;
//! - a JPEG is read up to its first scan, and its end has to be there;
//! - a HEIF is read without its coded pictures, a layered PSD without its layers, a TIFF without its strips (checked the
//!   same way).
//!
//! Anything else, and any file these ways can't vouch for, is read whole, as an import reads it.

use std::io;

use lightcraft_codecs::Format;
use lightcraft_raw::sparse::{HeaderPlan, Ranges, header_plan, preview_plan};
use sha2::Digest;

use super::ProbeInfo;
use super::probe::{describe, probe_bytes};

/// Bytes hashed at each end of a file by [`quick_hash`], and read for it.
pub const QUICK_EDGE: u64 = 64 * 1024;
/// The first read. A raw's tables, or a JPEG's metadata, are often all in it.
const HEAD: u64 = 128 * 1024;
/// A file this small is read whole at once: another trip to a network share or a seek costs more than the bytes.
const SMALL: u64 = 512 * 1024;
/// Wanted ranges closer together than this are one read, for the same reason.
const BRIDGE: u64 = 64 * 1024;
/// Rounds of asking the raw planner what else it needs.
const MAX_ROUNDS: usize = 32;
/// A plan that wants more than this share of the file (percent) gains nothing over reading it whole.
const MAX_SHARE: u64 = 60;
/// An image inside a TIFF smaller than this is read with the rest.
const BULK: u64 = 256 * 1024;
/// Rows of the raw image a NEF's header reader looks at.
const SAMPLE_ROWS: u64 = 128;
/// What a JPEG may keep before its picture: metadata, colour profiles, extended XMP.
const MAX_JPEG_HEADER: u64 = 64 << 20;
/// Boxes or segments looked at in one file.
const MAX_PARTS: usize = 4096;
/// The largest HEIF box or item read for its metadata.
const MAX_HEIF_PART: u64 = 32 << 20;

/// A file read where asked.
pub trait ReadAt {
    fn size(&self) -> u64;
    /// Fill `into` with the bytes from `at`; an error when they aren't all there.
    fn read_at(&mut self, at: u64, into: &mut [u8]) -> io::Result<()>;
}

/// Why a file could not be described.
#[derive(Debug)]
pub enum HeaderError {
    /// It could not be read: the drive, the network, permissions. Worth another try.
    Read(io::Error),
    /// It was read, and is of a kind this build can't open.
    Unsupported(String),
    /// It was read and is not a photo that can be opened.
    Refused(String),
}

impl From<io::Error> for HeaderError {
    fn from(e: io::Error) -> Self {
        HeaderError::Read(e)
    }
}

/// What [`probe_header`] learned.
#[derive(Clone, Debug)]
pub struct HeaderProbe {
    /// As [`probe_bytes`](super::probe_bytes) says it; `content_hash` only when the file was read whole.
    pub info: ProbeInfo,
    pub quick_hash: String,
    /// Bytes read.
    pub read: u64,
}

/// Who a file is, from its size and its two ends: SHA-256 (hex) of the size (big-endian, 64 bits), the first and the last
/// [`QUICK_EDGE`] bytes; a file no longer than both ends together is hashed whole. `first` is the file's start (at least
/// that much of it), `last` its final [`QUICK_EDGE`] bytes, unused for a short file. Two different photos practically never
/// share one, but it can't prove two files equal: compare them before anything is removed.
pub fn quick_hash(size: u64, first: &[u8], last: &[u8]) -> String {
    let mut h = sha2::Sha256::new();
    h.update(size.to_be_bytes());
    let short = size <= 2 * QUICK_EDGE;
    let edge = if short { size } else { QUICK_EDGE };
    h.update(first.get(..usize::try_from(edge).unwrap_or(usize::MAX)).unwrap_or(first));
    if !short {
        h.update(last);
    }
    h.finalize().iter().fold(String::with_capacity(64), |mut s, b| {
        use std::fmt::Write;
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// [`quick_hash`] of a file that is in memory.
pub(super) fn quick_hash_of(bytes: &[u8]) -> String {
    let last = bytes.len().saturating_sub(usize::try_from(QUICK_EDGE).unwrap_or(usize::MAX));
    quick_hash(bytes.len() as u64, bytes, bytes.get(last..).unwrap_or(&[]))
}

/// Describe the photo in `file` from as little of it as its format allows. `name` is its path or file name.
pub fn probe_header(name: &str, file: &mut dyn ReadAt) -> Result<HeaderProbe, HeaderError> {
    let total = file.size();
    if total == 0 {
        return Err(HeaderError::Refused("the file is empty".into()));
    }
    if total <= SMALL {
        return whole(name, file, None, 0);
    }
    let mut head = vec![0; index(HEAD)?];
    file.read_at(0, &mut head)?;
    can_open(&head)?;
    let mut tail = vec![0; index(QUICK_EDGE)?];
    file.read_at(total - QUICK_EDGE, &mut tail)?;
    let quick = quick_hash(total, &head, &tail);
    let mut parts = Parts::new(file, &head, tail)?;
    let info = match parts.kind(&head) {
        Kind::Jpeg => parts.jpeg(name)?,
        Kind::Heif => parts.heif(name)?,
        Kind::Psd => parts.psd(name)?,
        Kind::Raw => parts.raw(name)?,
        Kind::Other => None,
    };
    let read = parts.read;
    drop(parts);
    match info {
        Some(info) => {
            let info = ProbeInfo { file_size: total, content_hash: None, quick_hash: Some(quick.clone()), ..info };
            Ok(HeaderProbe { info, quick_hash: quick, read })
        }
        None => whole(name, file, Some(quick), read),
    }
}

/// Read the file whole and describe it, `read` bytes of it having been read already.
fn whole(name: &str, file: &mut dyn ReadAt, quick: Option<String>, read: u64) -> Result<HeaderProbe, HeaderError> {
    let total = file.size();
    let mut bytes = crate::read_file::zeroed(total)?;
    file.read_at(0, &mut bytes)?;
    can_open(&bytes)?;
    // (taken once the bytes are here: a drive that stops answering must not hold what every decode waits for)
    let _permit = crate::memory::work_gate().acquire(bytes.len());
    let quick = quick.unwrap_or_else(|| quick_hash_of(&bytes));
    let info = probe_bytes(name, &bytes).map_err(HeaderError::Refused)?;
    Ok(HeaderProbe { info, quick_hash: quick, read: read.saturating_add(total) })
}

/// Whether this build has the decoder the file that starts with `head` needs.
fn can_open(head: &[u8]) -> Result<(), HeaderError> {
    match lightcraft_codecs::sniff(head) {
        // (what looks like a TIFF is a camera raw or not one: only its reader can say)
        Some(f @ (Format::Heif | Format::Avif | Format::Jxl)) => {
            f.not_decodable().map_or(Ok(()), |why| Err(HeaderError::Unsupported(why.to_string())))
        }
        _ => Ok(()),
    }
}

fn index(at: u64) -> io::Result<usize> {
    usize::try_from(at).map_err(|_| io::Error::new(io::ErrorKind::OutOfMemory, "the file is too large for this machine"))
}

/// `len` zeros that take no memory, and no time, until something is written among them. Smaller buffers can come from memory
/// the C library kept from earlier ones, which it has to clear byte by byte; from this size on they are fresh pages.
fn untouched(len: u64) -> io::Result<Vec<u8>> {
    const FRESH: u64 = 33 << 20;
    let mut bytes = crate::read_file::zeroed(len.max(FRESH))?;
    bytes.truncate(index(len)?);
    Ok(bytes)
}

/// How a file is read in part.
enum Kind {
    Jpeg,
    Heif,
    Psd,
    /// A camera raw, or another TIFF.
    Raw,
    Other,
}

/// A file read in part: a buffer of its full length, zero where nothing was read (those pages are never touched).
struct Parts<'a> {
    file: &'a mut dyn ReadAt,
    bytes: Vec<u8>,
    loaded: Ranges,
    /// The file's end, read for the quick hash. It counts as loaded only once something wants it, so that
    /// [`Parts::metadata`] ends where the headers do.
    tail: Vec<u8>,
    read: u64,
}

impl<'a> Parts<'a> {
    fn new(file: &'a mut dyn ReadAt, head: &[u8], tail: Vec<u8>) -> io::Result<Self> {
        let mut bytes = untouched(file.size())?;
        if let Some(start) = bytes.get_mut(..head.len()) {
            start.copy_from_slice(head);
        }
        let mut loaded = Ranges::new();
        loaded.insert(0, head.len() as u64);
        let read = (head.len() + tail.len()) as u64;
        Ok(Parts { file, bytes, loaded, tail, read })
    }

    fn total(&self) -> u64 {
        self.bytes.len() as u64
    }

    fn kind(&self, head: &[u8]) -> Kind {
        if lightcraft_raw::probe(head).is_some() || is_tiff(head) {
            return Kind::Raw;
        }
        match lightcraft_codecs::sniff(head) {
            Some(Format::Jpeg) => Kind::Jpeg,
            Some(Format::Heif) => Kind::Heif,
            Some(Format::Psd) => Kind::Psd,
            _ => Kind::Other,
        }
    }

    /// Load what of `wanted` isn't loaded, near ranges in one read.
    fn load(&mut self, wanted: &Ranges) -> io::Result<()> {
        let mut joined: Vec<(u64, u64)> = Vec::new();
        for &(a, b) in wanted.minus(&self.loaded).spans() {
            match joined.last_mut() {
                Some(last) if a.saturating_sub(last.1) <= BRIDGE => last.1 = b,
                _ => joined.push((a, b)),
            }
        }
        for (a, b) in joined {
            let into = self.bytes.get_mut(index(a)?..index(b)?).ok_or_else(|| io::Error::from(io::ErrorKind::UnexpectedEof))?;
            let tail_at = self.file.size().saturating_sub(self.tail.len() as u64);
            match a.checked_sub(tail_at).and_then(|from| self.tail.get(usize::try_from(from).ok()?..)).and_then(|t| t.get(..into.len())) {
                Some(known) => into.copy_from_slice(known),
                None => {
                    self.file.read_at(a, into)?;
                    self.read = self.read.saturating_add(b - a);
                }
            }
            self.loaded.insert(a, b);
        }
        Ok(())
    }

    fn load_span(&mut self, a: u64, b: u64) -> io::Result<()> {
        let mut r = Ranges::new();
        r.insert(a, b.min(self.total()));
        self.load(&r)
    }

    /// What the metadata readers are given. They copy a TIFF, and nothing past the last byte loaded says anything in
    /// one: a plan covers every table and value, and [`Parts::checked`] looks.
    fn metadata(&self) -> &[u8] {
        if !is_tiff(&self.bytes) {
            return &self.bytes;
        }
        let end = self.loaded.spans().last().map_or(0, |s| s.1);
        usize::try_from(end).ok().and_then(|end| self.bytes.get(..end)).unwrap_or(&self.bytes)
    }

    /// Whether reading `more` besides what is loaded still beats reading the file whole.
    fn worth(&self, more: u64) -> bool {
        self.loaded.total().saturating_add(more).saturating_mul(100) <= self.total().saturating_mul(MAX_SHARE)
    }

    /// Load what `plan` asks for until it is content. `false`: the file has to be read another way.
    fn follow(&mut self, plan: fn(&[u8], &Ranges) -> HeaderPlan) -> io::Result<bool> {
        for _ in 0..MAX_ROUNDS {
            match plan(&self.bytes, &self.loaded) {
                HeaderPlan::Ready => return Ok(true),
                HeaderPlan::Whole(_) => return Ok(false),
                HeaderPlan::Need(ranges) if self.worth(ranges.total()) => self.load(&ranges)?,
                HeaderPlan::Need(_) => return Ok(false),
            }
        }
        Ok(false)
    }

    /// A raw or a TIFF.
    fn raw(&mut self, name: &str) -> io::Result<Option<ProbeInfo>> {
        if self.follow(header_plan)? {
            let info = describe(name, &self.bytes, self.metadata()).ok();
            if info.as_ref().is_some_and(|i| i.preview_only.is_none()) {
                return Ok(info);
            }
            // a coding nobody can decode yet: described from the picture the camera put in the file
            if self.follow(preview_plan)? {
                return Ok(describe(name, &self.bytes, self.metadata()).ok());
            }
            return Ok(None);
        }
        let Some(holes) = self.tiff_holes() else { return Ok(None) };
        self.checked(name, &holes)
    }

    /// The bulk of the pictures in a TIFF whose tables are loaded. A raw keeps the rows its header reader looks at.
    fn tiff_holes(&self) -> Option<Ranges> {
        let tiff = craft_tiff::Tiff::parse(&self.bytes).ok()?;
        let raw = lightcraft_raw::probe(&self.bytes).is_some();
        let mut holes = Vec::new();
        for ifd in tiff.all_ifds() {
            let Ok(image) = ifd.image() else { continue };
            let chunks = image.chunks(self.total());
            if chunks.iter().fold(0u64, |n, c| n.saturating_add(c.len)) < BULK {
                continue;
            }
            let rows = if raw { u64::from(image.width) * 2 * SAMPLE_ROWS } else { 0 };
            let mut keep = rows.saturating_add(QUICK_EDGE);
            for c in chunks {
                let kept = keep.min(c.len);
                keep -= kept;
                holes.push((c.offset.saturating_add(kept), c.offset.saturating_add(c.len).min(self.total())));
            }
        }
        let mut out = Ranges::new();
        out.extend(holes);
        (!out.is_empty()).then_some(out)
    }

    /// Load everything but `holes` and describe the file twice, with the holes zero and then 0xFF: an answer that
    /// changes (or fails) depends on what was not read.
    fn checked(&mut self, name: &str, holes: &Ranges) -> io::Result<Option<ProbeInfo>> {
        let wanted = holes.gaps(0, self.total());
        if !self.worth(wanted.minus(&self.loaded).total()) {
            return Ok(None);
        }
        self.load(&wanted)?;
        if is_tiff(&self.bytes) && !craft_tiff::Tiff::parse_with_status(self.metadata(), &Default::default()).is_ok_and(|(_, complete)| complete) {
            return Ok(None);
        }
        let left = self.loaded.gaps(0, self.total());
        let Some(zeros) = describe(name, &self.bytes, self.metadata()).ok().filter(|i| i.preview_only.is_none()) else { return Ok(None) };
        let _permit = crate::memory::work_gate().acquire(usize::try_from(left.total()).unwrap_or(usize::MAX));
        for &(a, b) in left.spans() {
            if let Some(hole) = self.bytes.get_mut(index(a)?..index(b)?) {
                hole.fill(0xff);
            }
        }
        let ones = describe(name, &self.bytes, self.metadata());
        Ok(ones.is_ok_and(|ones| format!("{ones:?}") == format!("{zeros:?}")).then_some(zeros))
    }

    /// A JPEG: everything before its first scan, then an end marker for the picture that was not read. The file's own
    /// end must hold one: a file cut short is refused, as when it is read whole.
    fn jpeg(&mut self, name: &str) -> io::Result<Option<ProbeInfo>> {
        let Some(scan) = self.jpeg_scan()? else { return Ok(None) };
        let after = usize::try_from(scan.saturating_sub(self.total().saturating_sub(self.tail.len() as u64))).unwrap_or(usize::MAX);
        if !self.tail.get(after..).is_some_and(|t| t.windows(2).any(|w| w == [0xff, 0xd9])) {
            return Ok(None);
        }
        let Some(header) = self.bytes.get(..index(scan)?) else { return Ok(None) };
        let mut short = header.to_vec();
        short.extend_from_slice(&[0xff, 0xd9]);
        Ok(describe(name, &short, &short).ok())
    }

    /// Where the header of a JPEG's first scan ends, with everything before it loaded.
    fn jpeg_scan(&mut self) -> io::Result<Option<u64>> {
        let mut at = 2u64;
        for _ in 0..MAX_PARTS {
            if at > MAX_JPEG_HEADER || at.saturating_add(4) > self.total() {
                return Ok(None);
            }
            self.load_ahead(at.saturating_add(4))?;
            let Some(&[0xff, marker, a, b]) = self.bytes.get(index(at)?..index(at)? + 4) else { return Ok(None) };
            match marker {
                0xff => at += 1,
                0x01 | 0xd0..=0xd8 => at += 2,
                0xd9 | 0x00 => return Ok(None),
                _ => {
                    let end = at.saturating_add(2).saturating_add(u64::from(u16::from_be_bytes([a, b])));
                    if marker == 0xda {
                        self.load_ahead(end)?;
                        return Ok((end < self.total()).then_some(end));
                    }
                    at = end;
                }
            }
        }
        Ok(None)
    }

    /// Have the file loaded from its start to at least `end`, and somewhat further when that takes a read.
    fn load_ahead(&mut self, end: u64) -> io::Result<()> {
        if self.loaded.contains(0, end.min(self.total())) {
            return Ok(());
        }
        self.load_span(0, end.saturating_add(HEAD))
    }

    /// A PSD: everything but its layers.
    fn psd(&mut self, name: &str) -> io::Result<Option<ProbeInfo>> {
        let large = self.bytes.get(4..6) == Some(&[0, 2]);
        let mut at = 26u64;
        // the colour mode data, then the resources (the metadata); each says how long it is
        for _ in 0..2 {
            self.load_span(at, at.saturating_add(4))?;
            let Some(len) = be(&self.bytes, at, 4) else { return Ok(None) };
            at = at.saturating_add(4).saturating_add(len);
        }
        let width = if large { 8 } else { 4 };
        self.load_span(0, at.saturating_add(width))?;
        let Some(len) = be(&self.bytes, at, width) else { return Ok(None) };
        let start = at.saturating_add(width);
        let Some(end) = start.checked_add(len).filter(|&e| e <= self.total() && len >= BULK) else { return Ok(None) };
        let mut holes = Ranges::new();
        holes.insert(start.saturating_add(QUICK_EDGE), end);
        self.checked(name, &holes)
    }

    /// A HEIF: every box but the one with the coded pictures, and the metadata kept in that.
    fn heif(&mut self, name: &str) -> io::Result<Option<ProbeInfo>> {
        let mut at = 0u64;
        let mut meta = None;
        for _ in 0..MAX_PARTS {
            if at.saturating_add(8) > self.total() {
                break;
            }
            self.load_span(at, at.saturating_add(16))?;
            let Some(b) = isobmff::header(&self.bytes, at, self.total()) else { return Ok(None) };
            if !matches!(&b.kind, b"mdat" | b"free" | b"skip") {
                if b.end - at > MAX_HEIF_PART {
                    return Ok(None);
                }
                self.load_span(at, b.end)?;
            }
            if &b.kind == b"meta" && meta.is_none() {
                meta = Some((b.start, b.end));
            }
            at = b.end;
        }
        let Some((start, end)) = meta else { return Ok(None) };
        let Some(items) = isobmff::uncoded_items(&self.bytes, start, end) else { return Ok(None) };
        let mut wanted = Ranges::new();
        for (a, b) in items {
            if b > self.total() || b.saturating_sub(a) > MAX_HEIF_PART {
                return Ok(None);
            }
            wanted.insert(a, b);
        }
        self.load(&wanted)?;
        let holes = self.loaded.gaps(0, self.total());
        self.checked(name, &holes)
    }
}

fn is_tiff(bytes: &[u8]) -> bool {
    matches!(bytes.get(..4), Some(b"II*\0" | b"MM\0*" | b"II+\0" | b"MM\0+"))
}

/// The big-endian number of `width` bytes at `at`.
fn be(bytes: &[u8], at: u64, width: u64) -> Option<u64> {
    let at = usize::try_from(at).ok()?;
    let bytes = bytes.get(at..at.checked_add(usize::try_from(width).ok()?)?)?;
    (bytes.len() <= 8).then(|| bytes.iter().fold(0u64, |n, &b| (n << 8) | u64::from(b)))
}

/// The little of the ISO base media format needed to find a HEIF's metadata items (ISO/IEC 14496-12, 8.11).
mod isobmff {
    use super::{MAX_PARTS, be};

    pub(super) struct BoxAt {
        pub kind: [u8; 4],
        /// Where its content starts.
        pub start: u64,
        pub end: u64,
    }

    /// The box at `at`, which has to end by `limit`.
    pub(super) fn header(bytes: &[u8], at: u64, limit: u64) -> Option<BoxAt> {
        let size = be(bytes, at, 4)?;
        let kind = be(bytes, at.checked_add(4)?, 4)? as u32;
        let (len, head) = match size {
            0 => (limit.checked_sub(at)?, 8),
            1 => (be(bytes, at.checked_add(8)?, 8)?, 16),
            n => (n, 8),
        };
        let end = at.checked_add(len).filter(|&e| len >= head && e <= limit)?;
        Some(BoxAt { kind: kind.to_be_bytes(), start: at + head, end })
    }

    /// The first box of `kind` in `[at, end)`.
    fn find(bytes: &[u8], mut at: u64, end: u64, kind: &[u8; 4]) -> Option<BoxAt> {
        for _ in 0..MAX_PARTS {
            let b = header(bytes, at, end)?;
            if &b.kind == kind {
                return Some(b);
            }
            at = b.end;
        }
        None
    }

    /// Where in the file the items that are no coded picture lie (Exif, XMP, a grid's layout), from the `meta` box whose
    /// content is `[start, end)`. `None` when its tables can't be read.
    pub(super) fn uncoded_items(bytes: &[u8], start: u64, end: u64) -> Option<Vec<(u64, u64)>> {
        let start = start.checked_add(4)?; // version and flags
        let coded = coded_items(bytes, &find(bytes, start, end, b"iinf")?)?;
        let mut r = Reader { bytes, at: find(bytes, start, end, b"iloc")?.start };
        let version = r.take(4)? >> 24;
        let sizes = r.take(2)?;
        let (offset_size, length_size, base_size) = (sizes >> 12 & 15, sizes >> 8 & 15, sizes >> 4 & 15);
        let index_size = if version == 1 || version == 2 { sizes & 15 } else { 0 };
        let id_size = if version < 2 { 2 } else { 4 };
        let count = r.take(id_size)?;
        let mut out = Vec::new();
        for _ in 0..count {
            let id = r.take(id_size)?;
            let construction = if version == 1 || version == 2 { r.take(2)? & 15 } else { 0 };
            let elsewhere = r.take(2)? != 0;
            let base = r.take(base_size)?;
            for _ in 0..r.take(2)? {
                r.take(index_size)?;
                let (offset, len) = (r.take(offset_size)?, r.take(length_size)?);
                if construction != 0 || elsewhere || coded.contains(&id) {
                    continue;
                }
                let at = base.checked_add(offset)?;
                // (a length of 0 is "to the end of the file": not worth reading in part)
                out.push((at, at.checked_add(Some(len).filter(|&l| l > 0)?)?));
                if out.len() > MAX_PARTS {
                    return None;
                }
            }
        }
        Some(out)
    }

    /// The ids of the coded pictures the item list names.
    fn coded_items(bytes: &[u8], iinf: &BoxAt) -> Option<std::collections::HashSet<u64>> {
        let mut r = Reader { bytes, at: iinf.start };
        let version = r.take(4)? >> 24;
        let count = r.take(if version == 0 { 2 } else { 4 })?;
        let mut out = std::collections::HashSet::new();
        let mut at = r.at;
        for _ in 0..count {
            let b = header(bytes, at, iinf.end)?;
            at = b.end;
            let mut e = Reader { bytes, at: b.start };
            let version = e.take(4)? >> 24;
            if version < 2 {
                return None;
            }
            let id = e.take(if version == 2 { 2 } else { 4 })?;
            e.take(2)?;
            let kind = (e.take(4)? as u32).to_be_bytes();
            if matches!(&kind, b"hvc1" | b"hev1" | b"lhv1" | b"hvt1" | b"av01" | b"avc1" | b"jpeg") {
                out.insert(id);
            }
        }
        Some(out)
    }

    struct Reader<'a> {
        bytes: &'a [u8],
        at: u64,
    }

    impl Reader<'_> {
        fn take(&mut self, width: u64) -> Option<u64> {
            let v = be(self.bytes, self.at, width)?;
            self.at = self.at.checked_add(width)?;
            Some(v)
        }
    }
}

#[cfg(test)]
#[path = "header_tests.rs"]
mod tests;
