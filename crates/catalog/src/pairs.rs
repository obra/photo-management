//! A raw and the JPEG or HEIF the camera wrote beside it are one photo.
//!
//! Both files stay photos of the library, with ids of their own. The raw leads, and the other one is its *companion*:
//! no list shows it, no count counts it, and what a search asks of a file ("JPEG", a file's extension) it may find on
//! either. Two files are a pair when they are in one folder under one name but for the extension, in any case, and what
//! their camera wrote doesn't tell them apart: the capture time (including known recorded subseconds), the camera and the shape of the frame agree wherever
//! both files say. So a JPEG that was cropped or made another day is a photo of its own, and so is every file that is no
//! JPEG or HEIF. A name that two raws have pairs nothing, as there is no saying which of them leads, and no raw is ever
//! hidden. Photos in Recently Deleted are never paired: what is about to go for good is all shown.
//!
//! Which photos are pairs is worked out from the columns ([`crate::columns`]) and kept there; a library can turn it off
//! ([`crate::LibrarySettings::pairs`]).

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use crate::columns::{self, Chunk, Columns, ROWS, Row, TimeKey, facts, tag};
use crate::{Catalog, Flag, Photo, PhotoId};

const EMPTY: u32 = u32::MAX;

/// The rows that can be one of a pair, found by their folder and name.
#[derive(Clone, Default)]
pub(crate) struct Pairs {
    table: Arc<Table>,
    /// The companions of the raws that have more than one, by the raw's row.
    several: Arc<HashMap<u32, Vec<PhotoId>>>,
}

/// Rows by the hash of a [`Member`]: only the rows, four bytes a slot, because the row says what it is.
#[derive(Clone, Default)]
struct Table {
    /// A power of two of slots, at most half of them taken; none at all while it is empty.
    slots: Vec<u32>,
    taken: usize,
}

/// Which folders are one, however a path spells them.
#[derive(Clone, Default)]
pub(crate) struct Folders {
    /// By the number of a folder's text, the first one that names the same folder.
    first: Vec<u32>,
    by_key: HashMap<String, u32>,
}

/// What the two files of a pair have in common.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Member {
    folder: u32,
    /// The file's name without its extension, in lower case.
    stem: String,
}

fn hash_of(folder: u32, stem: &str) -> u64 {
    let mut hasher = std::hash::DefaultHasher::new();
    (folder, stem).hash(&mut hasher);
    hasher.finish()
}

impl Folders {
    /// Take in the folders `pool` got since.
    pub(crate) fn follow(folders: &mut Arc<Folders>, pool: &columns::Pool) {
        if folders.first.len() == pool.len() {
            return;
        }
        let folders = Arc::make_mut(folders);
        for text in pool.iter().skip(folders.first.len()) {
            let number = u32::try_from(folders.first.len()).unwrap_or(EMPTY);
            let first = *folders.by_key.entry(crate::query::folder_key(text)).or_insert(number);
            folders.first.push(first);
        }
    }

    /// The number the folder with `number` goes by, however it is spelled there.
    pub(crate) fn first(&self, number: u32) -> u32 {
        self.first.get(number as usize).copied().unwrap_or(number)
    }
}

impl Table {
    fn with_room(rows: usize) -> Table {
        Table { slots: vec![EMPTY; if rows == 0 { 0 } else { (rows * 2).next_power_of_two().max(8) }], taken: 0 }
    }

    fn next(&self, slot: usize) -> usize {
        (slot + 1) & (self.slots.len() - 1)
    }

    /// The slots from the one a hash would like best on, up to the first that is free.
    fn probe(&self, hash: u64) -> impl Iterator<Item = (usize, u32)> {
        let mask = self.slots.len().wrapping_sub(1);
        (0..self.slots.len()).map(move |i| (hash as usize).wrapping_add(i) & mask).map_while(|slot| {
            let row = self.slots.get(slot).copied().filter(|row| *row != EMPTY)?;
            Some((slot, row))
        })
    }

    /// Puts a row in. There must be room ([`Table::is_full`]).
    fn insert(&mut self, hash: u64, row: u32) {
        let mask = self.slots.len().wrapping_sub(1);
        let mut slot = hash as usize & mask;
        while self.slots.get(slot).is_some_and(|row| *row != EMPTY) {
            slot = self.next(slot);
        }
        if let Some(at) = self.slots.get_mut(slot) {
            *at = row;
            self.taken += 1;
        }
    }

    fn is_full(&self) -> bool {
        self.taken * 2 >= self.slots.len()
    }

    /// Takes a row out, and moves back the ones that had to make way for it. `hash_of`: of the other rows.
    fn remove(&mut self, hash: u64, row: u32, hash_of: impl Fn(u32) -> u64) {
        let Some((mut hole, _)) = self.probe(hash).find(|(_, other)| *other == row) else { return };
        let mask = self.slots.len() - 1;
        let mut slot = self.next(hole);
        while let Some(other) = self.slots.get(slot).copied().filter(|other| *other != EMPTY) {
            let home = hash_of(other) as usize;
            // It may fill the hole only when the hole is between where it would like to be and where it is.
            if slot.wrapping_sub(home) & mask >= slot.wrapping_sub(hole) & mask {
                self.slots.swap(slot, hole);
                hole = slot;
            }
            slot = self.next(slot);
        }
        if let Some(at) = self.slots.get_mut(hole) {
            *at = EMPTY;
            self.taken -= 1;
        }
    }
}

/// How a row is paired: its [`tag::PAIR`] tags and the row it goes with.
struct Found {
    row: u32,
    tags: u32,
    partner: u32,
    /// All companions, when there are more than one.
    several: Vec<u32>,
}

/// Which part of a time is the last one it says, as the bits below it.
fn last_part(key: TimeKey) -> u32 {
    let parts = [(columns::SECOND_AT, 0x3F), (columns::MINUTE_AT, 0x3F), (columns::HOUR_AT, 0x1F), (columns::DAY_AT, 0x1F), (columns::MONTH_AT, 0xF)];
    parts.into_iter().find(|(at, mask)| key >> at & mask != 0).map_or(columns::YEAR_AT, |(at, _)| at)
}

/// Whether two capture times can be of one press: they say the same as far as both go, to the second.
fn same_time(a: TimeKey, b: TimeKey) -> bool {
    // (1: no time as we know it)
    if a <= 1 || b <= 1 {
        return true;
    }
    let at = last_part(a).max(last_part(b));
    a >> at == b >> at
}

/// How far apart the shapes of two frames of one press can be, in hundredths: a raw is often a few pixels larger.
const SHAPE_SLACK: u32 = 3;

fn same_shape(a: u32, b: u32) -> bool {
    let shape = |bits: u32| bits >> facts::bit::SHAPE_AT;
    shape(a) == 0 || shape(b) == 0 || shape(a).abs_diff(shape(b)) <= SHAPE_SLACK
}

impl Columns {
    fn row(&self, row: u32) -> Option<Row> {
        self.chunks.get(row as usize / ROWS)?.row(row as usize % ROWS)
    }

    pub(crate) fn agree(&self, a: &Row, b: &Row) -> bool {
        let time = |r: &Row| if r.facts.bits & facts::bit::CLOCK_UNTRUSTED != 0 { 0 } else { r.captured };
        let (a_time, b_time) = (time(a), time(b));
        let precise = |r: &Row| r.facts.bits & facts::bit::KNOWN_SUBSECOND != 0;
        // The derived flag requires RecordedMetadata and a valid canonical fraction.
        // TimeKey preserves seven fractional digits. Missing fractions still count as unknown;
        // explicit .000 is evidence, not the same thing as missing subseconds.
        let fractions_agree = !precise(a) || !precise(b) || a_time == b_time;
        same_time(a_time, b_time) && fractions_agree && same_shape(a.facts.bits, b.facts.bits) && self.same_camera(a, b)
    }

    /// A managed transfer needs positive evidence, not merely an absence of contradiction
    /// in the permissive legacy Add-in-place rule.
    pub(crate) fn positive_agree(&self, a: &Row, b: &Row) -> bool {
        let known =
            |r: &Row| r.id.0 != 0 && r.captured > 1 && r.facts.bits & facts::bit::RECORDED_TIME != 0 && r.facts.bits >> facts::bit::SHAPE_AT != 0;
        let serial = |r: &Row| self.pools.body.get(r.body).starts_with(facts::SERIAL);
        let named = |r: &Row| columns::parts(self.pools.gear.get(r.gear)).next().is_some_and(|name| !name.trim().is_empty());
        known(a) && known(b) && ((serial(a) && serial(b)) || (named(a) && named(b))) && self.agree(a, b)
    }

    fn same_camera(&self, a: &Row, b: &Row) -> bool {
        let serial = |r: &Row| self.pools.body.get(r.body).strip_prefix(facts::SERIAL);
        if let (Some(a), Some(b)) = (serial(a), serial(b)) {
            return a == b;
        }
        let name = |r: &Row| columns::parts(self.pools.gear.get(r.gear)).next().unwrap_or_default().trim();
        let (a, b) = (name(a), name(b));
        a.is_empty() || b.is_empty() || a.to_lowercase() == b.to_lowercase()
    }

    /// The name without its extension of the file in row `i`, when it can be one of a pair.
    fn stem(chunk: &Chunk, i: usize) -> Option<&str> {
        let tags = *chunk.tags.get(i)?;
        let must = tag::LIVE | tag::FILE;
        let must_not = tag::COPY | tag::ODD_PATH | tag::ODD_TEXT;
        if tags & (must | must_not) != must || tags & (tag::RAW | tag::PICTURE) == 0 {
            return None;
        }
        columns::parts(chunk.text_of(i)).next()?.rsplit_once('.').map(|(stem, _)| stem).filter(|stem| !stem.is_empty())
    }

    fn key(&self, row: u32) -> Option<(u32, &str)> {
        let chunk = self.chunks.get(row as usize / ROWS)?;
        let i = row as usize % ROWS;
        Some((self.folders.first(*chunk.folder.get(i)?), Self::stem(chunk, i)?))
    }

    fn hash(&self, row: u32) -> u64 {
        self.key(row).map_or(0, |(folder, stem)| hash_of(folder, stem))
    }

    /// What photo `id` is paired by, as its row says now.
    pub(crate) fn member(&self, id: PhotoId) -> Option<Member> {
        self.pairs.as_ref()?;
        let (folder, stem) = self.key(u32::try_from(self.row_of(id)?).ok()?)?;
        Some(Member { folder, stem: stem.to_string() })
    }

    /// The rows of the files that go by `folder` and `stem`, in order.
    fn named(&self, pairs: &Pairs, folder: u32, stem: &str) -> Vec<u32> {
        let same = |row: &u32| self.key(*row) == Some((folder, stem));
        let mut rows: Vec<u32> = pairs.table.probe(hash_of(folder, stem)).map(|(_, row)| row).filter(same).collect();
        rows.sort_unstable();
        rows
    }

    /// How the rows of one name are paired.
    fn match_up(&self, rows: &[u32]) -> Vec<Found> {
        let alone = |row: u32| Found { row, tags: 0, partner: 0, several: Vec::new() };
        let mut found: Vec<Found> = rows.iter().map(|row| alone(*row)).collect();
        let members: Vec<(u32, Row)> = rows.iter().filter_map(|row| Some((*row, self.row(*row)?))).collect();
        for state in [0, tag::LOCAL, tag::DELETED, tag::LOCAL | tag::DELETED] {
            let here = || members.iter().filter(move |(_, r)| r.tags & (tag::DELETED | tag::LOCAL) == state);
            // Destination name is not source provenance. A transferred original may only
            // join its explicit reciprocal peer under the usual recorded-camera guards.
            for (raw, lead) in here().filter(|(_, r)| r.tags & tag::RAW != 0 && r.transfer_peer.is_some_and(|id| id.0 != 0)) {
                let Some((picture, _)) = here().find(|(_, r)| {
                    r.tags & tag::PICTURE != 0 && lead.transfer_peer == Some(r.id) && r.transfer_peer == Some(lead.id) && self.positive_agree(lead, r)
                }) else {
                    continue;
                };
                for f in &mut found {
                    if f.row == *raw {
                        (f.tags, f.partner) = (tag::PAIRED, *picture);
                    } else if f.row == *picture {
                        (f.tags, f.partner) = (tag::PAIR, *raw);
                    }
                }
            }
            let mut raws = here().filter(|(_, r)| r.tags & tag::RAW != 0 && r.transfer_peer.is_none());
            let (Some((raw, lead)), None) = (raws.next(), raws.next()) else { continue };
            let with: Vec<u32> =
                here().filter(|(_, r)| r.tags & tag::PICTURE != 0 && r.transfer_peer.is_none() && self.agree(lead, r)).map(|(row, _)| *row).collect();
            let Some(first) = with.first() else { continue };
            for f in &mut found {
                if f.row == *raw {
                    (f.tags, f.partner) = (tag::PAIRED, *first);
                    if with.len() > 1 {
                        f.several.clone_from(&with);
                    }
                } else if with.contains(&f.row) {
                    (f.tags, f.partner) = (tag::PAIR, *raw);
                }
            }
        }
        found
    }

    /// Row `f.row` is paired so from now on; whether it was otherwise before.
    fn set_found(&mut self, pairs: &mut Pairs, f: Found) -> bool {
        let several: Vec<PhotoId> = f.several.iter().filter_map(|row| self.id_at(*row as usize)).collect();
        let had = pairs.several.get(&f.row).map_or(&[][..], Vec::as_slice);
        let mut changed = false;
        if had != several {
            changed = true;
            let kept = Arc::make_mut(&mut pairs.several);
            if several.is_empty() {
                kept.remove(&f.row);
            } else {
                kept.insert(f.row, several);
            }
        }
        let (at, i) = (f.row as usize / ROWS, f.row as usize % ROWS);
        let Some(chunk) = self.chunks.get_mut(at) else { return changed };
        let was = (chunk.tags.get(i).copied().unwrap_or(0) & tag::PAIR, chunk.partner.get(i).copied().unwrap_or(0));
        if was != (f.tags, f.partner) {
            changed = true;
            Arc::make_mut(chunk).set_pair(i, f.tags, f.partner);
        }
        changed
    }

    /// Photo `id`, which went by `was`, is what its row says now: pair it, and those it was or is named like, anew. The
    /// photos that are paired otherwise than before go to `paired`.
    pub(crate) fn pair_anew(&mut self, id: PhotoId, was: Option<Member>, paired: &mut Vec<PhotoId>) {
        let is = self.member(id);
        let Some(row) = self.row_of(id).and_then(|row| u32::try_from(row).ok()) else { return };
        let Some(mut pairs) = self.pairs.take() else { return };
        if was != is {
            let table = Arc::make_mut(&mut pairs.table);
            if let Some(m) = &was {
                table.remove(hash_of(m.folder, &m.stem), row, |row| self.hash(row));
            }
            if let Some(m) = &is {
                if table.is_full() {
                    let mut wider = Table::with_room((table.taken + 1) * 2);
                    table.slots.iter().filter(|row| **row != EMPTY).for_each(|row| wider.insert(self.hash(*row), *row));
                    *table = wider;
                }
                table.insert(hash_of(m.folder, &m.stem), row);
            }
        }
        let mut found = Vec::new();
        if is.is_none() {
            found.push(Found { row, tags: 0, partner: 0, several: Vec::new() });
        }
        for m in [was.filter(|was| is.as_ref() != Some(was)), is].iter().flatten() {
            found.extend(self.match_up(&self.named(&pairs, m.folder, &m.stem)));
        }
        for f in found {
            let row = f.row as usize;
            if self.set_found(&mut pairs, f) {
                paired.extend(self.id_at(row));
            }
        }
        self.pairs = Some(pairs);
    }

    /// Find the pairs among all photos when constructing the derived exposure index.
    pub(crate) fn pair(&mut self) {
        let mut pairs = Pairs::default();
        let at: Vec<usize> = (0..self.chunks.len()).collect();
        // (row, hash), chunk by chunk
        let hashes = columns::in_parts(&at, 8, |chunks| {
            let rows = chunks.iter().flat_map(|at| (0..ROWS).map(move |i| (at * ROWS + i) as u32));
            rows.filter_map(|row| self.key(row).map(|(folder, stem)| (row, hash_of(folder, stem)))).collect::<Vec<_>>()
        });
        let mut table = Table::with_room(hashes.iter().map(Vec::len).sum());
        hashes.iter().flatten().for_each(|(row, hash)| table.insert(*hash, *row));
        pairs.table = Arc::new(table);
        let found = columns::in_parts(&at, 8, |chunks| {
            let mut found = Vec::new();
            for chunk in chunks {
                let Some(tags) = self.chunks.get(*chunk).map(|c| &c.tags) else { continue };
                for raw in tags.iter().enumerate().filter(|(_, t)| **t & tag::RAW != 0).map(|(i, _)| (chunk * ROWS + i) as u32) {
                    let Some((folder, stem)) = self.key(raw) else { continue };
                    let rows = self.named(&pairs, folder, stem);
                    // (each name once, from its first raw)
                    if rows.len() > 1 && rows.iter().find(|row| self.tags_at(**row as usize) & tag::RAW != 0) == Some(&raw) {
                        found.extend(self.match_up(&rows).into_iter().filter(|f| f.tags != 0));
                    }
                }
            }
            found
        });
        for f in found.into_iter().flatten() {
            self.set_found(&mut pairs, f);
        }
        self.pairs = Some(pairs);
    }

    /// The row of the photo that is shown for the one in `row`: its raw's, or its own.
    pub(crate) fn lead_of(&self, row: usize) -> usize {
        if self.tags_at(row) & tag::COMPANION == 0 { row } else { self.partner_at(row) }
    }

    pub(crate) fn partner_at(&self, row: usize) -> usize {
        self.chunks.get(row / ROWS).and_then(|c| c.partner.get(row % ROWS)).map_or(row, |partner| *partner as usize)
    }

    /// The flag bits of the exposure in this row, calculated from physical flags.
    pub(crate) fn exposure_flag_at(&self, row: usize) -> u32 {
        let lead = self.lead_of(row);
        let own = self.tags_at(lead) & tag::FLAG;
        if own == tag::PICK || self.tags_at(lead) & tag::PAIR != tag::PAIRED {
            return own;
        }
        let mut all_rejected = own == tag::REJECT;
        for (chunk, i) in self.companion_rows(lead) {
            let flag = chunk.tags.get(i).copied().unwrap_or(0) & tag::FLAG;
            if flag == tag::PICK {
                return tag::PICK;
            }
            all_rejected &= flag == tag::REJECT;
        }
        if all_rejected { tag::REJECT } else { 0 }
    }

    /// The rows of the companions of the photo in `row`, each with its chunk and which row of that it is.
    pub(crate) fn companion_rows(&self, row: usize) -> impl Iterator<Item = (&Chunk, usize)> {
        self.companions_at(row).iter().filter_map(|id| self.row_of(*id)).filter_map(|row| Some((&**self.chunks.get(row / ROWS)?, row % ROWS)))
    }

    /// The companions of the photo in `row`.
    pub(crate) fn companions_at(&self, row: usize) -> &[PhotoId] {
        if self.tags_at(row) & tag::PAIR != tag::PAIRED {
            return &[];
        }
        let several = u32::try_from(row).ok().and_then(|row| self.pairs.as_ref()?.several.get(&row));
        several.map_or_else(
            || {
                let (at, i) = (self.partner_at(row) / ROWS, self.partner_at(row) % ROWS);
                self.chunks.get(at).and_then(|c| c.ids.get(i..=i)).unwrap_or_default()
            },
            Vec::as_slice,
        )
    }
}

impl Catalog {
    /// What the library decides for everyone who opens it ([`crate::Op::SetLibrarySettings`]).
    pub fn settings(&self) -> &crate::LibrarySettings {
        &self.settings
    }

    /// The raw photo `id` is the companion of: the photo that is shown for both.
    pub fn companion_of(&self, id: PhotoId) -> Option<PhotoId> {
        self.columns();
        self.kept.raw_of(id)
    }

    /// The JPEG or HEIF files that go with raw `id`, in the order they were added; mostly one or none.
    pub fn companions(&self, id: PhotoId) -> &[PhotoId] {
        let columns = self.columns();
        columns.row_of(id).map_or(&[], |row| columns.companions_at(row))
    }

    /// The read-only mark shown by an exposure, not permission to act on a file.
    /// A pick on any member is preserved; only unanimous rejects count as rejected.
    /// A missing id is undecided. For exact decisions, read the physical Photo.flag.
    pub fn exposure_flag(&self, id: PhotoId) -> Flag {
        self.photo(id).map_or(Flag::None, |p| self.exposure_flag_of(p))
    }

    /// Like exposure_flag, but honors the supplied photo's mark (also works
    /// for an uncommitted standalone photo being tested by a rule).
    pub(crate) fn exposure_flag_of(&self, p: &Photo) -> Flag {
        let lead = self.shown_for(p.id);
        let own = if lead == p.id { p.flag } else { self.photo(lead).map_or(Flag::None, |raw| raw.flag) };
        let marks = std::iter::once(own)
            .chain(self.companions(lead).iter().map(|id| if *id == p.id { p.flag } else { self.photo(*id).map_or(Flag::None, |other| other.flag) }));
        let mut all_rejected = true;
        for flag in marks {
            if flag == Flag::Pick {
                return Flag::Pick;
            }
            all_rejected &= flag == Flag::Reject;
        }
        if all_rejected { Flag::Reject } else { Flag::None }
    }

    /// The photos of the library but for the companions: what it shows and counts.
    pub fn shown_photos(&self) -> impl Iterator<Item = &Arc<Photo>> {
        self.photos().filter(|p| p.in_library() && self.companion_of(p.id).is_none())
    }

    /// The photo that is shown for photo `id`: the raw it goes with, else itself.
    pub fn shown_for(&self, id: PhotoId) -> PhotoId {
        self.companion_of(id).unwrap_or(id)
    }

    /// Whether one of the files of photo `p` is so: its own, or one of its companions'.
    pub(crate) fn any_file(&self, p: &Photo, is: impl Fn(&Photo) -> bool) -> bool {
        is(p) || self.companions(p.id).iter().filter_map(|id| self.photo(*id)).any(|p| is(p))
    }

    /// `ids` with every companion's raw in its place, each photo once, where it is first.
    pub(crate) fn all_shown_for(&self, mut ids: Vec<PhotoId>) -> Vec<PhotoId> {
        if ids.iter().any(|id| self.companion_of(*id).is_some()) {
            let mut seen = std::collections::HashSet::with_capacity(ids.len());
            ids = ids.into_iter().map(|id| self.shown_for(id)).filter(|id| seen.insert(*id)).collect();
        }
        ids
    }

    /// The pairs whose flag, rating or label is not the same on both files, as an older library may hold them: the raw,
    /// and its companion. Exact physical marks remain independent.
    pub fn pairs_that_differ(&self) -> Vec<(PhotoId, PhotoId)> {
        let columns = self.columns();
        let decided = tag::RATING | tag::FLAG | tag::LABEL;
        let mut found = Vec::new();
        for chunk in &columns.chunks {
            for (i, tags) in chunk.tags.iter().enumerate().filter(|(_, tags)| **tags & tag::COMPANION != 0) {
                let Some(raw) = chunk.partner.get(i).map(|row| *row as usize) else { continue };
                if (tags ^ columns.tags_at(raw)) & decided != 0 {
                    found.extend(columns.id_at(raw).zip(chunk.ids.get(i).copied()));
                }
            }
        }
        found.sort_unstable();
        found
    }
}
