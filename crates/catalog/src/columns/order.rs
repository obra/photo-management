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
        self.order_of(&mut self.kept.orders.lock(), by, if by == SortKey::Random { seed } else { 0 })
    }

    /// [`Catalog::order`] with the orders `kept` so far.
    fn order_of(&self, kept: &mut Vec<Order>, by: SortKey, seed: u64) -> Arc<Vec<u32>> {
        let columns = self.columns();
        let found = kept.iter().position(|o| (o.by, o.seed, o.generation) == (by, seed, columns.generation)).map(|at| kept.remove(at));
        let order = found.and_then(|o| self.brought_up(o)).unwrap_or_else(|| {
            let mostly_same = match by {
                SortKey::Rating | SortKey::Flag => true,
                SortKey::ImportDate => !columns.any(tag::ODD_IMPORTED),
                _ => false,
            };
            let rows = if mostly_same {
                // Then their names decide between most photos, and the order by name is one that is asked for too.
                let named = self.order_of(kept, SortKey::FileName, 0);
                let first = |row: usize| if by == SortKey::ImportDate { columns.imported_at(row) } else { rank(by, columns, row) };
                let mut v: Vec<(u64, u32)> = named.iter().map(|row| (first(*row as usize), *row)).collect();
                sort_by_key(&mut v, |(rank, _)| *rank);
                v.into_iter().map(|(_, row)| row).collect()
            } else {
                let mut live = Vec::with_capacity(columns.len());
                live.extend(columns.live().map(|row| row as u32));
                self.sorted(live, by, seed)
            };
            let rows = Arc::new(rows);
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
        back.sort_by(|a, b| sort.order_in(a, b, self));
        let before = |row: &u32, p: &Photo| {
            let other = columns.id_at(*row as usize).and_then(|id| self.photo(id));
            other.is_some_and(|other| sort.order_in(other, p, self).is_lt())
        };
        let items: Vec<(usize, u32)> = back
            .iter()
            .enumerate()
            .filter_map(|(n, p)| Some((rows.partition_point(|row| before(row, p)) + n, u32::try_from(columns.row_of(p.id)?).ok()?)))
            .collect();
        rearrange(rows, &[], &items);
        Some(order)
    }

    /// `rows` (from the lowest up) in the order by `by`.
    pub(crate) fn sorted(&self, rows: Vec<u32>, by: SortKey, seed: u64) -> Vec<u32> {
        let columns = self.columns();
        let odd = tag::ODD_NAME | if by == SortKey::ImportDate { tag::ODD_IMPORTED } else { 0 };
        let first: Option<Vec<u64>> = if columns.any(odd) && rows.iter().any(|row| columns.tags_at(*row as usize) & odd != 0) {
            None
        } else {
            let of = |f: &dyn Fn(usize) -> u64| Some(rows.iter().map(|row| f(*row as usize)).collect());
            match by {
                SortKey::CaptureDate | SortKey::Custom => of(&|row| columns.captured_at(row)),
                SortKey::ImportDate => of(&|row| columns.imported_at(row)),
                SortKey::FileName => of(&|row| (columns.name_at(row) >> 64) as u64),
                SortKey::Rating | SortKey::Flag => of(&|row| rank(by, columns, row)),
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
            v.sort_by(|(a, _), (b, _)| sort.order_in(a, b, self));
            return v.into_iter().map(|(_, row)| row).collect();
        };
        let mut v: Vec<(u64, u32)> = first.into_iter().zip(rows).collect();
        // (a stable sort: it keeps rows, and so ids, in order, and takes the runs in order a library is made of as
        // they are)
        sort_by_key(&mut v, |(key, _)| *key);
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
        sort_by_key(named, |(name, _)| *name);
        for same in named.chunk_by_mut(|a, b| a.0 == b.0).filter(|same| same.len() > 1) {
            let long = same.iter().any(|(_, row)| columns.tags_at(*row as usize) & tag::LONG_NAME != 0);
            // (of the same name, the row decides, but for photos of one capture time)
            if long || sort.key == SortKey::CaptureDate {
                let mut photos: Vec<(&Photo, u32)> = same.iter().filter_map(|(_, row)| Some((self.photo_at(*row)?, *row))).collect();
                photos.sort_by(|(a, _), (b, _)| cmp_name(&a.file_name, &b.file_name).then_with(|| sort.order_in(a, b, self)));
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

/// Where the rating, or the flag, of a photo with these tags puts it.
fn rank(by: SortKey, columns: &Columns, row: usize) -> u64 {
    let tags = columns.tags_at(row);
    if by == SortKey::Rating {
        return u64::from(tags & tag::RATING);
    }
    let flag = if tags & tag::PAIR == tag::PAIRED { columns.exposure_flag_at(row) } else { tags & tag::FLAG };
    match flag {
        tag::REJECT => 0,
        tag::PICK => 2,
        _ => 1,
    }
}

/// Sort `v` by `key`, photos of the same key staying as they are. Parts of it are sorted side by side when there is enough
/// to sort.
pub(super) fn sort_by_key<T: Send, K: Ord>(v: &mut [T], key: impl Fn(&T) -> K + Sync) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        // (asking how many threads there can be takes longer than most of these sorts)
        let parts = v.len() / 50_000;
        let threads = if parts > 1 { std::thread::available_parallelism().map_or(1, |n| n.get()).min(8).min(parts) } else { 1 };
        if threads > 1 && !v.is_sorted_by_key(&key) {
            let mut parts = v.chunks_mut(v.len().div_ceil(threads));
            let (key, first) = (&key, parts.next());
            std::thread::scope(|scope| {
                for part in parts {
                    // (one that couldn't be started leaves its part to the sort below)
                    let _ = std::thread::Builder::new().name("lc-sort".into()).spawn_scoped(scope, move || part.sort_by_key(key));
                }
                if let Some(first) = first {
                    first.sort_by_key(key);
                }
            });
        }
    }
    // (parts that are in order are only merged)
    v.sort_by_key(key);
}

/// Take what is at the places `removed` out of `v` and put `inserted` in, each at the place it has once all of them are
/// in; both from the first place to the last. What stands before the first change and after the last stays where it is
/// when as many come as go.
pub(crate) fn rearrange<T: Copy>(v: &mut Vec<T>, removed: &[usize], inserted: &[(usize, T)]) {
    let len = v.len();
    let (mut removed, mut places) = (removed.iter().copied().peekable(), inserted.iter().map(|(at, _)| *at).peekable());
    // the stretches that stay together: from where, to where, how many
    let mut moves: Vec<(usize, usize, usize)> = Vec::new();
    let (mut from, mut to) = (0, 0);
    loop {
        while removed.next_if_eq(&from).is_some() {
            from += 1;
        }
        while places.next_if_eq(&to).is_some() {
            to += 1;
        }
        let n = removed.peek().map_or(len, |at| *at).min(len).saturating_sub(from).min(places.peek().map_or(usize::MAX, |at| at.saturating_sub(to)));
        if n == 0 {
            break;
        }
        moves.push((from, to, n));
        (from, to) = (from + n, to + n);
    }
    let total = to + places.count();
    if let Some((_, any)) = inserted.first() {
        v.resize(len.max(total), *any);
    }
    // One that moves up goes where nothing stands that is still to move, when those before it went first; and one that
    // moves down when those after it did.
    moves.iter().filter(|(from, to, _)| to < from).for_each(|(from, to, n)| v.copy_within(*from..from + n, *to));
    moves.iter().rev().filter(|(from, to, _)| to > from).for_each(|(from, to, n)| v.copy_within(*from..from + n, *to));
    for (at, item) in inserted {
        if let Some(to) = v.get_mut(*at) {
            *to = *item;
        }
    }
    v.truncate(total);
}

impl Columns {
    /// The rows that have a photo.
    pub(crate) fn live(&self) -> impl Iterator<Item = usize> {
        self.chunks
            .iter()
            .enumerate()
            .flat_map(|(at, c)| c.tags.iter().enumerate().filter(|(_, t)| **t & tag::LIVE != 0).map(move |(i, _)| at * super::ROWS + i))
    }

    /// Whether a row has one of `tags`.
    pub(crate) fn any(&self, tags: u32) -> bool {
        self.chunks.iter().any(|c| c.tags.iter().fold(0, |all, t| all | t) & tags != 0)
    }

    /// Add the photos of those `rows` that are `wanted` to `out`, in that order or from the last to the first.
    pub(crate) fn ids_into(&self, out: &mut Vec<PhotoId>, rows: &[u32], forwards: bool, wanted: impl Fn(usize) -> bool) {
        // (mostly a row's id is the first one's and as many more, which saves looking it up)
        let first = self.first_of_all();
        let id = |row: &u32| {
            let row = *row as usize;
            if wanted(row) { first.map(|first| PhotoId(first.0 + row as u64)).or_else(|| self.id_at(row)) } else { None }
        };
        if forwards {
            out.extend(rows.iter().filter_map(id));
        } else {
            out.extend(rows.iter().rev().filter_map(id));
        }
    }
}
