//! Changing a few photos of an album without repeating its whole list ([`Op::ChangeAlbumPhotos`]): adding one photo to
//! an album of 100,000 used to log all 100,001 numbers, and its undo the 100,000 before.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::{Album, AlbumId, Catalog, CatalogError, Op, PhotoId, Result};

/// Photos that stand next to each other in an album's list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlbumRun {
    /// Where the first of them is in the list once the change is made (past its end: at the end).
    pub at: usize,
    pub photos: Vec<PhotoId>,
}

/// `list` with every run in its place.
fn put_in(list: impl Iterator<Item = PhotoId>, runs: &[AlbumRun]) -> Vec<PhotoId> {
    let mut rest = list;
    let mut out = Vec::new();
    for run in runs {
        while out.len() < run.at {
            let Some(p) = rest.next() else { break };
            out.push(p);
        }
        out.extend_from_slice(&run.photos);
    }
    out.extend(rest);
    out
}

/// Where the photos of `list` that are among `ids` stand in it.
fn runs_of(list: &[PhotoId], ids: &HashSet<PhotoId>) -> Vec<AlbumRun> {
    let mut runs: Vec<AlbumRun> = Vec::new();
    for (at, p) in list.iter().enumerate().filter(|(_, p)| ids.contains(p)) {
        match runs.last_mut() {
            Some(run) if run.at + run.photos.len() == at => run.photos.push(*p),
            _ => runs.push(AlbumRun { at, photos: vec![*p] }),
        }
    }
    runs
}

impl Album {
    /// The op that adds `photos` at the end of the album, those that are in it already left out. `None`: all of them are.
    pub fn add_op(&self, photos: &[PhotoId]) -> Option<Op> {
        let mut there: HashSet<PhotoId> = self.photos.iter().copied().collect();
        let photos: Vec<PhotoId> = photos.iter().copied().filter(|p| there.insert(*p)).collect();
        (!photos.is_empty()).then(|| Op::ChangeAlbumPhotos { id: self.id, out: Vec::new(), put: vec![AlbumRun { at: self.photos.len(), photos }] })
    }

    /// The op that takes `photos` out of the album. `None`: none of them is in it.
    pub fn remove_op(&self, photos: &[PhotoId]) -> Option<Op> {
        let gone: HashSet<PhotoId> = photos.iter().copied().collect();
        let out: Vec<PhotoId> = self.photos.iter().copied().filter(|p| gone.contains(p)).collect();
        (!out.is_empty()).then(|| Op::ChangeAlbumPhotos { id: self.id, out, put: Vec::new() })
    }
}

impl Catalog {
    /// Apply [`Op::ChangeAlbumPhotos`]: what isn't in the album can't be taken out, and what stays in it isn't put in
    /// again, so the inverse puts back exactly what changed.
    pub(crate) fn change_album_photos(&mut self, id: AlbumId, out: Vec<PhotoId>, mut put: Vec<AlbumRun>) -> Result<Op> {
        let a = self.albums.get_mut(&id).ok_or(CatalogError::NoAlbum(id))?;
        let gone: HashSet<PhotoId> = out.into_iter().collect();
        let mut there: HashSet<PhotoId> = a.photos.iter().copied().filter(|p| !gone.contains(p)).collect();
        for run in &mut put {
            run.photos.retain(|p| there.insert(*p));
        }
        if (a.folder || a.smart.is_some()) && !there.is_empty() {
            return Err(CatalogError::Invalid(if a.folder { "folders can't hold photos" } else { "smart albums update automatically" }.into()));
        }
        put.sort_by_key(|run| run.at);
        let taken = runs_of(&a.photos, &gone);
        // These photos may match an album filter differently even though their own records did
        // not change. Remember only the actual inserted/removed (including moved) photos.
        let mut moved: Vec<_> = taken.iter().chain(&put).flat_map(|run| run.photos.iter().copied()).collect();
        moved.sort_unstable();
        moved.dedup();
        a.photos = put_in(a.photos.iter().copied().filter(|p| !gone.contains(p)), &put);
        self.index.album_changed(id, Some(&a.photos));
        // photos taken out leave the custom order: added again, they go at the end
        let order: Vec<PhotoId> = a.photo_order.iter().copied().filter(|p| there.contains(p)).collect();
        let back = Op::ChangeAlbumPhotos { id, out: put.into_iter().flat_map(|run| run.photos).collect(), put: taken };
        let inverse = if order.len() == a.photo_order.len() {
            back
        } else {
            let order = std::mem::replace(&mut a.photo_order, order);
            Op::Batch { ops: vec![back, Op::SetAlbumPhotoOrder { id, order }] }
        };
        self.touch_album_members(&moved);
        Ok(inverse)
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn album(photos: Vec<u64>, order: Vec<u64>) -> (Catalog, AlbumId) {
        let mut c = Catalog::new();
        let id = c.alloc_album_id();
        let ids = |v: Vec<u64>| v.into_iter().map(PhotoId).collect::<Vec<_>>();
        let mut a = Album::new(id, "Best");
        a.photos = ids(photos);
        a.photo_order = ids(order);
        c.apply(Op::AddAlbum { album: a }).unwrap();
        (c, id)
    }

    fn distinct() -> impl Strategy<Value = Vec<u64>> {
        proptest::collection::hash_set(1u64..30, 0..20).prop_map(|s| s.into_iter().collect())
    }

    proptest! {
        /// Whatever is taken out and put in, and wherever, undo brings the album back exactly, its custom order
        /// included, and redo makes the same change again.
        #[test]
        fn undo_and_redo_are_exact(
            photos in distinct(),
            ordered in 0usize..20,
            out in proptest::collection::vec(1u64..30, 0..10),
            put in proptest::collection::vec((0usize..40, proptest::collection::vec(1u64..60, 0..5)), 0..4),
        ) {
            let order = photos.iter().rev().take(ordered).copied().collect();
            let (mut c, id) = album(photos, order);
            let before = c.album(id).unwrap().clone();
            let put = put.into_iter().map(|(at, photos)| AlbumRun { at, photos: photos.into_iter().map(PhotoId).collect() }).collect();
            let undo = c.apply(Op::ChangeAlbumPhotos { id, out: out.into_iter().map(PhotoId).collect(), put }).unwrap();
            let after = c.album(id).unwrap().clone();
            let distinct: HashSet<_> = after.photos.iter().collect();
            prop_assert_eq!(distinct.len(), after.photos.len(), "no photo twice");
            let redo = c.apply(undo).unwrap();
            prop_assert_eq!(c.album(id).unwrap(), &before);
            c.apply(redo).unwrap();
            prop_assert_eq!(c.album(id).unwrap(), &after);
        }
    }

    #[test]
    fn adding_one_photo_to_a_large_album_logs_only_it() {
        let (mut c, id) = album((1..=20_000).collect(), Vec::new());
        let whole = serde_json::to_string(c.album(id).unwrap()).unwrap().len();
        let op = c.album(id).unwrap().add_op(&[PhotoId(5), PhotoId(30_000)]).unwrap();
        let undo = c.apply(op.clone()).unwrap();
        assert_eq!(c.album(id).unwrap().photos.last(), Some(&PhotoId(30_000)), "at the end");
        for op in [op, undo] {
            assert!(serde_json::to_string(&op).unwrap().len() * 100 < whole);
        }
        assert!(c.album(id).unwrap().add_op(&[PhotoId(5)]).is_none(), "in it already");
    }
}
