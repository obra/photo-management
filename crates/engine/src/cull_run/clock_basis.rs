//! Recorded-clock disagreement is an independent decision-safety fact, not
//! a new catalog grouping, camera identity, or exposure/HDR diagnosis.
use lightcraft_catalog::{Aspects, Catalog, PhotoId};
use lightcraft_cull::run::ClockProtection;
use lightcraft_cull::stops::{Stops, Why};
use std::collections::{BTreeMap, BTreeSet};

const LOGICAL_LIMIT: usize = 512;
const PHYSICAL_LIMIT: usize = 1024;
const LATCH_LIMIT: usize = 16_384;
const CACHE_LIMIT: usize = 256;
#[cfg(not(target_arch = "wasm32"))]
pub(super) const VERSION: u8 = 1;

#[cfg(not(target_arch = "wasm32"))]
use serde::{Deserialize, Serialize};

/// Ancillary run state only; exact included logical members, not source
/// files, clock values or inferred identities. Never authorizes rejection.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Debug, Serialize)]
pub(super) struct Envelope {
    pub version: u8,
    pub partition_epoch: u64,
    pub keys: Vec<u64>,
    pub uncertain_keys: Vec<u64>,
    pub reauth_keys: Vec<u64>,
    pub uncertain: bool,
    pub legacy_reauth: bool,
}

/// A missing legacy field is different from a present invalid value.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Marker {
    #[default]
    Absent,
    Version(u8),
    Invalid,
}

#[cfg(not(target_arch = "wasm32"))]
impl Marker {
    pub(super) fn is_absent(&self) -> bool {
        *self == Self::Absent
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Serialize for Marker {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Version(v) => s.serialize_u8(*v),
            _ => s.serialize_unit(),
        }
    }
}

/// Only the containing Checkpoint's default for a missing field means
/// Absent. A present null, wrong shape or oversized value is Invalid.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Default)]
pub(super) enum SavedEnvelope {
    #[default]
    Absent,
    Valid(Envelope),
    Invalid,
}

#[cfg(not(target_arch = "wasm32"))]
impl SavedEnvelope {
    pub(super) fn is_absent(&self) -> bool {
        matches!(self, Self::Absent)
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Serialize for SavedEnvelope {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Valid(value) => value.serialize(s),
            _ => s.serialize_unit(),
        }
    }
}

// Optional ancillary evidence is not the saved sitting itself. Consume valid
// JSON of a wrong type as untrusted evidence, not as a broken Checkpoint.
// Bound actual stored keys during deserialization; never deserialize a Value
// tree or an unbounded Vec and then truncate it.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn deserialize_marker<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Marker, D::Error> {
    use serde::de::DeserializeSeed as _;
    Ok(match Probe::Number.deserialize(d)? {
        Some(ProbeValue::Number(n)) => u8::try_from(n).ok().map_or(Marker::Invalid, Marker::Version),
        _ => Marker::Invalid,
    })
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn deserialize_envelope<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<SavedEnvelope, D::Error> {
    use serde::de::DeserializeSeed as _;
    match Probe::Envelope.deserialize(deserializer)? {
        Some(ProbeValue::Envelope(value)) => Ok(SavedEnvelope::Valid(value)),
        _ => Ok(SavedEnvelope::Invalid),
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy)]
enum Probe {
    Envelope,
    Keys,
    Number,
    Boolean,
}
#[cfg(not(target_arch = "wasm32"))]
enum ProbeValue {
    Envelope(Envelope),
    Keys(Vec<u64>),
    Number(u64),
    Boolean(bool),
}
#[cfg(not(target_arch = "wasm32"))]
#[derive(Deserialize)]
#[serde(field_identifier, rename_all = "snake_case")]
enum GuardField {
    Version,
    PartitionEpoch,
    Keys,
    UncertainKeys,
    ReauthKeys,
    Uncertain,
    LegacyReauth,
    #[serde(other)]
    Other,
}
#[cfg(not(target_arch = "wasm32"))]
impl<'de> serde::de::DeserializeSeed<'de> for Probe {
    type Value = Option<ProbeValue>;
    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_any(self)
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl<'de> serde::de::Visitor<'de> for Probe {
    type Value = Option<ProbeValue>;
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("optional bounded review clock guard")
    }
    fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_bool<E: serde::de::Error>(self, value: bool) -> Result<Self::Value, E> {
        Ok(matches!(self, Self::Boolean).then_some(ProbeValue::Boolean(value)))
    }
    fn visit_u64<E: serde::de::Error>(self, value: u64) -> Result<Self::Value, E> {
        Ok(matches!(self, Self::Number).then_some(ProbeValue::Number(value)))
    }
    fn visit_i64<E: serde::de::Error>(self, value: i64) -> Result<Self::Value, E> {
        Ok(u64::try_from(value).ok().filter(|_| matches!(self, Self::Number)).map(ProbeValue::Number))
    }
    fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_str<E: serde::de::Error>(self, _: &str) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        use serde::de::IgnoredAny;
        match self {
            Self::Keys => {
                let mut keys = Vec::new();
                while keys.len() < LATCH_LIMIT {
                    match seq.next_element_seed(Self::Number)? {
                        None => return Ok(Some(ProbeValue::Keys(keys))),
                        Some(Some(ProbeValue::Number(key))) => keys.push(key),
                        Some(_) => {
                            while seq.next_element::<IgnoredAny>()?.is_some() {}
                            return Ok(None);
                        }
                    }
                }
                if seq.next_element::<IgnoredAny>()?.is_none() {
                    return Ok(Some(ProbeValue::Keys(keys)));
                }
            }
            _ => {}
        }
        // Wrong shape or first excess element; consume the rest without
        // retaining anything, so the enclosing saved checkpoint is intact.
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(None)
    }
    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        use serde::de::IgnoredAny;
        if !matches!(self, Self::Envelope) {
            while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
            return Ok(None);
        }
        let (mut version, mut epoch, mut keys, mut uncertain_keys, mut reauth_keys, mut uncertain, mut legacy_reauth) =
            (None, None, None, None, None, None, None);
        let mut valid = true;
        while let Some(key) = map.next_key::<GuardField>()? {
            match key {
                GuardField::Version => {
                    let value = match map.next_value_seed(Self::Number)? {
                        Some(ProbeValue::Number(n)) => u8::try_from(n).ok(),
                        _ => None,
                    };
                    valid &= version.is_none() && value.is_some();
                    version = value;
                }
                GuardField::PartitionEpoch => {
                    let value = match map.next_value_seed(Self::Number)? {
                        Some(ProbeValue::Number(n)) => Some(n),
                        _ => None,
                    };
                    valid &= epoch.is_none() && value.is_some();
                    epoch = value;
                }
                GuardField::Keys => {
                    // A duplicate field is invalid but still consumes the
                    // value, never allocates a second retained key vector.
                    if keys.is_some() {
                        map.next_value::<IgnoredAny>()?;
                        valid = false;
                    } else {
                        let value = match map.next_value_seed(Self::Keys)? {
                            Some(ProbeValue::Keys(t)) => Some(t),
                            _ => None,
                        };
                        valid &= value.is_some();
                        keys = value;
                    }
                }
                GuardField::UncertainKeys => {
                    if uncertain_keys.is_some() {
                        map.next_value::<IgnoredAny>()?;
                        valid = false;
                    } else {
                        let value = match map.next_value_seed(Self::Keys)? {
                            Some(ProbeValue::Keys(t)) => Some(t),
                            _ => None,
                        };
                        valid &= value.is_some();
                        uncertain_keys = value;
                    }
                }
                GuardField::ReauthKeys => {
                    if reauth_keys.is_some() {
                        map.next_value::<IgnoredAny>()?;
                        valid = false;
                    } else {
                        let value = match map.next_value_seed(Self::Keys)? {
                            Some(ProbeValue::Keys(t)) => Some(t),
                            _ => None,
                        };
                        valid &= value.is_some();
                        reauth_keys = value;
                    }
                }
                GuardField::Uncertain => {
                    let value = match map.next_value_seed(Self::Boolean)? {
                        Some(ProbeValue::Boolean(v)) => Some(v),
                        _ => None,
                    };
                    valid &= uncertain.is_none() && value.is_some();
                    uncertain = value;
                }
                GuardField::LegacyReauth => {
                    let value = match map.next_value_seed(Self::Boolean)? {
                        Some(ProbeValue::Boolean(v)) => Some(v),
                        _ => None,
                    };
                    valid &= legacy_reauth.is_none() && value.is_some();
                    legacy_reauth = value;
                }
                GuardField::Other => {
                    map.next_value::<IgnoredAny>()?;
                    valid = false;
                }
            }
        }
        Ok(match (valid, version, epoch, keys, uncertain_keys, reauth_keys, uncertain, legacy_reauth) {
            (
                true,
                Some(version),
                Some(partition_epoch),
                Some(keys),
                Some(uncertain_keys),
                Some(reauth_keys),
                Some(uncertain),
                Some(legacy_reauth),
            ) => Some(ProbeValue::Envelope(Envelope { version, partition_epoch, keys, uncertain_keys, reauth_keys, uncertain, legacy_reauth })),
            _ => None,
        })
    }
}

/// Historical evidence is monotone for this sitting. Matching any previously
/// protected included logical frame also protects inferred subgroups after
/// structural split/Undo. Explicit manual groups remain authoritative.
#[derive(Debug, Default)]
pub(super) struct Guards {
    protected: BTreeSet<u64>,
    uncertain_members: BTreeSet<u64>,
    reauth_members: BTreeSet<u64>,
    uncertain: bool,
    legacy_reauth: bool,
    cache_revision: Option<u64>,
    cache: BTreeMap<u64, RowFact>,
    tickets: BTreeMap<u64, RowTicket>,
    next_ticket: u64,
}

#[derive(Debug)]
struct RowFact {
    reason: Option<ClockProtection>,
    physical: Option<Vec<PhotoId>>,
}

#[derive(Debug)]
struct RowTicket {
    physical: Option<Vec<PhotoId>>,
    checked_revision: u64,
    serial: u64,
}

impl Guards {
    pub(super) fn clear_cache(&mut self) {
        self.cache_revision = None;
        self.cache.clear();
    }

    pub(super) fn clear_partition_cache(&mut self) {
        self.clear_cache();
        self.tickets.clear();
    }

    pub(super) fn reset_for_explicit_refresh(&mut self) {
        let mut reauth = self.legacy_reauth || self.uncertain;
        let mut reauth_members = std::mem::take(&mut self.reauth_members);
        for key in self.protected.iter().chain(&self.uncertain_members) {
            if reauth_members.contains(key) {
                continue;
            }
            if reauth_members.len() >= LATCH_LIMIT {
                reauth = true;
                break;
            }
            reauth_members.insert(*key);
        }
        *self = Self { legacy_reauth: reauth, reauth_members, ..Default::default() };
    }

    pub(super) fn has_protection(&self) -> bool {
        self.uncertain || !self.protected.is_empty() || !self.uncertain_members.is_empty()
    }

    pub(super) fn reauth_for(&self, current: &Stops, stop: usize, frozen: &Stops) -> bool {
        current.why(stop) == Why::Burst
            && (self.legacy_reauth
                || current
                    .frames(stop)
                    .first()
                    .and_then(|id| frozen.stop_of(*id))
                    .is_some_and(|n| frozen.frames(n).iter().any(|key| self.reauth_members.contains(key))))
    }

    pub(super) fn fail_closed(&mut self) {
        self.uncertain = true;
        self.clear_cache();
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn restore(saved: &SavedEnvelope, marker: Marker, epoch: u64, coherent: bool, frozen: &Stops) -> Self {
        let mut guards = Self::default();
        // A coherent pre-feature sitting could never have stored a historical
        // clock latch. Recompute present evidence before any new decision.
        if marker.is_absent() && saved.is_absent() && coherent && epoch != 0 {
            return guards;
        }
        let SavedEnvelope::Valid(saved) = saved else {
            guards.fail_closed();
            return guards;
        };
        if marker != Marker::Version(VERSION)
            || saved.version != VERSION
            || epoch == 0
            || saved.partition_epoch != epoch
            || saved.keys.len().saturating_add(saved.uncertain_keys.len()).saturating_add(saved.reauth_keys.len()) > LATCH_LIMIT
        {
            guards.fail_closed();
            return guards;
        }
        guards.uncertain = saved.uncertain || !coherent;
        guards.legacy_reauth = saved.legacy_reauth;
        for &key in &saved.keys {
            if frozen.stop_of(key).is_none() || !guards.protected.insert(key) {
                guards.fail_closed();
            }
        }
        for &key in &saved.uncertain_keys {
            if frozen.stop_of(key).is_none() || !guards.uncertain_members.insert(key) {
                guards.fail_closed();
            }
        }
        for &key in &saved.reauth_keys {
            if frozen.stop_of(key).is_none() || !guards.reauth_members.insert(key) {
                guards.fail_closed();
            }
        }
        guards
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn envelope(&self, epoch: u64) -> Envelope {
        Envelope {
            version: VERSION,
            partition_epoch: epoch,
            keys: self.protected.iter().copied().collect(),
            uncertain_keys: self.uncertain_members.iter().copied().collect(),
            reauth_keys: self.reauth_members.iter().copied().collect(),
            uncertain: self.uncertain,
            legacy_reauth: self.legacy_reauth,
        }
    }

    fn remember(&mut self, included: &[u64], uncertain: bool) {
        for &key in included {
            if if uncertain { self.uncertain_members.contains(&key) } else { self.protected.contains(&key) } {
                continue;
            }
            if self.protected.len().saturating_add(self.uncertain_members.len()).saturating_add(self.reauth_members.len()) >= LATCH_LIMIT {
                self.fail_closed();
                break;
            }
            if uncertain {
                self.uncertain_members.insert(key);
            } else {
                self.protected.insert(key);
            }
        }
    }

    pub(super) fn check(&mut self, catalog: &Catalog, current: &Stops, stop: usize, frozen: &Stops) -> Option<ClockProtection> {
        if current.why(stop) != Why::Burst {
            return None;
        }
        let Some(frozen_stop) = current.frames(stop).first().and_then(|id| frozen.stop_of(*id)) else {
            self.fail_closed();
            return Some(ClockProtection::UncertainScope);
        };
        let included = frozen.frames(frozen_stop);
        if frozen.why(frozen_stop) != Why::Burst {
            self.fail_closed();
        }
        if self.uncertain {
            return Some(ClockProtection::UncertainScope);
        }
        if included.len().checked_add(frozen.left_out_count(frozen_stop)).is_none_or(|n| n > LOGICAL_LIMIT)
            || !current.frames(stop).iter().all(|id| included.contains(id))
        {
            self.remember(included, true);
            return Some(ClockProtection::UncertainScope);
        }
        let anchor = *included.first()?;
        if self.cache_revision != Some(catalog.revision) {
            self.clear_cache();
            self.cache_revision = Some(catalog.revision);
        }
        if let Some(cached) = self.cache.get(&anchor) {
            return cached.reason;
        }
        let physical = physical_members(catalog, included.iter().copied().chain(frozen.left_out(frozen_stop)));
        let fact = match physical.as_ref().map(|members| conflicting_offsets(catalog, members)) {
            Some(true) => {
                self.remember(included, false);
                Some(ClockProtection::Disagreement)
            }
            None => {
                self.remember(included, true);
                Some(ClockProtection::UncertainScope)
            }
            Some(false) if included.iter().any(|key| self.uncertain_members.contains(key)) => Some(ClockProtection::UncertainScope),
            Some(false) if included.iter().any(|key| self.protected.contains(key)) => Some(ClockProtection::PreviouslyDisagreed),
            Some(false) => None,
        };
        if self.cache.len() >= CACHE_LIMIT {
            self.cache.clear();
        }
        self.cache.insert(anchor, RowFact { reason: fact, physical });
        fact
    }

    /// Exact authority for a clock-protected or reauthorized row. Catalog
    /// metadata A→B→A cannot resurrect a ticket: compare the authoritative
    /// physical-member topology deltas since its last use, not just the
    /// current plan or a global revision. Unknown deltas retire this row.
    pub(super) fn ticket_serial(&mut self, catalog: &Catalog, current: &Stops, stop: usize, frozen: &Stops) -> Option<u64> {
        let key = *current.frames(stop).first()?;
        let anchor = frozen.stop_of(key).and_then(|n| frozen.first(n)).unwrap_or(key);
        let _ = self.check(catalog, current, stop, frozen);
        let physical = self.cache.get(&anchor).and_then(|f| f.physical.clone());
        let topology = Aspects::CAPTURED.with(Aspects::PRESENCE).with(Aspects::FILE).with(Aspects::GEAR).with(Aspects::META);
        let changed = self.tickets.get(&anchor).is_none_or(|old| {
            if old.physical != physical {
                return true;
            }
            if old.checked_revision == catalog.revision {
                return false;
            }
            let ids = catalog.photos_changed_since(old.checked_revision, topology);
            ids.is_none_or(|ids| physical.as_ref().map_or(!ids.is_empty(), |members| ids.iter().any(|id| members.binary_search(id).is_ok())))
        });
        if !changed {
            let tracked = self.tickets.get_mut(&anchor)?;
            tracked.checked_revision = catalog.revision;
            return Some(tracked.serial);
        }
        self.next_ticket = self.next_ticket.checked_add(1)?;
        if self.tickets.len() >= CACHE_LIMIT {
            self.tickets.clear(); // eviction is conservative: future ticket has a new serial
        }
        self.tickets.insert(anchor, RowTicket { physical, checked_revision: catalog.revision, serial: self.next_ticket });
        Some(self.next_ticket)
    }
}

/// Complete frozen logical row and currently authoritative physical
/// companions (independent of the user's linked-decision preference).
/// Missing or invalid capture clocks are not contradictory evidence.
fn physical_members(catalog: &Catalog, keys: impl Iterator<Item = u64>) -> Option<Vec<PhotoId>> {
    let mut physical = BTreeSet::new();
    let mut logical = BTreeSet::new();
    for key in keys {
        if !logical.insert(key) {
            return None;
        }
        let id = PhotoId(key);
        let lead = catalog.shown_for(id);
        let companions = catalog.companions(lead);
        if companions.len() >= PHYSICAL_LIMIT
            || catalog.shown_for(lead) != lead
            || (id != lead && !companions.contains(&id))
            || companions.iter().any(|&other| catalog.shown_for(other) != lead)
        {
            return None;
        }
        for physical_id in std::iter::once(id).chain(std::iter::once(lead)).chain(companions.iter().copied()) {
            if physical.contains(&physical_id) {
                continue;
            }
            if physical.len() >= PHYSICAL_LIMIT || catalog.photo(physical_id).is_none() {
                return None;
            }
            physical.insert(physical_id);
        }
    }
    Some(physical.into_iter().collect())
}

fn conflicting_offsets(catalog: &Catalog, members: &[PhotoId]) -> bool {
    let mut first = None;
    for &id in members {
        if let Some(offset) = catalog.photo(id).and_then(|p| p.recorded_capture_offset_seconds())
            && first.replace(offset).is_some_and(|known| known != offset)
        {
            return true;
        }
    }
    false
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use serde_json::json;

    #[derive(Deserialize)]
    struct Saved {
        #[serde(default, deserialize_with = "deserialize_envelope")]
        clock_guards: SavedEnvelope,
        #[serde(default, deserialize_with = "deserialize_marker")]
        marker: Marker,
        cursor: u64,
    }

    #[test]
    fn optional_clock_envelope_remains_bounded_and_malformed_value_keeps_cursor() {
        let good =
            json!({"version":VERSION,"partition_epoch":2,"keys":[1,2],"uncertain_keys":[],"reauth_keys":[],"uncertain":false,"legacy_reauth":true});
        let saved: Saved = serde_json::from_value(json!({"clock_guards":good,"cursor":3})).unwrap();
        assert_eq!(saved.cursor, 3);
        let SavedEnvelope::Valid(value) = saved.clock_guards else { panic!("valid envelope") };
        assert_eq!(value.keys, vec![1, 2]);
        assert_eq!(saved.marker, Marker::Absent);
        let legacy: Saved = serde_json::from_value(json!({"cursor":3})).unwrap();
        assert!(legacy.clock_guards.is_absent());
        assert!(legacy.marker.is_absent());
        assert!(!Guards::restore(&legacy.clock_guards, legacy.marker, 2, true, &Stops::default()).has_protection());
        for invalid in [
            json!(null),
            json!([1, 2]),
            json!({"version":VERSION,"partition_epoch":2,"keys":[1,"x"],"uncertain_keys":[],"reauth_keys":[],"uncertain":false,"legacy_reauth":false}),
            json!({"version":VERSION,"partition_epoch":2,"keys":vec![1;LATCH_LIMIT+1],"uncertain_keys":[],"reauth_keys":[],"uncertain":false,"legacy_reauth":false}),
        ] {
            let saved: Saved = serde_json::from_value(json!({"clock_guards":invalid,"cursor":3})).unwrap();
            assert_eq!(saved.cursor, 3);
            assert!(matches!(&saved.clock_guards, SavedEnvelope::Invalid));
            assert!(Guards::restore(&saved.clock_guards, saved.marker, 2, true, &Stops::default()).has_protection());
        }
        for marker in [json!(null), json!(256), json!("wrong"), json!(1.5), json!([]), json!(0)] {
            let saved: Saved = serde_json::from_value(json!({"marker":marker,"cursor":3})).unwrap();
            assert_eq!(saved.cursor, 3);
            assert!(!saved.marker.is_absent());
            assert!(Guards::restore(&saved.clock_guards, saved.marker, 2, true, &Stops::default()).has_protection());
        }
    }
}
