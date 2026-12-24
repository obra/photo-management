//! What the library holds, counted from the columns: a pass over a few arrays, short enough to be made again after an edit.

use super::{Chunk, Columns, Pool, ROWS, parts, tag};
use crate::{Catalog, Photo};

/// How many photos the sidebar's fixed sources show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LibraryCounts {
    /// Photos of the library: not deleted, and not only browsed in Local.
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

/// Whether a row with these tags is a photo of the library ([`Photo::in_library`]).
pub(crate) fn in_library(tags: u32) -> bool {
    tags & (tag::LIVE | tag::DELETED | tag::LOCAL) == tag::LIVE
}

impl Columns {
    /// The rows of the library's photos, chunk by chunk, with their tags.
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

impl Catalog {
    /// The photo in `row`.
    pub(crate) fn photo_in(&self, row: usize) -> Option<&Photo> {
        self.columns().id_at(row).and_then(|id| self.photo(id)).map(|p| &**p)
    }

    pub fn library_counts(&self) -> LibraryCounts {
        let deleted = (tag::LIVE | tag::DELETED, tag::LIVE | tag::DELETED);
        let library = tag::LIVE | tag::DELETED | tag::LOCAL;
        let kinds = [(library, tag::LIVE), (library | tag::PICK, tag::LIVE | tag::PICK), (library | tag::REJECT, tag::LIVE | tag::REJECT), deleted];
        // (one sum at a time over a short column: that many rows are counted at once)
        let count = |(mask, want): (u32, u32)| {
            let chunks = self.columns().chunks.iter();
            chunks.map(|c| c.tags.iter().map(|t| u32::from(t & mask == want)).sum::<u32>() as usize).sum()
        };
        let [total, picks, rejects, deleted] = kinds.map(count);
        LibraryCounts { total, picks, rejects, deleted }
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
