use super::*;

fn scope(library: Arc<()>, members: BTreeSet<PhotoId>) -> Scope {
    Scope {
        library,
        revision: 10,
        members,
        source: LibrarySource::All,
        filter: Filter::default(),
        sort: Sort::default(),
        library_folder: None,
        explicit: None,
    }
}

#[test]
fn owner_tickets_are_not_forgeable_across_scopes_or_requests() {
    let mut a = Owner::default();
    let mut b = Owner::default();
    let model = ModelSpace::new(2).unwrap();
    let members = BTreeSet::from([PhotoId(5), PhotoId(9)]);
    let library = Arc::new(());
    let scope = scope(library, members);
    a.begin(scope.clone(), model).unwrap();
    b.begin(scope.clone(), model).unwrap();
    let first = a.issue(PhotoId(5)).unwrap();
    let foreign = b.issue(PhotoId(5)).unwrap();
    assert_eq!(a.take(&foreign), Err(Refusal::Stale));
    assert_eq!(a.issue(PhotoId(9)).err(), Some(Refusal::Busy));
    a.take(&first).unwrap();
    assert_eq!(a.take(&first), Err(Refusal::Stale));
    assert_eq!(a.issue(PhotoId(12)).err(), Some(Refusal::OutsideScope));
    let old = a.issue(PhotoId(5)).unwrap();
    a.withdraw();
    a.begin(scope, model).unwrap();
    let new = a.issue(PhotoId(5)).unwrap();
    assert_eq!(a.take(&old), Err(Refusal::Stale));
    a.take(&new).unwrap();
}

#[test]
fn model_space_and_vector_normalization_fail_closed() {
    assert!(ModelSpace::new(0).is_none());
    assert!(ModelSpace::new(769).is_none());
    let model = ModelSpace::new(2).unwrap();
    assert_eq!(model.normalize(&[1., 0., 0.]).err(), Some(Refusal::BadVector));
    assert_eq!(model.normalize(&[0., 0.]).err(), Some(Refusal::BadVector));
    assert_eq!(model.normalize(&[f32::NAN, 1.]).err(), Some(Refusal::BadVector));
    assert_eq!(model.normalize(&[f32::INFINITY, 1.]).err(), Some(Refusal::BadVector));
    assert_eq!(model.normalize(&[3., 4.]).unwrap().0, vec![0.6, 0.8]);
}

#[test]
fn scope_caps_do_not_truncate_or_synthesize_empty_authority() {
    let mut owner = Owner::default();
    let model = ModelSpace::new(2).unwrap();
    let library = Arc::new(());
    let oversized = scope(library.clone(), (1..=513).map(PhotoId).collect());
    assert_eq!(owner.begin(oversized, model), Err(Refusal::Capacity));
    assert_eq!(owner.issue(PhotoId(1)).err(), Some(Refusal::Inactive));
    let scope = scope(library, BTreeSet::new());
    owner.begin(scope, model).unwrap();
    assert_eq!(owner.issue(PhotoId(1)).err(), Some(Refusal::OutsideScope));
}

#[test]
fn exact_scope_does_not_confuse_equal_members_from_different_sources() {
    let a = scope(Arc::new(()), BTreeSet::from([PhotoId(1)]));
    let mut b = a.clone();
    b.source = LibrarySource::Picks;
    assert!(!a.same(&b));
    b = a.clone();
    b.filter.rating = 1;
    assert!(!a.same(&b));
    b = a.clone();
    b.library = Arc::new(());
    assert!(!a.same(&b));
}

#[test]
fn normalization_and_exact_dot_keep_f64_bounds_even_at_f32_extremes() {
    let model = ModelSpace::new(2).unwrap();
    let tiny = f32::from_bits(1);
    assert_eq!(model.normalize(&[tiny, 0.]).unwrap().0, vec![1.0, 0.0]);
    let large = model.normalize(&[f32::MAX, f32::MAX]).unwrap();
    let norm = large.0.iter().map(|v| v * v).sum::<f64>();
    assert!((norm - 1.0).abs() < 1e-12);
    assert_eq!(large.0.len(), 2);
}

#[test]
fn exact_index_filters_before_limit_and_ties_follow_exposure_id() {
    let model = ModelSpace::new(2).unwrap();
    let mut index = RowIndex::new();
    // The strongest hit is ineligible. Two eligible ties arrive backwards;
    // another eligible exposure has no committed row at all.
    index.insert(PhotoId(99), model.normalize(&[1., 0.]).unwrap(), ()).unwrap();
    index.insert(PhotoId(8), model.normalize(&[3., 4.]).unwrap(), ()).unwrap();
    index.insert(PhotoId(2), model.normalize(&[3., 4.]).unwrap(), ()).unwrap();
    index.insert(PhotoId(7), model.normalize(&[-1., 0.]).unwrap(), ()).unwrap();
    let eligible = BTreeSet::from([PhotoId(2), PhotoId(7), PhotoId(8), PhotoId(10)]);
    let query = model.normalize(&[1., 0.]).unwrap();
    let one = index.rank_exact(&eligible, &query, 1).unwrap();
    assert_eq!((one.eligible, one.covered, one.unsearchable), (4, 3, 1));
    assert_eq!(one.hits, vec![RankedHit { member: PhotoId(2), score: 0.6 }]);
    let all = index.rank_exact(&eligible, &query, 8).unwrap();
    assert_eq!(all.hits.iter().map(|h| h.member).collect::<Vec<_>>(), vec![PhotoId(2), PhotoId(8), PhotoId(7)]);
    let absent = index.rank_exact(&BTreeSet::from([PhotoId(10)]), &query, 1).unwrap();
    assert_eq!((absent.eligible, absent.covered, absent.unsearchable), (1, 0, 1));
    assert!(absent.hits.is_empty());
    assert_eq!(index.rank_exact(&eligible, &query, 0).err(), Some(Refusal::BadLimit));
    assert_eq!(index.rank_exact(&eligible, &query, 9).err(), Some(Refusal::BadLimit));
}

#[test]
fn row_capacity_and_vector_space_are_exact_not_truncated() {
    let model = ModelSpace::new(2).unwrap();
    let mut index = RowIndex::new();
    for id in 0..512 {
        index.insert(PhotoId(id), model.normalize(&[1., 0.]).unwrap(), ()).unwrap();
    }
    assert_eq!(index.insert(PhotoId(512), model.normalize(&[1., 0.]).unwrap(), ()).err(), Some(Refusal::Capacity));
    assert_eq!(index.rows.len(), 512);
    index.insert(PhotoId(0), model.normalize(&[0., 1.]).unwrap(), ()).unwrap();
    assert_eq!(index.rows.len(), 512);
    let q = ModelSpace::new(1).unwrap().normalize(&[1.]).unwrap();
    assert_eq!(index.rank_exact(&BTreeSet::from([PhotoId(0)]), &q, 1).err(), Some(Refusal::BadVector));
}

#[test]
fn query_ticket_is_distinct_bounded_and_single_use() {
    let mut owner = Owner::default();
    let mut foreign_owner = Owner::default();
    let model = ModelSpace::new(2).unwrap();
    let scope = scope(Arc::new(()), BTreeSet::from([PhotoId(5), PhotoId(9)]));
    owner.begin(scope.clone(), model).unwrap();
    foreign_owner.begin(scope.clone(), model).unwrap();
    assert_eq!(owner.issue_query(0).err(), Some(Refusal::BadLimit));
    assert_eq!(owner.issue_query(9).err(), Some(Refusal::BadLimit));
    let mut query = owner.issue_query(2).unwrap();
    assert_eq!(owner.issue(PhotoId(5)).err(), Some(Refusal::Busy));
    assert_eq!(owner.issue_query(1).err(), Some(Refusal::Busy));
    let foreign = foreign_owner.issue_query(2).unwrap();
    assert_eq!(owner.take_query(&foreign), Err(Refusal::Stale));
    query.limit = 1; // even the same identity cannot change the pre-issued limit
    assert_eq!(owner.take_query(&query), Err(Refusal::Stale));
    query.limit = 2;
    query.model = ModelSpace::new(1).unwrap();
    assert_eq!(owner.take_query(&query), Err(Refusal::Stale));
    query.model = model;
    assert_eq!(owner.take_query(&query), Ok(2));
    assert_eq!(owner.take_query(&query), Err(Refusal::Stale));
    let mut row = owner.issue(PhotoId(5)).unwrap();
    assert_eq!(owner.issue_query(1).err(), Some(Refusal::Busy));
    row.member = PhotoId(9); // a different member in the same scope is not the issued row
    assert_eq!(owner.take(&row), Err(Refusal::Stale));
    row.member = PhotoId(5);
    owner.take(&row).unwrap();
    let old = owner.issue_query(1).unwrap();
    owner.withdraw();
    owner.begin(scope, model).unwrap();
    let new = owner.issue_query(1).unwrap();
    assert_eq!(owner.take_query(&old), Err(Refusal::Stale));
    assert_eq!(owner.take_query(&new), Ok(1));
}

#[test]
fn pilot_query_refuses_empty_or_nine_exposures_without_choosing_first_eight() {
    let mut owner = Owner::default();
    let model = ModelSpace::new(2).unwrap();
    let library = Arc::new(());
    owner.begin(scope(library.clone(), BTreeSet::new()), model).unwrap();
    assert_eq!(owner.issue_query(1).err(), Some(Refusal::OutsideScope));
    owner.begin(scope(library.clone(), (1..=9).map(PhotoId).collect()), model).unwrap();
    assert_eq!(owner.issue_query(1).err(), Some(Refusal::Capacity));
    assert_eq!(owner.issue(PhotoId(1)).err(), Some(Refusal::Capacity));
    owner.begin(scope(library, (1..=8).map(PhotoId).collect()), model).unwrap();
    assert!(owner.issue_query(8).is_ok());
}

fn selected_library() -> Session {
    use lightcraft_catalog::MemStore;
    let mut session = Session::new();
    session
        .open_library_in(
            crate::library::LibraryStores {
                dir: "semantic-explicit-scope".into(),
                catalog: Box::new(MemStore::new()),
                files: Box::new(MemStore::new()),
                on_disk: false,
            },
            false,
        )
        .unwrap();
    session
}

fn add_selected_photo(session: &mut Session, name: &str, kind: lightcraft_catalog::MediaKind, rating: u8) -> PhotoId {
    use lightcraft_catalog::{Op, Photo, Source};
    let id = session.catalog.alloc_photo_id();
    let format = if kind == lightcraft_catalog::MediaKind::Raw { "NEF" } else { "JPEG" };
    let mut photo = Photo::new(id, Source::File { path: format!("/not-read/{name}") }, name, format, 40, 30, "2026-05-01T10:00:00");
    photo.captured = Some("2026-05-01T10:00:00".into());
    photo.kind = kind;
    photo.rating = rating;
    session.catalog.apply(Op::AddPhoto { photo: Box::new(photo) }).unwrap();
    id
}

#[test]
fn explicit_scope_deduplicates_selected_raw_jpeg_before_eight_exposure_cap() {
    use lightcraft_catalog::{LibrarySettings, MediaKind, Op};
    let mut s = selected_library();
    s.catalog.apply(Op::SetLibrarySettings { settings: LibrarySettings { pairs: true, ..Default::default() } }).unwrap();
    let raw = add_selected_photo(&mut s, "IMG_0000.NEF", MediaKind::Raw, 2);
    let jpeg = add_selected_photo(&mut s, "IMG_0000.JPG", MediaKind::Image, 2);
    let rest = (1..=8).map(|i| add_selected_photo(&mut s, &format!("IMG_{i:04}.JPG"), MediaKind::Image, 2)).collect::<Vec<_>>();
    assert_eq!(s.catalog.companion_of(jpeg), Some(raw));
    assert_eq!(s.visible().len(), 9);
    let mut selected = vec![raw, jpeg];
    selected.extend(&rest[..7]);
    s.selection = crate::Selection::new(selected, Some(raw));
    let captured = Scope::capture_explicit(&s).unwrap();
    assert_eq!(captured.members, std::iter::once(raw).chain(rest[..7].iter().copied()).collect::<BTreeSet<_>>());
    // Exact host selection, not gallery scope or selected-with-stacks expansion.
    assert!(!captured.members.contains(&rest[7]));
    // The prior full-scope owner entry cannot activate an explicit cohort
    // without the all-member preflight witness.
    let mut owner = Owner::default();
    assert_eq!(owner.begin(captured, ModelSpace::new(2).unwrap()), Err(Refusal::NoWitness));
    assert_eq!(owner.issue(raw).err(), Some(Refusal::Inactive));
    s.selection.ids.push(rest[7]);
    assert_eq!(Scope::capture_explicit(&s).err(), Some(Refusal::Capacity));
}

#[test]
fn explicit_scope_refuses_hidden_or_invalid_selected_member_and_active_only_fallback() {
    use lightcraft_catalog::MediaKind;
    let mut s = selected_library();
    let a = add_selected_photo(&mut s, "a.jpg", MediaKind::Image, 5);
    let b = add_selected_photo(&mut s, "b.jpg", MediaKind::Image, 1);
    s.filter.rating = 5;
    assert_eq!(s.visible(), &[a]);
    s.selection = crate::Selection::new(vec![a, b], Some(a));
    assert_eq!(Scope::capture_explicit(&s).err(), Some(Refusal::OutsideScope));
    s.selection = crate::Selection::new(vec![a, PhotoId(u64::MAX)], Some(a));
    assert_eq!(Scope::capture_explicit(&s).err(), Some(Refusal::OutsideScope));
    s.selection = crate::Selection::new(vec![], Some(a));
    assert_eq!(Scope::capture_explicit(&s).err(), Some(Refusal::OutsideScope));
    s.selection = crate::Selection::single(a);
    assert_eq!(Scope::capture_explicit(&s).unwrap().members, BTreeSet::from([a]));
    s.hold_view = true;
    assert_eq!(Scope::capture_explicit(&s).err(), Some(Refusal::UnsupportedScope));
    s.hold_view = false;
    s.filter.only = vec![a];
    assert_eq!(Scope::capture_explicit(&s).err(), Some(Refusal::UnsupportedScope));
}

#[test]
fn explicit_scope_requires_the_already_published_view_and_rejects_selection_replacement() {
    use lightcraft_catalog::MediaKind;
    let mut s = selected_library();
    let a = add_selected_photo(&mut s, "a.jpg", MediaKind::Image, 5);
    let b = add_selected_photo(&mut s, "b.jpg", MediaKind::Image, 1);
    s.selection = crate::Selection::single(a);
    assert_eq!(Scope::capture_explicit(&s).err(), Some(Refusal::Stale));
    s.visible();
    let captured = Scope::capture_explicit(&s).unwrap();
    s.selection = crate::Selection::single(b);
    assert!(!captured.same(&Scope::capture_explicit(&s).unwrap()));
    // A fresh selection mutation back to the same values is not the old
    // cohort. An unobserved direct saved-clone ABA is a separate host blocker.
    s.selection = crate::Selection::single(a);
    assert!(!captured.same(&Scope::capture_explicit(&s).unwrap()));
    s.filter.rating = 5;
    let prior_work = s.view_worked_out;
    assert_eq!(Scope::capture_explicit(&s).err(), Some(Refusal::Stale));
    assert_eq!(s.view_worked_out, prior_work, "semantic preflight cannot refresh the view");
    assert_eq!(s.visible(), &[a]);
    assert_eq!(Scope::capture_explicit(&s).unwrap().members, BTreeSet::from([a]));
}

#[test]
fn explicit_scope_does_not_apply_full_gallery_row_cap_to_one_selected_exposure() {
    use lightcraft_catalog::MediaKind;
    let mut s = selected_library();
    let ids = (0..513).map(|i| add_selected_photo(&mut s, &format!("frame_{i:04}.jpg"), MediaKind::Image, 1)).collect::<Vec<_>>();
    assert_eq!(s.visible().len(), ids.len());
    s.selection = crate::Selection::single(ids[512]);
    assert_eq!(Scope::capture(&s).err(), Some(Refusal::Capacity));
    assert_eq!(Scope::capture_explicit(&s).unwrap().members, BTreeSet::from([ids[512]]));
    // Even one selected row cannot authorize a query over an oversized
    // physical catalog. No published view refresh is needed for refusal.
    for i in 513..=MAX_PHYSICAL {
        add_selected_photo(&mut s, &format!("frame_{i:04}.jpg"), MediaKind::Image, 1);
    }
    let work = s.view_worked_out;
    assert_eq!(Scope::capture_explicit(&s).err(), Some(Refusal::Capacity));
    assert_eq!(s.view_worked_out, work);
}

#[test]
fn explicit_request_rejects_missing_consent_invalid_text_and_limit_before_scope() {
    let s = Session::new();
    assert_eq!(ExplicitPreflight::prepare(&s, false, "valid", 1).err(), Some(Refusal::Consent));
    assert_eq!(ExplicitPreflight::prepare(&s, true, " \t\n　", 1).err(), Some(Refusal::BadQuery));
    assert_eq!(ExplicitPreflight::prepare(&s, true, &"é".repeat(1025), 1).err(), Some(Refusal::BadQuery));
    assert_eq!(ExplicitPreflight::prepare(&s, true, "valid", 0).err(), Some(Refusal::BadLimit));
    assert_eq!(ExplicitPreflight::prepare(&s, true, "valid", 9).err(), Some(Refusal::BadLimit));
}
