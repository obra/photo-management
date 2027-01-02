//! Dormant catalog-owned authority for one marks-only Review decision.
use crate::{Catalog, CatalogError, Flag, Op, PhotoId, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_LEADS: usize = 256;
pub const MAX_PHYSICAL: usize = 512;
pub const MAX_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Decision {
    Keep,
    Pick,
    Reject,
    Clear,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PhysicalMark {
    pub lead: PhotoId,
    pub id: PhotoId,
    pub before: Flag,
    pub after: Flag,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CullReceipt {
    pub version: u8,
    pub decision_sequence: u64,
    pub run_serial: u64,
    pub partition_epoch: u64,
    pub decision: Decision,
    /// Canonical lead of the explicitly requested decision.
    pub chosen: PhotoId,
    pub stop: u32,
    pub scope: lightcraft_cull::run::Scope,
    pub kind: lightcraft_cull::stops::Why,
    #[serde(deserialize_with = "bounded_leads")]
    /// Every ordered frozen in-run lead in this stop, including protected ones.
    pub leads: Vec<PhotoId>,
    #[serde(deserialize_with = "bounded_leads")]
    /// Protected subset of leads (scope/protection rules), in frozen lead order.
    pub left_out: Vec<PhotoId>,
    #[serde(deserialize_with = "bounded_leads")]
    /// Frozen restriction's outside-run excluded leads, disjoint from leads.
    pub outside_run: Vec<PhotoId>,
    #[serde(deserialize_with = "bounded_marks")]
    pub marks: Vec<PhysicalMark>,
    pub pairs_linked: bool,
    pub stack_gap_ms: u32,
}

fn bounded<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>, const N: usize>(d: D) -> std::result::Result<Vec<T>, D::Error> {
    struct B<T, const N: usize>(std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>, const N: usize> serde::de::Visitor<'de> for B<T, N> {
        type Value = Vec<T>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "at most {N} receipt entries")
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut a: A) -> std::result::Result<Vec<T>, A::Error> {
            let mut out = Vec::new();
            while let Some(value) = a.next_element()? {
                if out.len() == N {
                    return Err(serde::de::Error::custom("Cull receipt exceeds entry limit"));
                }
                out.push(value);
            }
            Ok(out)
        }
    }
    d.deserialize_seq(B::<T, N>(std::marker::PhantomData))
}
fn bounded_leads<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Vec<PhotoId>, D::Error> {
    bounded::<D, PhotoId, MAX_LEADS>(d)
}
fn bounded_marks<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Vec<PhysicalMark>, D::Error> {
    bounded::<D, PhysicalMark, MAX_PHYSICAL>(d)
}
fn invalid() -> CatalogError {
    CatalogError::Invalid("Invalid Cull marks receipt".into())
}

impl CullReceipt {
    pub fn validate(&self) -> Result<()> {
        if self.version != 1
            || self.decision_sequence == 0
            || self.run_serial == 0
            || self.partition_epoch == 0
            || self.leads.is_empty()
            || self.leads.len().saturating_add(self.outside_run.len()) > MAX_LEADS
            || self.left_out.len() > self.leads.len()
            || self.marks.is_empty()
            || self.marks.len() > MAX_PHYSICAL
            || self.stack_gap_ms > crate::settings::MAX_STACK_GAP_MS
            || serde_json::to_vec(self).map_err(|_| invalid())?.len() > MAX_BYTES
        {
            return Err(invalid());
        }
        let all: BTreeSet<_> = self.leads.iter().chain(&self.outside_run).copied().collect();
        let left: BTreeSet<_> = self.left_out.iter().copied().collect();
        if all.len() != self.leads.len() + self.outside_run.len()
            || all.contains(&PhotoId(0))
            || left.len() != self.left_out.len()
            || self.leads.iter().filter(|id| left.contains(*id)).copied().ne(self.left_out.iter().copied())
            || !self.leads.contains(&self.chosen)
            || left.contains(&self.chosen)
        {
            return Err(invalid());
        }
        if self.kind == lightcraft_cull::stops::Why::Single && self.leads.len() != 1 {
            return Err(invalid());
        }
        let mut seen = BTreeSet::new();
        let mut lead_marks = BTreeSet::new();
        let mut changed = false;
        let mut changed_leads = BTreeSet::new();
        for m in &self.marks {
            if m.id.0 == 0
                || !all.contains(&m.lead)
                || !seen.insert(m.id)
                || (all.contains(&m.id) && m.id != m.lead)
                || ((left.contains(&m.lead) || self.outside_run.contains(&m.lead)) && m.before != m.after)
                || (!self.pairs_linked && m.id != m.lead && m.before != m.after)
            {
                return Err(invalid());
            }
            if m.id == m.lead {
                lead_marks.insert(m.lead);
            }
            if m.before != m.after {
                let expected = if m.lead == self.chosen {
                    match self.decision {
                        Decision::Keep | Decision::Pick => Flag::Pick,
                        Decision::Reject => Flag::Reject,
                        Decision::Clear => Flag::None,
                    }
                } else if self.decision == Decision::Keep && m.before == Flag::None {
                    match self.kind {
                        lightcraft_cull::stops::Why::Single => return Err(invalid()),
                        lightcraft_cull::stops::Why::Bracket => Flag::Pick,
                        _ => Flag::Reject,
                    }
                } else {
                    return Err(invalid());
                };
                if m.after != expected {
                    return Err(invalid());
                }
                changed = true;
                changed_leads.insert(m.lead);
            }
        }
        let chosen_after = match self.decision {
            Decision::Keep | Decision::Pick => Flag::Pick,
            Decision::Reject => Flag::Reject,
            Decision::Clear => Flag::None,
        };
        if lead_marks != all
            || !changed
            || self.marks.iter().any(|m| m.lead == self.chosen && (self.pairs_linked || m.id == m.lead) && m.after != chosen_after)
        {
            return Err(invalid());
        }
        // Mirror flag_ops' exact linked target policy. Every implicitly
        // changed peer had to be entirely undecided and non-divergent before
        // the gesture, including physical members not changed by an unlinked
        // bracket. An unlinked paired exposure cannot be implicitly rejected.
        for lead in changed_leads.into_iter().filter(|lead| *lead != self.chosen) {
            let bracket = self.kind == lightcraft_cull::stops::Why::Bracket;
            let expected = if bracket { Flag::Pick } else { Flag::Reject };
            if self.marks.iter().filter(|m| m.lead == lead).any(|m| {
                m.before != Flag::None
                    || ((!self.pairs_linked && !bracket) && m.id != lead)
                    || ((self.pairs_linked || m.id == lead) && m.after != expected)
            }) {
                return Err(invalid());
            }
        }
        Ok(())
    }
    pub fn matches_marks(&self, catalog: &Catalog, after: bool) -> bool {
        self.validate().is_ok()
            && catalog.settings().pairs == self.pairs_linked
            && catalog.settings().stack_gap_ms == self.stack_gap_ms
            && self.marks.iter().all(|m| {
                catalog.shown_for(m.id) == m.lead
                    && catalog.photo(m.id).is_some_and(|p| p.in_library() && p.flag == if after { m.after } else { m.before })
            })
            && self.leads.iter().chain(&self.outside_run).all(|lead| {
                let actual = catalog.companions(*lead);
                let count = self.marks.iter().filter(|m| m.lead == *lead && m.id != *lead).count();
                actual.len() == count && actual.iter().all(|id| self.marks.iter().any(|m| m.lead == *lead && m.id == *id))
            })
    }
    /// Journal record before-state: only exact changed SetFlag ops and existing XMP intent ops.
    pub(crate) fn validate_decision(&self, catalog: &Catalog, ops: &[Op]) -> Result<()> {
        if !self.matches_marks(catalog, false) {
            return Err(invalid());
        }
        self.validate_ops(ops)
    }
    fn validate_ops(&self, ops: &[Op]) -> Result<()> {
        self.validate()?;
        let expected: BTreeMap<_, _> = self.marks.iter().filter(|m| m.before != m.after).map(|m| (m.id, m.after)).collect();
        let mut actual = BTreeMap::new();
        let mut pending: Vec<_> = ops.iter().collect();
        while let Some(op) = pending.pop() {
            match op {
                Op::Batch { ops } => pending.extend(ops),
                Op::SetFlag { id, flag } if actual.insert(*id, *flag).is_none() => {}
                Op::SetXmpIntent { .. } => {}
                _ => return Err(invalid()),
            }
        }
        if actual != expected {
            return Err(invalid());
        }
        Ok(())
    }
}

pub(crate) fn contains(op: &Op) -> bool {
    match op {
        Op::SetCullReceipt { .. } => true,
        Op::Batch { ops } => ops.iter().any(contains),
        _ => false,
    }
}
pub(crate) fn benign(op: &Op) -> bool {
    match op {
        Op::SetAnalysis { .. } | Op::SetXmpIntent { .. } | Op::AdoptEmptyLightroomIndex | Op::LightroomIdentityDelta { .. } => true,
        Op::Batch { ops } => ops.iter().all(benign),
        _ => false,
    }
}

/// Only one terminal top-level receipt may accompany a decision. Standalone
/// Some is forbidden everywhere. Standalone None clears authority.
pub(crate) fn decision_in(op: &Op) -> Result<Option<&CullReceipt>> {
    match op {
        Op::SetCullReceipt { receipt: Some(_) } => Err(invalid()),
        Op::SetCullReceipt { receipt: None } => Ok(None),
        Op::Batch { ops } => {
            let Some((last, rest)) = ops.split_last() else { return Ok(None) };
            if rest.iter().any(contains) {
                return Err(invalid());
            }
            match last {
                Op::SetCullReceipt { receipt: Some(r) } => Ok(Some(r)),
                op if contains(op) => Err(invalid()),
                _ => Ok(None),
            }
        }
        _ => Ok(None),
    }
}
pub(crate) fn validate_record(op: &Op, seq: u64) -> Result<()> {
    if let Some(r) = decision_in(op)? {
        let Op::Batch { ops } = op else { return Err(invalid()) };
        if r.decision_sequence != seq {
            return Err(invalid());
        }
        let Some((_, rest)) = ops.split_last() else { return Err(invalid()) };
        r.validate_ops(rest)?;
    }
    Ok(())
}

/// A decorated journal record is never a generic XMP undo entry.
pub(crate) fn flags_only_inverse(op: Op) -> Op {
    match op {
        Op::SetFlag { .. } => op,
        Op::Batch { ops } => {
            Op::Batch { ops: ops.into_iter().map(flags_only_inverse).filter(|op| !matches!(op, Op::Batch { ops } if ops.is_empty())).collect() }
        }
        _ => Op::Batch { ops: Vec::new() },
    }
}
