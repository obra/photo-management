//! The library in the orders it is asked for: each worked out once from the columns, kept, and patched after an edit.
//!
//! An order is of every photo, whatever a filter lets through, as rows from first to last ([`Sort::order`] ascending;
//! descending is the same list read backwards). A query then walks it and takes the rows it wants, which costs a few
//! milliseconds for a million photos where sorting them costs a hundred.

use std::sync::{Arc, Mutex, PoisonError};

use super::{Columns, Rows, plain_time, tag, time_key};
use crate::query::{cmp_name, shuffle_rank};
use crate::{Aspects, Catalog, Photo, PhotoId, Sort, SortKey};

/// How many orders are kept: the grid's, and those of the few views that sort by something else.
const KEPT: usize = 6;

#[derive(Clone)]
struct Order {
    by: SortKey,
    seed: u64,
    /// Of the columns whose rows these are.
    generation: u64,
    /// The catalog's when this was the order.
    revision: u64,
    rows: Arc<Vec<u32>>,
}

/// The orders last asked for, the latest first.
#[derive(Default)]
pub(crate) struct Orders(Mutex<Vec<Order>>);

impl Clone for Orders {
    fn clone(&self) -> Self {
        Orders(Mutex::new(self.lock().clone()))
    }
}

impl Orders {
    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Order>> {
        // (what a thread that panicked left is a list of whole orders, or lacks one)
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What decides a photo's place in the order by `key`: an edit of anything else leaves the order as it is.
pub(crate) fn reads(key: SortKey) -> Aspects {
    // the file name decides between photos that are the same in everything else
    let always = Aspects::PRESENCE.with(Aspects::FILE);
    match key {
        SortKey::CaptureDate => always.with(Aspects::CAPTURED),
        SortKey::Custom => always.with(Aspects::CAPTURED).with(Aspects::ALBUM),
        SortKey::EditDate => always.with(Aspects::DEVELOP),
        SortKey::Rating => always.with(Aspects::RATING),
        SortKey::Flag => always.with(Aspects::FLAG),
        SortKey::ImportDate | SortKey::FileName | SortKey::FileSize | SortKey::Random => always,
    }
}

impl Catalog {
    /// Every photo's row, in the order by `by` (ascending).
    pub(crate) fn order(&self, by: SortKey, seed: u64) -> Arc<Vec<u32>> {
        let by = if by == SortKey::Custom { SortKey::CaptureDate } else { by };
        let seed = if by == SortKey::Random { seed } else { 0 };
        let columns = self.columns();
        let mut kept = self.kept.orders.lock();
        let found = kept.iter().position(|o| (o.by, o.seed, o.generation) == (by, seed, columns.generation)).map(|at| kept.remove(at));
        let order = found.and_then(|o| self.brought_up(o)).unwrap_or_else(|| {
            let live = columns.live().map(|row| row as u32).collect();
            let rows = Arc::new(self.sorted(live, by, seed));
            Order { by, seed, generation: columns.generation, revision: self.revision, rows }
        });
        let rows = order.rows.clone();
        kept.retain(|o| o.generation == columns.generation);
        kept.insert(0, order);
        kept.truncate(KEPT);
        rows
    }

    /// `order` as it is after the ops since: the photos whose place they may have changed taken out and put back.
    /// `None` when they are not known, or so many that sorting is as quick.
    fn brought_up(&self, mut order: Order) -> Option<Order> {
        let columns = self.columns();
        let changed = self.photos_changed_since(order.revision, reads(order.by))?;
        if changed.len() > order.rows.len() / 8 + 64 {
            return None;
        }
        order.revision = self.revision;
        if changed.is_empty() {
            return Some(order);
        }
        let mut moved = Rows::none(columns);
        changed.iter().filter_map(|id| columns.row_of(*id)).for_each(|row| moved.add(row));
        let rows = Arc::make_mut(&mut order.rows);
        rows.retain(|row| !moved.has(*row as usize));
        let sort = Sort { key: order.by, ascending: true, seed: order.seed, ..Default::default() };
        let mut back: Vec<&Photo> = changed.iter().filter_map(|id| self.photo(*id)).map(|p| &**p).collect();
        back.sort_by(|a, b| sort.order(a, b));
        let before = |row: &u32, p: &Photo| {
            let other = columns.id_at(*row as usize).and_then(|id| self.photo(id));
            other.is_some_and(|other| sort.order(other, p).is_lt())
        };
        let items: Vec<(usize, u32)> = back
            .iter()
            .enumerate()
            .filter_map(|(n, p)| Some((rows.partition_point(|row| before(row, p)) + n, u32::try_from(columns.row_of(p.id)?).ok()?)))
            .collect();
        insert_all(rows, &items);
        Some(order)
    }

    /// `rows` (from the lowest up) in the order by `by`.
    pub(crate) fn sorted(&self, rows: Vec<u32>, by: SortKey, seed: u64) -> Vec<u32> {
        let columns = self.columns();
        let odd = tag::ODD_NAME | if by == SortKey::ImportDate { tag::ODD_IMPORTED } else { 0 };
        let first: Option<Vec<u64>> = if rows.iter().any(|row| columns.tags_at(*row as usize) & odd != 0) {
            None
        } else {
            let of = |f: &dyn Fn(usize) -> u64| Some(rows.iter().map(|row| f(*row as usize)).collect());
            match by {
                SortKey::CaptureDate | SortKey::Custom => of(&|row| columns.captured_at(row)),
                SortKey::ImportDate => of(&|row| columns.imported_at(row)),
                SortKey::FileName => of(&|row| (columns.name_at(row) >> 64) as u64),
                SortKey::Rating => of(&|row| u64::from(columns.tags_at(row) & tag::RATING)),
                SortKey::Flag => of(&|row| match columns.tags_at(row) & tag::FLAG {
                    tag::REJECT => 0,
                    tag::PICK => 2,
                    _ => 1,
                }),
                SortKey::Random => of(&|row| columns.id_at(row).map_or(0, |id| shuffle_rank(seed, id))),
                SortKey::FileSize => Some(self.photos_at(&rows).iter().map(|p| p.map_or(0, |p| p.file_size)).collect()),
                SortKey::EditDate => self
                    .photos_at(&rows)
                    .iter()
                    .map(|p| match p.and_then(|p| p.edited.as_deref()) {
                        None => Some(0),
                        Some(at) => (plain_time(at) == Some(at.len())).then(|| time_key(Some(at))),
                    })
                    .collect(),
            }
        };
        let sort = Sort { key: by, ascending: true, seed, ..Default::default() };
        let Some(first) = first else {
            // something doesn't fit a column: compared photo by photo
            let photos = self.photos_at(&rows);
            let mut v: Vec<(&Photo, u32)> = photos.into_iter().zip(rows).filter_map(|(p, row)| Some((p?, row))).collect();
            v.sort_by(|(a, _), (b, _)| sort.order(a, b));
            return v.into_iter().map(|(_, row)| row).collect();
        };
        let mut v: Vec<(u64, u32)> = first.into_iter().zip(rows).collect();
        // (a stable sort: it keeps rows, and so ids, in order, and takes the runs in order a library is made of as
        // they are)
        v.sort_by_key(|(key, _)| *key);
        let mut named = Vec::new();
        for run in v.chunk_by_mut(|a, b| a.0 == b.0).filter(|run| run.len() > 1) {
            self.sort_run(run, &sort, &mut named);
        }
        v.into_iter().map(|(_, row)| row).collect()
    }

    /// Sort `run`, photos that are the same in what `sort` sorts by, by what decides then: the file name first.
    fn sort_run(&self, run: &mut [(u64, u32)], sort: &Sort, named: &mut Vec<(u128, u32)>) {
        let columns = self.columns();
        named.clear();
        named.extend(run.iter().map(|(_, row)| (columns.name_at(*row as usize), *row)));
        named.sort_by_key(|(name, _)| *name);
        for same in named.chunk_by_mut(|a, b| a.0 == b.0).filter(|same| same.len() > 1) {
            let long = same.iter().any(|(_, row)| columns.tags_at(*row as usize) & tag::LONG_NAME != 0);
            // (of the same name, the row decides, but for photos of one capture time)
            if long || sort.key == SortKey::CaptureDate {
                let mut photos: Vec<(&Photo, u32)> = same.iter().filter_map(|(_, row)| Some((self.photo_at(*row)?, *row))).collect();
                photos.sort_by(|(a, _), (b, _)| cmp_name(&a.file_name, &b.file_name).then_with(|| sort.order(a, b)));
                for (to, (_, row)) in same.iter_mut().zip(photos) {
                    to.1 = row;
                }
            }
        }
        for (to, (_, row)) in run.iter_mut().zip(named) {
            to.1 = *row;
        }
    }

    fn photo_at(&self, row: u32) -> Option<&Photo> {
        self.columns().id_at(row as usize).and_then(|id| self.photo(id)).map(|p| &**p)
    }

    /// The photos of `rows`, which go up.
    fn photos_at(&self, rows: &[u32]) -> Vec<Option<&Photo>> {
        let columns = self.columns();
        if rows.len() < self.photos.len() / 16 {
            return rows.iter().map(|row| self.photo_at(*row)).collect();
        }
        // most of them: walked, which is a tenth of the work of looking each one up
        let mut photos = self.photos.iter().peekable();
        rows.iter()
            .map(|row| {
                let id = columns.id_at(*row as usize)?;
                while photos.next_if(|(at, _)| **at < id).is_some() {}
                photos.next_if(|(at, _)| **at == id).map(|(_, p)| &**p)
            })
            .collect()
    }
}

/// Put `items` in `v`, each at the place it has once all of them are in; from the first place to the last.
pub(crate) fn insert_all<T: Copy>(v: &mut Vec<T>, items: &[(usize, T)]) {
    let Some((_, any)) = items.first() else { return };
    let mut end = v.len();
    v.resize(end + items.len(), *any);
    // from the last one back, moving what stands after each to its place
    for (n, (at, item)) in items.iter().enumerate().rev() {
        let from = at.saturating_sub(n).min(end);
        v.copy_within(from..end, from + n + 1);
        if let Some(to) = v.get_mut(from + n) {
            *to = *item;
        }
        end = from;
    }
}

impl Columns {
    /// The rows that have a photo.
    pub(crate) fn live(&self) -> impl Iterator<Item = usize> {
        self.chunks
            .iter()
            .enumerate()
            .flat_map(|(at, c)| c.tags.iter().enumerate().filter(|(_, t)| **t & tag::LIVE != 0).map(move |(i, _)| at * super::ROWS + i))
    }

    /// Add the photos of those `rows` that are `wanted` to `out`, in that order or from the last to the first.
    pub(crate) fn ids_into(&self, out: &mut Vec<PhotoId>, rows: &[u32], forwards: bool, wanted: impl Fn(usize) -> bool) {
        let id = |row: &u32| Some(*row as usize).filter(|row| wanted(*row)).and_then(|row| self.id_at(row));
        if forwards {
            out.extend(rows.iter().filter_map(id));
        } else {
            out.extend(rows.iter().rev().filter_map(id));
        }
    }
}
