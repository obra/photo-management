//! What the library holds, counted from the columns: a pass over a few arrays, short enough to be made again after an edit.

use std::sync::{Mutex, PoisonError};

use super::{Chunk, Columns, Pool, ROWS, facts, parts, tag};
use crate::{Catalog, Photo};

/// How many photos the sidebar's fixed sources show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LibraryCounts {
    /// Photos of the library: not deleted, and not only browsed in Local. A raw and its JPEG count once ([`crate::pairs`]).
    pub total: usize,
    /// …with this flag.
    pub picks: usize,
    pub rejects: usize,
    /// Photos in Recently Deleted.
    pub deleted: usize,
}

/// The distinct values of what the library's photos were taken with, as they are written, each with how many photos have
/// it; by value, the photos without one under `""`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GearCounts {
    pub cameras: Vec<(String, usize)>,
    pub lenses: Vec<(String, usize)>,
    pub film_stocks: Vec<(String, usize)>,
    pub film_cameras: Vec<(String, usize)>,
    pub film_lenses: Vec<(String, usize)>,
}

/// The tags that say whether a photo is one the library shows: there, not deleted, not only browsed in Local
/// ([`Photo::in_library`]), and no companion of another ([`crate::pairs`]).
const SHOWN: u32 = tag::LIVE | tag::DELETED | tag::LOCAL | tag::COMPANION;

/// Whether a row with these tags is a photo the library shows and counts.
pub(crate) fn in_library(tags: u32) -> bool {
    tags & SHOWN == tag::LIVE
}

impl Columns {
    /// The rows of the photos the library shows, chunk by chunk, with their tags.
    pub(crate) fn library(&self) -> impl Iterator<Item = (&Chunk, usize, u32)> {
        self.chunks.iter().flat_map(|c| c.tags.iter().enumerate().filter(|(_, t)| in_library(**t)).map(move |(i, t)| (&**c, i, *t)))
    }

    /// How many photos of the library have each text of `pool`, whose numbers are in `column`, and the rows (tagged `odd`)
    /// whose text doesn't say it all, which are not counted.
    pub(crate) fn count_texts(&self, pool: &Pool, column: impl Fn(&Chunk) -> &[u32], odd: u32) -> (Vec<usize>, Vec<usize>) {
        let (mut counts, mut odd_rows) = (vec![0usize; pool.len()], Vec::new());
        for (at, chunk) in self.chunks.iter().enumerate() {
            for (i, (tags, number)) in chunk.tags.iter().zip(column(chunk)).enumerate() {
                if !in_library(*tags) {
                    continue;
                }
                if tags & odd != 0 {
                    odd_rows.push(at * ROWS + i);
                } else if let Some(n) = counts.get_mut(*number as usize) {
                    *n += 1;
                }
            }
        }
        (counts, odd_rows)
    }
}

/// The number of the last import, and the columns and the revision of the catalog it is of: a list that asks for it asks
/// again for every photo it follows.
#[derive(Default)]
pub(crate) struct LastImport(Mutex<Option<(u64, u64, Option<u32>)>>);

impl Catalog {
    /// The number of the last import that brought in a photo that is still there.
    pub(crate) fn last_import(&self) -> Option<u32> {
        let columns = self.columns();
        let mut kept = self.kept.last_import.0.lock().unwrap_or_else(PoisonError::into_inner);
        match *kept {
            Some((generation, revision, last)) if (generation, revision) == (columns.generation, self.revision) => last,
            _ => {
                let last = columns.chunks.iter().flat_map(|c| &c.facts.ingest).copied().filter(|n| *n != facts::NONE).max();
                *kept = Some((columns.generation, self.revision, last));
                last
            }
        }
    }

    /// The photo in `row`.
    pub(crate) fn photo_in(&self, row: usize) -> Option<&Photo> {
        self.columns().id_at(row).and_then(|id| self.photo(id)).map(|p| &**p)
    }

    pub fn library_counts(&self) -> LibraryCounts {
        let columns = self.columns();
        let mut counts = LibraryCounts::default();
        for (at, chunk) in columns.chunks.iter().enumerate() {
            for (i, tags) in chunk.tags.iter().copied().enumerate() {
                if in_library(tags) {
                    counts.total += 1;
                    let flag = if tags & tag::PAIR == 0 { tags & tag::FLAG } else { columns.exposure_flag_at(at * ROWS + i) };
                    counts.picks += usize::from(flag == tag::PICK);
                    counts.rejects += usize::from(flag == tag::REJECT);
                } else if tags & (tag::LIVE | tag::DELETED | tag::COMPANION) == (tag::LIVE | tag::DELETED) {
                    counts.deleted += 1;
                }
            }
        }
        counts
    }

    /// The cameras, lenses and films of the library's photos.
    pub fn gear_counts(&self) -> GearCounts {
        let columns = self.columns();
        let (counts, odd) = columns.count_texts(&columns.pools.gear, |c| &c.gear, tag::ODD_TEXT);
        let mut by_value: [std::collections::BTreeMap<&str, usize>; 5] = Default::default();
        let mut count = |which: usize, value, n| {
            if let Some(values) = by_value.get_mut(which) {
                *values.entry(value).or_default() += n;
            }
        };
        // (the parts of a gear text are in this order)
        for (text, n) in columns.pools.gear.iter().zip(counts).filter(|(_, n)| *n > 0) {
            parts(text).enumerate().for_each(|(which, value)| count(which, value, n));
        }
        for m in odd.into_iter().filter_map(|row| self.photo_in(row)).map(|p| &p.meta) {
            let values = [&m.camera, &m.lens, &m.film_stock, &m.film_camera, &m.film_lens];
            values.into_iter().enumerate().for_each(|(which, value)| count(which, value, 1));
        }
        let [cameras, lenses, film_stocks, film_cameras, film_lenses] =
            by_value.map(|values| values.into_iter().map(|(value, n)| (value.to_string(), n)).collect());
        GearCounts { cameras, lenses, film_stocks, film_cameras, film_lenses }
    }
}
