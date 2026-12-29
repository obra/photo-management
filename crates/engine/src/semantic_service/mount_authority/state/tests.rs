use super::*;
use std::collections::VecDeque;

struct Fake {
    observations: VecDeque<bool>,
    clear_calls: usize,
    samples: usize,
    time: Instant,
    jump_on_clear: Option<Instant>,
}

impl Fake {
    fn steady(now: Instant) -> Self {
        Self { observations: VecDeque::new(), clear_calls: 0, samples: 0, time: now, jump_on_clear: None }
    }
}

impl Probe for Fake {
    type Anchor = Option<NonZeroU64>;
    fn now(&self) -> Instant {
        self.time
    }

    fn clear(&mut self) -> bool {
        self.clear_calls += 1;
        if let Some(next) = self.jump_on_clear.take() {
            self.time = next;
        }
        self.observations.pop_front().unwrap_or(true)
    }

    fn mount_of(&mut self, anchor: &Self::Anchor) -> Option<NonZeroU64> {
        self.samples += 1;
        *anchor
    }
}

fn id(n: u64) -> Option<NonZeroU64> {
    NonZeroU64::new(n)
}

fn ids(ns: &[u64]) -> BTreeSet<PhotoId> {
    ns.iter().map(|&n| PhotoId(n)).collect()
}

fn host(now: Instant) -> HostRequest {
    HostRequest::new(now, now + Duration::from_secs(12)).unwrap()
}

fn one(now: Instant) -> (HostRequest, MountGuard<Fake>) {
    let mut h = host(now);
    let g = MountGuard::begin(Fake::steady(now), h.take().unwrap(), ids(&[1])).unwrap();
    (h, g)
}

#[test]
fn full_frozen_cohort_only_then_consume_once() {
    let now = Instant::now();
    let mut h = host(now);
    let ticket = h.take().unwrap();
    assert!(h.take().is_none(), "the same explicit host request cannot open another observer");
    let mut g = MountGuard::begin(Fake::steady(now), ticket, ids(&[1, 2])).unwrap();
    g.bind(PhotoId(1), &id(17), &id(17)).unwrap();
    g.bind(PhotoId(2), &id(92), &id(92)).unwrap();
    g.seal().unwrap();
    g.check().unwrap();
    g.consume(&h).unwrap();
    assert!(!h.current(now), "consumption retires the request, not merely the result");
    assert_eq!(g.consume(&h), Err(Refusal::Stale));
}

#[test]
fn absent_unique_bit_or_zero_id_retires_whole_request() {
    let now = Instant::now();
    for (root, source) in [(None, id(9)), (id(9), None), (id(0), id(9))] {
        let (h, mut g) = one(now);
        assert_eq!(g.bind(PhotoId(1), &root, &source), Err(Refusal::UnknownMount));
        assert!(!h.current(now));
        assert_eq!(g.bind(PhotoId(1), &id(9), &id(9)), Err(Refusal::Stale));
    }
}

#[test]
fn same_named_disk_or_uuid_cannot_override_different_mount_incarnation() {
    let now = Instant::now();
    let (h, mut g) = one(now);
    assert_eq!(g.bind(PhotoId(1), &id(11), &id(12)), Err(Refusal::MountMismatch));
    assert!(!h.current(now));
}

#[test]
fn event_between_samples_invalidates_even_if_same_final_id() {
    let now = Instant::now();
    let (h, mut g) = one(now);
    g.probe.observations.extend([true, false]);
    assert_eq!(g.bind(PhotoId(1), &id(77), &id(77)), Err(Refusal::ObserverLost));
    assert!(!h.current(now));
    // The kernel poll consumable notification is gone; old authority must stay dead.
    assert_eq!(g.bind(PhotoId(1), &id(77), &id(77)), Err(Refusal::Stale));
}

#[test]
fn observed_topology_aba_after_seal_withdraws_entire_cohort() {
    let now = Instant::now();
    let mut h = host(now);
    let mut g = MountGuard::begin(Fake::steady(now), h.take().unwrap(), ids(&[1, 2])).unwrap();
    for p in [PhotoId(1), PhotoId(2)] {
        g.bind(p, &id(8), &id(8)).unwrap();
    }
    g.seal().unwrap();
    g.probe.observations.push_back(false);
    assert_eq!(g.check(), Err(Refusal::ObserverLost));
    assert!(!h.current(now));
    assert_eq!(g.consume(&h), Err(Refusal::Stale));
    let (fresh, mut new) = one(now);
    // A fresh host and fresh observer may deliberately start again, never reuse the result.
    new.bind(PhotoId(1), &id(8), &id(8)).unwrap();
    new.seal().unwrap();
    new.consume(&fresh).unwrap();
}

#[test]
fn incomplete_duplicate_or_unselected_bind_never_yields_result() {
    let now = Instant::now();
    let mut h = host(now);
    let mut g = MountGuard::begin(Fake::steady(now), h.take().unwrap(), ids(&[1, 2])).unwrap();
    g.bind(PhotoId(1), &id(4), &id(4)).unwrap();
    assert_eq!(g.seal(), Err(Refusal::OutsideCohort));
    assert!(!h.current(now));

    let (h, mut g) = one(now);
    g.bind(PhotoId(1), &id(4), &id(4)).unwrap();
    assert_eq!(g.bind(PhotoId(1), &id(4), &id(4)), Err(Refusal::OutsideCohort));
    assert!(!h.current(now));

    let (h, mut g) = one(now);
    let before = g.probe.samples;
    assert_eq!(g.bind(PhotoId(2), &id(4), &id(4)), Err(Refusal::OutsideCohort));
    assert_eq!(g.probe.samples, before, "never sample foreign scope");
    assert!(!h.current(now));
}

#[test]
fn expiry_is_original_minimum_and_never_refreshed_by_observation() {
    let now = Instant::now();
    let (h, mut g) = one(now);
    g.bind(PhotoId(1), &id(4), &id(4)).unwrap();
    g.seal().unwrap();
    g.probe.time = now + Duration::from_secs(11);
    g.check().unwrap();
    g.probe.time = now + Duration::from_secs(12);
    assert_eq!(g.check(), Err(Refusal::Stale));
    assert!(!h.current(now));
    assert_eq!(g.probe.clear_calls, 5, "expired check performs no observer I/O");
    assert!(HostRequest::new(now, now + Duration::from_secs(16)).is_none());
    assert!(HostRequest::new(now, now).is_none());
}

#[test]
fn host_revocation_before_route_write_is_sticky_even_after_route_aba() {
    let now = Instant::now();
    let (mut h, mut g) = one(now);
    g.bind(PhotoId(1), &id(4), &id(4)).unwrap();
    g.seal().unwrap();
    h.retire(); // Before route A->B, not after comparison to final A.
    let before = g.probe.clear_calls;
    assert_eq!(g.check(), Err(Refusal::Stale));
    assert_eq!(g.probe.clear_calls, before);
    assert!(h.take().is_none());
    assert_eq!(g.consume(&h), Err(Refusal::Stale));
}

#[test]
fn dropping_host_or_guard_retires_owned_request() {
    let now = Instant::now();
    let (h, mut g) = one(now);
    g.bind(PhotoId(1), &id(4), &id(4)).unwrap();
    g.seal().unwrap();
    drop(h);
    assert_eq!(g.check(), Err(Refusal::Stale));
    let (h, g) = one(now);
    drop(g);
    assert!(!h.current(now));
}

#[test]
fn foreign_host_cannot_consume_a_result_or_retire_its_own_request() {
    let now = Instant::now();
    let (h, mut g) = one(now);
    let other = host(now);
    g.bind(PhotoId(1), &id(4), &id(4)).unwrap();
    g.seal().unwrap();
    assert_eq!(g.consume(&other), Err(Refusal::Stale));
    assert!(!h.current(now));
    assert!(other.current(now));
}

#[test]
fn observer_start_failure_and_invalid_cohort_refuse_without_mount_sampling() {
    let now = Instant::now();
    let mut h = host(now);
    let mut p = Fake::steady(now);
    p.observations.push_back(false);
    assert!(matches!(MountGuard::begin(p, h.take().unwrap(), ids(&[1])), Err(Refusal::ObserverLost)));
    assert!(!h.current(now));
    for bad in [ids(&[]), ids(&[1, 2, 3, 4, 5, 6, 7, 8, 9])] {
        let mut h = host(now);
        assert!(matches!(MountGuard::begin(Fake::steady(now), h.take().unwrap(), bad), Err(Refusal::OutsideCohort)));
        assert!(!h.current(now));
    }
}

#[test]
fn event_at_last_synchronous_consumption_refuses_publication() {
    let now = Instant::now();
    let (h, mut g) = one(now);
    g.bind(PhotoId(1), &id(4), &id(4)).unwrap();
    g.seal().unwrap();
    g.check().unwrap();
    g.probe.observations.push_back(false);
    assert_eq!(g.consume(&h), Err(Refusal::ObserverLost));
    assert!(!h.current(now));
}

#[test]
fn deadline_expiring_inside_last_observer_check_refuses() {
    let now = Instant::now();
    let (h, mut g) = one(now);
    g.bind(PhotoId(1), &id(4), &id(4)).unwrap();
    g.seal().unwrap();
    g.probe.time = now;
    g.probe.jump_on_clear = Some(now + Duration::from_secs(12));
    assert_eq!(g.consume(&h), Err(Refusal::Stale));
    assert!(!h.current(now));
}

#[test]
fn cancellation_watch_never_revives_and_cannot_mint_authority() {
    let now = Instant::now();
    let (mut h, mut g) = one(now);
    let cancel = h.watch();
    assert!(!cancel.cancelled());
    g.bind(PhotoId(1), &id(4), &id(4)).unwrap();
    g.seal().unwrap();
    h.retire();
    assert!(cancel.cancelled());
    assert_eq!(g.check(), Err(Refusal::Stale));
    let (fresh, g) = one(now);
    let fresh_cancel = fresh.watch();
    assert!(!fresh_cancel.cancelled());
    assert!(cancel.cancelled());
    drop(g);
    assert!(fresh_cancel.cancelled());
    // No observer or worker call extends the preflight's original deadline.
    let h = host(now);
    assert!(!h.watch().cancelled_at(now + Duration::from_secs(11)));
    assert!(h.watch().cancelled_at(now + Duration::from_secs(12)));
}

#[test]
fn actual_observation_refusal_signals_the_same_worker_watch() {
    let now = Instant::now();
    let (h, mut g) = one(now);
    let cancel = h.watch();
    g.bind(PhotoId(1), &id(4), &id(4)).unwrap();
    g.seal().unwrap();
    g.probe.observations.push_back(false);
    assert_eq!(g.check(), Err(Refusal::ObserverLost));
    assert!(cancel.cancelled());
}
