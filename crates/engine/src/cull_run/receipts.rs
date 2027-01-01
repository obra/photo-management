//! Recovered marks-only authority. The catalog and its single journal
//! transaction own physical marks; the run file only qualifies authority.
use super::{CullRun, flag_ops};
use crate::{EngineError, Result, Session};
use lightcraft_catalog::{
    Flag, Op, PhotoId,
    cull_receipt::{CullReceipt, Decision, MAX_LEADS, MAX_PHYSICAL, PhysicalMark},
};
use lightcraft_cull::run::Mark;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn fresh_nonce() -> Option<String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        use std::fmt::Write;
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).ok()?;
        let mut nonce = String::with_capacity(32);
        for b in bytes {
            write!(&mut nonce, "{b:02x}").ok()?;
        }
        Some(nonce)
    }
    #[cfg(target_arch = "wasm32")]
    {
        None
    }
}

/// Opaque to the user interface: all fields are exact engine ownership,
/// not a caller-provided list of photos or desired marks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct UndoTicket {
    nonce: String,
    library_generation: u64,
    run: u64,
    partition_epoch: u64,
    decision_sequence: u64,
}

fn unavailable() -> EngineError {
    EngineError::Other("Last Review marks are no longer recoverable".into())
}

fn not_saved(error: EngineError) -> EngineError {
    match error {
        e @ EngineError::NotSaved(_) => e,
        other => EngineError::NotSaved(other.to_string()),
    }
}

impl CullRun {
    fn witnesses_partition(&self, receipt: &CullReceipt) -> bool {
        let stop = receipt.stop as usize;
        self.serial == receipt.run_serial
            && self.partition_epoch != 0
            && self.partition_epoch == receipt.partition_epoch
            && self.run.stops().why(stop) == receipt.kind
            && self.frozen.why(stop) == receipt.kind
            && self.run.stops().frames(stop).iter().copied().eq(receipt.leads.iter().map(|id| id.0))
            && self.frozen.frames(stop).iter().copied().eq(receipt.leads.iter().map(|id| id.0))
            && self.run.stops().left_out(stop).eq(receipt.outside_run.iter().map(|id| id.0))
            && self.frozen.left_out(stop).eq(receipt.outside_run.iter().map(|id| id.0))
            && self.run.scope() == receipt.scope
    }

    fn build_receipt(
        &self,
        catalog: &lightcraft_catalog::Catalog,
        chosen: u64,
        decision: Decision,
        left_out: &[u64],
        ops: &[Op],
        sequence: u64,
    ) -> Option<CullReceipt> {
        let stop = self.run.stops().stop_of(chosen)?;
        let frames = self.run.stops().frames(stop);
        let outside = self.run.stops().left_out(stop);
        let outside_run: Vec<_> = outside.take(MAX_LEADS + 1).map(PhotoId).collect();
        if frames.is_empty() || frames.len().saturating_add(outside_run.len()) > MAX_LEADS {
            return None;
        }
        let leads: Vec<_> = frames.iter().copied().map(PhotoId).collect();
        let mut after = BTreeMap::<PhotoId, Flag>::new();
        for op in ops {
            let Op::SetFlag { id, flag } = op else { return None };
            if after.insert(*id, *flag).is_some() {
                return None;
            }
        }
        let mut marks = Vec::new();
        for lead in leads.iter().chain(&outside_run).copied() {
            let companions = catalog.companions(lead);
            if marks.len().saturating_add(companions.len()).saturating_add(1) > MAX_PHYSICAL {
                return None;
            }
            for id in std::iter::once(lead).chain(companions.iter().copied()) {
                let before = catalog.photo(id)?.flag;
                marks.push(PhysicalMark { lead, id, before, after: after.remove(&id).unwrap_or(before) });
            }
        }
        if !after.is_empty() {
            return None;
        }
        let protected: BTreeSet<_> = left_out.iter().copied().collect();
        let left_out =
            leads.iter().copied().filter(|lead| if decision == Decision::Keep { protected.contains(&lead.0) } else { lead.0 != chosen }).collect();
        let receipt = CullReceipt {
            version: 1,
            decision_sequence: sequence,
            run_serial: self.serial,
            partition_epoch: self.partition_epoch,
            decision,
            chosen: PhotoId(chosen),
            stop: u32::try_from(stop).ok()?,
            scope: self.run.scope(),
            kind: self.run.stops().why(stop),
            leads,
            left_out,
            outside_run,
            marks,
            pairs_linked: catalog.settings().pairs,
            stack_gap_ms: catalog.settings().stack_gap_ms,
        };
        (self.witnesses_partition(&receipt) && receipt.matches_marks(catalog, false)).then_some(receipt)
    }
}

impl Session {
    fn receipt_library(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.library.as_ref().is_some_and(|lib| lib.on_disk && lib.lock.as_ref().is_some_and(|lock| lock.held()))
        }
        #[cfg(target_arch = "wasm32")]
        {
            false
        }
    }

    fn prospective_cull_sequence(&self) -> Option<u64> {
        let lib = self.library.as_ref()?;
        lib.journal().seq().checked_add(u64::try_from(self.pending_log.len()).ok()?)?.checked_add(1)
    }

    fn cull_receipt_eligible(&self) -> bool {
        if !self.receipt_library() {
            return false;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.cull_run.as_ref().is_some_and(|r| {
                r.partition_epoch != 0
                    && r.receipt_nonce.is_some()
                    && r.writer.is_some()
                    && r.save_problem().is_none()
                    && r.pair_scope.is_some()
                    && r.pair_scope_matches(&self.catalog)
            })
        }
        #[cfg(target_arch = "wasm32")]
        {
            false
        }
    }

    /// Retire before replacing ancillary run/partition state. Failed writes
    /// stop replacement, leaving an older durable receipt bound to the old run.
    pub(super) fn retire_cull_marks(&mut self) -> Result<()> {
        if let Some(clear) = self.catalog.cull_receipt_clear_op() {
            if !self.receipt_library() {
                return Err(unavailable());
            }
            self.apply_system(clear)?;
        }
        // Absence in memory is not a durable absence: a failed append can
        // leave the clear queued, or a failed sync can leave it with the
        // journal writer. Likewise a normal edit may have consumed it while
        // still unwritten. At an explicit run/partition replacement, always
        // fence prior native catalog work before changing ancillary state.
        if self.receipt_library() {
            if self.xmp.auto_write && self.xmp_log_staged < self.pending_log.len() {
                let mode = if self.skip_auto_write { crate::sidecar::AutoXmpMode::Suppress } else { crate::sidecar::AutoXmpMode::Queue };
                // A prior pending metadata op must retain its normal outbox
                // generation when this boundary flushes it earlier than the
                // outer command normally would. The queued mirror retry
                // remains in unsaved_sidecars; no direct file write here.
                self.stage_auto_xmp_since(0, mode).map_err(not_saved)?;
            }
            self.persist().map_err(not_saved)?;
            self.flush_log().map_err(not_saved)?;
        }
        Ok(())
    }

    /// Scope changes are ancillary state changes. Retire the durable receipt
    /// before changing scope so an A -> B -> A transition cannot revive it.
    /// The caller distinguishes a no-op scope request from a transition.
    pub(crate) fn retire_cull_scope(&mut self) -> Result<()> {
        self.retire_cull_marks()?;
        if let Some(run) = &mut self.cull_run {
            run.recovery_open = false;
        }
        Ok(())
    }

    /// A successful explicit close ends this opening's authority, but the
    /// receipt remains durable for a later genuine native open using a new
    /// nonce. The Session and its lock may outlive close_library() itself.
    pub(crate) fn close_cull_recovery(&mut self) {
        if let Some(run) = &mut self.cull_run {
            run.recovery_open = false;
            run.receipt_nonce = None;
            // A successful close already flushed the checkpoint. Retire
            // the writer too: a rejected stale ticket must not queue a
            // detached rewrite that races a new opening of this library.
            #[cfg(not(target_arch = "wasm32"))]
            {
                run.writer = None;
            }
        }
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn cull_persistence_attached(&self) -> bool {
        self.cull_run.as_ref().is_some_and(|run| run.writer.is_some())
    }

    /// Exact eligible stage/compare action, never board/multirow or learned
    /// decisions. Unsupported/oversized receipts leave normal Undo intact.
    pub(crate) fn cull_stage_marks(
        &mut self,
        marks: impl IntoIterator<Item = (u64, Mark)>,
        label: &str,
        chosen: u64,
        decision: Decision,
        left_out: &[u64],
        learned: bool,
    ) -> Result<bool> {
        if self.cull_run.as_ref().is_some_and(|run| !run.pair_scope_matches(&self.catalog)) {
            return Err(EngineError::Other("Exposure membership changed; start a fresh Cull run".into()));
        }
        if self.cull_run.as_ref().is_some_and(|run| run.requires_original_choice(&self.catalog, chosen)) {
            return Err(EngineError::Other(
                "Different original decisions. Open Exposure files or turn linked actions off to mark a file separately.".into(),
            ));
        }
        let ops = flag_ops(&self.catalog, marks);
        if ops.is_empty() {
            return Ok(false);
        }
        // Older pending XMP records must have prepared their own generations
        // before sampling any new generation. Otherwise keep normal edit path.
        let eligible = !learned && self.cull_receipt_eligible() && (!self.xmp.auto_write || self.xmp_log_staged >= self.pending_log.len());
        let receipt = eligible
            .then(|| self.prospective_cull_sequence())
            .flatten()
            .and_then(|seq| self.cull_run.as_ref()?.build_receipt(&self.catalog, chosen, decision, left_out, &ops, seq));
        let Some(receipt) = receipt else {
            self.commit(label, Op::Batch { ops })?;
            return Ok(true);
        };
        let mut ops = ops;
        let (intents, _) = self.cull_mark_intents(&ops)?;
        ops.extend(intents);
        self.commit_cull_receipt(label, ops, Some(receipt))?;
        if let Some(run) = &mut self.cull_run {
            run.recovery_open = false;
        }
        Ok(true)
    }

    /// Prepare every mirror generation before applying any mark. Inverse
    /// generations must not fail after the flags have already been restored.
    fn cull_mark_intents(&self, ops: &[Op]) -> Result<(Vec<Op>, Vec<PhotoId>)> {
        let mut intents = Vec::new();
        let mut queued = Vec::new();
        if self.xmp.auto_write && !self.skip_auto_write {
            for op in ops {
                let Op::SetFlag { id, .. } = op else { return Err(unavailable()) };
                if self.catalog.photo(*id).is_some_and(|photo| crate::sidecar::auto_xmp_photo(photo)) {
                    intents.push(self.catalog.queue_xmp(*id)?);
                    queued.push(*id);
                }
            }
        }
        Ok((intents, queued))
    }

    /// Opening validates ancillary and run ownership before ever offering a ticket.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn cull_recovery_partition_matches(&self) -> bool {
        let Some(run) = &self.cull_run else { return false };
        let Some(receipt) = self.catalog.last_cull_receipt() else { return false };
        run.recovery_open && run.witnesses_partition(receipt) && run.pair_scope_matches(&self.catalog) && receipt.matches_marks(&self.catalog, true)
    }

    /// Only a freshly opened native library can offer this marks-only step.
    /// In-session decisions keep the normal cursor and taste aware Undo.
    pub(crate) fn cull_undo_ticket(&self) -> Option<(UndoTicket, usize)> {
        if !self.cull_receipt_eligible()
            || !self.pending_log.is_empty()
            || !self.undo.is_empty()
            || !self.redo.is_empty()
            || self.interaction.is_some()
        {
            return None;
        }
        let lib = self.library.as_ref()?;
        let run = self.cull_run.as_ref()?;
        let receipt = self.catalog.last_cull_receipt()?;
        if !run.recovery_open
            || lib.journal().unwritten().is_some()
            || lib.journal().seq() < receipt.decision_sequence
            || !run.witnesses_partition(receipt)
            || !receipt.matches_marks(&self.catalog, true)
        {
            return None;
        }
        Some((
            UndoTicket {
                nonce: run.receipt_nonce.clone()?,
                library_generation: self.library_generation(),
                run: run.serial,
                partition_epoch: run.partition_epoch,
                decision_sequence: receipt.decision_sequence,
            },
            receipt.marks.iter().filter(|m| m.before != m.after).count(),
        ))
    }

    pub(crate) fn cull_undo_last(&mut self, ticket: UndoTicket) -> Result<usize> {
        self.sync_cull();
        let Some((current, count)) = self.cull_undo_ticket() else { return Err(unavailable()) };
        if ticket != current {
            return Err(unavailable());
        }
        let receipt = self.catalog.last_cull_receipt().ok_or_else(unavailable)?;
        let mut ops: Vec<_> = receipt.marks.iter().filter(|m| m.before != m.after).map(|m| Op::SetFlag { id: m.id, flag: m.before }).collect();
        let (intents, queued) = self.cull_mark_intents(&ops)?;
        ops.extend(intents);
        // An ordinary physical-marks batch consumes this receipt in the same
        // journal transaction, including prevalidated mirror intents. No
        // cursor, taste, or outbox inverse enters user history.
        self.commit_cull_receipt("Undo last review marks", ops, None)?;
        self.xmp_log_staged = self.pending_log.len();
        self.unsaved_sidecars.extend(queued.iter().copied());
        if let Some(run) = &mut self.cull_run {
            run.recovery_open = false;
        }
        self.persist()?;
        self.flush_log().map_err(not_saved)?;
        self.auto_write_sidecar_ids(queued);
        Ok(count)
    }
}
