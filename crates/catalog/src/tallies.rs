//! What a source of the library holds, counted in one pass over the columns: the line above a grid, and the calendar.

use std::collections::BTreeMap;

use chrono::NaiveDate;

use crate::columns::{DAY_AT, MONTH_AT, Rows, YEAR_AT, day_of, tag};
use crate::{Catalog, Filter, PhotoId};

/// How many photos a list shows, and how they are decided ([`Catalog::tallies`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Tallies {
    pub photos: usize,
    /// Stops with more than one of the photos ([`Catalog::stops`]).
    pub stacks: usize,
    pub picked: usize,
    pub rejected: usize,
    /// Neither: the three add up to `photos`.
    pub undecided: usize,
    /// More photos the source has that the filters keep out.
    pub hidden: usize,
}

/// A day with photos ([`Catalog::calendar`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DayTally {
    /// The day the camera showed; `None` for the photos whose capture time doesn't say one.
    pub day: Option<NaiveDate>,
    pub photos: usize,
    /// …without a flag.
    pub undecided: usize,
}

impl Catalog {
    /// What a list shows: the photos of `shown`, which is `source` (an album, a folder, the library) with the filters on
    /// it that the person set.
    pub fn tallies(&self, source: &Filter, shown: &Filter) -> Tallies {
        let columns = self.columns();
        let rows = self.sift(shown);
        let mut out = Tallies { stacks: self.stacks_among(&rows), ..Tallies::default() };
        for (chunk, words) in columns.chunks.iter().zip(rows.0.chunks(crate::columns::WORDS)) {
            for (tags, words) in chunk.tags.chunks(64).zip(words) {
                for tags in crate::columns::bits(*words).filter_map(|i| tags.get(i)) {
                    out.photos += 1;
                    out.picked += usize::from(tags & tag::FLAG == tag::PICK);
                    out.rejected += usize::from(tags & tag::FLAG == tag::REJECT);
                }
            }
        }
        out.undecided = out.photos - out.picked - out.rejected;
        if source != shown {
            let all = self.sift(source);
            out.hidden = all.0.iter().zip(&rows.0).map(|(all, shown)| (all & !shown).count_ones() as usize).sum();
        }
        out
    }

    fn stacks_among(&self, rows: &Rows) -> usize {
        let (stops, columns) = (self.stops(), self.columns());
        let shown = |key: &&u64| columns.row_of(PhotoId(**key)).is_some_and(|row| rows.has(row));
        (0..stops.len()).map(|i| stops.frames(i)).filter(|frames| frames.len() > 1 && frames.iter().filter(shown).take(2).count() == 2).count()
    }

    /// The days on which the photos `filter` lets through were taken, from the first to the last; those without a day come
    /// before them.
    pub fn calendar(&self, filter: &Filter) -> Vec<DayTally> {
        let columns = self.columns();
        let rows = self.sift(filter);
        let mut days: BTreeMap<u64, (usize, usize)> = BTreeMap::new();
        // (photos beside each other are mostly of one day)
        let mut run = (0, 0, 0);
        let mut close = |(day, photos, undecided): (u64, usize, usize)| {
            if photos > 0 {
                let of = days.entry(day).or_default();
                *of = (of.0 + photos, of.1 + undecided);
            }
        };
        for row in rows.iter() {
            let Some((chunk, i)) = columns.chunks.get(row / crate::columns::ROWS).map(|c| (c, row % crate::columns::ROWS)) else { continue };
            let day = chunk.captured.get(i).copied().map_or(0, day_of);
            if day != run.0 {
                close(run);
                run = (day, 0, 0);
            }
            run.1 += 1;
            run.2 += usize::from(chunk.tags.get(i).is_some_and(|tags| tags & tag::FLAG == 0));
        }
        close(run);
        let mut found: Vec<DayTally> = Vec::with_capacity(days.len());
        for (day, (photos, undecided)) in days {
            let day = date_of(day);
            match found.first_mut().filter(|first| day.is_none() && first.day.is_none()) {
                Some(undated) => (undated.photos, undated.undecided) = (undated.photos + photos, undated.undecided + undecided),
                None if day.is_none() => found.insert(0, DayTally { day, photos, undecided }),
                None => found.push(DayTally { day, photos, undecided }),
            }
        }
        found
    }
}

/// The day of a [`day_of`]; `None` when it says only the year or the month, or there is no such day.
fn date_of(day: u64) -> Option<NaiveDate> {
    let part = |at: u32, mask: u64| u32::try_from(day >> (at - DAY_AT) & mask).unwrap_or(0);
    NaiveDate::from_ymd_opt(i32::try_from(day >> (YEAR_AT - DAY_AT)).ok()?, part(MONTH_AT, 0xF), part(DAY_AT, 0x1F))
}
