//! Model-free mount/host authority experiment, deliberately compiled only in tests.
//! The owner must arm an actual topology observer BEFORE the exact root/source
//! descriptors are acquired and any corresponding canonical receipt is issued.
//! Mount equality is not proof of root containment, file identity or source
//! provenance. No production caller, path argument, original read or mutation.
use lightcraft_catalog::PhotoId;
use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU64,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const MAX_MEMBERS: usize = 8;
const MAX_AGE: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Refusal {
    Stale,
    UnknownMount,
    MountMismatch,
    ObserverLost,
    OutsideCohort,
}

/// A single private observer, armed before samples. false includes an event,
/// missing observer, interrupted syscall, namespace mismatch or unknown state.
/// Anchor is an already-authorized descriptor; test doubles use opaque IDs.
pub(super) trait Probe {
    type Anchor;
    fn now(&self) -> Instant;
    fn clear(&mut self) -> bool;
    fn mount_of(&mut self, anchor: &Self::Anchor) -> Option<NonZeroU64>;
}

struct RequestState {
    deadline: Instant,
    retired: AtomicBool,
}
impl RequestState {
    fn current(&self, now: Instant) -> bool {
        !self.retired.load(Ordering::Acquire) && now < self.deadline
    }
    fn retire(&self) {
        self.retired.store(true, Ordering::Release);
    }
}

/// Read-only cancellation signal; grants no row, source, rank or publication
/// capability. A worker must still observe its own cooperative stop policy;
/// the real host must join/drop the worker before releasing its permit.
pub(super) struct WorkerCancel(Arc<RequestState>);
impl WorkerCancel {
    pub(super) fn cancelled(&self) -> bool {
        self.cancelled_at(Instant::now())
    }

    fn cancelled_at(&self, now: Instant) -> bool {
        !self.0.current(now)
    }
}

/// A new, explicit host request. A real host must retire it BEFORE every
/// relevant mutation or loss of authority. The private token cannot be
/// restored by comparing view state, generation, or selected IDs.
pub(super) struct HostRequest {
    state: Arc<RequestState>,
    issued: bool,
}

impl HostRequest {
    pub(super) fn new(now: Instant, deadline: Instant) -> Option<Self> {
        (deadline > now && deadline - now <= MAX_AGE)
            .then(|| Self { state: Arc::new(RequestState { deadline, retired: AtomicBool::new(false) }), issued: false })
    }

    pub(super) fn watch(&self) -> WorkerCancel {
        WorkerCancel(self.state.clone())
    }

    // At most one observer can own this request. No clone/reissue or renewal.
    pub(super) fn take(&mut self) -> Option<Ticket> {
        if self.issued || self.state.retired.load(Ordering::Acquire) {
            return None;
        }
        self.issued = true;
        Some(Ticket(self.state.clone()))
    }

    pub(super) fn current(&self, now: Instant) -> bool {
        self.state.current(now)
    }

    pub(super) fn retire(&mut self) {
        self.state.retire();
    }
}

impl Drop for HostRequest {
    fn drop(&mut self) {
        self.state.retire();
    }
}

pub(super) struct Ticket(Arc<RequestState>);
impl Drop for Ticket {
    fn drop(&mut self) {
        self.0.retire();
    }
}

/// A single owner consumes every observation. Kernel event counters can be
/// acknowledged by polling; a false result permanently revokes this batch.
/// Do not clone the probe or share its event FD with another consumer.
pub(super) struct MountGuard<P: Probe> {
    probe: P,
    ticket: Ticket,
    expected: BTreeSet<PhotoId>,
    observed: BTreeMap<PhotoId, NonZeroU64>,
    sealed: bool,
}

impl<P: Probe> MountGuard<P> {
    pub(super) fn begin(mut probe: P, ticket: Ticket, expected: BTreeSet<PhotoId>) -> Result<Self, Refusal> {
        if !ticket.0.current(probe.now()) {
            return Err(Refusal::Stale);
        }
        if expected.is_empty() || expected.len() > MAX_MEMBERS {
            return Err(Refusal::OutsideCohort);
        }
        if !probe.clear() {
            return Err(Refusal::ObserverLost);
        }
        if !ticket.0.current(probe.now()) {
            return Err(Refusal::Stale);
        }
        Ok(Self { probe, ticket, expected, observed: BTreeMap::new(), sealed: false })
    }

    fn refuse<T>(&self, why: Refusal) -> Result<T, Refusal> {
        self.ticket.0.retire();
        Err(why)
    }

    fn live(&mut self) -> Result<(), Refusal> {
        if !self.ticket.0.current(self.probe.now()) {
            return self.refuse(Refusal::Stale);
        }
        if !self.probe.clear() {
            return self.refuse(Refusal::ObserverLost);
        }
        // A concurrent host retirement while a probe was running is sticky.
        if !self.ticket.0.current(self.probe.now()) {
            return self.refuse(Refusal::Stale);
        }
        Ok(())
    }

    /// Sample exact retained root and source descriptors; never resolve a
    /// pathname a second time. The caller must independently bind these
    /// descriptors to the authorized recorded root and actual receipt source.
    pub(super) fn bind(&mut self, member: PhotoId, root: &P::Anchor, source: &P::Anchor) -> Result<(), Refusal> {
        if !self.ticket.0.current(self.probe.now()) {
            return self.refuse(Refusal::Stale);
        }
        if self.sealed || !self.expected.contains(&member) || self.observed.contains_key(&member) {
            return self.refuse(Refusal::OutsideCohort);
        }
        self.live()?;
        let Some(root) = self.probe.mount_of(root) else { return self.refuse(Refusal::UnknownMount) };
        if !self.ticket.0.current(self.probe.now()) {
            return self.refuse(Refusal::Stale);
        }
        let Some(source) = self.probe.mount_of(source) else { return self.refuse(Refusal::UnknownMount) };
        if root != source {
            return self.refuse(Refusal::MountMismatch);
        }
        self.live()?;
        self.observed.insert(member, root);
        Ok(())
    }

    pub(super) fn seal(&mut self) -> Result<(), Refusal> {
        if !self.ticket.0.current(self.probe.now()) {
            return self.refuse(Refusal::Stale);
        }
        if self.sealed || !self.expected.iter().eq(self.observed.keys()) {
            return self.refuse(Refusal::OutsideCohort);
        }
        self.live()?;
        self.sealed = true;
        Ok(())
    }

    pub(super) fn check(&mut self) -> Result<(), Refusal> {
        if !self.sealed {
            return self.refuse(Refusal::OutsideCohort);
        }
        self.live()
    }

    /// A final synchronous check, not a reusable result/paint authority.
    /// The real host would have to consume the exact still-current rank in
    /// the same bounded owner action, not store this as a validity flag.
    pub(super) fn consume(&mut self, host: &HostRequest) -> Result<(), Refusal> {
        if !Arc::ptr_eq(&self.ticket.0, &host.state) {
            return self.refuse(Refusal::Stale);
        }
        self.check()?;
        if !self.ticket.0.current(self.probe.now())
            || self.ticket.0.retired.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_err()
        {
            return self.refuse(Refusal::Stale);
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "state/tests.rs"]
mod tests;
