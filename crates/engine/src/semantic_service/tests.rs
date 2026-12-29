use super::*;

fn scope(library: Arc<()>, members: BTreeSet<PhotoId>) -> Scope {
    Scope { library, revision: 10, members, source: LibrarySource::All, filter: Filter::default(), sort: Sort::default(), library_folder: None }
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
