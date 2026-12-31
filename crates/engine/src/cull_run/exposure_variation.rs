//! Decision protection, not a new grouping or HDR attribution. Use existing
//! recorded metadata only, with deliberately narrow high-specificity evidence.
use chrono::{DateTime, NaiveDateTime};
use lightcraft_catalog::{CaptureProvenance, Catalog, MediaKind, Photo, PhotoId, Source, StopHint};
use lightcraft_cull::stops::{Stops, Why};
#[cfg(not(target_arch = "wasm32"))]
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path};

const LIMIT: usize = 4096;
#[cfg(not(target_arch = "wasm32"))]
const VERSION: u8 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Protection {
    None,
    Measured,
    Uncertain,
}

/// Bounded ancillary preservation evidence. The catalog remains the only
/// owner of physical marks. No envelope ever confers authority to reject.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Debug, Serialize)]
pub(super) struct Envelope {
    pub version: u8,
    pub partition_epoch: u64,
    pub trios: Vec<[u64; 3]>,
    pub uncertain: bool,
    pub legacy_reauth: bool,
}

// Optional ancillary evidence is not the saved sitting itself. Consume valid
// JSON of a wrong type as untrusted evidence, not as a broken Checkpoint.
// Bound actual stored trios during deserialization; never deserialize a Value
// tree or an unbounded Vec and then truncate it.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn deserialize_envelope<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<Envelope>, D::Error> {
    use serde::de::DeserializeSeed as _;
    match Probe::Envelope.deserialize(deserializer)? {
        Some(ProbeValue::Envelope(value)) => Ok(Some(value)),
        _ => Ok(None),
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy)]
enum Probe {
    Envelope,
    Trios,
    Trio,
    Number,
    Boolean,
}
#[cfg(not(target_arch = "wasm32"))]
enum ProbeValue {
    Envelope(Envelope),
    Trios(Vec<[u64; 3]>),
    Trio([u64; 3]),
    Number(u64),
    Boolean(bool),
}
#[cfg(not(target_arch = "wasm32"))]
#[derive(Deserialize)]
#[serde(field_identifier, rename_all = "snake_case")]
enum GuardField {
    Version,
    PartitionEpoch,
    Trios,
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
        f.write_str("optional bounded review exposure guard")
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
            Self::Trio => {
                let mut trio = [0; 3];
                for slot in &mut trio {
                    let Some(Some(ProbeValue::Number(value))) = seq.next_element_seed(Self::Number)? else {
                        while seq.next_element::<IgnoredAny>()?.is_some() {}
                        return Ok(None);
                    };
                    *slot = value;
                }
                if seq.next_element::<IgnoredAny>()?.is_none() {
                    return Ok(Some(ProbeValue::Trio(trio)));
                }
            }
            Self::Trios => {
                let mut trios = Vec::new();
                while trios.len() < LIMIT {
                    match seq.next_element_seed(Self::Trio)? {
                        None => return Ok(Some(ProbeValue::Trios(trios))),
                        Some(Some(ProbeValue::Trio(trio))) => trios.push(trio),
                        Some(_) => {
                            while seq.next_element::<IgnoredAny>()?.is_some() {}
                            return Ok(None);
                        }
                    }
                }
                if seq.next_element::<IgnoredAny>()?.is_none() {
                    return Ok(Some(ProbeValue::Trios(trios)));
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
        let (mut version, mut epoch, mut trios, mut uncertain, mut legacy_reauth) = (None, None, None, None, None);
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
                GuardField::Trios => {
                    // A duplicate field is invalid but still consumes the
                    // value, never allocates a second retained trio vector.
                    if trios.is_some() {
                        map.next_value::<IgnoredAny>()?;
                        valid = false;
                    } else {
                        let value = match map.next_value_seed(Self::Trios)? {
                            Some(ProbeValue::Trios(t)) => Some(t),
                            _ => None,
                        };
                        valid &= value.is_some();
                        trios = value;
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
        Ok(match (valid, version, epoch, trios, uncertain, legacy_reauth) {
            (true, Some(version), Some(partition_epoch), Some(trios), Some(uncertain), Some(legacy_reauth)) => {
                Some(ProbeValue::Envelope(Envelope { version, partition_epoch, trios, uncertain, legacy_reauth }))
            }
            _ => None,
        })
    }
}

#[derive(Debug, Default)]
pub(super) struct Guards {
    by_member: BTreeMap<u64, [u64; 3]>,
    uncertain: bool,
    legacy_reauth: bool,
}

impl Guards {
    pub(super) fn legacy_reauth(&self) -> bool {
        self.legacy_reauth
    }
    pub(super) fn reset_for_partition(&mut self) {
        // The legacy page API historically did not require a current paint
        // ticket. Once an explicit regroup changes automatic guard authority,
        // keep its reauthorization requirement for this sitting, including
        // when that exact trio returns after structural Undo or a cold open.
        let reauth = self.legacy_reauth || self.has_protection();
        *self = Self { legacy_reauth: reauth, ..Default::default() };
    }
    pub(super) fn has_protection(&self) -> bool {
        self.uncertain || !self.by_member.is_empty()
    }
    pub(super) fn fail_closed(&mut self) {
        self.uncertain = true;
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn restore(saved: Option<&Envelope>, epoch: u64, coherent: bool, frozen: &Stops) -> Self {
        let mut guards = Self::default();
        let Some(saved) = saved.filter(|s| s.version == VERSION && epoch != 0 && s.partition_epoch == epoch && s.trios.len() <= LIMIT) else {
            guards.fail_closed();
            return guards;
        };
        guards.uncertain = saved.uncertain || !coherent;
        guards.legacy_reauth = saved.legacy_reauth;
        for &ids in &saved.trios {
            let matches = ids.iter().find_map(|id| frozen.stop_of(*id)).and_then(|stop| members(frozen, stop)) == Some(ids);
            if !matches || ids.iter().any(|id| guards.by_member.contains_key(id)) {
                guards.fail_closed();
                continue;
            }
            guards.remember(ids);
        }
        guards
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn envelope(&self, epoch: u64) -> Envelope {
        Envelope {
            version: VERSION,
            partition_epoch: epoch,
            trios: self.by_member.iter().filter_map(|(id, ids)| (*id == ids[0]).then_some(*ids)).collect(),
            uncertain: self.uncertain,
            legacy_reauth: self.legacy_reauth,
        }
    }
    fn remember(&mut self, ids: [u64; 3]) {
        if self.by_member.get(&ids[0]) == Some(&ids) {
            return;
        }
        if self.by_member.len() / 3 >= LIMIT || ids.iter().any(|id| self.by_member.contains_key(id)) {
            self.fail_closed();
            return;
        }
        for id in ids {
            self.by_member.insert(id, ids);
        }
    }
    pub(super) fn check(&mut self, catalog: &Catalog, current: &Stops, stop: usize, frozen: &Stops) -> Protection {
        let Some(ids) = current_frozen_trio(current, stop, frozen) else {
            return Protection::None;
        };
        if from_catalog(catalog, ids) {
            self.remember(ids);
            return Protection::Measured;
        }
        if self.uncertain || self.by_member.get(&ids[0]) == Some(&ids) { Protection::Uncertain } else { Protection::None }
    }
}

/// Exact full automatic three-frame membership, including restricted/deleted
/// siblings; reused by the narrowly scoped legacy presentation authority.
pub(super) fn current_frozen_trio(current: &Stops, stop: usize, frozen: &Stops) -> Option<[u64; 3]> {
    if current.why(stop) != Why::Burst {
        return None;
    }
    let frames = current.frames(stop);
    if !(2..=3).contains(&frames.len()) {
        return None;
    }
    let ids = frames.first().and_then(|first| frozen.stop_of(*first)).and_then(|stop| members(frozen, stop))?;
    frames.iter().all(|id| ids.contains(id)).then_some(ids)
}
#[cfg(test)]
#[path = "exposure_variation_tests.rs"]
mod tests;

fn counter(name: &str) -> Option<(&str, &str, usize, u32)> {
    let stem = Path::new(name).file_stem()?.to_str()?;
    let bytes = stem.as_bytes();
    let end = bytes.iter().rposition(u8::is_ascii_digit)? + 1;
    let start = bytes[..end].iter().rposition(|b| !b.is_ascii_digit()).map_or(0, |i| i + 1);
    let width = end - start;
    if !(1..=9).contains(&width) || (start == 0 && end == stem.len()) {
        return None;
    }
    Some((&stem[..start], &stem[end..], width, stem[start..end].parse().ok()?))
}

fn clock(p: &Photo) -> Option<(i64, Option<i32>)> {
    if p.capture_provenance != CaptureProvenance::RecordedMetadata {
        return None;
    }
    let t = p.captured.as_deref()?;
    let b = t.as_bytes();
    if b.get(19) != Some(&b'.') || !b.get(20).is_some_and(u8::is_ascii_digit) {
        return None;
    }
    if let Ok(parsed) = DateTime::parse_from_rfc3339(t) {
        return Some((parsed.timestamp_millis(), Some(parsed.offset().local_minus_utc())));
    }
    let parsed = NaiveDateTime::parse_from_str(t, "%Y-%m-%dT%H:%M:%S%.f").ok()?;
    Some((parsed.and_utc().timestamp_millis(), None))
}

fn folder(p: &Photo) -> Option<&Path> {
    let Source::File { path } = &p.source else {
        return None;
    };
    Path::new(path).parent()
}
fn manual(p: &Photo) -> bool {
    p.stop_hint != StopHint::None || p.analysis.as_ref().is_some_and(|a| a.by_hand())
}
fn positive(t: f64) -> bool {
    t.is_finite() && t > 0.
}
fn exact_shutter(meta: &lightcraft_catalog::Meta) -> Option<f64> {
    let t = meta.exposure_time.filter(|v| positive(*v))?;
    let formatted = lightcraft_meta::format_exposure_time(t)?;
    (formatted == meta.shutter.trim() && meta.shutter_seconds() == Some(t)).then_some(t)
}
fn qualifies(photos: [&Photo; 3]) -> bool {
    let first = photos[0];
    let m = &first.meta;
    if m.make.trim().is_empty()
        || m.camera.trim().is_empty()
        || !m.serial_number.trim().chars().any(|c| c != '0')
        || !m.iso.is_some_and(|i| i > 0)
        || !m.aperture.is_some_and(|x| positive(f64::from(x)))
        || !m.focal_mm.is_some_and(|x| positive(f64::from(x)))
        || first.width == 0
        || first.height == 0
        || folder(first).is_none()
    {
        return false;
    }
    let Some((prefix, suffix, width, n)) = counter(&first.file_name) else {
        return false;
    };
    let Some((start, offset)) = clock(first) else {
        return false;
    };
    let known_lens = photos.iter().find_map(|p| (!p.meta.lens.is_empty()).then_some(p.meta.lens.as_str()));
    let mut previous = start;
    let mut ev = [0.; 3];
    for (i, p) in photos.iter().enumerate() {
        let q = &p.meta;
        if !p.in_library()
            || manual(p)
            || p.copy_of.is_some()
            || p.kind != MediaKind::Raw
            || p.format != first.format
            || p.width != first.width
            || p.height != first.height
            || folder(p) != folder(first)
            || q.make != m.make
            || q.camera != m.camera
            || q.serial_number != m.serial_number
            || q.focal_mm != m.focal_mm
            || q.iso != m.iso
            || q.aperture != m.aperture
            || q.flash != Some(false)
            || q.exposure_bias != Some(0.)
            || (!q.lens.is_empty() && known_lens != Some(q.lens.as_str()))
            || photos[..i].iter().any(|other| other.id == p.id)
        {
            return false;
        }
        let Some((a, b, w, c)) = counter(&p.file_name) else {
            return false;
        };
        if !a.eq_ignore_ascii_case(prefix) || !b.eq_ignore_ascii_case(suffix) || w != width || n.checked_add(i as u32) != Some(c) {
            return false;
        }
        let Some((at, zone)) = clock(p) else {
            return false;
        };
        if zone != offset || (i > 0 && at <= previous) || at.checked_sub(start).is_none_or(|d| !(0..=1000).contains(&d)) {
            return false;
        }
        previous = at;
        // A user-edited display can disagree with the old original duration.
        // Only the documented exact metadata representation is authority.
        let Some(t) = exact_shutter(q) else {
            return false;
        };
        let (Some(iso), Some(f)) = (q.iso, q.aperture) else {
            return false;
        };
        ev[i] = t.log2() + f64::from(iso).log2() - 2. * f64::from(f).log2();
        if !ev[i].is_finite() {
            return false;
        }
    }
    let (a, b) = (ev[1] - ev[0], ev[2] - ev[0]);
    a * b < 0. && (1.5..=3.).contains(&a.abs()) && (1.5..=3.).contains(&b.abs()) && (a.abs() - b.abs()).abs() <= 1. / 3.
}

// The actual representative must be a recorded RAW. For an attached
// JPEG/HEIF, unknown metadata is not evidence against its RAW; contradictory
// known facts or explicit hand grouping refuse the new predicate.
fn companion_compatible(raw: &Photo, other: &Photo) -> bool {
    let (a, b) = (&raw.meta, &other.meta);
    other.in_library()
        && other.copy_of.is_none()
        && !manual(other)
        && (b.make.is_empty() || b.make == a.make)
        && (b.camera.is_empty() || b.camera == a.camera)
        && (b.serial_number.is_empty() || b.serial_number == a.serial_number)
        && b.focal_mm.is_none_or(|x| Some(x) == a.focal_mm)
        && b.iso.is_none_or(|x| Some(x) == a.iso)
        && b.aperture.is_none_or(|x| Some(x) == a.aperture)
        && (if b.exposure_time.is_some() {
            exact_shutter(b) == exact_shutter(a)
        } else {
            b.shutter.trim().is_empty() || b.shutter_seconds() == exact_shutter(a)
        })
        && b.exposure_bias.is_none_or(|x| Some(x) == a.exposure_bias)
        && b.flash.is_none_or(|x| Some(x) == a.flash)
        && (b.lens.is_empty() || a.lens.is_empty() || b.lens == a.lens)
        && (other.capture_provenance != CaptureProvenance::RecordedMetadata || other.captured == raw.captured)
}

/// Three logical exposures in a full inferred stop, even when the
/// restricted sitting omitted one. Never scan a large omitted complement.
pub(super) fn members(stops: &Stops, stop: usize) -> Option<[u64; 3]> {
    let frames = stops.frames(stop);
    let omitted = stops.left_out_count(stop);
    if stops.why(stop) != Why::Burst || frames.len().checked_add(omitted) != Some(3) {
        return None;
    }
    let mut ids = [0; 3];
    for (id, key) in ids.iter_mut().zip(frames.iter().copied().chain(stops.left_out(stop))) {
        *id = key;
    }
    ids.sort_unstable();
    (ids[0] != ids[1] && ids[1] != ids[2]).then_some(ids)
}

pub(super) fn from_catalog(catalog: &Catalog, ids: [u64; 3]) -> bool {
    let lookup = |key| -> Option<&Photo> {
        let id = PhotoId(key);
        if catalog.shown_for(id) != id || catalog.stack_of(id).is_some() {
            return None;
        }
        let p = catalog.photo(id)?;
        if p.kind != MediaKind::Raw {
            return None;
        }
        for &other in catalog.companions(id) {
            if catalog.stack_of(other).is_some() || !catalog.photo(other).is_some_and(|q| companion_compatible(p, q)) {
                return None;
            }
        }
        Some(p.as_ref())
    };
    let (Some(a), Some(b), Some(c)) = (lookup(ids[0]), lookup(ids[1]), lookup(ids[2])) else {
        return false;
    };
    let mut photos = [a, b, c];
    // Each timestamp is subsequently strictly validated, including same zone.
    photos.sort_by_key(|p| clock(p).map(|t| t.0));
    qualifies(photos)
}
