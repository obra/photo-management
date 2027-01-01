//! The engine's culling run. The catalog is the only owner of decisions;
//! the run retains membership, navigation and what the user has seen.

use lightcraft_catalog::{Aspects, Catalog, Flag, Op, PhotoId};
use lightcraft_cull::run::{ClockProtection, Commit, Mark, Moved, Run};
use lightcraft_cull::stops::Stops;
use lightcraft_cull::taste::{Lesson, Trait, Traits};
use lightcraft_preview::Hash128;
use lightcraft_reads::{Best, Reason, Verdict};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use crate::{Result, Session};

pub const DIR: &str = "cull-runs";
mod clock_basis;
mod exposure_variation;
#[cfg(not(target_arch = "wasm32"))]
mod persistence;
mod receipts;
pub(crate) use receipts::UndoTicket;

#[derive(Debug)]
pub struct CullRun {
    pub serial: u64,
    pub name: String,
    pub(crate) run: Run,
    frozen: Arc<Stops>,
    partition_epoch: u64,
    receipt_nonce: Option<String>,
    recovery_open: bool,
    /// Live catalog partition generation last compared to this run.
    stack_updates: Option<(u64, bool)>,
    stack_updates_checked: Option<web_time::Instant>,
    /// Exact companions at the start, absent only in old saved runs.
    pair_scope: Option<PairScope>,
    pair_scope_checked: Cell<Option<(u64, bool)>>,
    // A once displayed protected sibling must not become an implicit reject
    // after a metadata edit within this open sitting. Exact member IDs only;
    // an explicitly refreshed partition or new sitting resets the protection.
    exposure_guards: RefCell<exposure_variation::Guards>,
    clock_guards: RefCell<clock_basis::Guards>,
    exposure_authority_revision: Option<u64>,
    stack_updates_waiting_looks: Option<u64>,
    pub(crate) revision: u64,
    pub(crate) plain: bool,
    pub(crate) source: String,
    pub(crate) board: Option<lightcraft_cull::board::Board>,
    // The Board's window epoch is local to an instance. The engine's token
    // advances across replacement too, including structural Undo of the
    // exact same frame tuple in the same run/library.
    board_window_epoch: Option<u64>,
    board_window_token: u64,
    // Exact stamps bound to an accepted current-row presentation. This is
    // distinct from the cache of images seen anywhere in the run.
    board_window_stamps: HashMap<PhotoId, Hash128>,
    entered: web_time::Instant,
    taste_input: Option<TasteInput>,
    /// Explicit renderer acknowledgments, local to the open run and current derived picture.
    presented: HashMap<PhotoId, Hash128>,
    #[cfg(not(target_arch = "wasm32"))]
    writer: Option<persistence::Writer>,
}

#[derive(Clone, Debug)]
pub(crate) struct CursorSwap {
    pub serial: u64,
    pub before: Option<u64>,
    pub after: Option<u64>,
    lesson: Option<(u64, Lesson)>,
    learn_again: bool,
    partition: Option<(Arc<Stops>, Arc<Stops>)>,
}

#[derive(Debug)]
struct TasteInput {
    frames: Vec<PhotoId>,
    traits: Vec<Traits>,
    tied: Vec<usize>,
    led: bool,
}

pub(crate) fn mark(catalog: &Catalog, key: u64) -> Mark {
    // A hidden JPEG pick is still the photographer's pick: protect it from
    // an automatic rejection when keeping another frame. A group is rejected
    // only when every member is rejected. Explicit decisions obey the
    // library's action scope and can be undone to the independent old flags.
    let lead = catalog.shown_for(PhotoId(key));
    let flags = std::iter::once(lead).chain(catalog.companions(lead).iter().copied()).filter_map(|id| catalog.photo(id).map(|p| p.flag));
    let mut all_reject = true;
    let mut any = false;
    for flag in flags {
        any = true;
        if flag == Flag::Pick {
            return Mark::Pick;
        }
        all_reject &= flag == Flag::Reject;
    }
    if any && all_reject { Mark::Reject } else { Mark::None }
}

pub(crate) fn flag(mark: Mark) -> Flag {
    match mark {
        Mark::None => Flag::None,
        Mark::Pick => Flag::Pick,
        Mark::Reject => Flag::Reject,
    }
}

/// Make an explicit user's decision, including the companion when pairing is
/// enabled. Deduplicate so a gesture remains one batch even in a large selection.
pub(crate) fn flag_ops(catalog: &Catalog, marks: impl IntoIterator<Item = (u64, Mark)>) -> Vec<Op> {
    let mut touched = std::collections::BTreeSet::new();
    marks
        .into_iter()
        .flat_map(|(key, mark)| targets(catalog, key).into_iter().map(move |id| (id, flag(mark))))
        .filter_map(|(id, flag)| {
            let p = catalog.photo(id)?;
            (p.in_library() && p.flag != flag && touched.insert(id)).then_some(Op::SetFlag { id, flag })
        })
        .collect()
}

pub(crate) fn targets(catalog: &Catalog, key: u64) -> Vec<PhotoId> {
    let lead = catalog.shown_for(PhotoId(key));
    if !catalog.settings().pairs {
        return vec![lead];
    }
    std::iter::once(lead).chain(catalog.companions(lead).iter().copied()).collect()
}

/// Any independent physical mark is evidence of file-level choice, not
/// permission for a stack, bracket, or Board to overwrite either file.
pub(crate) fn mixed_file_marks(catalog: &Catalog, key: u64) -> bool {
    let lead = catalog.shown_for(PhotoId(key));
    let Some(raw) = catalog.photo(lead) else { return true };
    if !raw.in_library() {
        return true;
    }
    catalog
        .companions(lead)
        .iter()
        .any(|id| catalog.photo(*id).is_none_or(|p| !p.in_library() || (p.flag, p.rating, p.label) != (raw.flag, raw.rating, raw.label)))
}

/// An unlinked paired exposure cannot be implicitly rejected: changing
/// only the displayed RAW would not decide the exposure as a whole.
pub(crate) fn may_implicitly_reject(catalog: &Catalog, key: u64) -> bool {
    !mixed_file_marks(catalog, key) && (catalog.settings().pairs || catalog.companions(catalog.shown_for(PhotoId(key))).is_empty())
}

fn source_with_pair_mode(source: String, pairs: bool) -> String {
    let mut source = serde_json::from_str::<serde_json::Value>(&source)
        .ok()
        .filter(serde_json::Value::is_object)
        .unwrap_or_else(|| serde_json::json!({"namedSource": source}));
    if pairs {
        source["pairMode"] = serde_json::json!(true);
    } else if let Some(object) = source.as_object_mut() {
        object.remove("pairMode");
    }
    source.to_string()
}

/// Sparse, stable file membership; an empty map explicitly means no frozen
/// lead had companions. Persist this rather than reconstructing it on reopen.
type PairScope = BTreeMap<u64, Vec<u64>>;

fn capture_pair_scope(catalog: &Catalog, stops: &Stops) -> PairScope {
    stops
        .all()
        .iter()
        .filter_map(|&key| {
            let mut companions: Vec<_> = catalog.companions(PhotoId(key)).iter().map(|id| id.0).collect();
            companions.sort_unstable();
            (!companions.is_empty()).then_some((key, companions))
        })
        .collect()
}

impl CullRun {
    pub fn run(&self) -> &Run {
        &self.run
    }

    /// The catalog has stack updates for this particular frozen source.
    pub fn stack_updates_ready(&self) -> bool {
        self.stack_updates.is_some_and(|(_, ready)| ready)
    }

    pub(crate) fn refresh_stacks_problem(&self) -> Option<&'static str> {
        // Named runs now persist pair mode as JSON; recognize both the legacy and
        // wrapped identity so refreshing never replaces a ranked sitting.
        let sitting = self.source.starts_with("sitting:")
            || serde_json::from_str::<serde_json::Value>(&self.source)
                .ok()
                .and_then(|source| source["namedSource"].as_str().map(|name| name.starts_with("sitting:")))
                .unwrap_or(false);
        if sitting {
            // Ranked/limited review order is intentional, not capture order.
            Some("Timed sittings keep their selected stack order; start a new sitting instead")
        } else if self.frozen.all().len() != self.run.stops().all().len() {
            // Keep temporarily removed members in the frozen partition so
            // Undo or Reopen can restore them rather than forgetting them.
            Some("Some photos were removed from this run; restore them or start a new run before refreshing stacks")
        } else {
            None
        }
    }

    /// Returns whether a large-run check is pending and should trigger another
    /// UI repaint. Once an update is announced, latch it until explicit
    /// refresh rather than repeatedly walking the source during survey.
    fn sync_stack_updates(&mut self, catalog: &Catalog, defer_large: bool) -> bool {
        if self.refresh_stacks_problem().is_some() {
            self.stack_updates = None;
            self.stack_updates_checked = None;
            self.stack_updates_waiting_looks = None;
            return false;
        }
        if self.stack_updates_ready() {
            return false;
        }
        let generation = catalog.stops_generation();
        if self.stack_updates.is_some_and(|(known, _)| known == generation)
            && self.stack_updates_waiting_looks.is_none_or(|known| known == catalog.look_hash_revision())
        {
            return false;
        }
        // Catalog generation changes can arrive in bursts while measurements
        // finish. Coalesce large archive checks instead of re-sorting the
        // selected membership on each frame; the pending repaint ensures
        // the final batch is checked even if the survey has just finished.
        if defer_large
            && self.frozen.all().len() >= 100_000
            && self.stack_updates_checked.is_some_and(|last| last.elapsed() < std::time::Duration::from_secs(2))
        {
            return true;
        }
        // Compare only members of this frozen source, not global stack totals.
        let live = catalog.stops().restrict_to(self.frozen.all());
        // restrict_to can omit an id that has become a hidden RAW+JPEG
        // companion even while the record remains in the library.
        let waiting = would_split_unmeasured_lookalikes(catalog, self.run.stops(), &live);
        self.stack_updates_waiting_looks = waiting.then(|| catalog.look_hash_revision());
        let changed = !waiting && live.all().len() == self.frozen.all().len() && !same_partition(&live, self.run.stops());
        self.stack_updates = Some((generation, changed));
        self.stack_updates_checked = Some(web_time::Instant::now());
        false
    }

    pub fn save_problem(&self) -> Option<String> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.writer.as_ref().and_then(persistence::Writer::problem)
        }
        #[cfg(target_arch = "wasm32")]
        {
            None
        }
    }

    /// The frozen source identity, or an explicit selection/sitting name.
    pub fn source_key(&self) -> &str {
        &self.source
    }
    pub fn plain(&self) -> bool {
        self.plain
    }

    pub fn staged(&self) -> Option<u64> {
        self.run.staged().filter(|key| self.run.shows(*key))
    }

    pub fn pair_mode_matches(&self, pairs: bool) -> bool {
        // Legacy non-JSON named runs recorded no mode. Do not guess which
        // files belonged to the frozen membership; require a fresh run.
        serde_json::from_str::<serde_json::Value>(&self.source)
            .ok()
            .filter(serde_json::Value::is_object)
            .is_some_and(|source| source["pairMode"].as_bool().unwrap_or(false) == pairs)
    }

    /// No frozen exposure may acquire a file or change its lead behind the
    /// photographer's back. Unrelated imports do not change the old scope.
    pub fn pair_scope_matches(&self, catalog: &Catalog) -> bool {
        if !self.pair_mode_matches(catalog.settings().pairs) {
            return false;
        }
        // Old unpaired runs did not record companions. They are safe to
        // resume only if none of their frozen files now belongs to a pair.
        // Old linked runs with unknown membership remain fail-closed.
        if self.pair_scope.is_none() && catalog.settings().pairs {
            return false;
        }
        let topology = Aspects::PRESENCE.with(Aspects::FILE).with(Aspects::CAPTURED).with(Aspects::GEAR).with(Aspects::META);
        if let Some((revision, matches)) = self.pair_scope_checked.get()
            && (revision == catalog.revision || catalog.photo_aspects_since(revision).is_some_and(|a| !a.any_of(topology)))
        {
            self.pair_scope_checked.set(Some((catalog.revision, matches)));
            return matches;
        }
        let matches = self.frozen.all().iter().all(|&key| {
            let id = PhotoId(key);
            if catalog.shown_for(id) != id {
                return false;
            }
            let expected = self.pair_scope.as_ref().and_then(|scope| scope.get(&key)).map_or(&[][..], Vec::as_slice);
            let actual = catalog.companions(id);
            expected.len() == actual.len() && actual.iter().all(|id| expected.binary_search(&id.0).is_ok())
        });
        self.pair_scope_checked.set(Some((catalog.revision, matches)));
        matches
    }

    /// Conservative protection is monotone within the open frozen partition.
    /// A newly qualified stop protects siblings immediately; a later metadata
    /// edit cannot silently remove an already displayed protection.
    pub fn exposure_variation(&self, catalog: &Catalog, stop: usize) -> bool {
        self.exposure_protection(catalog, stop) != exposure_variation::Protection::None
    }
    pub(crate) fn exposure_protection_uncertain(&self, catalog: &Catalog, stop: usize) -> bool {
        self.exposure_protection(catalog, stop) == exposure_variation::Protection::Uncertain
    }
    fn exposure_protection(&self, catalog: &Catalog, stop: usize) -> exposure_variation::Protection {
        self.exposure_guards.borrow_mut().check(catalog, self.run.stops(), stop, &self.frozen)
    }
    /// Independent restriction on bulk-reject authority for a frozen
    /// inferred group. Never reports an exposure variation.
    pub fn clock_protection(&self, catalog: &Catalog, stop: usize) -> Option<ClockProtection> {
        self.clock_guards.borrow_mut().check(catalog, self.run.stops(), stop, &self.frozen)
    }

    pub fn implicit_protection(&self, catalog: &Catalog, stop: usize) -> bool {
        // Evaluate both so clock evidence is latched even if an independent
        // exposure guard already withholds rejection.
        let exposure = self.exposure_variation(catalog, stop);
        let clock = self.clock_protection(catalog, stop).is_some();
        exposure || clock
    }

    fn clock_reauth(&self, stop: usize) -> bool {
        self.clock_guards.borrow().reauth_for(self.run.stops(), stop, &self.frozen)
    }

    pub(crate) fn clock_scope_ticket_required(&self, catalog: &Catalog, stop: usize) -> bool {
        self.clock_protection(catalog, stop).is_some() || self.clock_reauth(stop)
    }

    pub(crate) fn scope_ticket_required(&self, catalog: &Catalog, stop: usize) -> bool {
        self.implicit_protection(catalog, stop) || self.clock_reauth(stop)
    }

    pub(crate) fn legacy_scope_reauth(&self, catalog: &Catalog, stop: usize) -> bool {
        self.legacy_exposure_reauth(stop) || self.clock_protection(catalog, stop).is_some() || self.clock_reauth(stop)
    }

    /// Re-evaluate a formerly protected grouping even if its catalog
    /// partition happens to be identical. Use the existing refresh command.
    pub fn clock_refresh_available(&self) -> bool {
        self.clock_guards.borrow().has_protection() && self.refresh_stacks_problem().is_none()
    }

    pub(crate) fn decision_scope_ticket(&self, catalog: &Catalog, stop: usize) -> Option<String> {
        let base = self.exposure_protection_ticket()?;
        if self.clock_scope_ticket_required(catalog, stop) {
            let serial = self.clock_guards.borrow_mut().ticket_serial(catalog, self.run.stops(), stop, &self.frozen)?;
            Some(format!("{base}:c:{serial}"))
        } else {
            Some(base)
        }
    }

    /// Legacy pages expose one presentation ticket. Bind any affected
    /// materialized clock rows to it, leaving ordinary unprotected rows
    /// ungated; changing a row elsewhere does not revoke this page.
    pub(crate) fn legacy_scope_ticket(&self, catalog: &Catalog) -> Option<String> {
        let mut ticket = self.exposure_protection_ticket()?;
        for row in self.board.as_ref()?.rows().iter().filter(|row| row.oversized.is_none()) {
            let stop = row.stop as usize;
            if self.clock_scope_ticket_required(catalog, stop) {
                use std::fmt::Write as _;
                let serial = self.clock_guards.borrow_mut().ticket_serial(catalog, self.run.stops(), stop, &self.frozen)?;
                write!(ticket, ":c:{}={serial}", row.stop).ok()?;
            }
        }
        Some(ticket)
    }

    pub(crate) fn exposure_protection_ticket(&self) -> Option<String> {
        let revision = self.exposure_authority_revision?;
        self.receipt_nonce.as_ref().map(|nonce| format!("{nonce}:{}:{revision}", self.partition_epoch))
    }

    pub(crate) fn legacy_exposure_reauth(&self, stop: usize) -> bool {
        self.exposure_guards.borrow().legacy_reauth() && exposure_variation::current_frozen_trio(self.run.stops(), stop, &self.frozen).is_some()
    }

    /// Visual pairing is independent of authority to overwrite mixed original marks.
    pub fn requires_original_choice(&self, catalog: &Catalog, key: u64) -> bool {
        catalog.settings().pairs && !catalog.companions(catalog.shown_for(PhotoId(key))).is_empty() && mixed_file_marks(catalog, key)
    }

    pub fn plan(&self, catalog: &Catalog) -> Option<Commit> {
        let key = self.staged()?;
        if self.requires_original_choice(catalog, key) {
            return None;
        }
        self.run.plan_commit().map(|plan| self.protect_plan(catalog, plan))
    }

    /// Exact hypothetical plan on the same currently shown stop, using the
    /// same protection filter as the actual staged commit (no staging/IO).
    pub fn plan_for(&self, catalog: &Catalog, key: u64) -> Option<Commit> {
        self.staged()?;
        if self.requires_original_choice(catalog, key) {
            return None;
        }
        self.run.plan_commit_for_current_stop(key).map(|plan| self.protect_plan(catalog, plan))
    }

    fn protect_plan(&self, catalog: &Catalog, mut plan: Commit) -> Commit {
        let stop = plan.stop as usize;
        let protection = self.exposure_protection(catalog, stop);
        plan.clock_protection = self.clock_protection(catalog, stop);
        if protection != exposure_variation::Protection::None {
            plan.exposure_variation = true;
            plan.exposure_protection_uncertain = protection == exposure_variation::Protection::Uncertain;
        }
        if plan.exposure_variation || plan.clock_protection.is_some() {
            plan.left_out.append(&mut plan.reject);
        }
        if plan.exposure_variation || plan.clock_protection.is_some() || self.clock_reauth(stop) {
            plan.protection_ticket = self.decision_scope_ticket(catalog, stop);
            if self.clock_reauth(stop) && plan.protection_ticket.is_none() && plan.clock_protection.is_none() {
                plan.clock_protection = Some(ClockProtection::UncertainScope);
                plan.left_out.append(&mut plan.reject);
            }
        }
        // The staged keep is explicit. Every other automatic pick/reject
        // leaves independent conflicting companion marks unchanged.
        plan.exposures.retain(|key| {
            if mixed_file_marks(catalog, *key) {
                plan.left_out.push(*key);
                false
            } else {
                true
            }
        });
        plan.reject.retain(|key| {
            if !may_implicitly_reject(catalog, *key) {
                plan.left_out.push(*key);
                false
            } else {
                true
            }
        });
        plan
    }

    pub(crate) fn clear_board(&mut self) {
        self.board = None;
        self.board_window_epoch = None;
        self.board_window_stamps.clear();
    }

    pub(crate) fn window_board(&self) -> bool {
        self.board.as_ref().is_some_and(|board| board.window_epoch().is_some())
    }

    pub(crate) fn clear_window_board(&mut self) {
        if self.window_board() {
            self.clear_board();
        }
    }

    pub(crate) fn set_observed_only(&mut self, on: bool) {
        if on != self.run.observed_only() {
            self.clear_window_board();
        }
        self.run.set_observed_only(on);
    }

    pub(crate) fn refresh_board_window_token(&mut self) -> Result<Option<u64>> {
        let epoch = self.board.as_ref().and_then(|board| board.window_epoch());
        if epoch != self.board_window_epoch {
            self.board_window_stamps.clear();
            if epoch.is_some() {
                self.board_window_token = self
                    .board_window_token
                    .checked_add(1)
                    .ok_or_else(|| crate::EngineError::Other("review board presentation tokens exhausted".into()))?;
            }
            self.board_window_epoch = epoch;
        }
        Ok(epoch.map(|_| self.board_window_token))
    }

    // Same bounded stamp discipline as the run's existing 2048 picture
    // acknowledgments. A long viewport may evict earlier rows' authority;
    // a later commit must have a fresh exact row presentation instead.
    pub(crate) fn remember_board_window_stamps(&mut self, stamps: &[(PhotoId, Hash128)]) {
        let additional = stamps.iter().filter(|(id, _)| !self.board_window_stamps.contains_key(id)).count();
        if self.board_window_stamps.len().saturating_add(additional) > 2048 {
            self.board_window_stamps.clear();
        }
        if stamps.len() <= 2048 {
            self.board_window_stamps.extend(stamps.iter().copied());
        }
    }

    pub(crate) fn stale_board_window_stamps(&self, current: impl Fn(PhotoId) -> Option<Hash128>) -> bool {
        self.board_window_stamps.iter().any(|(&id, &stamp)| current(id) != Some(stamp))
    }

    pub(crate) fn invalidate_window_presentation(&mut self) {
        if let Some(board) = &mut self.board {
            board.invalidate_window_presentation();
        }
        self.board_window_stamps.clear();
    }

    pub(crate) fn board_window_stamp(&self, id: PhotoId) -> Option<Hash128> {
        self.board_window_stamps.get(&id).copied()
    }

    fn set_partition(&mut self, stops: Arc<Stops>, catalog: &Catalog) {
        self.recovery_open = false;
        self.partition_epoch = if self.partition_epoch == 0 { 0 } else { self.partition_epoch.checked_add(1).unwrap_or(0) };
        self.run.restack((*stops).clone());
        self.run.drop_photos(&|key| !catalog.photo(PhotoId(key)).is_some_and(|p| p.in_library()));
        self.frozen = stops;
        self.exposure_guards.get_mut().reset_for_partition();
        // Structural edits/Undo do not erase previously known clock disagreement.
        self.clock_guards.get_mut().clear_partition_cache();
        self.exposure_authority_revision = self.exposure_authority_revision.and_then(|r| r.checked_add(1));
        self.stack_updates = None;
        self.stack_updates_checked = None;
        self.pair_scope_checked.set(None);
        self.stack_updates_waiting_looks = None;
        self.clear_board();
        self.taste_input = None;
        self.presented.clear();
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(writer) = &self.writer {
            writer.repartition(self.frozen.freeze(), self.partition_epoch);
        }
    }

    pub(crate) fn sync(&mut self, catalog: &Catalog) {
        if self.revision == catalog.revision {
            return;
        }
        let topology = Aspects::PRESENCE.with(Aspects::FILE).with(Aspects::CAPTURED).with(Aspects::GEAR).with(Aspects::META);
        let topology_changed = catalog.photos_changed_since(self.revision, topology).is_none_or(|ids| !ids.is_empty());
        let changed = if topology_changed { None } else { catalog.photos_changed_since(self.revision, Aspects::FLAG.with(Aspects::PRESENCE)) };
        let unknown_flag_changes = changed.is_none();
        let keys: Vec<u64> = changed.map_or_else(
            || self.frozen.all().to_vec(),
            |ids| {
                let mut keys: Vec<_> = ids.into_iter().flat_map(|id| [id.0, catalog.shown_for(id).0]).collect();
                keys.sort_unstable();
                keys.dedup();
                keys
            },
        );
        let gone: std::collections::HashSet<u64> = keys
            .iter()
            .copied()
            .filter(|key| self.run.stops().position(*key).is_some() && !catalog.photo(PhotoId(*key)).is_some_and(|p| p.in_library()))
            .collect();
        let came_back = keys.iter().any(|key| {
            self.frozen.position(*key).is_some()
                && self.run.stops().position(*key).is_none()
                && catalog.photo(PhotoId(*key)).is_some_and(|photo| photo.in_library())
        });
        if came_back {
            self.run.restack((*self.frozen).clone());
            self.run.drop_photos(&|key| !catalog.photo(PhotoId(key)).is_some_and(|photo| photo.in_library()));
            self.clear_board();
        } else if !gone.is_empty() {
            self.run.drop_photos(&|key| gone.contains(&key));
            self.clear_board();
        }
        // A change to one physical companion may affect which implicit
        // decisions are safe even if the virtual exposure mark is unchanged.
        // For a known delta keys is sorted and includes each shown exposure
        // lead. Unknown deltas conservatively retire paint but keep drafts.
        let window_physical_changed = self.board.as_ref().is_some_and(|board| {
            if board.window_epoch().is_none() {
                return false;
            }
            let touches = |keys: &[u64]| board.rows().iter().any(|row| row.frames.iter().any(|key| keys.binary_search(key).is_ok()));
            if unknown_flag_changes || touches(&keys) {
                return true;
            }
            let Some(changed) = catalog.photos_changed_since(self.revision, Aspects::RATING.with(Aspects::LABEL)) else {
                return true;
            };
            let mut relevant: Vec<_> = changed.into_iter().flat_map(|id| [id.0, catalog.shown_for(id).0]).collect();
            relevant.sort_unstable();
            relevant.dedup();
            touches(&relevant)
        });
        if window_physical_changed {
            self.invalidate_window_presentation();
        }
        self.run.sync(&keys, |key| mark(catalog, key));
        self.revision = catalog.revision;
        if let Some(board) = &mut self.board {
            board.refresh(&self.run);
        }
    }
}

/// A previous measured look-alike group must not split merely because the
/// live catalog has not yet loaded its evidence (notably after reopening).
fn would_split_unmeasured_lookalikes(catalog: &Catalog, old: &Stops, new: &Stops) -> bool {
    (0..old.len()).any(|i| {
        if old.why(i) != lightcraft_cull::stops::Why::LookAlike {
            return false;
        }
        let frames = old.frames(i);
        let Some(first) = frames.first().and_then(|&key| new.stop_of(key)) else { return true };
        if frames.iter().all(|&key| new.stop_of(key) == Some(first)) {
            return false; // preserves this group, possibly merging more frames
        }
        // A filtered frozen source can have been grouped via an excluded
        // frame. Include still-live excluded leads in the necessary evidence.
        let relevant: Vec<_> = frames
            .iter()
            .copied()
            .chain(old.left_out(i))
            .map(PhotoId)
            .filter(|&id| catalog.photo(id).is_some_and(|photo| photo.in_library()) && catalog.shown_for(id) == id)
            .collect();
        !catalog.has_look_hashes(relevant)
    })
}

fn same_partition(a: &Stops, b: &Stops) -> bool {
    a.len() == b.len()
        && a.all() == b.all()
        && (0..a.len()).all(|i| a.frames(i) == b.frames(i) && a.why(i) == b.why(i) && a.left_out(i).eq(b.left_out(i)))
}

fn comparable(v: &Verdict, n: usize) -> Option<(Option<usize>, Vec<usize>)> {
    match (&v.best, v.reason) {
        (Best::Clear(i), Reason::Sharper { .. } | Reason::OthersHaveIssues { .. }) if *i < n => Some((Some(*i), vec![*i])),
        (Best::Tied(tied), Reason::TooClose { .. })
            if tied.len() > 1
                && tied.iter().all(|i| *i < n)
                && tied.iter().copied().collect::<std::collections::HashSet<_>>().len() == tied.len() =>
        {
            Some((None, tied.clone()))
        }
        _ => None,
    }
}

impl Session {
    pub(crate) fn sync_cull(&mut self) {
        if let Some(run) = &mut self.cull_run {
            run.sync(&self.catalog);
        }
    }

    /// Check after survey results arrive; unchanged catalog generations never
    /// rebuild the source subset on every repaint.
    pub(crate) fn sync_cull_stack_updates(&mut self, defer_large: bool) -> bool {
        self.cull_run.as_mut().is_some_and(|cull| cull.sync_stack_updates(&self.catalog, defer_large))
    }

    pub(crate) fn cull_cursor(&self) -> Option<(u64, Option<u64>)> {
        self.cull_run.as_ref().map(|r| (r.serial, r.run.staged()))
    }

    pub(crate) fn remember_cull_cursor(&mut self, before: Option<(u64, Option<u64>)>, changed: bool) {
        if !changed {
            return;
        }
        let Some((serial, before)) = before else { return };
        let Some((now, after)) = self.cull_cursor() else { return };
        if serial == now
            && let Some(entry) = self.undo.last_mut()
        {
            entry.cull_cursor = Some(CursorSwap { serial, before, after, lesson: None, learn_again: false, partition: None });
        }
    }

    pub(crate) fn put_back_cull_cursor(&mut self, cursor: Option<CursorSwap>) -> Option<CursorSwap> {
        self.sync_cull();
        let cursor = cursor?;
        if let Some(r) = &mut self.cull_run
            && r.serial == cursor.serial
        {
            if let Some((before, _)) = &cursor.partition {
                r.set_partition(Arc::clone(before), &self.catalog);
                // The cursor swap did not store the old guard envelope; it
                // cannot grant an implicit rejection under changed metadata.
                r.exposure_guards.get_mut().fail_closed();
            }
            if let Some(key) = cursor.before {
                r.run.go_to(key);
            }
        }
        if let Some((id, lesson)) = &cursor.lesson {
            if cursor.learn_again {
                self.cull_taste.committed(*id, lesson.clone());
            } else {
                self.cull_taste.take_back(*id);
            }
        }
        Some(CursorSwap {
            serial: cursor.serial,
            before: cursor.after,
            after: cursor.before,
            lesson: cursor.lesson,
            learn_again: !cursor.learn_again,
            partition: cursor.partition.map(|(before, after)| (after, before)),
        })
    }

    /// Create a new run, or resume its frozen membership when called for the same source.
    pub fn start_cull(&mut self, ids: &[PhotoId], name: String, source: String, restart: bool) -> Result<()> {
        self.start_cull_observed(ids, name, source, restart, None)
    }
    pub fn start_cull_observed(&mut self, ids: &[PhotoId], name: String, source: String, restart: bool, observed_only: Option<bool>) -> Result<()> {
        let source = source_with_pair_mode(source, self.catalog.settings().pairs);
        if !restart && self.cull_run.as_ref().is_some_and(|run| !run.pair_scope_matches(&self.catalog)) {
            return Err(crate::EngineError::Other("Exposure membership or action scope changed; start a fresh Cull run".into()));
        }
        if !restart
            && let Some(cull) = &mut self.cull_run
            && cull.source == source
        {
            if !cull.pair_scope_matches(&self.catalog) {
                return Err(crate::EngineError::Other("Exposure membership changed; start a fresh Cull run".into()));
            }
            if let Some(on) = observed_only {
                cull.set_observed_only(on);
            }
            return Ok(());
        }
        let keys: Vec<u64> = ids.iter().map(|id| self.catalog.shown_for(*id).0).collect();
        let stops = self.catalog.stops().restrict_to(&keys);
        if self.xmp.auto_write {
            self.catalog.warm_sidecar_stems();
        }
        self.start_cull_stops_observed(stops, name, source, restart, observed_only)
    }

    pub(crate) fn start_cull_stops_observed(
        &mut self,
        stops: lightcraft_cull::stops::Stops,
        name: String,
        source: String,
        restart: bool,
        observed_only: Option<bool>,
    ) -> Result<()> {
        let source = source_with_pair_mode(source, self.catalog.settings().pairs);
        if !restart && self.cull_run.as_ref().is_some_and(|run| !run.pair_scope_matches(&self.catalog)) {
            return Err(crate::EngineError::Other("Exposure membership or action scope changed; start a fresh Cull run".into()));
        }
        if !restart
            && let Some(cull) = &mut self.cull_run
            && cull.source == source
        {
            if !cull.pair_scope_matches(&self.catalog) {
                return Err(crate::EngineError::Other("Exposure membership changed; start a fresh Cull run".into()));
            }
            if let Some(on) = observed_only {
                cull.set_observed_only(on);
            }
            return Ok(());
        }
        self.flush_cull()?;
        // Do not publish a new run while an earlier decision survives as authority.
        self.retire_cull_marks()?;
        let time = web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).map_or(0, |t| t.as_micros().min(u128::from(u64::MAX)) as u64);
        self.cull_serial = self.cull_serial.saturating_add(1).max(time);
        let pair_scope = Some(capture_pair_scope(&self.catalog, &stops));
        let mut run = CullRun {
            serial: self.cull_serial,
            name,
            source,
            frozen: Arc::new(stops.clone()),
            partition_epoch: 1,
            receipt_nonce: receipts::fresh_nonce(),
            recovery_open: false,
            stack_updates: Some((self.catalog.stops_generation(), false)),
            stack_updates_checked: Some(web_time::Instant::now()),
            pair_scope,
            pair_scope_checked: Cell::new(None),
            exposure_guards: RefCell::new(Default::default()),
            clock_guards: RefCell::new(Default::default()),
            exposure_authority_revision: Some(0),
            stack_updates_waiting_looks: None,
            run: Run::new_observed(stops, |key| mark(&self.catalog, key), observed_only.unwrap_or(false)),
            revision: self.catalog.revision,
            plain: false,
            board: None,
            board_window_epoch: None,
            board_window_token: 0,
            board_window_stamps: HashMap::new(),
            entered: web_time::Instant::now(),
            taste_input: None,
            presented: HashMap::new(),
            #[cfg(not(target_arch = "wasm32"))]
            writer: None,
        };
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(lib) = self.library.as_ref().filter(|lib| lib.on_disk) {
            let membership = persistence::Membership {
                serial: run.serial,
                name: run.name.clone(),
                source: run.source.clone(),
                partition: run.run.stops().freeze(),
                partition_epoch: run.partition_epoch,
                pair_scope: run.pair_scope.clone(),
                clock_guard_version: clock_basis::Marker::Version(clock_basis::VERSION),
            };
            let mut position = run.run.save_position();
            position.seen = run.run.staged().filter(|id| run.run.is_seen(*id)).into_iter().collect();
            let checkpoint = persistence::Checkpoint {
                serial: run.serial,
                partition_epoch: run.partition_epoch,
                position,
                plain: false,
                pace: self.cull_pace.clone(),
                taste: self.cull_taste.clone(),
                catalog_sequence: Some(lib.journal().seq().saturating_add(self.pending_log.len() as u64)),
                exposure_guards: Some(run.exposure_guards.borrow().envelope(run.partition_epoch)),
                clock_guards: clock_basis::SavedEnvelope::Valid(run.clock_guards.borrow().envelope(run.partition_epoch)),
            };
            run.writer = Some(
                persistence::Writer::start(&lib.dir, membership, checkpoint, true)
                    .map_err(|e| crate::EngineError::Other(format!("cannot start saving cull run: {e}")))?,
            );
        }
        run.run.drain_state_changes();
        self.cull_run = Some(run);
        Ok(())
    }

    /// Restore only current library members; a lost metadata file cannot change a flag.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn restore_cull(&mut self) {
        let Some(lib) = self.library.as_ref().filter(|lib| lib.on_disk) else { return };
        let dir = lib.dir.clone();
        let recovered_sequence = lib.journal().seq();
        let restored = persistence::load(&dir);
        let (membership, mut checkpoint) = match restored {
            Ok(Some(saved)) => saved,
            Ok(None) => {
                if self.catalog.last_cull_receipt().is_some()
                    && let Err(e) = self.retire_cull_marks()
                {
                    log::warn!("stale Cull receipt not retired: {e}");
                }
                return;
            }
            Err(e) => {
                log::warn!("cull run could not be resumed: {e}");
                if self.catalog.last_cull_receipt().is_some()
                    && let Err(e) = self.retire_cull_marks()
                {
                    log::warn!("stale Cull receipt not retired: {e}");
                }
                return;
            }
        };
        let mixed_epoch = membership.partition_epoch == 0 || membership.partition_epoch != checkpoint.partition_epoch;
        let missing_sequence = checkpoint.catalog_sequence.is_none();
        let guard_coherent = !mixed_epoch && checkpoint.catalog_sequence == Some(recovered_sequence);
        let rewound = checkpoint.recover_catalog(recovered_sequence);
        let recovery_open = !mixed_epoch && !missing_sequence && !rewound;
        if !recovery_open
            && self.catalog.last_cull_receipt().is_some()
            && let Err(e) = self.retire_cull_marks()
        {
            // Do not replace failed ancillary with a new checkpoint that could revive authority.
            log::warn!("cull run place cannot be safely resumed until old receipt retires: {e}");
            return;
        }
        if rewound {
            log::warn!("cull run place was ahead of the recovered catalog; reviewing undecided photos from the start");
        }
        self.cull_serial = self.cull_serial.max(membership.serial);
        let Some(stops) = membership.partition.clone().into_stops() else {
            log::warn!("cull run is damaged; refusing its partition");
            if self.catalog.last_cull_receipt().is_some()
                && let Err(e) = self.retire_cull_marks()
            {
                log::warn!("stale Cull receipt not retired: {e}");
            }
            return;
        };
        let frozen = Arc::new(stops.clone());
        let exposure_guards =
            exposure_variation::Guards::restore(checkpoint.exposure_guards.as_ref(), membership.partition_epoch, guard_coherent, &frozen);
        let clock_guards = clock_basis::Guards::restore(
            &checkpoint.clock_guards,
            membership.clock_guard_version,
            membership.partition_epoch,
            guard_coherent,
            &frozen,
        );
        let mut run = Run::restore(stops, &checkpoint.position, |key| mark(&self.catalog, key));
        run.drop_photos(&|key| !self.catalog.photo(PhotoId(key)).is_some_and(|photo| photo.in_library()));
        let serial = membership.serial;
        let partition_epoch = if recovery_open { membership.partition_epoch } else { 0 };
        let name = membership.name.clone();
        let source = membership.source.clone();
        let plain = checkpoint.plain;
        let pair_scope = membership.pair_scope.clone();
        self.cull_pace = checkpoint.pace.clone();
        self.cull_taste = checkpoint.taste.clone();
        let writer = match persistence::Writer::start(&dir, membership, checkpoint, false) {
            Ok(writer) => Some(writer),
            Err(e) => {
                log::warn!("cull run cannot be saved: {e}");
                None
            }
        };
        self.cull_run = Some(CullRun {
            serial,
            name,
            source,
            run,
            frozen,
            partition_epoch,
            receipt_nonce: receipts::fresh_nonce(),
            recovery_open,
            stack_updates: None,
            stack_updates_checked: None,
            pair_scope,
            pair_scope_checked: Cell::new(None),
            exposure_guards: RefCell::new(exposure_guards),
            clock_guards: RefCell::new(clock_guards),
            exposure_authority_revision: Some(0),
            stack_updates_waiting_looks: None,
            revision: self.catalog.revision,
            plain,
            writer,
            board: None,
            board_window_epoch: None,
            board_window_token: 0,
            board_window_stamps: HashMap::new(),
            entered: web_time::Instant::now(),
            taste_input: None,
            presented: HashMap::new(),
        });
        // A valid envelope can still name a different decision's run or
        // scope. Do not let future navigation revive its stale authority.
        if self.catalog.last_cull_receipt().is_some() && !self.cull_recovery_partition_matches() {
            if let Some(cull) = &mut self.cull_run {
                cull.recovery_open = false;
                cull.exposure_guards.get_mut().fail_closed();
                cull.clock_guards.get_mut().fail_closed();
            }
            if let Err(e) = self.retire_cull_marks() {
                log::warn!("stale Cull receipt not retired: {e}");
            }
        }
        if rewound {
            self.queue_cull();
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn restore_cull(&mut self) {}

    pub(crate) fn queue_cull(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        let catalog_sequence = self.library.as_ref().map(|lib| lib.journal().seq().saturating_add(self.pending_log.len() as u64));
        let Some(cull) = &mut self.cull_run else { return };
        let states = cull.run.drain_state_changes();
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(writer) = &cull.writer {
            writer.update(
                cull.run.save_position(),
                cull.plain,
                states,
                self.cull_pace.clone(),
                self.cull_taste.clone(),
                persistence::GuardUpdate {
                    catalog_sequence,
                    exposure_guards: cull.exposure_guards.borrow().envelope(cull.partition_epoch),
                    clock_guards: cull.clock_guards.borrow().envelope(cull.partition_epoch),
                },
            );
        }
        #[cfg(target_arch = "wasm32")]
        let _ = states;
    }

    pub(crate) fn flush_cull(&mut self) -> Result<()> {
        self.cull_taste.settle();
        self.queue_cull();
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(writer) = self.cull_run.as_ref().and_then(|cull| cull.writer.as_ref()) {
            writer.flush().map_err(|e| crate::EngineError::Other(format!("cull run place not saved: {e}")))?;
        }
        Ok(())
    }

    /// Skipped photos in the open run, not necessarily the current grid source.
    pub fn cull_skipped(&self) -> Option<usize> {
        self.cull_run.as_ref().map(|cull| cull.run.counts().skipped)
    }

    pub fn cull_warm(&self, stops_ahead: usize) -> Vec<PhotoId> {
        self.cull_run.as_ref().map_or_else(Vec::new, |cull| cull.run.warm_bounded(stops_ahead, 512).into_iter().map(PhotoId).collect())
    }

    /// Recommendations are about a frozen stop, never a reason to write a decision.
    pub fn cull_recommend(&mut self, first: PhotoId, best: Option<PhotoId>) {
        if let Some(cull) = &mut self.cull_run
            && !cull.plain
            && let Some(stop) = cull.run.stops().stop_of(first.0)
            && cull.run.stops().first(stop) == Some(first.0)
        {
            let best = best
                .filter(|id| !cull.implicit_protection(&self.catalog, stop) && cull.run.shows(id.0) && cull.run.stops().frames(stop).contains(&id.0));
            cull.run.set_best(stop as u32, best.map(|id| id.0));
        }
    }

    /// The survey supplies facts already measured, in the frozen stop order.
    /// Taste can break a tie only after its own validation; never clear verdicts.
    pub fn cull_taste_inputs(&mut self, first: PhotoId, frames: &[PhotoId], traits: Vec<Traits>, tied: Vec<usize>) -> Option<PhotoId> {
        let cull = self.cull_run.as_mut()?;
        let stop = cull.run.stops().stop_of(first.0)?;
        if cull.run.stops().first(stop) != Some(first.0)
            || frames.len() != traits.len()
            || cull.run.stops().frames(stop).iter().copied().ne(frames.iter().map(|id| id.0))
            || cull.run.stops().why(stop) == lightcraft_cull::stops::Why::Bracket
            || cull.implicit_protection(&self.catalog, stop)
            || tied.is_empty()
            || tied.iter().any(|i| *i >= frames.len())
        {
            return None;
        }
        let named = if cull.plain || tied.len() < 2 { None } else { self.cull_taste.name(&traits, &tied) };
        let best = named.as_ref().and_then(|n| frames.get(n.frame)).copied().filter(|id| cull.run.shows(id.0));
        if cull.run.place().stop as usize == stop {
            cull.taste_input = Some(TasteInput { frames: frames.to_vec(), traits, tied, led: best.is_some() });
        }
        best
    }

    /// Acknowledge a decision-sized picture only after the frontend displayed its exact stamp.
    /// An old run/library, hidden frame, or stale/stand-in image cannot create this acknowledgment.
    pub fn cull_presented(&mut self, run: u64, library_generation: u64, id: PhotoId, stamp: Hash128) -> Result<()> {
        if self.library_generation() != library_generation
            || self.cull_run.as_ref().is_none_or(|r| r.serial != run || !r.pair_scope_matches(&self.catalog))
        {
            return Err(crate::EngineError::Other("the cull run or library changed".into()));
        }
        self.sync_cull();
        if self.survey_decision_stamp(id) != Some(stamp) {
            return Err(crate::EngineError::Other("the displayed picture is stale or not at decision quality".into()));
        }
        let Some(cull) = &mut self.cull_run else {
            return Err(crate::EngineError::Other("no cull run is open".into()));
        };
        let current = cull.run.stops().stop_of(id.0) == Some(cull.run.place().stop as usize);
        let board = cull.board.as_mut().is_some_and(|b| {
            b.refresh(&cull.run);
            b.rows().iter().any(|r| r.frames.contains(&id.0))
        });
        if !(current && cull.run.shows(id.0) || board) {
            return Err(crate::EngineError::Other("the frame is not on the current stop or board".into()));
        }
        if cull.presented.len() >= 2048 && !cull.presented.contains_key(&id) {
            cull.presented.clear();
        }
        cull.presented.insert(id, stamp);
        if board {
            // A board includes previously decided context even when the walk hides it.
            cull.run.see(&[id.0]);
        } else {
            cull.run.acknowledge(id.0);
        }
        Ok(())
    }

    /// Trusted host only: this isolated picture never creates generic survey
    /// presentation or Board/Compare texture authority.
    pub fn stage_display_presented(&mut self, owner: &crate::survey::StageDisplayOwner, serial: u64) -> bool {
        self.sync_cull();
        let Some(id) = self.stage_display_accept(owner, serial) else { return false };
        let Some(run) = &mut self.cull_run else { return false };
        if !run.run.is_seen(id.0) {
            run.run.acknowledge(id.0);
            self.queue_cull();
        }
        true
    }

    /// A renderer acknowledgment is not a flag; edits/reloads invalidate it even after the picture leaves RAM.
    pub fn cull_seen_decision(&self, id: PhotoId) -> bool {
        self.cull_seen_stamp(id).is_some() || self.stage_display_seen(id)
    }

    /// The stamp of a still-current observed image, even after the survey's
    /// decoded picture has left its bounded cache. Lets the UI retain only an
    /// exact, already-presented texture while the worker fetches another one.
    pub fn cull_seen_stamp(&self, id: PhotoId) -> Option<Hash128> {
        let seen = self.cull_run.as_ref()?.presented.get(&id).copied()?;
        (self.survey_stamp(id) == Some(seen)).then_some(seen)
    }

    /// Update the current and nearby frozen stops, using only current measurements.
    /// Old machine recommendations are retired before navigation can land on one.
    pub(crate) fn cull_refresh_recommendations(&mut self, stops_ahead: usize) -> Option<Verdict> {
        self.sync_cull();
        let Some(cull) = &mut self.cull_run else {
            return None;
        };
        cull.run.clear_best();
        cull.taste_input = None;
        let current = cull.run.place().stop as usize;
        if cull.plain {
            return None;
        }
        let mut stops = vec![current];
        for id in cull.run.warm_bounded(stops_ahead.min(4), 24) {
            if let Some(stop) = cull.run.stops().stop_of(id)
                && !stops.contains(&stop)
            {
                stops.push(stop);
            }
        }
        let inputs = stops
            .into_iter()
            .filter_map(|stop| {
                let frames = cull.run.stops().frames(stop);
                if frames.is_empty() || frames.len() > 512 {
                    return None;
                }
                let bracket = cull.run.stops().why(stop) == lightcraft_cull::stops::Why::Bracket;
                let variation = cull.implicit_protection(&self.catalog, stop);
                Some((stop, frames.iter().copied().map(PhotoId).collect::<Vec<_>>(), bracket, variation))
            })
            .collect::<Vec<_>>();
        let mut staged = None;
        for (stop, frames, bracket, variation) in inputs {
            let v = self.survey_verdict(&frames);
            if variation {
                if let Some(cull) = &mut self.cull_run {
                    cull.run.set_best(stop as u32, None);
                    if stop == current {
                        cull.taste_input = None;
                    }
                }
            } else if !bracket && let Some((clear, tied)) = comparable(&v, frames.len()) {
                let first = frames[0];
                // Keep all measured traits in frozen order; never teach from a missing frame.
                let traits = frames
                    .iter()
                    .enumerate()
                    .map(|(i, id)| {
                        self.cull_traits(*id)
                            .map(|t| if frames.len() > 1 { t.with(Trait::Lateness, i as f32 / (frames.len() - 1) as f32) } else { t })
                    })
                    .collect::<Option<Vec<_>>>();
                let personalized = traits.and_then(|traits| self.cull_taste_inputs(first, &frames, traits, tied));
                let best = clear.and_then(|i| frames.get(i).copied()).or(personalized);
                self.cull_recommend(first, best);
            }
            if stop == current {
                staged = Some(v);
            }
        }
        staged
    }

    pub(crate) fn cull_cached_verdict(&self) -> Option<Verdict> {
        let cull = self.cull_run.as_ref()?;
        if cull.plain {
            return None;
        }
        let run = cull.run();
        let frames = run.stops().frames(run.place().stop as usize);
        if frames.len() > 512 {
            return None;
        }
        self.survey_cached_verdict(&frames.iter().copied().map(PhotoId).collect::<Vec<_>>())
    }

    /// Frame tick for the culler. Warm requests precede ordinary archive scanning.
    pub fn cull_survey_tick(&mut self, visible: &[PhotoId], pause: bool, stops_ahead: usize) -> (bool, Option<Verdict>) {
        self.sync_cull();
        let warm = self.cull_warm(stops_ahead.min(4));
        self.survey_prioritize(&warm, visible);
        let active = self.survey_pump(pause);
        let pending_stacks = self.sync_cull_stack_updates(true);
        let verdict = if pause { None } else { self.cull_refresh_recommendations(stops_ahead) };
        (active || pending_stacks || self.survey_comparing(), verdict)
    }

    pub(crate) fn cull_lesson(&self, plan: &Commit, observed: bool) -> Option<Lesson> {
        // Scripted decisions may be intentional, but do not imply which images a human saw.
        if !observed {
            return None;
        }
        let cull = self.cull_run.as_ref()?;
        let input = cull.taste_input.as_ref()?;
        let run = cull.run();
        if plan.exposure_variation
            || plan.clock_protection.is_some()
            || run.stops().why(plan.stop as usize) == lightcraft_cull::stops::Why::Bracket
            || run.stops().frames(plan.stop as usize).iter().copied().ne(input.frames.iter().map(|id| id.0))
        {
            return None;
        }
        // Stage-only pixels authorize an explicitly observed decision, not
        // a technical/Taste comparison or a lesson from a missing keeper.
        if std::iter::once(plan.keep)
            .chain(plan.also_kept.iter().copied())
            .any(|id| self.stage_display_seen(PhotoId(id)) && self.cull_seen_stamp(PhotoId(id)).is_none())
        {
            return None;
        }
        let shown: Vec<usize> =
            input.frames.iter().enumerate().filter(|(_, id)| run.shows(id.0) && self.cull_seen_stamp(**id).is_some()).map(|(i, _)| i).collect();
        // An intentionally protected physical rendition is not a negative
        // preference example. Abstain rather than teaching from incomplete
        // exposure decisions even when its lead was genuinely displayed.
        if shown.iter().any(|i| {
            let key = input.frames[*i].0;
            plan.left_out.contains(&key) && mixed_file_marks(&self.catalog, key)
        }) {
            return None;
        }
        let kept = shown
            .iter()
            .enumerate()
            .filter(|(_, i)| {
                let key = input.frames[**i].0;
                key == plan.keep || plan.also_kept.contains(&key)
            })
            .map(|(i, _)| i)
            .collect();
        let tied = shown.iter().enumerate().filter(|(_, i)| input.tied.contains(i)).map(|(i, _)| i).collect();
        let only_one_seen = shown.len() < 2;
        Some(Lesson { frames: shown.iter().map(|i| input.traits[*i]).collect(), kept, tied, led: input.led, only_one_seen })
    }

    pub(crate) fn cull_learn(&mut self, lesson: Option<Lesson>, changed: bool) {
        let Some(lesson) = lesson.filter(|_| changed) else { return };
        let id = self.commits();
        self.cull_taste.committed(id, lesson.clone());
        if let Some(cursor) = self.undo.last_mut().and_then(|entry| entry.cull_cursor.as_mut()) {
            cursor.lesson = Some((id, lesson));
        }
    }

    /// Explicitly adopt newly discovered stack boundaries without touching any
    /// catalog decisions or extending the current run's frozen source membership.
    pub(crate) fn refresh_cull_stacks(&mut self) -> Result<()> {
        let Some(cull) = &mut self.cull_run else { return Ok(()) };
        // Revalidate an announced update at click time: the live grouping
        // might have returned to the frozen partition in a later survey batch.
        let after = self.catalog.stops().restrict_to(cull.frozen.all());
        // restrict_to yields only the supplied keys, without duplicates.
        // An exact length match therefore proves unchanged membership. A
        // late companion can hide a JPEG without removing its catalog row.
        if after.all().len() != cull.frozen.all().len() {
            return Err(crate::EngineError::Other("Stack membership changed; start a new Cull run to adopt the new RAW+JPEG grouping".into()));
        }
        if would_split_unmeasured_lookalikes(&self.catalog, cull.run.stops(), &after) {
            // Clear a previously latched offer if a later invalidation made
            // it unsafe. Wait until relevant fingerprints are available.
            cull.stack_updates = Some((self.catalog.stops_generation(), false));
            cull.stack_updates_waiting_looks = Some(self.catalog.look_hash_revision());
            return Err(crate::EngineError::Other("Wait for photo analysis before refreshing previously discovered stacks".into()));
        }
        let repartition = !same_partition(&after, cull.run.stops());
        self.retire_cull_marks()?;
        let Some(cull) = &mut self.cull_run else { return Ok(()) };
        // Explicit refresh can remove automatic protection, but it must
        // never reauthorize a Board row painted under the old guard. The
        // existing partition reset keeps per-photo marks, cursor and scope,
        // retires actual Board/presentation state, and advances the ticket.
        let reset_protection = cull.exposure_guards.get_mut().has_protection() || cull.clock_guards.get_mut().has_protection();
        if repartition || reset_protection {
            cull.clock_guards.get_mut().reset_for_explicit_refresh();
            cull.set_partition(Arc::new(after), &self.catalog);
        }
        cull.stack_updates = Some((self.catalog.stops_generation(), false));
        cull.stack_updates_checked = Some(web_time::Instant::now());
        cull.stack_updates_waiting_looks = None;
        Ok(())
    }

    pub(crate) fn cull_restack(&mut self) {
        let Some(cull) = &mut self.cull_run else { return };
        let before = Arc::clone(&cull.frozen);
        let after = Arc::new(self.catalog.stops().restrict_to(before.all()));
        cull.set_partition(Arc::clone(&after), &self.catalog);
        if let Some(cursor) = self.undo.last_mut().and_then(|entry| entry.cull_cursor.as_mut()) {
            cursor.partition = Some((before, after));
        }
    }

    pub(crate) fn cull_flags(&mut self, marks: impl IntoIterator<Item = (u64, Mark)>, label: &str) -> Result<bool> {
        if self.cull_run.as_ref().is_some_and(|run| !run.pair_scope_matches(&self.catalog)) {
            return Err(crate::EngineError::Other("Exposure membership changed; start a fresh Cull run".into()));
        }
        let ops = flag_ops(&self.catalog, marks);
        if ops.is_empty() {
            return Ok(false);
        }
        self.commit(label, Op::Batch { ops })?;
        Ok(true)
    }

    pub(crate) fn cull_paced(&mut self, before: u32, finished: bool, frames: usize) {
        if let Some(cull) = &mut self.cull_run
            && (finished || cull.run.place().stop != before)
        {
            self.cull_pace.stop_done(frames, cull.entered.elapsed().as_secs_f64());
            cull.entered = web_time::Instant::now();
        }
    }

    pub(crate) fn cull_moved(&mut self, f: impl FnOnce(&mut Run) -> Moved) -> Option<Moved> {
        self.sync_cull();
        self.cull_run.as_mut().map(|r| {
            let stop = r.run.place().stop;
            let moved = f(&mut r.run);
            if r.run.place().stop != stop {
                r.entered = web_time::Instant::now();
            }
            moved
        })
    }
}

#[cfg(test)]
#[test]
fn old_unlinked_scope_with_no_companion_can_resume_until_matching_raw_arrives() {
    use lightcraft_catalog::{Flag, MediaKind, Photo, Source};
    let mut s = Session::new();
    let jpeg = PhotoId(1);
    let raw = PhotoId(2);
    let make = |id, name: &str, format, kind| {
        let mut p = Photo::new(id, Source::File { path: format!("/pairs/{name}") }, name, format, 6000, 4000, "2026-01-01T00:00:00");
        p.kind = kind;
        p.captured = Some("2026-01-01T00:00:00".into());
        p
    };
    s.catalog.apply(Op::AddPhoto { photo: Box::new(make(jpeg, "OLD.JPG", "JPEG", MediaKind::Image)) }).unwrap();
    let before = s.execute("cull.start", &serde_json::json!({"sourceOnly":true})).unwrap();
    // Shipped OFF membership persisted no companion map. The source's
    // action scope was also omitted; all frozen members then stood alone.
    s.cull_run.as_mut().unwrap().pair_scope = None;
    assert_eq!(s.execute("cull.state", &serde_json::json!({})).unwrap()["active"], true);
    s.catalog.apply(Op::SetFlag { id: jpeg, flag: Flag::Pick }).unwrap();
    s.catalog.apply(Op::AddPhoto { photo: Box::new(make(raw, "OLD.NEF", "NEF", MediaKind::Raw)) }).unwrap();
    assert_eq!(s.execute("cull.state", &serde_json::json!({})).unwrap()["active"], false);
    assert!(s.execute("cull.start", &serde_json::json!({"sourceOnly":true})).is_err());
    assert!(s.execute("cull.reject", &serde_json::json!({"run":before["run"],"photo":jpeg.0})).is_err());
    let after = s.execute("cull.start", &serde_json::json!({"sourceOnly":true,"restart":true})).unwrap();
    assert_ne!(before["run"], after["run"]);
    assert_eq!(after["counts"]["photos"], 1);
    assert_eq!(s.catalog.photo(jpeg).unwrap().flag, Flag::Pick);
    assert_eq!(s.catalog.photo(raw).unwrap().flag, Flag::None);
}

#[cfg(test)]
mod survey_evidence_tests {
    use super::*;
    fn verdict(best: Best, reason: Reason) -> Verdict {
        Verdict { best, reason, frames: vec![], people: vec![], early: false }
    }

    #[test]
    fn only_comparable_exact_in_range_verdicts_can_guide_or_teach() {
        for reason in [
            Reason::Bracket,
            Reason::NotAlike { tied: 2 },
            Reason::FocusMoved { tied: 2 },
            Reason::NoDetail,
            Reason::StillReading { read: 1, of: 3 },
            Reason::OnlyOneRead,
        ] {
            assert!(comparable(&verdict(Best::Clear(0), reason), 3).is_none());
            assert!(comparable(&verdict(Best::Tied(vec![0, 1]), reason), 3).is_none());
        }
        assert!(comparable(&verdict(Best::Unread, Reason::TooClose { tied: 0 }), 3).is_none());
        assert!(comparable(&verdict(Best::Tied(vec![0, 0]), Reason::TooClose { tied: 2 }), 3).is_none());
        assert!(comparable(&verdict(Best::Tied(vec![0, 3]), Reason::TooClose { tied: 2 }), 3).is_none());
        assert!(comparable(&verdict(Best::Clear(3), Reason::Sharper { percent: Some(20), over: 2 }), 3).is_none());
        assert_eq!(comparable(&verdict(Best::Clear(1), Reason::Sharper { percent: Some(20), over: 2 }), 3), Some((Some(1), vec![1])));
        assert_eq!(comparable(&verdict(Best::Tied(vec![0, 2]), Reason::TooClose { tied: 2 }), 3), Some((None, vec![0, 2])));
    }
}
