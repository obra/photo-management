//! A list brought up to date is the list worked out anew.

use std::collections::HashSet;

use proptest::prelude::*;

use crate::columns::tests::{Dice, filter, library, op, sort};
use crate::rules::set_now;
use crate::{
    AlbumId, Catalog, Filter, Flag, ListPatch, Listing, Match, MediaKind, Op, Photo, PhotoId, Refreshed, Rule, RuleSet, Sort, SortKey, Source, Stack,
    StackId,
};

fn anew(c: &Catalog, f: &Filter, sort: &Sort, stacked: bool) -> Vec<PhotoId> {
    let found = c.query(f, sort);
    if stacked { c.arrange_stacks(&found) } else { found }
}

fn shot(id: u64, minute: u64) -> Photo {
    let name = format!("a{id}.jpg");
    let mut p = Photo::new(PhotoId(id), Source::File { path: format!("/p/{name}") }, &name, "JPEG", 60, 40, "2026-01-02T00:00:00");
    p.captured = Some(format!("2026-01-01T{:02}:{:02}:00", minute / 60, minute % 60));
    p
}

/// `n` photos, a minute apart.
fn roll(n: u64) -> Catalog {
    let mut c = Catalog::new();
    c.apply(Op::Batch { ops: (1..=n).map(|id| Op::AddPhoto { photo: Box::new(shot(id, id)) }).collect() }).unwrap();
    c
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(400))]

    /// Any list, stacks arranged or not, after any ops; whoever applies the patches it gives has the same list.
    #[test]
    fn a_list_followed_is_the_list_asked_for_again(seed in any::<u64>()) {
        set_now(Some("2016-05-20T10:00:00".into()));
        let d = &mut Dice(seed);
        let mut c = library(d);
        let mut lists: Vec<(Filter, Sort, bool, Listing, Vec<PhotoId>)> = (0..12)
            .map(|i| {
                let (f, sort, stacked) = (filter(d, i % 4), sort(d), !d.one_in(3));
                let list = Listing::of(&c, f.clone(), sort, stacked);
                let beside = list.photos().to_vec();
                (f, sort, stacked, list, beside)
            })
            .collect();
        for step in 0..12 {
            for _ in 0..=d.roll(3) {
                let next = op(d, &c);
                c.apply(next).ok();
            }
            for (f, sort, stacked, list, beside) in &mut lists {
                let was = beside.clone();
                let how = list.refresh(&c, None);
                match &how {
                    Refreshed::Same => {}
                    Refreshed::Patched(patch) => patch.apply(beside),
                    Refreshed::Anew => *beside = list.photos().to_vec(),
                }
                let want = anew(&c, f, sort, *stacked);
                prop_assert_eq!(&**list.photos(), &want, "step {}: {:?} {:?} {:?}, was {:?}", step, f, sort, how, was);
                prop_assert_eq!(&*beside, &want, "step {}: {:?} from {:?}", step, how, was);
                prop_assert_eq!(&**list.found(), &c.query(f, sort));
            }
        }
    }

    /// What a filter says it reads of a photo is all it reads: while nothing outside the photos changed that it asks about, a
    /// photo that matches after an op and didn't before, or the other way round, is among those to ask again.
    #[test]
    fn a_photo_that_matches_differently_is_one_to_ask(seed in any::<u64>()) {
        set_now(Some("2016-05-20T10:00:00".into()));
        let d = &mut Dice(seed);
        let mut c = library(d);
        let filters: Vec<Filter> = (0..16).map(|i| filter(d, 1 + i % 3)).collect();
        for _ in 0..12 {
            let was: Vec<HashSet<PhotoId>> = filters.iter().map(|f| c.query(f, &Sort::default()).into_iter().collect()).collect();
            let outside: Vec<_> = filters.iter().map(|f| f.outside(&c)).collect();
            let revision = c.revision;
            let next = op(d, &c);
            c.apply(next.clone()).ok();
            for ((f, was), _) in filters.iter().zip(was).zip(outside).filter(|((f, _), outside)| f.outside(&c) == *outside) {
                let Some(asked) = c.photos_to_ask_since(revision, f.reads(&c)) else { continue };
                let now: HashSet<PhotoId> = c.query(f, &Sort::default()).into_iter().collect();
                for id in was.symmetric_difference(&now) {
                    prop_assert!(asked.contains(id), "{:?} after {:?}: {:?} reads {:?}", id, next, f, f.reads(&c));
                }
            }
        }
    }

    /// A list that keeps the photos it had keeps them through any edits, as a query that keeps them does.
    #[test]
    fn a_list_that_keeps_its_photos_is_the_query_that_keeps_them(seed in any::<u64>()) {
        set_now(Some("2016-05-20T10:00:00".into()));
        let d = &mut Dice(seed);
        let mut c = library(d);
        let (narrow, within, sort) = (filter(d, 2), filter(d, 1), sort(d));
        let mut list = Listing::of(&c, narrow.clone(), sort, false);
        for _ in 0..12 {
            let had: HashSet<PhotoId> = list.photos().iter().copied().collect();
            let next = op(d, &c);
            c.apply(next).ok();
            list.refresh(&c, Some(&within));
            prop_assert_eq!(&**list.photos(), &c.query_keeping(&narrow, &sort, &had, &within));
        }
        list.refresh(&c, None);
        prop_assert_eq!(&**list.photos(), &c.query(&narrow, &sort));
    }
}

/// A patch leaves out the photos that stand still, whatever else moves round them.
#[test]
fn a_patch_names_only_what_moved() {
    let mut c = roll(9);
    let mut list = Listing::of(&c, Filter::default(), Sort { ascending: true, ..Default::default() }, true);
    // a photo goes to the end, another is deleted, a third is only rated
    c.apply(Op::SetCaptured { id: PhotoId(3), captured: Some("2027-01-01T00:00:00".into()) }).unwrap();
    c.apply(Op::SetDeleted { id: PhotoId(6), deleted: true }).unwrap();
    c.apply(Op::SetRating { id: PhotoId(5), rating: 3 }).unwrap();
    let patch = ListPatch { removed: vec![2, 5], inserted: vec![(7, PhotoId(3))] };
    assert_eq!(list.refresh(&c, None), Refreshed::Patched(patch));
    // and what the list doesn't read changes nothing of it
    c.apply(Op::SetFlag { id: PhotoId(1), flag: Flag::Pick }).unwrap();
    let before = list.photos().clone();
    assert_eq!(list.refresh(&c, None), Refreshed::Same);
    assert!(std::sync::Arc::ptr_eq(&before, list.photos()));
}

/// Opening a stack puts its photos in after the one shown, and closing it takes them out; the others stay where they are.
#[test]
fn a_stack_opens_and_closes_by_a_patch() {
    let mut c = roll(9);
    let photos = vec![PhotoId(4), PhotoId(3), PhotoId(5)];
    c.apply(Op::AddStack { stack: Stack { id: StackId(1), photos: photos.clone(), collapsed: true } }).unwrap();
    let mut list = Listing::of(&c, Filter::default(), Sort { ascending: true, ..Default::default() }, true);
    let closed = list.photos().clone();
    let open = |collapsed| Op::SetStack { id: StackId(1), photos: photos.clone(), collapsed };
    c.apply(open(false)).unwrap();
    let patch = ListPatch { removed: vec![], inserted: vec![(3, PhotoId(3)), (4, PhotoId(5))] };
    assert_eq!(list.refresh(&c, None), Refreshed::Patched(patch));
    c.apply(open(true)).unwrap();
    assert_eq!(list.refresh(&c, None), Refreshed::Patched(ListPatch { removed: vec![3, 4], inserted: vec![] }));
    assert_eq!(list.photos(), &closed);
}

/// A smart album's rules, and what those test, are read by a filter that shows it.
#[test]
fn a_filter_reads_what_its_album_reads() {
    let mut c = roll(3);
    let rule = Rule::Field { field: "flag".into(), op: "is".into(), value: serde_json::json!("pick") };
    let smart = Filter { rule_set: Some(RuleSet { mode: Match::All, rules: vec![rule] }), ..Default::default() };
    c.apply(Op::AddAlbum { album: crate::Album { smart: Some(Box::new(smart)), ..crate::Album::new(AlbumId(1), "Picks") } }).unwrap();
    let mut list = Listing::of(&c, Filter { album: Some(AlbumId(1)), kind: Some(MediaKind::Image), ..Default::default() }, Sort::default(), false);
    assert!(list.photos().is_empty());
    c.apply(Op::SetFlag { id: PhotoId(2), flag: Flag::Pick }).unwrap();
    assert_eq!(list.refresh(&c, None), Refreshed::Patched(ListPatch { removed: vec![], inserted: vec![(0, PhotoId(2))] }));
    let rules = Box::new(Filter { flag: Some(Flag::None), ..Default::default() });
    c.apply(Op::SetAlbumRules { id: AlbumId(1), rules }).unwrap();
    assert_eq!(list.refresh(&c, None), Refreshed::Anew);
    assert_eq!(**list.photos(), vec![PhotoId(3), PhotoId(1)]);
    assert_eq!(c.photos_changed_since(c.revision, Sort { key: SortKey::Rating, ..Default::default() }.reads()), Some(vec![]));
}

/// A batch larger than change history must not strand a stale list, even when all photos
/// cross the rating threshold together. Verify the refreshed list with an arithmetic oracle.
#[test]
fn a_large_batch_refreshes_every_changed_photo() {
    let mut c = Catalog::new();
    // Repeated valid capture times also exercise the tie breakers.
    c.apply(Op::Batch { ops: (1..=8300).map(|id| Op::AddPhoto { photo: Box::new(shot(id, id % 24)) }).collect() }).unwrap();
    let filter = Filter { text: "rating:4+".into(), ..Default::default() };
    let sort = Sort { ascending: true, ..Default::default() };
    let mut list = Listing::of(&c, filter, sort, false);
    assert!(list.photos().is_empty());
    c.apply(Op::Batch { ops: (1..=8300).map(|id| Op::SetRating { id: PhotoId(id), rating: if id % 2 == 0 { 5 } else { 3 } }).collect() }).unwrap();
    list.refresh(&c, None);
    let mut got = list.photos().to_vec();
    got.sort_unstable();
    assert_eq!(got, (2..=8300).step_by(2).map(PhotoId).collect::<Vec<_>>());
}

/// Delta album edits update cached filtered lists as well as the catalog's membership index.
/// The same applies to undo of a delta: neither adding nor removing a photo mutates its record.
#[test]
fn album_delta_membership_refreshes_existing_listing() {
    let mut c = roll(3);
    let album_id = AlbumId(1);
    let mut album = crate::Album::new(album_id, "Album");
    album.photos.push(PhotoId(1));
    c.apply(Op::AddAlbum { album }).unwrap();
    let filter = Filter { album: Some(album_id), ..Default::default() };
    let sort = Sort::default();
    let mut list = Listing::of(&c, filter.clone(), sort, false);
    let mut followed = c.query(&filter, &sort);
    assert_eq!(*list.photos().as_ref(), vec![PhotoId(1)]);

    let mut apply = |c: &mut Catalog, op: Op| {
        let revision = c.revision;
        let inverse = c.apply(op).unwrap();
        list.refresh(c, None);
        let touched = c.touched_since(revision).unwrap();
        followed = c.follow(&followed, &touched, &filter, &sort, None);
        assert_eq!(*list.photos().as_ref(), c.query(&filter, &sort));
        assert_eq!(followed, c.query(&filter, &sort));
        inverse
    };
    let add = c.album(album_id).unwrap().add_op(&[PhotoId(2)]).unwrap();
    let undo_add = apply(&mut c, add);
    let remove = c.album(album_id).unwrap().remove_op(&[PhotoId(1)]).unwrap();
    let undo_remove = apply(&mut c, remove);
    apply(&mut c, undo_remove);
    apply(&mut c, undo_add);
    assert_eq!(c.query(&filter, &sort), vec![PhotoId(1)]);
}

/// A renamed album may stop matching one name term and start matching another.
#[test]
fn an_album_name_moving_between_search_terms_invalidates_the_listing() {
    let mut c = roll(2);
    let id = AlbumId(1);
    c.apply(Op::AddAlbum { album: crate::Album { photos: vec![PhotoId(1)], ..crate::Album::new(id, "Old") } }).unwrap();
    let filter = Filter { text: "album:old -album:new".into(), ..Default::default() };
    let sort = Sort::default();
    let mut list = Listing::of(&c, filter.clone(), sort, false);
    assert_eq!(list.photos().as_slice(), &[PhotoId(1)]);
    c.apply(Op::RenameAlbum { id, name: "New".into() }).unwrap();
    assert!(c.query(&filter, &sort).is_empty());
    list.refresh(&c, None);
    assert!(list.photos().is_empty());
}

/// Old or damaged catalogs can contain a self-referencing smart album. Its
/// rules may look satisfied if evaluated directly, but the album itself is empty.
#[test]
fn named_search_respects_the_smart_album_loop_guard() {
    let mut c = roll(2);
    let id = AlbumId(1);
    let rules = RuleSet { mode: Match::Any, rules: vec![Rule::Field { field: "album".into(), op: "isNot".into(), value: serde_json::json!(id.0) }] };
    c.apply(Op::AddAlbum {
        album: crate::Album { smart: Some(Box::new(Filter { rule_set: Some(rules), ..Default::default() })), ..crate::Album::new(id, "Best") },
    })
    .unwrap();
    let filter = Filter { text: "album:best".into(), ..Default::default() };
    assert!(c.photos().all(|p| !filter.matches(p, &c)));
    assert!(c.query(&filter, &Sort::default()).is_empty());
    assert!(Listing::of(&c, filter, Sort::default(), false).photos().is_empty());
}

#[test]
fn worker_listing_cancellation_never_publishes_partial_rows() {
    let c = roll(8_300);
    let checked = std::cell::Cell::new(0);
    let cancelled = || {
        checked.set(checked.get() + 1);
        checked.get() > 2
    };
    assert!(Listing::of_while(&c, Filter::default(), Sort::default(), true, &cancelled).is_none());
    let list = Listing::of_while(&c, Filter::default(), Sort::default(), true, &|| false).unwrap();
    assert_eq!(list.photos().as_slice(), c.arrange_stacks(&c.query(&Filter::default(), &Sort::default())));
}

/// A view-only predicate must not disappear after a smart album is saved/replayed.
#[test]
fn a_transient_import_constraint_cannot_be_persisted_as_an_album_rule() {
    let mut c = roll(2);
    let id = AlbumId(1);
    let rules = Filter { source_import: Some(7), ..Default::default() };
    let album = crate::Album { smart: Some(Box::new(rules)), ..crate::Album::new(id, "Transient") };
    assert!(c.apply(Op::AddAlbum { album }).is_err());
    assert!(c.album(id).is_none());
}
