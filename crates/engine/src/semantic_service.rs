//! Reconstructed dormant semantic authority foundation. No production caller,
//! provider activation, model installation, user-facing command, preview
//! read, or automatic analysis. Explicit preflight is dormant and needs
//! real host/source/mount/worker authority before use. These bounds are a conservative replacement
//! for the lost larger Session adapter; they require fresh native qualification.
#![allow(dead_code, reason = "closed semantic reconstruction, no live product activation")]

use crate::view::LibrarySource;
use crate::{
    Session,
    availability::PresenceWitness,
    reads::{Entry, Store},
};
use lightcraft_catalog::{Filter, PhotoId, Sort};
use lightcraft_preview::{
    Hash128,
    pack::{PackStore, ResidentWitness},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::{Duration, Instant},
};

#[cfg(all(
    feature = "local-semantic-pilot",
    any(all(target_os = "linux", target_arch = "x86_64"), all(target_os = "macos", target_arch = "aarch64"))
))]
pub(crate) mod provider;

// Isolated host/mount research; ordinary application builds have no observer.
#[cfg(test)]
pub(crate) mod mount_authority;

const MAX_PHYSICAL: usize = 2048;
const MAX_ROWS: usize = 512;
const MAX_PILOT_EXPOSURES: usize = 8;
const MAX_DIM: usize = 768;
const MAX_QUERY_BYTES: usize = 2048;
const MAX_FILTER_FIELD_BYTES: usize = 4096;

pub(crate) struct WitnessInputs {
    pub member: PhotoId,
    pub recipe: Hash128,
    pub pack: Arc<PackStore>,
    pub store: Arc<Store>,
    pub resident: ResidentWitness,
    pub entry: Arc<Entry>,
    pub reads_epoch: u64,
    pub presence: PresenceWitness,
}

/// Exact identity of a retained canonical preview and its actual ordinary
/// survey pair. This says NOTHING about the present original or its mount.
/// In particular, an absent/offline original does not turn this historical
/// display into an available original, editing source, or live Witness.
pub(crate) struct RetainedPreviewWitness {
    pub member: PhotoId,
    pub recipe: Hash128,
    pub pack: Arc<PackStore>,
    pub store: Arc<Store>,
    pub resident: ResidentWitness,
    pub entry: Arc<Entry>,
    pub reads_epoch: u64,
}

impl RetainedPreviewWitness {
    fn same(&self, other: &Self) -> bool {
        self.member == other.member
            && self.recipe == other.recipe
            && Arc::ptr_eq(&self.pack, &other.pack)
            && Arc::ptr_eq(&self.store, &other.store)
            && self.resident.same(&other.resident)
            && Arc::ptr_eq(&self.entry, &other.entry)
            && self.reads_epoch == other.reads_epoch
            && self.resident.is_current(&self.pack)
            && self.store.get(self.member, self.recipe).is_some_and(|current| Arc::ptr_eq(&self.entry, &current))
            && self.store.semantic_epoch() == Some(self.reads_epoch)
    }
}

#[cfg(all(
    feature = "local-semantic-pilot",
    any(all(target_os = "linux", target_arch = "x86_64"), all(target_os = "macos", target_arch = "aarch64"))
))]
pub(crate) mod preview_worker;
#[cfg(all(
    feature = "local-semantic-pilot",
    any(all(target_os = "linux", target_arch = "x86_64"), all(target_os = "macos", target_arch = "aarch64"))
))]
pub(crate) mod retained_preview_search;

/// Exact, ephemeral resource/location/Entry/availability identity. Never
/// serialized, synthesized from matching dimensions, or compared via digest.
pub(crate) struct Witness(WitnessInputs);
impl Witness {
    pub(crate) fn new(inputs: WitnessInputs) -> Self {
        Self(inputs)
    }

    pub(crate) fn same(&self, other: &Self) -> bool {
        let (a, b) = (&self.0, &other.0);
        a.member == b.member
            && a.recipe == b.recipe
            && Arc::ptr_eq(&a.pack, &b.pack)
            && Arc::ptr_eq(&a.store, &b.store)
            && a.resident.same(&b.resident)
            && Arc::ptr_eq(&a.entry, &b.entry)
            && a.reads_epoch == b.reads_epoch
            && a.resident.is_current(&a.pack)
            && a.store.get(a.member, a.recipe).is_some_and(|current| Arc::ptr_eq(&a.entry, &current))
            && a.store.semantic_epoch() == Some(a.reads_epoch)
            && a.presence.same(&b.presence)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Refusal {
    Inactive,
    Busy,
    Stale,
    OutsideScope,
    UnsupportedScope,
    Capacity,
    BadVector,
    BadLimit,
    NoWitness,
    NoAnswer,
    IncompleteRows,
    Consent,
    BadQuery,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ModelSpace {
    dimension: usize,
}
impl ModelSpace {
    /// The closed model-independent state can be tested at tiny dimensions;
    /// live provider must use its descriptor-bound 768-dimensional space and
    /// fresh activation identity, never a caller-chosen dimension.
    fn new(dimension: usize) -> Option<Self> {
        (1..=MAX_DIM).contains(&dimension).then_some(Self { dimension })
    }

    fn normalize(self, vector: &[f32]) -> Result<NormalizedVector, Refusal> {
        if vector.len() != self.dimension || vector.iter().any(|v| !v.is_finite()) {
            return Err(Refusal::BadVector);
        }
        let norm = vector.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>().sqrt();
        if !norm.is_finite() || norm <= 0. {
            return Err(Refusal::BadVector);
        }
        Ok(NormalizedVector(vector.iter().map(|v| f64::from(*v) / norm).collect()))
    }
}

#[derive(Clone)]
struct Scope {
    library: Arc<()>,
    revision: u64,
    members: BTreeSet<PhotoId>,
    source: LibrarySource,
    filter: Filter,
    sort: Sort,
    library_folder: Option<String>,
    explicit: Option<ExplicitSelection>,
}

/// Host-provided selection as observed from the settled, published view.
/// Generation helps reject normal replacement; it is not a host ABA lease:
/// direct saved-clone restores can bypass it. Product activation stays closed.
#[derive(Clone, PartialEq, Eq)]
struct ExplicitSelection {
    ids: crate::view::SelectionIds,
    selection_generation: u64,
    active: Option<PhotoId>,
    published_generation: u64,
    stops_generation: u64,
}

impl Scope {
    fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.library, &other.library)
            && self.revision == other.revision
            && self.members == other.members
            && self.source == other.source
            && self.filter == other.filter
            && self.sort == other.sort
            && self.library_folder == other.library_folder
            && self.explicit == other.explicit
    }

    /// Work only on the authoritative structured Catalog query, not a stale
    /// visible/folded listing. Refuse scope types with unstated or clocked
    /// semantics rather than silently broadening them. This pilot is not the
    /// eventual large-catalog query path.
    fn capture(session: &Session) -> Result<Self, Refusal> {
        let scope = Self::capture_eligible(session)?;
        if scope.members.len() > MAX_ROWS {
            return Err(Refusal::Capacity);
        }
        Ok(scope)
    }

    fn capture_eligible(session: &Session) -> Result<Self, Refusal> {
        let filter = Self::eligible_filter(session)?;
        Ok(Self::capture_members(session, &filter))
    }

    fn eligible_filter(session: &Session) -> Result<Filter, Refusal> {
        if session.library.is_none() || session.catalog.len() > MAX_PHYSICAL {
            return Err(Refusal::Capacity);
        }
        if session.hold_view
            || session.view_updating()
            || session.narrow.is_some()
            || !session.filter.text.is_empty()
            || session.filter.rule_set.is_some()
            || session.filter.deleted
            || session.filter.imported_from.is_some()
        {
            return Err(Refusal::UnsupportedScope);
        }
        let album = match session.source {
            LibrarySource::All
            | LibrarySource::Import(_)
            | LibrarySource::Picks
            | LibrarySource::Rejects
            | LibrarySource::NotCulled
            | LibrarySource::LibraryFolder => session.filter.album,
            LibrarySource::Album(id) => Some(id),
            _ => return Err(Refusal::UnsupportedScope),
        };
        if album.is_some_and(|id| session.catalog.album(id).is_none_or(|a| a.folder || a.smart.is_some())) {
            return Err(Refusal::UnsupportedScope);
        }
        Ok(session.view_filter(session.source, &session.filter))
    }

    fn capture_members(session: &Session, filter: &Filter) -> Self {
        let members: BTreeSet<_> = session
            .catalog
            .query(filter, &session.sort)
            .into_iter()
            .map(|id| session.catalog.shown_for(id))
            .filter(|id| session.catalog.photo(*id).is_some_and(|p| p.in_library() && !p.is_video()))
            .collect();
        Self {
            library: session.library_identity.clone(),
            revision: session.catalog.revision,
            members,
            source: session.source,
            filter: session.filter.clone(),
            sort: session.sort,
            library_folder: session.library_folder.clone(),
            explicit: None,
        }
    }

    /// Never start a view query/refresh from preflight. Explicit selection
    /// must already refer to the exact published view, not a stale listing
    /// or fallback active photo. Conservative pilot refuses custom stop
    /// folding and browse context; manual-stack omissions are checked against
    /// the actual published order. RAW+JPEG maps to one lead before the cap.
    fn capture_explicit(session: &Session) -> Result<Self, Refusal> {
        if session.library.is_none() || session.catalog.len() > MAX_PHYSICAL {
            return Err(Refusal::Capacity);
        }
        if session.selection.ids.is_empty() {
            return Err(Refusal::OutsideScope);
        }
        if session.selection.ids.len() > MAX_PHYSICAL {
            return Err(Refusal::Capacity);
        }
        if session.browse.is_some()
            || !session.stop_folds.collapsed.is_empty()
            || !session.stop_folds.manual.is_empty()
            || !bounded_explicit_filter(&session.filter)
            || session.library_folder.as_ref().is_some_and(|s| s.len() > MAX_FILTER_FIELD_BYTES)
        {
            return Err(Refusal::UnsupportedScope);
        }
        let filter = Self::eligible_filter(session)?;
        if crate::filter_depends_on_clock(&filter, &session.catalog) {
            return Err(Refusal::UnsupportedScope);
        }
        // This is the same definition as visible_unnarrowed for the supported
        // structured sources. The special Missing Photos suffix is excluded.
        let published = (
            session.catalog.revision,
            format!("{:?}|{:?}|{:?}|{:?}|{:?}", session.source, session.filter, session.sort, session.browse, session.library_folder),
        );
        let stops_generation = session.catalog.stops_generation();
        if session.visible_key.as_ref() != Some(&published)
            || session.visible_clock_minute.is_some()
            || session.visible_stops_generation.is_some_and(|g| g != stops_generation)
            || session.stop_folds.active
            || session.visible_gen == 0
        {
            return Err(Refusal::Stale);
        }
        let mut scope = Self::capture_members(session, &filter);
        let visible: BTreeSet<_> = session.visible.iter().copied().collect();
        let mut selected = BTreeSet::new();
        for member in &session.selection.ids {
            if !session.catalog.photo(*member).is_some_and(|p| p.in_library() && !p.is_video()) {
                return Err(Refusal::OutsideScope);
            }
            let lead = session.catalog.shown_for(*member);
            if !scope.members.contains(&lead) || !visible.contains(&lead) {
                return Err(Refusal::OutsideScope);
            }
            selected.insert(lead);
        }
        if selected.len() > MAX_PILOT_EXPOSURES {
            return Err(Refusal::Capacity);
        }
        scope.members = selected;
        scope.explicit = Some(ExplicitSelection {
            ids: session.selection.ids.clone(),
            selection_generation: session.selection.ids.generation(),
            active: session.selection.active,
            published_generation: session.visible_gen,
            stops_generation,
        });
        Ok(scope)
    }
}

/// Refuse derived search-only constraints and bound all caller-controlled
/// text and vector inputs before any query or debug-formatting of the view
/// definition. The ordinary product filter/search behavior is unchanged.
fn bounded_explicit_filter(filter: &Filter) -> bool {
    filter.text.is_empty()
        && filter.rule_set.is_none()
        && filter.only.is_empty()
        && !filter.only_none
        && filter.labels.len() <= 16
        && filter.flags.len() <= 16
        && [
            &filter.date,
            &filter.library_folder,
            &filter.keyword,
            &filter.missing,
            &filter.person,
            &filter.camera,
            &filter.lens,
            &filter.film_stock,
            &filter.film_camera,
            &filter.film_lens,
            &filter.date_from,
            &filter.date_to,
            &filter.imported,
            &filter.imported_from,
            &filter.merged,
            &filter.folder,
        ]
        .into_iter()
        .all(|field| field.as_ref().is_none_or(|s| s.len() <= MAX_FILTER_FIELD_BYTES))
}

/// No model access, scan, decode, new preview, presence probe, or queue.
/// This closed preflight freezes the entire selected cohort before the first
/// issue and retains the original minimum expiry. The future host must supply
/// fresh real consent/lease and qualified provider/mount authority; neither
/// this bool nor successful preflight is that authority.
struct ExplicitPreflight {
    scope: Scope,
    query: String,
    limit: usize,
    deadline: Instant,
    witnesses: BTreeMap<PhotoId, Witness>,
}

impl ExplicitPreflight {
    fn prepare(session: &Session, consent: bool, query: &str, limit: usize) -> Result<Self, Refusal> {
        if !consent {
            return Err(Refusal::Consent);
        }
        if query.len() > MAX_QUERY_BYTES || query.trim().is_empty() {
            return Err(Refusal::BadQuery);
        }
        if !(1..=MAX_PILOT_EXPOSURES).contains(&limit) {
            return Err(Refusal::BadLimit);
        }
        let scope = Scope::capture_explicit(session)?;
        if !session.semantic_survey_idle() {
            return Err(Refusal::Busy);
        }
        let mut deadline = Instant::now() + Duration::from_secs(15);
        let mut witnesses = BTreeMap::new();
        for member in &scope.members {
            let witness = session.semantic_witness(*member).ok_or(Refusal::NoWitness)?;
            deadline = deadline.min(witness.0.presence.expiry());
            witnesses.insert(*member, witness);
        }
        let ready = Self { scope, query: query.to_owned(), limit, deadline, witnesses };
        // Invalidation during collection (even of another row/volume) may
        // have made previously collected witnesses stale. Never admit partial.
        if !ready.current(session) {
            return Err(Refusal::Stale);
        }
        Ok(ready)
    }

    fn current(&self, session: &Session) -> bool {
        Instant::now() < self.deadline
            && session.semantic_survey_idle()
            && self.witnesses.iter().all(|(member, witness)| session.semantic_witness(*member).is_some_and(|now| witness.same(&now)))
    }
}

/// Model outputs arrive as finite f32 values. Normalize and score in f64;
/// 512 rows of at most 768 dimensions occupy at most 3 MiB of vector values.
struct NormalizedVector(Vec<f64>);

impl NormalizedVector {
    fn dot(&self, other: &Self) -> Result<f64, Refusal> {
        if self.0.len() != other.0.len() {
            return Err(Refusal::BadVector);
        }
        let score = self.0.iter().zip(&other.0).map(|(a, b)| a * b).sum::<f64>();
        if !score.is_finite() {
            return Err(Refusal::BadVector);
        }
        // Signed zero is the same mathematical score; break ties by exposure id.
        Ok(if score == 0.0 { 0.0 } else { score })
    }
}

struct StoredRow<W> {
    vector: NormalizedVector,
    witness: W,
}

/// Dormant, bounded, exact private rank store. W is Witness in the owner;
/// tiny mathematical tests use a unit marker, never a product injection path.
struct RowIndex<W> {
    rows: BTreeMap<PhotoId, StoredRow<W>>,
}

#[derive(Debug, PartialEq)]
struct RankedHit {
    member: PhotoId,
    /// Cosine for ordering only; not a calibrated probability.
    score: f64,
}

struct Answer {
    eligible: usize,
    covered: usize,
    unsearchable: usize,
    hits: Vec<RankedHit>,
}

impl<W> RowIndex<W> {
    fn new() -> Self {
        Self { rows: BTreeMap::new() }
    }

    /// This helper is private to the module. The Session admission path must
    /// consume a current exact row ticket and recheck the joint witness first.
    fn insert(&mut self, member: PhotoId, vector: NormalizedVector, witness: W) -> Result<(), Refusal> {
        if self.rows.len() >= MAX_ROWS && !self.rows.contains_key(&member) {
            return Err(Refusal::Capacity);
        }
        self.rows.insert(member, StoredRow { vector, witness });
        Ok(())
    }

    fn rank_exact(&self, eligible: &BTreeSet<PhotoId>, query: &NormalizedVector, limit: usize) -> Result<Answer, Refusal> {
        if !(1..=MAX_PILOT_EXPOSURES).contains(&limit) {
            return Err(Refusal::BadLimit);
        }
        if eligible.len() > MAX_ROWS {
            return Err(Refusal::Capacity);
        }
        // Eligibility is applied BEFORE scoring/top-K. This loop is bounded
        // by MAX_ROWS; no archive-wide candidates, approximate index or IO.
        // Count all covered exposures before truncating the result.
        let mut hits = Vec::new();
        for member in eligible {
            if let Some(row) = self.rows.get(member) {
                hits.push(RankedHit { member: *member, score: row.vector.dot(query)? });
            }
        }
        let covered = hits.len();
        hits.sort_unstable_by(|a, b| b.score.total_cmp(&a.score).then_with(|| a.member.cmp(&b.member)));
        hits.truncate(limit);
        Ok(Answer { eligible: eligible.len(), covered, unsearchable: eligible.len() - covered, hits })
    }
}

struct Ticket {
    identity: Arc<()>,
    activation: Arc<()>,
    model: ModelSpace,
    member: PhotoId,
}

struct QueryTicket {
    identity: Arc<()>,
    activation: Arc<()>,
    model: ModelSpace,
    limit: usize,
}

enum Flight {
    Row { identity: Arc<()>, member: PhotoId },
    Query { identity: Arc<()>, limit: usize },
}

struct Active {
    scope: Scope,
    model: ModelSpace,
    identity: Arc<()>,
    outstanding: Option<Flight>,
    rows: RowIndex<Witness>,
    answer: Option<Answer>,
    explicit: Option<ExplicitPreflight>,
}

#[derive(Default)]
pub(crate) struct Owner {
    active: Option<Active>,
}

impl Owner {
    pub(crate) fn withdraw(&mut self) {
        // No serial wrap, generation reuse, or cross-Session token equality.
        self.active = None;
    }

    fn begin(&mut self, scope: Scope, model: ModelSpace) -> Result<(), Refusal> {
        self.withdraw();
        if scope.members.len() > MAX_ROWS {
            return Err(Refusal::Capacity);
        }
        if scope.explicit.is_some() {
            return Err(Refusal::NoWitness);
        }
        self.active = Some(Active { scope, model, identity: Arc::new(()), outstanding: None, rows: RowIndex::new(), answer: None, explicit: None });
        Ok(())
    }

    /// Model-free supervised test only. Production admission must be owned
    /// by the future source/mount/host-qualified worker, not by this probe.
    #[cfg(test)]
    fn begin_explicit(&mut self, model: ModelSpace, ready: ExplicitPreflight) -> Result<(), Refusal> {
        self.withdraw();
        let scope = ready.scope.clone();
        if scope.explicit.is_none()
            || scope.members.is_empty()
            || scope.members.len() > MAX_PILOT_EXPOSURES
            || !scope.members.iter().eq(ready.witnesses.keys())
        {
            return Err(Refusal::OutsideScope);
        }
        self.active =
            Some(Active { scope, model, identity: Arc::new(()), outstanding: None, rows: RowIndex::new(), answer: None, explicit: Some(ready) });
        Ok(())
    }

    fn issue(&mut self, member: PhotoId) -> Result<Ticket, Refusal> {
        let active = self.active.as_mut().ok_or(Refusal::Inactive)?;
        if active.scope.members.len() > MAX_PILOT_EXPOSURES {
            return Err(Refusal::Capacity);
        }
        if !active.scope.members.contains(&member) {
            return Err(Refusal::OutsideScope);
        }
        if active.outstanding.is_some() {
            return Err(Refusal::Busy);
        }
        let identity = Arc::new(());
        active.outstanding = Some(Flight::Row { identity: identity.clone(), member });
        // Replacement attempts cannot leave a previously scored row or answer
        // behind if a completion fails, is invalid or never arrives.
        active.answer = None;
        active.rows.rows.remove(&member);
        Ok(Ticket { identity, activation: active.identity.clone(), model: active.model, member })
    }

    fn take(&mut self, ticket: &Ticket) -> Result<(), Refusal> {
        let active = self.active.as_mut().ok_or(Refusal::Stale)?;
        if !Arc::ptr_eq(&active.identity, &ticket.activation)
            || active.model != ticket.model
            || !active.scope.members.contains(&ticket.member)
            || !matches!(active.outstanding.as_ref(), Some(Flight::Row { identity, member })
                if *member == ticket.member && Arc::ptr_eq(identity, &ticket.identity))
        {
            return Err(Refusal::Stale);
        }
        active.outstanding = None;
        Ok(())
    }

    fn issue_query(&mut self, limit: usize) -> Result<QueryTicket, Refusal> {
        if !(1..=MAX_PILOT_EXPOSURES).contains(&limit) {
            return Err(Refusal::BadLimit);
        }
        let active = self.active.as_mut().ok_or(Refusal::Inactive)?;
        if active.scope.members.is_empty() {
            return Err(Refusal::OutsideScope);
        }
        if active.scope.members.len() > MAX_PILOT_EXPOSURES {
            // The first pilot must use the ENTIRE frozen structured scope,
            // never silently pick or truncate the first eight exposures.
            return Err(Refusal::Capacity);
        }
        if active.outstanding.is_some() {
            return Err(Refusal::Busy);
        }
        let identity = Arc::new(());
        active.outstanding = Some(Flight::Query { identity: identity.clone(), limit });
        active.answer = None;
        Ok(QueryTicket { identity, activation: active.identity.clone(), model: active.model, limit })
    }

    fn take_query(&mut self, ticket: &QueryTicket) -> Result<usize, Refusal> {
        let active = self.active.as_mut().ok_or(Refusal::Stale)?;
        if !Arc::ptr_eq(&active.identity, &ticket.activation)
            || active.model != ticket.model
            || !matches!(active.outstanding.as_ref(), Some(Flight::Query { identity, limit })
                if *limit == ticket.limit && Arc::ptr_eq(identity, &ticket.identity))
        {
            return Err(Refusal::Stale);
        }
        active.outstanding = None;
        Ok(ticket.limit)
    }
}

struct RowJob {
    ticket: Ticket,
    witness: Witness,
}

/// No pixels nor model are obtained. The exact rank is dormant, model-free
/// arithmetic: no production caller, public raw-vector API, persistent index,
/// background inference or persisted query text. The private preflight owns
/// a bounded original query; no provider/tokenizer gets it here. Live
/// provider/worker, mount identity,
/// permit and complete direct-public-field scope ABA guards remain blockers.
impl Session {
    pub(crate) fn semantic_withdraw(&mut self) {
        #[cfg(all(
            feature = "local-semantic-pilot",
            any(all(target_os = "linux", target_arch = "x86_64"), all(target_os = "macos", target_arch = "aarch64"))
        ))]
        self.preview_owner.withdraw();
        self.semantic.withdraw();
    }

    fn semantic_current_scope(&mut self) -> Result<(), Refusal> {
        let check = if let Some(active) = self.semantic.active.as_ref() {
            let current = if active.scope.explicit.is_some() { Scope::capture_explicit(self) } else { Scope::capture(self) };
            current.and_then(|current| if active.scope.same(&current) { Ok(()) } else { Err(Refusal::Stale) })
        } else {
            Err(Refusal::Inactive)
        };
        // An observed divergence must retire authority, even if a caller
        // returns to an equal scope. Unobserved direct-field ABA remains a
        // product activation blocker; ordinary command/refresh withdraw.
        if check.is_err() {
            self.semantic.withdraw();
        }
        check
    }

    fn semantic_current_rows(&mut self) -> Result<(), Refusal> {
        self.semantic_current_scope()?;
        let active = self.semantic.active.as_ref().ok_or(Refusal::Inactive)?;
        let current = active.explicit.as_ref().is_none_or(|ready| ready.current(self))
            && active.rows.rows.iter().all(|(member, row)| {
                active.scope.members.contains(member) && self.semantic_witness(*member).is_some_and(|now| row.witness.same(&now))
            });
        if !current {
            // Never publish a partial answer by silently dropping a formerly
            // covered, now-stale row. Observe staleness once, retire entirely.
            self.semantic.withdraw();
            return Err(Refusal::Stale);
        }
        Ok(())
    }

    fn semantic_issue(&mut self, member: PhotoId) -> Result<RowJob, Refusal> {
        self.semantic_current_rows()?;
        let active = self.semantic.active.as_ref().ok_or(Refusal::Inactive)?;
        if active.scope.members.len() > MAX_PILOT_EXPOSURES {
            return Err(Refusal::Capacity);
        }
        if !active.scope.members.contains(&member) {
            return Err(Refusal::OutsideScope);
        }
        let witness = self.semantic_witness(member);
        if active
            .explicit
            .as_ref()
            .is_some_and(|ready| !witness.as_ref().is_some_and(|w| ready.witnesses.get(&member).is_some_and(|frozen| frozen.same(w))))
        {
            self.semantic.withdraw();
            return Err(Refusal::Stale);
        }
        let witness = witness.ok_or(Refusal::NoWitness)?;
        let ticket = self.semantic.issue(member)?;
        Ok(RowJob { ticket, witness })
    }

    // Each valid completion may add exactly one row to this activation.
    // Wrong/old tickets do not consume a different outstanding request.
    fn semantic_offer(&mut self, job: RowJob, vector: &[f32]) -> Result<(), Refusal> {
        self.semantic.take(&job.ticket)?;
        self.semantic_current_rows()?;
        let vector = self.semantic.active.as_ref().ok_or(Refusal::Stale)?.model.normalize(vector)?;
        if !self.semantic_witness(job.ticket.member).is_some_and(|current| job.witness.same(&current)) {
            self.semantic.withdraw();
            return Err(Refusal::Stale);
        }
        let active = self.semantic.active.as_mut().ok_or(Refusal::Stale)?;
        active.rows.insert(job.ticket.member, vector, job.witness)
    }

    fn semantic_query_ready(&mut self) -> Result<(), Refusal> {
        self.semantic_current_rows()?;
        let active = self.semantic.active.as_ref().ok_or(Refusal::Inactive)?;
        if active.scope.members.is_empty() {
            return Err(Refusal::OutsideScope);
        }
        if active.scope.members.len() > MAX_PILOT_EXPOSURES {
            return Err(Refusal::Capacity);
        }
        // The mathematical store can represent partial coverage explicitly;
        // the dormant Session does not yet qualify preflight absence/epochs.
        // Refuse incomplete coverage instead of publishing a misleading answer.
        if active.rows.rows.len() != active.scope.members.len() {
            return Err(Refusal::IncompleteRows);
        }
        Ok(())
    }

    fn semantic_issue_query(&mut self, limit: usize) -> Result<QueryTicket, Refusal> {
        if !(1..=MAX_PILOT_EXPOSURES).contains(&limit) {
            return Err(Refusal::BadLimit);
        }
        // Preserve an outstanding row/query ticket on a competing issue.
        self.semantic_current_scope()?;
        if self.semantic.active.as_ref().is_some_and(|active| active.outstanding.is_some()) {
            return Err(Refusal::Busy);
        }
        self.semantic_query_ready()?;
        if self.semantic.active.as_ref().and_then(|active| active.explicit.as_ref()).is_some_and(|ready| ready.limit != limit) {
            return Err(Refusal::BadLimit);
        }
        self.semantic.issue_query(limit)
    }

    fn semantic_rank(&mut self, ticket: QueryTicket, vector: &[f32]) -> Result<(), Refusal> {
        let limit = self.semantic.take_query(&ticket)?;
        self.semantic_query_ready()?;
        let active = self.semantic.active.as_ref().ok_or(Refusal::Stale)?;
        let query = active.model.normalize(vector)?;
        let answer = active.rows.rank_exact(&active.scope.members, &query, limit)?;
        // Recheck after arithmetic, then at each read. This is not yet an
        // atomic worker/publication boundary; B2 must prove the live lifecycle.
        self.semantic_query_ready()?;
        self.semantic.active.as_mut().ok_or(Refusal::Stale)?.answer = Some(answer);
        Ok(())
    }

    fn semantic_answer(&mut self) -> Result<&Answer, Refusal> {
        self.semantic_current_rows()?;
        if self.semantic.active.as_ref().is_none_or(|active| active.answer.is_none()) {
            return Err(Refusal::NoAnswer);
        }
        self.semantic_query_ready()?;
        self.semantic.active.as_ref().ok_or(Refusal::Inactive)?.answer.as_ref().ok_or(Refusal::NoAnswer)
    }
}

#[cfg(all(
    test,
    feature = "local-semantic-pilot",
    any(all(target_os = "linux", target_arch = "x86_64"), all(target_os = "macos", target_arch = "aarch64"))
))]
pub(crate) mod authored_probe;

#[cfg(test)]
mod tests;

#[cfg(test)]
impl Session {
    /// Test-only owner probe against the actual survey worker's joint receipt.
    /// No arbitrary model injection is compiled into normal product builds.
    pub(crate) fn semantic_test_owner_round_trip(&mut self, member: PhotoId) {
        self.hold_view = true;
        assert_eq!(Scope::capture(self).err(), Some(Refusal::UnsupportedScope));
        self.hold_view = false;
        let scope = Scope::capture(self).unwrap();
        self.semantic.begin(scope, ModelSpace::new(2).unwrap()).unwrap();
        let withheld = self.semantic_issue(member).unwrap();
        self.hold_view = true;
        assert_eq!(self.semantic_offer(withheld, &[3., 4.]), Err(Refusal::UnsupportedScope));
        self.hold_view = false;
        let scope = Scope::capture(self).unwrap();
        self.semantic.begin(scope, ModelSpace::new(2).unwrap()).unwrap();
        // A live Session cannot present an incomplete scope as a complete
        // answer. Partial coverage is mathematical-layer evidence only until
        // missing members have a qualified preflight/epoch classification.
        assert_eq!(self.semantic_issue_query(1).err(), Some(Refusal::IncompleteRows));
        let first = self.semantic_issue(member).unwrap();
        self.semantic_offer(first, &[3., 4.]).unwrap();
        let invalid = self.semantic_issue_query(1).unwrap();
        assert_eq!(self.semantic_rank(invalid, &[0., 0.]), Err(Refusal::BadVector));
        assert_eq!(self.semantic_answer().err(), Some(Refusal::NoAnswer));
        let query = self.semantic_issue_query(1).unwrap();
        self.semantic_rank(query, &[1., 0.]).unwrap();
        let answer = self.semantic_answer().unwrap();
        assert_eq!((answer.eligible, answer.covered, answer.unsearchable), (1, 1, 0));
        assert_eq!(answer.hits, vec![RankedHit { member, score: 0.6 }]);
        let old = self.semantic_issue(member).unwrap();
        assert_eq!(self.semantic_answer().err(), Some(Refusal::NoAnswer));
        self.refresh_view();
        let scope = Scope::capture(self).unwrap();
        self.semantic.begin(scope, ModelSpace::new(2).unwrap()).unwrap();
        let new = self.semantic_issue(member).unwrap();
        assert_eq!(self.semantic_offer(old, &[1., 0.]), Err(Refusal::Stale));
        self.semantic_offer(new, &[0., 1.]).unwrap();
        let query = self.semantic_issue_query(1).unwrap();
        self.semantic_rank(query, &[0., 1.]).unwrap();
        assert_eq!(self.semantic_answer().unwrap().hits, vec![RankedHit { member, score: 1.0 }]);
        self.hold_view = true;
        assert_eq!(self.semantic_answer().err(), Some(Refusal::UnsupportedScope));
        self.hold_view = false;
        assert_eq!(self.semantic_answer().err(), Some(Refusal::Inactive));
        self.semantic_withdraw();
        assert_eq!(self.semantic_issue(member).err(), Some(Refusal::Inactive));
    }
}

#[cfg(test)]
impl Session {
    pub(crate) fn semantic_test_begin_rank(&mut self, member: PhotoId) {
        let scope = Scope::capture(self).unwrap();
        self.semantic.begin(scope, ModelSpace::new(2).unwrap()).unwrap();
        let row = self.semantic_issue(member).unwrap();
        self.semantic_offer(row, &[1., 0.]).unwrap();
        let query = self.semantic_issue_query(1).unwrap();
        self.semantic_rank(query, &[1., 0.]).unwrap();
        assert_eq!(self.semantic_answer().unwrap().hits, vec![RankedHit { member, score: 1.0 }]);
    }

    pub(crate) fn semantic_test_rank_refuses_mutation(&mut self, member: PhotoId, mutate: impl FnOnce(&mut Self)) {
        let scope = Scope::capture(self).unwrap();
        self.semantic.begin(scope, ModelSpace::new(2).unwrap()).unwrap();
        let row = self.semantic_issue(member).unwrap();
        self.semantic_offer(row, &[1., 0.]).unwrap();
        let query = self.semantic_issue_query(1).unwrap();
        mutate(self);
        assert_eq!(self.semantic_rank(query, &[1., 0.]), Err(Refusal::Stale));
        assert_eq!(self.semantic_answer().err(), Some(Refusal::Inactive));
    }

    /// Test-only two-exposure proof over already settled, actual survey
    /// receipts. No worker dispatch or model access is added here.
    pub(crate) fn semantic_test_two_rows(&mut self, members: [PhotoId; 2]) {
        let scope = Scope::capture(self).unwrap();
        assert_ne!(members[0], members[1]);
        assert_eq!(scope.members, BTreeSet::from(members));
        assert!(members.iter().all(|id| self.semantic_witness(*id).is_some()));
        self.semantic.begin(scope, ModelSpace::new(2).unwrap()).unwrap();
        let first = self.semantic_issue(members[0]).unwrap();
        self.semantic_offer(first, &[1., 0.]).unwrap();
        assert_eq!(self.semantic_issue_query(2).err(), Some(Refusal::IncompleteRows));
        let second = self.semantic_issue(members[1]).unwrap();
        self.semantic_offer(second, &[0., 1.]).unwrap();

        let query = self.semantic_issue_query(1).unwrap();
        self.semantic_rank(query, &[1., 0.]).unwrap();
        let answer = self.semantic_answer().unwrap();
        assert_eq!((answer.eligible, answer.covered, answer.unsearchable), (2, 2, 0));
        assert_eq!(answer.hits, vec![RankedHit { member: members[0], score: 1.0 }]);

        let query = self.semantic_issue_query(2).unwrap();
        self.semantic_rank(query, &[0., 1.]).unwrap();
        let answer = self.semantic_answer().unwrap();
        assert_eq!((answer.eligible, answer.covered, answer.unsearchable), (2, 2, 0));
        assert_eq!(answer.hits, vec![RankedHit { member: members[1], score: 1.0 }, RankedHit { member: members[0], score: 0.0 }]);
    }

    pub(crate) fn semantic_test_two_row_query_stale(&mut self, members: [PhotoId; 2], mutate: impl FnOnce(&mut Self)) {
        self.semantic_test_two_rows(members);
        let query = self.semantic_issue_query(2).unwrap();
        mutate(self);
        assert_eq!(self.semantic_rank(query, &[1., 0.]), Err(Refusal::Stale));
        assert_eq!(self.semantic_answer().err(), Some(Refusal::Inactive));
    }

    pub(crate) fn semantic_test_answer_stale(&mut self) {
        assert_eq!(self.semantic_answer().err(), Some(Refusal::Stale));
    }

    pub(crate) fn semantic_test_answer_inactive(&mut self) {
        assert_eq!(self.semantic_answer().err(), Some(Refusal::Inactive));
    }
}

#[cfg(test)]
impl Session {
    pub(crate) fn semantic_test_explicit_preflight(&mut self, members: [PhotoId; 2], invalidate: impl FnOnce(&mut Self)) {
        self.visible();
        self.selection = crate::Selection::new(members.to_vec(), Some(members[0]));
        let query = "  Red café 日本語  ";
        let mut ready = ExplicitPreflight::prepare(self, true, query, 2).unwrap();
        assert_eq!(ready.scope.members, BTreeSet::from(members));
        assert_eq!(ready.query, query, "qualified tokenizer receives the original case and whitespace");
        assert_eq!(ready.limit, 2);
        assert_eq!(ready.witnesses.len(), 2);
        assert_eq!(ready.deadline, ready.witnesses.values().map(|w| w.0.presence.expiry()).min().unwrap());
        // Expire only the request deadline, without a sleep or changing the
        // actual fresh receipts. Old ready state must not grant a row issue.
        ready.deadline = Instant::now();
        self.semantic.begin_explicit(ModelSpace::new(2).unwrap(), ready).unwrap();
        assert_eq!(self.semantic_issue(members[0]).err(), Some(Refusal::Stale));
        assert_eq!(self.semantic_answer().err(), Some(Refusal::Inactive));
        let ready = ExplicitPreflight::prepare(self, true, query, 2).unwrap();

        // A withdrawn receipt for the *second* selected row must retire the
        // entire activation BEFORE offering or decoding the first row.
        self.semantic.begin_explicit(ModelSpace::new(2).unwrap(), ready).unwrap();
        invalidate(self);
        assert_eq!(self.semantic_issue(members[0]).err(), Some(Refusal::Stale));
        assert_eq!(self.semantic_answer().err(), Some(Refusal::Inactive));
        assert_eq!(ExplicitPreflight::prepare(self, true, query, 2).err(), Some(Refusal::NoWitness));
        self.selection = crate::Selection::single(members[0]);
        let ready = ExplicitPreflight::prepare(self, true, query, 1).unwrap();
        assert_eq!(ready.scope.members, BTreeSet::from([members[0]]));
        self.semantic.begin_explicit(ModelSpace::new(2).unwrap(), ready).unwrap();
        let row = self.semantic_issue(members[0]).unwrap();
        self.semantic_offer(row, &[1., 0.]).unwrap();
        assert_eq!(self.semantic_issue_query(2).err(), Some(Refusal::BadLimit));
        let ticket = self.semantic_issue_query(1).unwrap();
        self.semantic_rank(ticket, &[1., 0.]).unwrap();
        let answer = self.semantic_answer().unwrap();
        assert_eq!((answer.eligible, answer.covered, answer.unsearchable), (1, 1, 0));
        assert_eq!(answer.hits, vec![RankedHit { member: members[0], score: 1.0 }]);

        // Observer sees the route selection change; the completed answer
        // must never reappear when a similarly named cohort returns.
        self.selection = crate::Selection::single(members[1]);
        assert_eq!(self.semantic_answer().err(), Some(Refusal::Stale));
        self.selection = crate::Selection::single(members[0]);
        assert_eq!(self.semantic_answer().err(), Some(Refusal::Inactive));
    }
}
