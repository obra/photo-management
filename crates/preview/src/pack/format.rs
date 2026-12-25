//! The bytes on disk. All numbers are little-endian.
//!
//! - A **pack** (`thumb-v0001-00000007.lcpack`: kind, version of what made the pictures, number) is a 32-byte header and
//!   then records, one after another: 56 bytes that say what follows and carry their own checksum, then the picture's bytes.
//!   A record without a picture says that a key was removed.
//! - The **index** (`index-00000003.lcidx`) is a header and then frames of rows, each frame with a checksum: first a whole
//!   picture of the index, closed by an "end" frame, then what changed since. It only saves reading the packs.

use super::table::Held;
use super::{Class, Kind};
use crate::Hasher128;

/// Format of both kinds of file (Teststrip numbers its formats from 1001).
pub(super) const FORMAT: u16 = 1001;

pub(super) const PACK_HEADER: usize = 32;
const PACK_MAGIC: [u8; 8] = *b"lcpack\r\n";

/// Bytes in front of every picture in a pack.
pub(super) const RECORD: usize = 56;
pub(super) const RECORD_MAGIC: [u8; 4] = [0xF5, b'P', b'i', b'c'];

pub(super) const INDEX_HEADER: usize = 32;
const INDEX_MAGIC: [u8; 8] = *b"lcpidx\r\n";
pub(super) const FRAME_HEADER: usize = 40;
const FRAME_MAGIC: [u8; 4] = [0xF6, b'R', b'o', b'w'];
pub(super) const ROW: usize = 36;
pub(super) const PACK_ROW: usize = 16;

pub(super) fn checksum(bytes: &[u8]) -> u64 {
    Hasher128::new().update(bytes).finish().0 as u64
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    b.get(at..at + 2).and_then(|s| s.try_into().ok()).map_or(0, u16::from_le_bytes)
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4).and_then(|s| s.try_into().ok()).map_or(0, u32::from_le_bytes)
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    b.get(at..at + 8).and_then(|s| s.try_into().ok()).map_or(0, u64::from_le_bytes)
}

fn u128_at(b: &[u8], at: usize) -> u128 {
    b.get(at..at + 16).and_then(|s| s.try_into().ok()).map_or(0, u128::from_le_bytes)
}

/// `head` when it starts with `magic` and its last 8 bytes are the checksum of the rest.
fn sealed<'a>(bytes: &'a [u8], len: usize, magic: &[u8]) -> Option<&'a [u8]> {
    let head = bytes.get(..len)?;
    let (body, _) = head.split_at_checked(len - 8)?;
    (head.starts_with(magic) && checksum(body) == u64_at(head, len - 8)).then_some(head)
}

fn seal(mut head: Vec<u8>, len: usize) -> Vec<u8> {
    head.resize(len - 8, 0);
    let sum = checksum(&head);
    head.extend_from_slice(&sum.to_le_bytes());
    head
}

/// What a pack's file name says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct PackName {
    pub seq: u32,
    pub kind: Kind,
    pub version: u16,
}

impl PackName {
    pub fn file_name(self) -> String {
        format!("{}-v{:04x}-{:08x}.lcpack", self.kind.name(), self.version, self.seq)
    }

    pub fn parse(name: &str) -> Option<PackName> {
        let (kind, rest) = Kind::ALL.iter().find_map(|k| Some((*k, name.strip_prefix(k.name())?.strip_prefix("-v")?)))?;
        let (version, seq) = rest.strip_suffix(".lcpack")?.split_once('-')?;
        let pack = PackName { seq: u32::from_str_radix(seq, 16).ok()?, kind, version: u16::from_str_radix(version, 16).ok()? };
        // (one spelling per pack: nothing else in the folder is taken for one)
        (pack.file_name() == name).then_some(pack)
    }

    pub fn header(self) -> Vec<u8> {
        let mut h = PACK_MAGIC.to_vec();
        h.extend_from_slice(&FORMAT.to_le_bytes());
        h.extend_from_slice(&[self.kind.index() as u8, 0]);
        h.extend_from_slice(&self.version.to_le_bytes());
        h.extend_from_slice(&[0, 0]);
        h.extend_from_slice(&self.seq.to_le_bytes());
        seal(h, PACK_HEADER)
    }
}

/// The format a pack was written in, when its header can be read.
pub(super) fn pack_format(header: &[u8]) -> Option<u16> {
    sealed(header, PACK_HEADER, &PACK_MAGIC).map(|h| u16_at(h, 8))
}

pub(super) fn index_name(number: u32) -> String {
    format!("index-{number:08x}.lcidx")
}

pub(super) fn parse_index_name(name: &str) -> Option<u32> {
    let number = u32::from_str_radix(name.strip_prefix("index-")?.strip_suffix(".lcidx")?, 16).ok()?;
    (index_name(number) == name).then_some(number)
}

/// What stands in front of a picture in a pack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Record {
    /// This key was removed: no picture follows, and every record of the key with a lower stamp is dead.
    pub removed: bool,
    pub class: Class,
    pub key: u128,
    /// Counts up over the store's life and stays with a record when it is moved: the highest stamp of a key wins.
    pub stamp: u64,
    pub len: u32,
    pub width: u16,
    pub height: u16,
    pub sum: u64,
}

impl Record {
    pub fn encode(&self, out: &mut Vec<u8>) {
        let start = out.len();
        out.extend_from_slice(&RECORD_MAGIC);
        out.extend_from_slice(&[u8::from(self.removed), self.class as u8, 0, 0]);
        out.extend_from_slice(&self.key.to_le_bytes());
        out.extend_from_slice(&self.stamp.to_le_bytes());
        out.extend_from_slice(&self.len.to_le_bytes());
        out.extend_from_slice(&self.width.to_le_bytes());
        out.extend_from_slice(&self.height.to_le_bytes());
        out.extend_from_slice(&self.sum.to_le_bytes());
        let sum = checksum(out.get(start..).unwrap_or_default());
        out.extend_from_slice(&sum.to_le_bytes());
    }

    pub fn decode(bytes: &[u8]) -> Option<Record> {
        let h = sealed(bytes, RECORD, &RECORD_MAGIC)?;
        Some(Record {
            removed: h[4] != 0,
            class: Class::from_bits(h[5]),
            key: u128_at(h, 8),
            stamp: u64_at(h, 24),
            len: u32_at(h, 32),
            width: u16_at(h, 36),
            height: u16_at(h, 38),
            sum: u64_at(h, 40),
        })
    }

    /// Bytes in the pack, picture included.
    pub fn size(&self) -> u64 {
        RECORD as u64 + u64::from(self.len)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum What {
    /// The key is at this place now, wherever it was before.
    Put,
    /// The key is gone, if it still was at this place.
    Drop,
    /// The key has this class, if it still is at this place.
    Class,
}

/// One line of the index.
#[derive(Clone, Copy, Debug)]
pub(super) struct Row {
    pub what: What,
    pub kind: Kind,
    /// The pack's number (`held.slot` only means something in this process).
    pub seq: u32,
    pub key: u128,
    pub held: Held,
}

impl Row {
    pub fn encode(&self, out: &mut Vec<u8>) {
        let mut r = [0u8; ROW];
        r[..16].copy_from_slice(&self.key.to_le_bytes());
        r[16..20].copy_from_slice(&self.seq.to_le_bytes());
        r[20..24].copy_from_slice(&self.held.offset.to_le_bytes());
        r[24..28].copy_from_slice(&self.held.len.to_le_bytes());
        r[28..30].copy_from_slice(&self.held.width.to_le_bytes());
        r[30..32].copy_from_slice(&self.held.height.to_le_bytes());
        r[32..34].copy_from_slice(&self.held.used.to_le_bytes());
        r[34] = self.what as u8;
        r[35] = (self.kind.index() as u8) << 4 | self.held.class as u8;
        out.extend_from_slice(&r);
    }

    /// The key of an encoded row.
    pub fn key(r: &[u8; ROW]) -> u128 {
        u128_at(r, 0)
    }

    pub fn kind(r: &[u8; ROW]) -> Kind {
        if r[35] >> 4 == 0 { Kind::Thumb } else { Kind::Cull }
    }

    /// (`held.slot` is 0: the caller finds it from `seq`.)
    pub fn decode(r: &[u8; ROW]) -> Row {
        let what = match r[34] {
            0 => What::Put,
            1 => What::Drop,
            _ => What::Class,
        };
        let held = Held {
            offset: u32::from_le_bytes([r[20], r[21], r[22], r[23]]),
            len: u32::from_le_bytes([r[24], r[25], r[26], r[27]]),
            width: u16::from_le_bytes([r[28], r[29]]),
            height: u16::from_le_bytes([r[30], r[31]]),
            slot: 0,
            used: u16::from_le_bytes([r[32], r[33]]),
            class: Class::from_bits(r[35]),
        };
        Row { what, kind: Row::kind(r), seq: u32::from_le_bytes([r[16], r[17], r[18], r[19]]), key: Row::key(r), held }
    }
}

/// How far the index knows a pack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PackRow {
    pub seq: u32,
    /// The rows so far tell everything about the pack's first `covered` bytes.
    pub covered: u32,
    /// Bytes of "this key was removed" records among them.
    pub tombs: u32,
}

impl PackRow {
    fn encode(&self, out: &mut Vec<u8>) {
        for v in [self.seq, self.covered, self.tombs, 0] {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }

    fn decode(r: &[u8; PACK_ROW]) -> PackRow {
        PackRow { seq: u32_at(r, 0), covered: u32_at(r, 4), tombs: u32_at(r, 8) }
    }
}

pub(super) fn index_header(number: u32, day: u16) -> Vec<u8> {
    let mut h = INDEX_MAGIC.to_vec();
    h.extend_from_slice(&FORMAT.to_le_bytes());
    h.extend_from_slice(&day.to_le_bytes());
    h.extend_from_slice(&number.to_le_bytes());
    seal(h, INDEX_HEADER)
}

/// (format, day it was written) of an index file.
pub(super) fn parse_index_header(bytes: &[u8]) -> Option<(u16, u16)> {
    sealed(bytes, INDEX_HEADER, &INDEX_MAGIC).map(|h| (u16_at(h, 8), u16_at(h, 10)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Part {
    /// A piece of the whole index.
    Whole,
    /// The whole index has been told.
    End,
    /// What changed since.
    Change,
}

/// The next numbers to be given out: neither a pack's nor a record's is ever used twice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Next {
    pub seq: u32,
    pub stamp: u64,
}

/// Where a frame's checksum is.
const FRAME_SUM: std::ops::Range<usize> = 32..40;

/// Append a frame to `out`. `rows` are encoded [`Row`]s.
pub(super) fn frame(out: &mut Vec<u8>, part: Part, next: Next, rows: &[u8], packs: &[PackRow]) {
    let start = out.len();
    out.extend_from_slice(&FRAME_MAGIC);
    out.extend_from_slice(&[part as u8, 0, 0, 0]);
    out.extend_from_slice(&((rows.len() / ROW) as u32).to_le_bytes());
    out.extend_from_slice(&(packs.len() as u32).to_le_bytes());
    out.extend_from_slice(&next.stamp.to_le_bytes());
    out.extend_from_slice(&next.seq.to_le_bytes());
    out.extend_from_slice(&[0; 4 + FRAME_SUM.end - FRAME_SUM.start]);
    out.extend_from_slice(rows);
    for p in packs {
        p.encode(out);
    }
    let sum = frame_sum(out.get(start..).unwrap_or_default());
    if let Some(at) = out.get_mut(start + FRAME_SUM.start..start + FRAME_SUM.end) {
        at.copy_from_slice(&sum.to_le_bytes());
    }
}

/// The checksum of a whole frame, all but the bytes it is kept in.
fn frame_sum(frame: &[u8]) -> u64 {
    let mut h = Hasher128::new();
    h.update(frame.get(..FRAME_SUM.start).unwrap_or_default()).update(frame.get(FRAME_SUM.end..).unwrap_or_default());
    h.finish().0 as u64
}

/// A frame as it lies in an index file, not yet checked.
#[derive(Clone, Copy)]
pub(super) struct Frame<'a> {
    pub part: Part,
    pub next: Next,
    bytes: &'a [u8],
    rows: usize,
}

impl<'a> Frame<'a> {
    /// The frame `bytes` start with, when it looks like one and is all there.
    pub fn read(bytes: &'a [u8]) -> Option<Frame<'a>> {
        let head = bytes.get(..FRAME_HEADER).filter(|h| h.starts_with(&FRAME_MAGIC))?;
        let part = match head[4] {
            0 => Part::Whole,
            1 => Part::End,
            2 => Part::Change,
            _ => return None,
        };
        let (rows, packs) = (u32_at(head, 8) as usize, u32_at(head, 12) as usize);
        let len = rows.checked_mul(ROW)?.checked_add(packs.checked_mul(PACK_ROW)?)?.checked_add(FRAME_HEADER)?;
        let next = Next { stamp: u64_at(head, 16), seq: u32_at(head, 24) };
        Some(Frame { part, next, bytes: bytes.get(..len)?, rows })
    }

    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    pub fn is_whole(&self) -> bool {
        frame_sum(self.bytes) == u64_at(self.bytes, FRAME_SUM.start)
    }

    fn body(&self) -> (&'a [u8], &'a [u8]) {
        self.bytes.get(FRAME_HEADER..).and_then(|b| b.split_at_checked(self.rows * ROW)).unwrap_or_default()
    }

    pub fn rows(&self) -> &'a [[u8; ROW]] {
        self.body().0.as_chunks().0
    }

    pub fn packs(&self) -> impl Iterator<Item = PackRow> + use<'a> {
        self.body().1.as_chunks().0.iter().map(PackRow::decode)
    }
}
