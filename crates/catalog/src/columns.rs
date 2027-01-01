//! The facts filters, sorts and counts read of every photo, each in a column of its own.
//!
//! A [`Photo`] is a few kilobytes spread over a dozen allocations, so a question put to a million of them is a million
//! walks through memory, however simple the question. Here each fact is an array over all photos (what a filter asks
//! most is one number a photo, texts that repeat are numbered once), and a question reads only the arrays it needs.
//!
//! A photo has a **row**: its place in the order of ids, kept for as long as these columns are. A photo that goes leaves
//! its row empty, and one that comes back (an undo) takes it again; new photos have the highest ids, so their rows go
//! at the end. Rows are in chunks of [`ROWS`], shared between copies: a copy of the catalog (a worker's) costs a
//! pointer a chunk, and an edit after that copies the one chunk it is in.
//!
//! Nothing here is saved, and nothing else is known here than in the photos: the columns are made from them when first
//! asked for, and [`crate::Catalog::apply`] brings the row of every photo an op touches up to date. Where a fact doesn't
//! fit its column (a capture time that is no time, a name with a NUL in it) the row says so ([`tag`]) and the photo
//! itself is asked.

mod count;
pub(crate) mod facts;
pub(crate) mod order;
pub(crate) mod sift;
#[cfg(test)]
pub(crate) mod tests;

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

pub(crate) use count::in_library;
pub use count::{GearCounts, LibraryCounts};
use facts::Facts;

use crate::pairs::{Folders, Pairs};
use crate::{Catalog, ColorLabel, Flag, MediaKind, Photo, PhotoId, Source, StackId};

/// Rows in a chunk. A multiple of 64: a chunk's rows are whole words of a [`Rows`].
pub(crate) const ROWS: usize = 4096;
/// Words of a [`Rows`] for one chunk.
pub(crate) const WORDS: usize = ROWS / 64;
/// The stack of a photo in none.
pub(crate) const NO_STACK: StackId = StackId(u64::MAX);
/// Separates the texts kept as one. A text that holds one itself is told apart by [`tag::ODD_TEXT`].
const SEP: char = '\0';

/// What a row's tags say of its photo.
pub(crate) mod tag {
    /// The rating, as it is.
    pub(crate) const RATING: u32 = 0xFF;
    pub(crate) const PICK: u32 = 1 << 8;
    pub(crate) const REJECT: u32 = 1 << 9;
    pub(crate) const FLAG: u32 = PICK | REJECT;
    /// The label, counted from 1; 0 for none.
    pub(crate) const LABEL_AT: u32 = 10;
    pub(crate) const LABEL: u32 = 0b111 << LABEL_AT;
    pub(crate) const RAW: u32 = 1 << 13;
    pub(crate) const VIDEO: u32 = 1 << 14;
    pub(crate) const KIND: u32 = RAW | VIDEO;
    pub(crate) const DELETED: u32 = 1 << 15;
    pub(crate) const LOCAL: u32 = 1 << 16;
    pub(crate) const COPY: u32 = 1 << 17;
    /// Has a named face.
    pub(crate) const PEOPLE: u32 = 1 << 18;
    /// The row has a photo. The others are left over from photos that went.
    pub(crate) const LIVE: u32 = 1 << 19;
    /// The capture time is not written as one is, so the photo has to be asked what matches it.
    pub(crate) const ODD_CAPTURED: u32 = 1 << 20;
    /// The import time is not `YYYY-MM-DDTHH:MM:SS` or the start of it.
    pub(crate) const ODD_IMPORTED: u32 = 1 << 21;
    /// The file name is one [`super::NameKey`] can't hold in order.
    pub(crate) const ODD_NAME: u32 = 1 << 22;
    /// The file name goes on past its [`super::NameKey`].
    pub(crate) const LONG_NAME: u32 = 1 << 23;
    /// A text of the photo has a NUL in it.
    pub(crate) const ODD_TEXT: u32 = 1 << 24;
    /// The photo has a file (it is no demo scene), whose folder is in the folder column.
    pub(crate) const FILE: u32 = 1 << 25;
    /// The file's path doesn't end in a plain name, so its folder doesn't say what it is in.
    pub(crate) const ODD_PATH: u32 = 1 << 26;
    /// The file is a JPEG or a HEIF, as cameras write them beside a raw.
    pub(crate) const PICTURE: u32 = 1 << 27;
    /// The photo is one of a pair ([`crate::pairs`]): the raw, or, with [`COMPANION`], what goes with it.
    pub(crate) const PAIRED: u32 = 1 << 28;
    /// The photo goes with a raw and isn't shown or counted.
    pub(crate) const COMPANION: u32 = 1 << 29;
    pub(crate) const PAIR: u32 = PAIRED | COMPANION;
}

/// A capture or import time as a number that sorts as the time does: year, month, day, hour, minute, second and the
/// fraction of it, from the highest bits down. A part that isn't there counts as before every value it could have, so
/// `2016-05` comes before `2016-05-01`. 0: no time. 1: something that is no time.
pub(crate) type TimeKey = u64;

pub(crate) const YEAR_AT: u32 = 50;
pub(crate) const MONTH_AT: u32 = 46;
pub(crate) const DAY_AT: u32 = 41;
pub(crate) const HOUR_AT: u32 = 36;
pub(crate) const MINUTE_AT: u32 = 30;
pub(crate) const SECOND_AT: u32 = 24;
/// The day of a [`TimeKey`] and what is above it.
pub(crate) const fn day_of(key: TimeKey) -> u64 {
    key >> DAY_AT
}

/// The [`TimeKey`] of an ISO 8601 local time, read as far as it is one. The zone is not read: a photo sorts by the time
/// its camera showed.
pub(crate) fn time_key(s: Option<&str>) -> TimeKey {
    let Some(b) = s.map(|s| s.trim_ascii().as_bytes()) else { return 0 };
    let digits = |from: usize, n: usize| -> Option<u64> {
        b.get(from..from + n)?.iter().try_fold(0u64, |v, c| c.is_ascii_digit().then(|| v * 10 + u64::from(c - b'0')))
    };
    let Some(year) = digits(0, 4) else { return 1 };
    let mut key = year << YEAR_AT;
    // (where the digits are, the first and last value, where the value goes in the key and what is added to tell the
    // first one from a part that isn't there)
    let parts = [(5, 1, 12, MONTH_AT, 0), (8, 1, 31, DAY_AT, 0), (11, 0, 23, HOUR_AT, 1), (14, 0, 59, MINUTE_AT, 1), (17, 0, 59, SECOND_AT, 1)];
    for (at, first, last, shift, added) in parts {
        match digits(at, 2) {
            Some(v) if (first..=last).contains(&v) => key |= (v + added) << shift,
            _ => return key.max(1),
        }
    }
    if matches!(b.get(19), Some(b'.' | b',')) {
        // to the tenth of a microsecond: what the bits left hold
        let mut unit = 1_000_000;
        for c in b.iter().skip(20).take_while(|c| c.is_ascii_digit()).take(7) {
            key += u64::from(c - b'0') * unit;
            unit /= 10;
        }
    }
    key
}

/// How much of `s` is the start of a time as we write it, `YYYY-MM-DDTHH:MM:SS`, up to the end of one of its parts and of
/// at most the seconds; `None` when it is written otherwise. Two texts of which this is so sort as their
/// [`time_key`]s do, as far as the seconds.
pub(crate) fn plain_time(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    let n = b.len().min(19);
    let shaped = b.iter().zip(b"0000-00-00T00:00:00").all(|(c, like)| if *like == b'0' { c.is_ascii_digit() } else { c == like });
    if !shaped || !matches!(n, 4 | 7 | 10 | 13 | 16 | 19) {
        return None;
    }
    // (the key stops before a part no time has: all of them are there when the last one is)
    let (at, above) = match n {
        // (the year 0 has no key of its own)
        4 => return (time_key(Some(s)) > 1).then_some(n),
        7 => (MONTH_AT, YEAR_AT),
        10 => (DAY_AT, MONTH_AT),
        13 => (HOUR_AT, DAY_AT),
        16 => (MINUTE_AT, HOUR_AT),
        _ => (SECOND_AT, MINUTE_AT),
    };
    ((time_key(Some(s)) & ((1 << above) - 1)) >> at != 0).then_some(n)
}

/// Whether `key` says the day.
pub(crate) const fn has_day(key: TimeKey) -> bool {
    key >> DAY_AT & 0x1F != 0
}

/// The day of `key` as the times say it, `YYYY-MM-DD`; `None` when the time doesn't say the day.
pub(crate) fn day_text(key: TimeKey) -> Option<String> {
    has_day(key).then(|| format!("{:04}-{:02}-{:02}", key >> YEAR_AT, key >> MONTH_AT & 0xF, key >> DAY_AT & 0x1F))
}

/// Whether `key` says the hour and not the minute.
pub(crate) const fn stops_at_the_hour(key: TimeKey) -> bool {
    key >> HOUR_AT & 0x1F != 0 && key >> MINUTE_AT & 0x3F == 0
}

/// The first and last [`TimeKey`] of the times that start with `s`, when `s` is the start of a time as we write it
/// ([`plain_time`]) and nothing more.
pub(crate) fn time_range(s: &str) -> Option<(TimeKey, TimeKey)> {
    let n = plain_time(s).filter(|n| *n == s.len())?;
    let below = match n {
        4 => YEAR_AT,
        7 => MONTH_AT,
        10 => DAY_AT,
        13 => HOUR_AT,
        16 => MINUTE_AT,
        _ => SECOND_AT,
    };
    let first = time_key(Some(s));
    Some((first, first | ((1 << below) - 1)))
}

/// The start of a file name as a number that sorts as [`crate::query::cmp_name`] sorts the names: letters in lower case,
/// a run of digits as its length and then its digits, two to a byte. Names that agree but for leading zeros are told
/// apart after the end of the name, the last thing that counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NameKey {
    pub(crate) key: u128,
    /// The name goes on past the key: names with this key may still differ.
    pub(crate) long: bool,
    /// The name can't be put in order this way (a NUL in it, a number of hundreds of digits).
    pub(crate) odd: bool,
}

impl NameKey {
    pub(crate) fn of(name: &str) -> NameKey {
        if name.is_ascii() {
            NameKey::from_lowered(name.bytes().map(|b| char::from(b.to_ascii_lowercase())))
        } else {
            NameKey::from_lowered(name.chars().flat_map(char::to_lowercase))
        }
    }

    fn from_lowered(chars: impl Iterator<Item = char>) -> NameKey {
        let mut out = KeyBytes { bytes: [0; 16], len: 0, long: false };
        let mut odd = false;
        let mut chars = chars.peekable();
        // the leading zeros of each number
        let (mut zeros, mut numbers) = ([0u8; 16], 0usize);
        while let Some(c) = chars.next() {
            if !c.is_ascii_digit() {
                odd |= c == SEP;
                out.push_char(c);
                continue;
            }
            let (mut c, mut leading) = (Some(c), 0u8);
            while c == Some('0') {
                odd |= leading == u8::MAX;
                leading = leading.saturating_add(1);
                c = chars.next_if(char::is_ascii_digit);
            }
            if let Some(z) = zeros.get_mut(numbers) {
                *z = leading;
            }
            numbers += 1;
            // (a digit's own byte first, so that a number stands among other characters where its digits do)
            out.push(b'0');
            let len_at = out.len;
            out.push(1);
            let (mut digits, mut half) = (0usize, None);
            while let Some(d) = c {
                let nibble = d as u8 - b'0';
                half = match half {
                    None => Some(nibble << 4),
                    Some(high) => {
                        out.push(high | nibble);
                        None
                    }
                };
                digits += 1;
                c = chars.next_if(char::is_ascii_digit);
            }
            if let Some(high) = half {
                out.push(high);
            }
            match u8::try_from(digits + 1) {
                Ok(n) => out.set(len_at, n),
                Err(_) => odd = true,
            }
        }
        if zeros.iter().any(|z| *z > 0) {
            out.push(0);
            zeros.iter().take(numbers).for_each(|z| out.push(*z));
        }
        // (past sixteen numbers the zeros aren't kept, but such a name is longer than the key)
        NameKey { key: u128::from_be_bytes(out.bytes), long: out.long, odd }
    }
}

struct KeyBytes {
    bytes: [u8; 16],
    len: usize,
    long: bool,
}

impl KeyBytes {
    fn push(&mut self, b: u8) {
        match self.bytes.get_mut(self.len) {
            Some(at) => {
                *at = b;
                self.len += 1;
            }
            None => self.long = true,
        }
    }

    fn push_char(&mut self, c: char) {
        c.encode_utf8(&mut [0; 4]).bytes().for_each(|b| self.push(b));
    }

    fn set(&mut self, at: usize, b: u8) {
        if let Some(to) = self.bytes.get_mut(at) {
            *to = b;
        }
    }
}

/// Texts that repeat from photo to photo, each numbered once. One no photo has any more keeps its number.
#[derive(Clone, Default)]
pub(crate) struct Pool {
    texts: Vec<Arc<str>>,
    numbers: HashMap<Arc<str>, u32>,
}

impl Pool {
    pub(crate) fn len(&self) -> usize {
        self.texts.len()
    }

    pub(crate) fn get(&self, number: u32) -> &str {
        self.texts.get(number as usize).map_or("", |t| t)
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = &str> {
        self.texts.iter().map(|t| &**t)
    }
}

/// `text`'s number in `pool`, a new one when it has none. `near`: the number the photo before had, which most have too.
fn number(pool: &mut Arc<Pool>, text: &str, near: u32) -> u32 {
    if pool.texts.get(near as usize).is_some_and(|t| **t == *text) {
        return near;
    }
    if let Some(n) = pool.numbers.get(text) {
        return *n;
    }
    let text: Arc<str> = text.into();
    let pool = Arc::make_mut(pool);
    let n = u32::try_from(pool.texts.len()).unwrap_or(u32::MAX);
    pool.texts.push(text.clone());
    pool.numbers.insert(text, n);
    n
}

/// The repeated texts of the photos.
#[derive(Clone, Default)]
pub(crate) struct Pools {
    /// Camera, lens, film stock, film camera, film lens and format, each followed by [`SEP`].
    pub(crate) gear: Arc<Pool>,
    /// The folder a file is in, with the separator that ends it, as the photo's path spells it.
    pub(crate) folder: Arc<Pool>,
    /// All keywords of a photo, each followed by [`SEP`].
    pub(crate) keywords: Arc<Pool>,
    /// Which camera took it ([`facts::body`]).
    pub(crate) body: Arc<Pool>,
    /// City, state, country and location, each followed by [`SEP`].
    pub(crate) place: Arc<Pool>,
}

/// The parts of a [`Pools::gear`] or [`Pools::keywords`] text.
pub(crate) fn parts(text: &str) -> impl Iterator<Item = &str> {
    text.split_terminator(SEP)
}

/// What the columns have of one photo, but its stack, its pair and its own text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Row {
    pub(crate) id: PhotoId,
    pub(crate) tags: u32,
    pub(crate) captured: TimeKey,
    imported: TimeKey,
    name: u128,
    pub(crate) folder: u32,
    pub(crate) gear: u32,
    keywords: u32,
    pub(crate) body: u32,
    place: u32,
    pub(crate) facts: Facts,
    /// None: ordinary in-place evidence; Some(0): unproven transfer; otherwise reciprocal peer.
    pub(crate) transfer_peer: Option<PhotoId>,
}

impl Row {
    fn empty(id: PhotoId) -> Row {
        Row {
            id,
            tags: 0,
            captured: 0,
            imported: 0,
            name: 0,
            folder: 0,
            gear: 0,
            keywords: 0,
            body: 0,
            place: 0,
            facts: Facts::NONE,
            transfer_peer: None,
        }
    }
}

/// The numbers of the repeated texts the last photo had, which the next one mostly has too.
#[derive(Clone, Copy, Default)]
struct Near {
    gear: u32,
    keywords: u32,
    folder: u32,
    body: u32,
    place: u32,
}

impl From<Row> for Near {
    fn from(r: Row) -> Near {
        Near { gear: r.gear, keywords: r.keywords, folder: r.folder, body: r.body, place: r.place }
    }
}

/// [`ROWS`] rows, fewer in the last chunk.
#[derive(Clone, Default)]
pub(crate) struct Chunk {
    pub(crate) ids: Vec<PhotoId>,
    pub(crate) tags: Vec<u32>,
    pub(crate) captured: Vec<TimeKey>,
    pub(crate) imported: Vec<TimeKey>,
    pub(crate) name: Vec<u128>,
    pub(crate) folder: Vec<u32>,
    pub(crate) gear: Vec<u32>,
    pub(crate) keywords: Vec<u32>,
    pub(crate) body: Vec<u32>,
    pub(crate) place: Vec<u32>,
    /// What says how a photo was taken, in columns of numbers.
    pub(crate) facts: facts::Columns,
    pub(crate) stack: Vec<StackId>,
    /// The row of the photo it is paired with ([`tag::PAIRED`]): of a raw, the first of its companions.
    pub(crate) partner: Vec<u32>,
    pub(crate) transfer_peer: Vec<Option<PhotoId>>,
    /// The texts a search looks through that are a photo's own, in lower case, one photo after the other: file name,
    /// title, caption, location and the people's names, with a [`SEP`] between them and one after the last.
    pub(crate) text: String,
    /// Where each photo's text ends.
    pub(crate) ends: Vec<u32>,
}

impl Chunk {
    pub(crate) fn len(&self) -> usize {
        self.ids.len()
    }

    pub(crate) fn row(&self, i: usize) -> Option<Row> {
        Some(Row {
            id: *self.ids.get(i)?,
            tags: *self.tags.get(i)?,
            captured: *self.captured.get(i)?,
            imported: *self.imported.get(i)?,
            name: *self.name.get(i)?,
            folder: *self.folder.get(i)?,
            gear: *self.gear.get(i)?,
            keywords: *self.keywords.get(i)?,
            body: *self.body.get(i)?,
            place: *self.place.get(i)?,
            facts: self.facts.at(i)?,
            transfer_peer: *self.transfer_peer.get(i)?,
        })
    }

    fn set(&mut self, i: usize, row: Row) {
        put(&mut self.ids, i, row.id);
        put(&mut self.tags, i, row.tags);
        put(&mut self.captured, i, row.captured);
        put(&mut self.imported, i, row.imported);
        put(&mut self.name, i, row.name);
        put(&mut self.folder, i, row.folder);
        put(&mut self.gear, i, row.gear);
        put(&mut self.keywords, i, row.keywords);
        put(&mut self.body, i, row.body);
        put(&mut self.place, i, row.place);
        self.facts.set(i, row.facts);
        put(&mut self.transfer_peer, i, row.transfer_peer);
    }

    /// Row `i` has these [`tag::PAIR`] tags, and the photo in row `partner` with it.
    pub(crate) fn set_pair(&mut self, i: usize, tags: u32, partner: u32) {
        put(&mut self.partner, i, partner);
        if let Some(t) = self.tags.get_mut(i) {
            *t = *t & !tag::PAIR | tags;
        }
    }

    /// Add a row whose text is what was pushed to `text` since the last one.
    fn push(&mut self, row: Row) {
        self.ids.push(row.id);
        self.tags.push(row.tags);
        self.captured.push(row.captured);
        self.imported.push(row.imported);
        self.name.push(row.name);
        self.folder.push(row.folder);
        self.gear.push(row.gear);
        self.keywords.push(row.keywords);
        self.body.push(row.body);
        self.place.push(row.place);
        self.facts.push(row.facts);
        self.transfer_peer.push(row.transfer_peer);
        self.stack.push(NO_STACK);
        self.partner.push(0);
        self.ends.push(u32::try_from(self.text.len()).unwrap_or(u32::MAX));
    }

    fn text_range(&self, i: usize) -> std::ops::Range<usize> {
        let at = |i: usize| self.ends.get(i).map_or(self.text.len(), |e| *e as usize);
        (if i == 0 { 0 } else { at(i - 1) })..at(i)
    }

    pub(crate) fn text_of(&self, i: usize) -> &str {
        self.text.get(self.text_range(i)).unwrap_or_default()
    }

    fn set_text(&mut self, i: usize, text: &str) {
        let range = self.text_range(i);
        if self.text.get(range.clone()).is_none_or(|was| was == text) {
            return;
        }
        let (was, now) = (range.len(), text.len());
        self.text.replace_range(range, text);
        for end in self.ends.iter_mut().skip(i) {
            *end = u32::try_from((*end as usize + now).saturating_sub(was)).unwrap_or(u32::MAX);
        }
    }
}

fn put<T>(column: &mut [T], i: usize, v: T) {
    if let Some(at) = column.get_mut(i) {
        *at = v;
    }
}

/// See the [module](self) docs.
#[derive(Clone, Default)]
pub(crate) struct Columns {
    pub(crate) chunks: Vec<Arc<Chunk>>,
    pub(crate) pools: Pools,
    pub(crate) folders: Arc<Folders>,
    /// Which photos are one with another, unless the library keeps them apart.
    pub(crate) pairs: Option<Pairs>,
    len: usize,
    /// Told apart from the columns made before or after a rebuild, which number the rows anew.
    pub(crate) generation: u64,
    /// The catalog was read with a photo in two stacks, or with one it doesn't have in a stack (only a hand-edited file
    /// can hold that: ops refuse it). Which stack counts is then found by looking through them.
    pub(crate) odd_stacks: bool,
}

static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// The texts and numbers of one photo, read with buffers used again for the next.
#[derive(Default)]
struct Reader {
    joined: String,
    near: Near,
}

/// See [`Columns::finder`]. Photos beside each other in a list mostly have their rows in one chunk.
pub(crate) struct Finder<'a> {
    columns: &'a Columns,
    first: Option<PhotoId>,
    /// The chunk the last photo was in, and which one that is.
    last: Option<(usize, &'a Chunk)>,
}

impl<'a> Finder<'a> {
    /// The row of photo `id` as [`Columns::row_of`] gives it, with its chunk and which row of that it is.
    pub(crate) fn find(&mut self, id: PhotoId) -> Option<(usize, &'a Chunk, usize)> {
        let row = match self.first {
            Some(first) => usize::try_from(id.0.checked_sub(first.0)?).ok().filter(|row| *row < self.columns.len)?,
            None => self.columns.row_of(id)?,
        };
        let at = row / ROWS;
        let chunk = match self.last {
            Some((last, chunk)) if last == at => chunk,
            _ => {
                let chunk = &**self.columns.chunks.get(at)?;
                self.last = Some((at, chunk));
                chunk
            }
        };
        Some((row, chunk, row % ROWS))
    }
}

/// Append `s` in lower case, as `str::to_lowercase` gives it, without a temporary string for ASCII.
pub(crate) fn push_lowercase(out: &mut String, s: &str) {
    if s.is_ascii() {
        let from = out.len();
        out.push_str(s);
        if let Some(added) = out.get_mut(from..) {
            added.make_ascii_lowercase();
        }
    } else {
        out.push_str(&s.to_lowercase());
    }
}

/// `path` up to and with its last separator, and whether that says which folder the file is in: what follows is a plain
/// name, and not a part of what [`crate::query::folder_key`] takes for a disk or a share.
fn folder_part(path: &str) -> (&str, bool) {
    let separates = |c: char| c == '/' || c == '\\';
    let at = path.rfind(separates).map_or(0, |i| i + 1);
    let (dir, name) = path.split_at_checked(at).unwrap_or((path, ""));
    let mut start = dir.chars();
    let network = start.next().is_some_and(separates) && start.next().is_some_and(separates);
    let root = || crate::query::split_path(dir, false).prefix;
    let whole = !network || Some(root()).is_some_and(|root| !root.is_empty() && !root.ends_with('/'));
    (dir, whole && !dir.is_empty() && !matches!(name, "" | "." | ".."))
}

impl Reader {
    /// Join `texts` in the reader's buffer, a [`SEP`] after each; whether one had a [`SEP`] in it.
    fn join<'a>(&mut self, texts: impl Iterator<Item = &'a str>) -> bool {
        self.joined.clear();
        let mut odd = false;
        for t in texts {
            odd |= t.contains(SEP);
            self.joined.push_str(t);
            self.joined.push(SEP);
        }
        odd
    }

    /// Photo `p`'s row; its own text goes to the end of `text`.
    fn read(&mut self, p: &Photo, pools: &mut Pools, text: &mut String) -> Row {
        let m = &p.meta;
        push_lowercase(text, &p.file_name);
        text.push(SEP);
        let people = p.people();
        if !(m.title.is_empty() && m.caption.is_empty() && m.location.is_empty() && people.is_empty()) {
            for t in [&m.title, &m.caption, &m.location].into_iter().map(String::as_str).chain(people.iter().copied()) {
                push_lowercase(text, t);
                text.push(SEP);
            }
        }
        let own = [&p.file_name, &m.title, &m.caption, &m.location].into_iter().map(String::as_str);
        let mut odd_text = own.chain(people.iter().copied()).any(|t| t.contains(SEP));
        odd_text |= self.join([&m.camera, &m.lens, &m.film_stock, &m.film_camera, &m.film_lens, &p.format].into_iter().map(String::as_str));
        let gear = number(&mut pools.gear, &self.joined, self.near.gear);
        odd_text |= self.join(m.keywords.iter().map(String::as_str));
        let keywords = number(&mut pools.keywords, &self.joined, self.near.keywords);
        odd_text |= self.join([&m.city, &m.state, &m.country, &m.location].into_iter().map(String::as_str));
        let place = number(&mut pools.place, &self.joined, self.near.place);
        self.joined.clear();
        facts::body(p, &mut self.joined);
        let body = number(&mut pools.body, &self.joined, self.near.body);
        let (folder, plain) = match &p.source {
            Source::File { path } => folder_part(path),
            Source::Demo { .. } => ("", true),
        };
        let folder = number(&mut pools.folder, folder, self.near.folder);
        self.near = Near { gear, keywords, folder, body, place };

        let name = NameKey::of(&p.file_name);
        let captured = p.captured.as_deref();
        let marks = [
            (p.deleted, tag::DELETED),
            (p.local, tag::LOCAL),
            (p.copy_of.is_some(), tag::COPY),
            (!people.is_empty(), tag::PEOPLE),
            (captured.is_some_and(|c| plain_time(c).is_none() || !crate::dates::ends_as_a_time_does(c)), tag::ODD_CAPTURED),
            (plain_time(&p.imported) != Some(p.imported.len()), tag::ODD_IMPORTED),
            (name.odd, tag::ODD_NAME),
            (name.long, tag::LONG_NAME),
            (odd_text, tag::ODD_TEXT),
            (matches!(p.source, Source::File { .. }), tag::FILE),
            (!plain, tag::ODD_PATH),
            (p.kind == MediaKind::Image && facts::is_picture(&p.format), tag::PICTURE),
        ];
        let tags = marks.into_iter().filter(|(on, _)| *on).fold(tag::LIVE | own_tags(p), |all, (_, t)| all | t);
        Row {
            id: p.id,
            tags,
            captured: time_key(captured),
            imported: time_key(Some(&p.imported)),
            name: name.key,
            folder,
            gear,
            keywords,
            body,
            place,
            facts: Facts::of(p),
            transfer_peer: p
                .transfer_exposure
                .as_ref()
                .map(
                    |proof| {
                        if matches!(&p.source, Source::File { path } if path == &proof.path) { proof.peer.unwrap_or(PhotoId(0)) } else { PhotoId(0) }
                    },
                )
                .or_else(|| p.managed_copy.is_some().then_some(PhotoId(0))),
        }
    }
}

/// Check the same recorded-camera compatibility used by the live exposure index
/// before the importer records positive reciprocal transfer evidence.
pub fn transfer_pair_compatible(a: &Photo, b: &Photo) -> bool {
    let mut cols = Columns::default();
    let mut reader = Reader::default();
    let mut text = String::new();
    let a = reader.read(a, &mut cols.pools, &mut text);
    text.clear();
    let b = reader.read(b, &mut cols.pools, &mut text);
    (a.tags & tag::RAW != 0 && b.tags & tag::PICTURE != 0 || b.tags & tag::RAW != 0 && a.tags & tag::PICTURE != 0) && cols.positive_agree(&a, &b)
}

/// The tags of the rating, flag, label and kind of `p`.
fn own_tags(p: &Photo) -> u32 {
    let flag = match p.flag {
        Flag::None => 0,
        Flag::Pick => tag::PICK,
        Flag::Reject => tag::REJECT,
    };
    let kind = match p.kind {
        MediaKind::Image => 0,
        MediaKind::Raw => tag::RAW,
        MediaKind::Video => tag::VIDEO,
    };
    u32::from(p.rating) | flag | label_tag(p.label) | kind
}

/// The tags of a label.
pub(crate) fn label_tag(label: Option<ColorLabel>) -> u32 {
    label.map_or(0, |l| (l as u32 + 1) << tag::LABEL_AT)
}

/// `f` of each part of `items`, the parts worked on side by side when there are enough of them to be worth a thread.
/// In the order of the items.
pub(crate) fn in_parts<T: Sync, R: Send>(items: &[T], enough: usize, f: impl Fn(&[T]) -> R + Sync) -> Vec<R> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8).min(items.len() / enough.max(1));
        if threads > 1 {
            let size = items.len().div_ceil(threads);
            return std::thread::scope(|scope| {
                let (f, mut parts) = (&f, items.chunks(size));
                let first = parts.next();
                let jobs: Vec<_> =
                    parts.map(|part| (part, std::thread::Builder::new().name("lc-columns".into()).spawn_scoped(scope, move || f(part)))).collect();
                let mut out: Vec<R> = first.map(f).into_iter().collect();
                // (a thread that couldn't be started, or that failed: its part is done here)
                out.extend(jobs.into_iter().map(|(part, job)| job.ok().and_then(|job| job.join().ok()).unwrap_or_else(|| f(part))));
                out
            });
        }
    }
    let _ = enough;
    vec![f(items)]
}

impl Columns {
    /// The columns of `cat` as it is.
    fn of(cat: &Catalog) -> Columns {
        let t = web_time::Instant::now();
        let span = match (cat.photos.first_key_value(), cat.photos.last_key_value()) {
            (Some((first, _)), Some((last, _))) => (last.0 - first.0).saturating_add(1),
            _ => 0,
        };
        // ids count up from 1, so a row for each id there could be makes finding a row a subtraction, and leaves the
        // photos a library lost their place; not in a library whose ids are far apart
        let filled = usize::try_from(span).unwrap_or(usize::MAX) <= cat.photos.len().saturating_mul(2).saturating_add(ROWS);
        let mut slots: Vec<(PhotoId, Option<&Photo>)> = Vec::with_capacity(cat.photos.len());
        for (id, p) in cat.photos.iter() {
            while filled && slots.last().is_some_and(|(last, _)| last.0 + 1 < id.0) {
                let next = slots.last().map_or(id.0, |(last, _)| last.0 + 1);
                slots.push((PhotoId(next), None));
            }
            slots.push((*id, Some(p)));
        }
        let groups: Vec<&[(PhotoId, Option<&Photo>)]> = slots.chunks(ROWS).collect();
        let read = in_parts(&groups, 4, |groups| {
            let (mut pools, mut reader) = (Pools::default(), Reader::default());
            let chunks: Vec<Chunk> = groups.iter().map(|slots| read_chunk(slots, &mut pools, &mut reader)).collect();
            (chunks, pools)
        });
        let mut out = Columns { len: slots.len(), generation: GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed), ..Default::default() };
        for (chunks, pools) in read {
            out.take_in(chunks, &pools);
        }
        out.restack(cat);
        Folders::follow(&mut out.folders, &out.pools.folder);
        // Exposure recognition is part of the view, not a file-action preference.
        out.pair();
        log::info!("catalog: columns of {} photos made in {:.1} ms", cat.photos.len(), t.elapsed().as_secs_f64() * 1e3);
        out
    }

    /// Add `chunks`, whose numbers are `pools`'.
    fn take_in(&mut self, chunks: Vec<Chunk>, pools: &Pools) {
        let renumber = |from: &Pool, to: &mut Arc<Pool>| from.iter().map(|t| number(to, t, u32::MAX)).collect::<Vec<u32>>();
        let gear = renumber(&pools.gear, &mut self.pools.gear);
        let folder = renumber(&pools.folder, &mut self.pools.folder);
        let keywords = renumber(&pools.keywords, &mut self.pools.keywords);
        let body = renumber(&pools.body, &mut self.pools.body);
        let place = renumber(&pools.place, &mut self.pools.place);
        let apply = |column: &mut [u32], numbers: &[u32]| {
            for n in column {
                *n = numbers.get(*n as usize).copied().unwrap_or(*n);
            }
        };
        for mut c in chunks {
            apply(&mut c.gear, &gear);
            apply(&mut c.folder, &folder);
            apply(&mut c.keywords, &keywords);
            apply(&mut c.body, &body);
            apply(&mut c.place, &place);
            self.chunks.push(Arc::new(c));
        }
    }

    /// Fill in the stack column from the catalog's stacks.
    fn restack(&mut self, cat: &Catalog) {
        for s in cat.stacks.values() {
            for p in &s.photos {
                match self.row_of(*p).filter(|row| self.stack_at(*row) == NO_STACK) {
                    Some(row) => self.set_stack(row, s.id),
                    None => self.odd_stacks = true,
                }
            }
        }
    }

    /// Rows, those left empty too.
    pub(crate) fn len(&self) -> usize {
        self.len
    }

    /// The row of photo `id`, if there is one; it may be empty ([`tag::LIVE`]).
    pub(crate) fn row_of(&self, id: PhotoId) -> Option<usize> {
        // most libraries have a row for every id, from the first one on
        let first = self.chunks.first()?.ids.first()?;
        let guess = usize::try_from(id.0.checked_sub(first.0)?).ok()?;
        if self.id_at(guess) == Some(id) {
            return Some(guess);
        }
        let chunk = self.chunks.partition_point(|c| c.ids.first().is_some_and(|first| *first <= id)).checked_sub(1)?;
        let at = self.chunks.get(chunk)?.ids.binary_search(&id).ok()?;
        Some(chunk * ROWS + at)
    }

    /// The id of row 0 when each row has the id after the one before it, as in most libraries.
    pub(crate) fn first_of_all(&self) -> Option<PhotoId> {
        let last = self.len.checked_sub(1)?;
        self.id_at(0).filter(|first| self.id_at(last).is_some_and(|id| id.0 - first.0 == last as u64))
    }

    /// Finds the rows of the photos of a list, one after the other.
    pub(crate) fn finder(&self) -> Finder<'_> {
        Finder { columns: self, first: self.first_of_all(), last: None }
    }

    fn at<T: Copy>(&self, row: usize, column: impl Fn(&Chunk) -> &[T]) -> Option<T> {
        column(self.chunks.get(row / ROWS)?).get(row % ROWS).copied()
    }

    pub(crate) fn id_at(&self, row: usize) -> Option<PhotoId> {
        self.at(row, |c| &c.ids)
    }

    pub(crate) fn tags_at(&self, row: usize) -> u32 {
        self.at(row, |c| &c.tags).unwrap_or(0)
    }

    /// Whether `row` has a photo that isn't deleted.
    pub(crate) fn shows(&self, row: usize) -> bool {
        self.tags_at(row) & (tag::LIVE | tag::DELETED) == tag::LIVE
    }

    pub(crate) fn stack_at(&self, row: usize) -> StackId {
        self.at(row, |c| &c.stack).unwrap_or(NO_STACK)
    }

    pub(crate) fn captured_at(&self, row: usize) -> TimeKey {
        self.at(row, |c| &c.captured).unwrap_or(0)
    }

    pub(crate) fn imported_at(&self, row: usize) -> TimeKey {
        self.at(row, |c| &c.imported).unwrap_or(0)
    }

    pub(crate) fn name_at(&self, row: usize) -> u128 {
        self.at(row, |c| &c.name).unwrap_or(0)
    }

    fn set_stack(&mut self, row: usize, stack: StackId) {
        if self.stack_at(row) != stack
            && let Some(at) = self.chunks.get_mut(row / ROWS).and_then(|c| Arc::make_mut(c).stack.get_mut(row % ROWS))
        {
            *at = stack;
        }
    }

    /// Photo `id` is `p` now (`None`: it is gone). The photos (`id` may be one) that are paired otherwise for it go to
    /// `paired`. `false`: there is no place for it, and the columns have to be made anew.
    fn refresh(&mut self, id: PhotoId, p: Option<&Photo>, paired: &mut Vec<PhotoId>) -> bool {
        let was = self.member(id);
        if !self.put(id, p) {
            return false;
        }
        Folders::follow(&mut self.folders, &self.pools.folder);
        self.pair_anew(id, was, paired);
        true
    }

    fn put(&mut self, id: PhotoId, p: Option<&Photo>) -> bool {
        let Some(row) = self.row_of(id) else { return p.is_none_or(|p| self.append(p)) };
        let was = self.chunks.get(row / ROWS).and_then(|c| c.row(row % ROWS));
        let mut text = String::new();
        let mut now = p.map_or(Row::empty(id), |p| {
            Reader { near: was.map_or(Near::default(), Near::from), ..Default::default() }.read(p, &mut self.pools, &mut text)
        });
        // (which pair it is in is found out next)
        now.tags |= was.map_or(0, |was| was.tags & tag::PAIR);
        if let Some(chunk) = self.chunks.get_mut(row / ROWS) {
            // (an edit that changes nothing here, such as a slider's, copies no chunk a worker holds)
            if chunk.row(row % ROWS) != Some(now) || chunk.text_of(row % ROWS) != text {
                let chunk = Arc::make_mut(chunk);
                chunk.set(row % ROWS, now);
                chunk.set_text(row % ROWS, &text);
            }
        }
        true
    }

    /// Give new photo `p` a row, after the others.
    fn append(&mut self, p: &Photo) -> bool {
        let last = self.len.checked_sub(1).and_then(|row| self.id_at(row));
        if last.is_some_and(|last| last > p.id) {
            return false;
        }
        // (the ids between, handed out and not used, get their rows too, as long as every id has had one)
        if let Some(last) = last {
            let first = self.id_at(0).unwrap_or(last);
            let filled = usize::try_from(last.0 - first.0).is_ok_and(|d| d + 1 == self.len);
            if filled && p.id.0 - last.0 <= ROWS as u64 {
                (last.0 + 1..p.id.0).for_each(|id| self.push(Row::empty(PhotoId(id)), ""));
            }
        }
        let near = self.chunks.last().and_then(|c| c.row(c.len().checked_sub(1)?)).map_or(Near::default(), Near::from);
        let mut text = String::new();
        let row = Reader { near, ..Default::default() }.read(p, &mut self.pools, &mut text);
        self.push(row, &text);
        true
    }

    fn push(&mut self, row: Row, text: &str) {
        if self.chunks.last().is_none_or(|c| c.len() == ROWS) {
            self.chunks.push(Arc::default());
        }
        if let Some(c) = self.chunks.last_mut() {
            let c = Arc::make_mut(c);
            c.text.push_str(text);
            c.push(row);
            self.len += 1;
        }
    }
}

fn read_chunk(slots: &[(PhotoId, Option<&Photo>)], pools: &mut Pools, reader: &mut Reader) -> Chunk {
    let n = slots.len();
    let mut c = Chunk {
        ids: Vec::with_capacity(n),
        tags: Vec::with_capacity(n),
        captured: Vec::with_capacity(n),
        imported: Vec::with_capacity(n),
        name: Vec::with_capacity(n),
        folder: Vec::with_capacity(n),
        gear: Vec::with_capacity(n),
        keywords: Vec::with_capacity(n),
        body: Vec::with_capacity(n),
        place: Vec::with_capacity(n),
        facts: facts::Columns::with_capacity(n),
        stack: Vec::with_capacity(n),
        partner: Vec::with_capacity(n),
        transfer_peer: Vec::with_capacity(n),
        text: String::with_capacity(n * 16),
        ends: Vec::with_capacity(n),
    };
    for (id, p) in slots {
        let row = p.map_or(Row::empty(*id), |p| reader.read(p, pools, &mut c.text));
        c.push(row);
    }
    c.text.shrink_to_fit();
    c
}

/// A set of rows, a bit each.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Rows(pub(crate) Vec<u64>);

impl Rows {
    /// None of the rows of `columns`.
    pub(crate) fn none(columns: &Columns) -> Rows {
        Rows(vec![0; columns.chunks.len() * WORDS])
    }

    pub(crate) fn has(&self, row: usize) -> bool {
        self.0.get(row / 64).is_some_and(|w| w >> (row % 64) & 1 != 0)
    }

    pub(crate) fn add(&mut self, row: usize) {
        if let Some(w) = self.0.get_mut(row / 64) {
            *w |= 1 << (row % 64);
        }
    }

    /// Take `row` out; whether it was in.
    pub(crate) fn take(&mut self, row: usize) -> bool {
        let was = self.has(row);
        if let Some(w) = self.0.get_mut(row / 64) {
            *w &= !(1 << (row % 64));
        }
        was
    }

    pub(crate) fn count(&self) -> usize {
        self.0.iter().map(|w| w.count_ones() as usize).sum()
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = usize> {
        self.0.iter().enumerate().flat_map(|(at, word)| bits(*word).map(move |b| at * 64 + b))
    }
}

/// The bits set in `word`, lowest first.
pub(crate) fn bits(mut word: u64) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        (word != 0).then(|| {
            let b = word.trailing_zeros() as usize;
            word &= word - 1;
            b
        })
    })
}

/// The catalog's [`Columns`], made when first asked for, and what was last worked out from them: the orders ([`order`]) and
/// the stops ([`crate::stops`]).
#[derive(Default)]
pub(crate) struct Kept {
    columns: OnceLock<Columns>,
    pub(crate) orders: order::Orders,
    pub(crate) stops: crate::stops::Kept,
    last_import: count::LastImport,
    /// The photos the op being applied touched, whose rows are out of date until it is done.
    stale: Vec<PhotoId>,
}

/// A copy shares the chunks.
impl Clone for Kept {
    fn clone(&self) -> Self {
        Kept {
            columns: self.columns.clone(),
            orders: self.orders.clone(),
            stops: self.stops.clone(),
            last_import: Default::default(),
            stale: self.stale.clone(),
        }
    }
}

/// Worked out from the photos: no part of what a catalog is.
impl PartialEq for Kept {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl std::fmt::Debug for Kept {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Kept").field("rows", &self.columns.get().map(Columns::len)).finish()
    }
}

impl Kept {
    /// The raw photo `id` is the companion of, as far as that is worked out.
    pub(crate) fn raw_of(&self, id: PhotoId) -> Option<PhotoId> {
        let columns = self.columns.get()?;
        let row = columns.row_of(id).filter(|row| columns.tags_at(*row) & tag::COMPANION != 0)?;
        columns.id_at(columns.partner_at(row))
    }

    /// The op being applied changes, adds or removes photo `id`.
    pub(crate) fn touched(&mut self, id: PhotoId) {
        if self.columns.get().is_some() {
            self.stale.push(id);
        }
    }

    /// Stack `id` held `old` and holds `new` now (empty: it was added, or is gone).
    pub(crate) fn stack_changed(&mut self, id: StackId, old: &[PhotoId], new: &[PhotoId]) {
        let Some(columns) = self.columns.get_mut() else { return };
        if columns.odd_stacks {
            self.columns.take();
            return;
        }
        if old == new {
            return;
        }
        for p in old {
            if let Some(row) = columns.row_of(*p).filter(|row| columns.stack_at(*row) == id) {
                columns.set_stack(row, NO_STACK);
            }
        }
        for p in new {
            match columns.row_of(*p) {
                Some(row) => columns.set_stack(row, id),
                None => columns.odd_stacks = true,
            }
        }
    }

    /// Bring the rows of the photos an op touched up to date with `photos`. Gives the photos that are paired otherwise now;
    /// `None` when that is not known, as the columns have to be made anew.
    pub(crate) fn settle(&mut self, photos: &crate::photo_map::PhotoMap) -> Option<Vec<PhotoId>> {
        let mut paired = Vec::new();
        for id in std::mem::take(&mut self.stale) {
            let columns = self.columns.get_mut()?;
            if !columns.refresh(id, photos.get(&id).map(|p| &**p), &mut paired) {
                self.columns.take();
                return None;
            }
        }
        paired.sort_unstable();
        paired.dedup();
        Some(paired)
    }
}

impl Catalog {
    pub(crate) fn columns(&self) -> &Columns {
        self.kept.columns.get_or_init(|| Columns::of(self))
    }

    /// Work out what the first look at the library needs (the photos' columns, their order by capture time), which a
    /// thread that has just read a big library can do before it hands it over. What is not made here is made when it is
    /// first asked for.
    pub fn warm(&self) {
        self.order(crate::SortKey::CaptureDate, 0);
    }
}
