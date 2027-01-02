//! Lightroom migration identity follows the catalog's journal and backup, not a mutable Interop mirror.
//! Only changed entries are retained in ordinary Undo/redo. A damaged/recovered owner can never
//! be re-authorized by replaying a historic inverse.
use crate::{CatalogError, Result};
use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{Error as _, MapAccess, SeqAccess, Visitor},
    ser::SerializeMap,
};
use std::{collections::BTreeMap, io, sync::Arc};
use std::{fmt, marker::PhantomData};

pub const MAX_INDEX_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_DELTA_PAYLOAD: usize = 48 * 1024 * 1024;
pub const MAX_RETAINED_DELTA_PAYLOAD: usize = 128 * 1024 * 1024;
const MAX_STATE_PAYLOAD: usize = 128 * 1024 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LightroomIdentity {
    #[default]
    LegacyUnadopted,
    Ready(Arc<LightroomImportIndex>),
    Unavailable,
}

impl LightroomIdentity {
    pub fn is_legacy(&self) -> bool {
        matches!(self, Self::LegacyUnadopted)
    }

    pub fn ready_empty() -> Self {
        Self::Ready(Arc::new(LightroomImportIndex::default()))
    }

    pub fn has_positive_bindings(&self) -> bool {
        matches!(self, Self::Ready(index) if !(index.photos.is_empty() && index.collections.is_empty()
            && index.collection_owners.is_empty() && index.photo_owners.is_empty()))
    }
}

/// Wire keys deliberately retain the original Interop index's shape, for the optional
/// diagnostic mirror only. No caller outside the catalog mutates the authoritative map.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LightroomImportIndex {
    #[serde(deserialize_with = "read_map")]
    photos: BTreeMap<String, u64>,
    #[serde(deserialize_with = "read_map")]
    collections: BTreeMap<String, u64>,
    #[serde(default, deserialize_with = "read_map")]
    collection_owners: BTreeMap<String, String>,
    /// Stable ownership of individual exact photo aliases, plus disjoint source
    /// path guard keys. The latest source at a reused path does not change the
    /// owners of another source's untouched alias entries.
    #[serde(default, deserialize_with = "read_map")]
    photo_owners: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Change<V> {
    key: String,
    before: Option<V>,
    after: Option<V>,
}

/// Inverses share these allocations and flip direction; no historical full-state map.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LightroomDelta {
    #[serde(deserialize_with = "read_changes")]
    photos: Vec<Change<u64>>,
    #[serde(deserialize_with = "read_changes")]
    collections: Vec<Change<u64>>,
    #[serde(deserialize_with = "read_changes")]
    collection_owners: Vec<Change<String>>,
    #[serde(deserialize_with = "read_changes")]
    photo_owners: Vec<Change<String>>,
}

fn bad(what: &str) -> CatalogError {
    CatalogError::Invalid(format!("Lightroom identity: {what}"))
}

trait Value: PartialEq + Clone + Serialize {
    fn owned_bytes(&self) -> usize;
}

impl Value for u64 {
    fn owned_bytes(&self) -> usize {
        0
    }
}

impl Value for String {
    fn owned_bytes(&self) -> usize {
        self.capacity()
    }
}

// A deliberately conservative owned payload charge, not a process RSS guarantee. Fixed
// overhead covers the duplicated keys/entries of overlay and terminal vectors.
const ENTRY_OVERHEAD: usize = 256;

// These visitors bound retained decoded entries and reject duplicate map keys. The enclosing
// journal already reads its serialized input, and serde may allocate one scalar before
// this check, so this isn't a promise of total parser or process RSS.
fn read_map<'de, D: Deserializer<'de>, V: Value + Deserialize<'de>>(d: D) -> std::result::Result<BTreeMap<String, V>, D::Error> {
    struct MapVisitor<V>(PhantomData<V>);
    impl<'de, V: Value + Deserialize<'de>> Visitor<'de> for MapVisitor<V> {
        type Value = BTreeMap<String, V>;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a bounded unique Lightroom identity map")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut input: A) -> std::result::Result<Self::Value, A::Error> {
            let mut result = BTreeMap::new();
            let mut charged = 0;
            while let Some((key, value)) = input.next_entry::<String, V>()? {
                if key.is_empty() || result.contains_key(&key) {
                    return Err(A::Error::custom("duplicate or empty Lightroom identity key"));
                }
                charged = plus(charged, charge(&key, None, Some(&value)).map_err(A::Error::custom)?).map_err(A::Error::custom)?;
                if charged > MAX_STATE_PAYLOAD {
                    return Err(A::Error::custom("Lightroom identity map payload exceeds budget"));
                }
                result.insert(key, value);
            }
            Ok(result)
        }
    }
    d.deserialize_map(MapVisitor(PhantomData))
}

fn read_changes<'de, D: Deserializer<'de>, V: Value + Deserialize<'de>>(d: D) -> std::result::Result<Vec<Change<V>>, D::Error> {
    struct ChangesVisitor<V>(PhantomData<V>);
    impl<'de, V: Value + Deserialize<'de>> Visitor<'de> for ChangesVisitor<V> {
        type Value = Vec<Change<V>>;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("bounded ordered Lightroom identity changes")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut input: A) -> std::result::Result<Self::Value, A::Error> {
            // Do not allocate from the untrusted sequence length.
            let mut result: Vec<Change<V>> = Vec::new();
            let mut charged = 0;
            while let Some(c) = input.next_element::<Change<V>>()? {
                if c.key.is_empty() || c.before == c.after || result.last().is_some_and(|prev| prev.key >= c.key) {
                    return Err(A::Error::custom("invalid or unordered Lightroom identity changes"));
                }
                charged = plus(charged, charge(&c.key, c.before.as_ref(), c.after.as_ref()).map_err(A::Error::custom)?).map_err(A::Error::custom)?;
                if charged > MAX_DELTA_PAYLOAD {
                    return Err(A::Error::custom("Lightroom identity delta payload exceeds budget"));
                }
                result.push(c);
            }
            Ok(result)
        }
    }
    d.deserialize_seq(ChangesVisitor(PhantomData))
}

fn plus(a: usize, b: usize) -> Result<usize> {
    a.checked_add(b).ok_or_else(|| bad("payload size overflow"))
}

fn charge<V: Value>(key: &str, before: Option<&V>, after: Option<&V>) -> Result<usize> {
    let n = plus(ENTRY_OVERHEAD, key.len().checked_mul(2).ok_or_else(|| bad("key size overflow"))?)?;
    let n = plus(n, before.map_or(0, Value::owned_bytes))?;
    plus(n, after.map_or(0, Value::owned_bytes))
}

fn validate_changes<V: Value>(base: &BTreeMap<String, V>, changes: &[Change<V>], reverse: bool) -> Result<usize> {
    let mut bytes = 0;
    let mut previous: Option<&str> = None;
    for c in changes {
        if previous.is_some_and(|p| p >= c.key.as_str()) || c.key.is_empty() || c.before == c.after {
            return Err(bad("delta keys are not unique ordered changes"));
        }
        previous = Some(&c.key);
        let expected = if reverse { c.after.as_ref() } else { c.before.as_ref() };
        if base.get(&c.key) != expected {
            return Err(bad("stale delta"));
        }
        bytes = plus(bytes, charge(&c.key, c.before.as_ref(), c.after.as_ref())?)?;
        if bytes > MAX_DELTA_PAYLOAD {
            return Err(bad("delta exceeds retained payload budget"));
        }
    }
    Ok(bytes)
}

impl LightroomDelta {
    pub fn is_empty(&self) -> bool {
        self.photos.is_empty() && self.collections.is_empty() && self.collection_owners.is_empty() && self.photo_owners.is_empty()
    }

    /// Count entries already charged by staging. This does not claim a bound for the parser,
    /// source archive, or other session allocations.
    pub fn charged_bytes(&self) -> Result<usize> {
        fn count<V: Value>(v: &[Change<V>]) -> Result<usize> {
            v.iter().try_fold(0usize, |n, c| plus(n, charge(&c.key, c.before.as_ref(), c.after.as_ref())?))
        }
        let bytes = plus(plus(count(&self.photos)?, count(&self.collections)?)?, plus(count(&self.collection_owners)?, count(&self.photo_owners)?)?)?;
        if bytes > MAX_DELTA_PAYLOAD {
            return Err(bad("delta exceeds retained payload budget"));
        }
        Ok(bytes)
    }

    fn validate(&self, base: &LightroomImportIndex, reverse: bool) -> Result<()> {
        let bytes = plus(
            plus(validate_changes(&base.photos, &self.photos, reverse)?, validate_changes(&base.collections, &self.collections, reverse)?)?,
            plus(
                validate_changes(&base.collection_owners, &self.collection_owners, reverse)?,
                validate_changes(&base.photo_owners, &self.photo_owners, reverse)?,
            )?,
        )?;
        if bytes > MAX_DELTA_PAYLOAD {
            return Err(bad("delta exceeds retained payload budget"));
        }
        Ok(())
    }
}

fn append_changes<V: Value>(base: &mut BTreeMap<String, V>, changes: &[Change<V>], reverse: bool) {
    for c in changes {
        let wanted = if reverse { &c.before } else { &c.after };
        match wanted {
            Some(v) => {
                base.insert(c.key.clone(), v.clone());
            }
            None => {
                base.remove(&c.key);
            }
        }
    }
}

/// Ordered, allocation-free serialization of a map merged with the direction's ordered
/// delta. The changed keys have already been checked against the base.
struct MergedMap<'a, V> {
    base: &'a BTreeMap<String, V>,
    changes: &'a [Change<V>],
    reverse: bool,
}

impl<V: Value> Serialize for MergedMap<'_, V> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let mut output = serializer.serialize_map(None)?;
        let mut base = self.base.iter().peekable();
        let mut delta = self.changes.iter().peekable();
        while let Some(d) = delta.peek() {
            while let Some((k, _)) = base.peek() {
                if k.as_str() >= d.key.as_str() {
                    break;
                }
                if let Some((k, v)) = base.next() {
                    output.serialize_entry(k, v)?;
                }
            }
            if base.peek().is_some_and(|(k, _)| k.as_str() == d.key.as_str()) {
                base.next();
            }
            let value = if self.reverse { &d.before } else { &d.after };
            if let Some(v) = value {
                output.serialize_entry(&d.key, v)?;
            }
            delta.next();
        }
        for (k, v) in base {
            output.serialize_entry(k, v)?;
        }
        output.end()
    }
}

#[derive(Serialize)]
struct MergedIndex<'a> {
    photos: MergedMap<'a, u64>,
    collections: MergedMap<'a, u64>,
    collection_owners: MergedMap<'a, String>,
    photo_owners: MergedMap<'a, String>,
}

impl<V: Value> MergedMap<'_, V> {
    fn validate_owned_payload(&self) -> Result<usize> {
        let mut charged = 0usize;
        let mut add = |k: &str, v: &V| -> Result<()> {
            charged = plus(charged, charge(k, None, Some(v))?)?;
            if charged > MAX_STATE_PAYLOAD {
                return Err(bad("identity map exceeds decoded payload budget"));
            }
            Ok(())
        };
        let mut base = self.base.iter().peekable();
        for d in self.changes {
            while let Some((k, _)) = base.peek() {
                if k.as_str() >= d.key.as_str() {
                    break;
                }
                if let Some((k, v)) = base.next() {
                    add(k, v)?;
                }
            }
            if base.peek().is_some_and(|(k, _)| k.as_str() == d.key.as_str()) {
                base.next();
            }
            let value = if self.reverse { &d.before } else { &d.after };
            if let Some(v) = value {
                add(&d.key, v)?;
            }
        }
        for (k, v) in base {
            add(k, v)?;
        }
        Ok(charged)
    }
}

impl<'a> MergedIndex<'a> {
    fn validate_owned_payload(&self) -> Result<()> {
        let total = plus(
            plus(self.photos.validate_owned_payload()?, self.collections.validate_owned_payload()?)?,
            plus(self.collection_owners.validate_owned_payload()?, self.photo_owners.validate_owned_payload()?)?,
        )?;
        if total > MAX_STATE_PAYLOAD {
            return Err(bad("aggregate decoded identity state exceeds budget"));
        }
        Ok(())
    }

    fn new(base: &'a LightroomImportIndex, delta: &'a LightroomDelta, reverse: bool) -> Self {
        Self {
            photos: MergedMap { base: &base.photos, changes: &delta.photos, reverse },
            collections: MergedMap { base: &base.collections, changes: &delta.collections, reverse },
            collection_owners: MergedMap { base: &base.collection_owners, changes: &delta.collection_owners, reverse },
            photo_owners: MergedMap { base: &base.photo_owners, changes: &delta.photo_owners, reverse },
        }
    }
}

// Count exactly what serde writes; optionally retain the bounded existing mirror bytes.
// The writer allocates no bytes when validating replay/undo.
struct BoundedWriter {
    count: usize,
    bytes: Option<Vec<u8>>,
}
impl io::Write for BoundedWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.count = self
            .count
            .checked_add(bytes.len())
            .filter(|n| *n <= MAX_INDEX_BYTES)
            .ok_or_else(|| io::Error::other("Lightroom import index exceeds 16 MiB"))?;
        if let Some(v) = &mut self.bytes {
            v.extend_from_slice(bytes);
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn encode<T: Serialize>(value: &T, keep: bool) -> Result<Option<Vec<u8>>> {
    let mut writer = BoundedWriter { count: 0, bytes: keep.then(Vec::new) };
    serde_json::to_writer(&mut writer, value).map_err(|e| bad(&e.to_string()))?;
    Ok(writer.bytes)
}

impl LightroomIdentity {
    /// Validate snapshot map length before publishing authority (after serde's existing
    /// file read; do not represent this as a universal deserialization memory bound).
    pub(crate) fn validate(&self) -> Result<()> {
        if let Self::Ready(base) = self {
            let empty = LightroomDelta::default();
            MergedIndex::new(base, &empty, false).validate_owned_payload()?;
            encode(base.as_ref(), false)?;
        }
        Ok(())
    }

    /// Apply only a validated complete change and its exact direction, or nothing. A retired
    /// owner ignores old authority operations, including inverses, without rewriting marks.
    pub(crate) fn apply_delta(&mut self, delta: &Arc<LightroomDelta>, reverse: bool) -> Result<bool> {
        let base = match self {
            Self::Ready(base) => base,
            Self::Unavailable => return Ok(false),
            Self::LegacyUnadopted => return Err(bad("delta without an authoritative baseline")),
        };
        if delta.is_empty() {
            return Err(bad("empty delta"));
        }
        delta.validate(base, reverse)?;
        let merged = MergedIndex::new(base, delta, reverse);
        merged.validate_owned_payload()?;
        encode(&merged, false)?;
        let base = Arc::make_mut(base);
        append_changes(&mut base.photos, &delta.photos, reverse);
        append_changes(&mut base.collections, &delta.collections, reverse);
        append_changes(&mut base.collection_owners, &delta.collection_owners, reverse);
        append_changes(&mut base.photo_owners, &delta.photo_owners, reverse);
        Ok(true)
    }
}

fn get<'a, V: Value>(base: &'a BTreeMap<String, V>, changed: &'a BTreeMap<String, V>, key: &str) -> Option<&'a V> {
    changed.get(key).or_else(|| base.get(key))
}

// No deletes are staged by current import; the inverse supports deletions naturally.
// Charge every replacement before insertion, using the previous overlay charge.
fn stage<V: Value>(
    base: &BTreeMap<String, V>,
    changed: &mut BTreeMap<String, V>,
    bytes: &mut usize,
    key: String,
    value: V,
    limit: usize,
) -> Result<()> {
    if key.is_empty() {
        return Err(bad("empty identity key"));
    }
    let before = base.get(&key);
    let prior = changed.get(&key).map_or(Ok(0), |prior| charge(&key, before, Some(prior)))?;
    let equal = before == Some(&value);
    let add = if equal { 0 } else { charge(&key, before, Some(&value))? };
    let next = plus(bytes.checked_sub(prior).ok_or_else(|| bad("invalid overlay charge"))?, add)?;
    if next > limit {
        return Err(bad("retained identity history budget exceeded"));
    }
    if equal {
        changed.remove(&key);
    } else {
        changed.insert(key, value);
    }
    *bytes = next;
    Ok(())
}

fn materialize<V: Value>(base: &BTreeMap<String, V>, changed: BTreeMap<String, V>) -> Vec<Change<V>> {
    let mut result = Vec::with_capacity(changed.len());
    for (key, after) in changed {
        let before = base.get(&key).cloned();
        result.push(Change { key, before, after: Some(after) });
    }
    result
}

/// Private sparse importer staging. Holds the current baseline Arc only until finish, not
/// in any inverse. A legacy master-only import uses the transient stage with no authority.
pub struct LightroomStage {
    base: Arc<LightroomImportIndex>,
    photos: BTreeMap<String, u64>,
    collections: BTreeMap<String, u64>,
    collection_owners: BTreeMap<String, String>,
    photo_owners: BTreeMap<String, String>,
    // Temporary diagnostics for just the current source, never identity authority.
    mirror_photos: BTreeMap<String, u64>,
    mirror_charge: usize,
    charged: usize,
    limit: usize,
    authoritative: bool,
}

pub struct LightroomFinished {
    pub delta: Option<Arc<LightroomDelta>>,
    pub mirror: Option<Vec<u8>>,
}

impl LightroomStage {
    pub fn new(identity: &LightroomIdentity, prior_charge: usize) -> Result<Self> {
        let LightroomIdentity::Ready(base) = identity else {
            return Err(bad("no authoritative baseline"));
        };
        let limit = MAX_RETAINED_DELTA_PAYLOAD
            .checked_sub(prior_charge)
            .ok_or_else(|| bad("retained identity history budget exceeded"))?
            .min(MAX_DELTA_PAYLOAD);
        Ok(Self::from_base(Arc::clone(base), limit, true))
    }

    pub fn transient_master_only() -> Self {
        Self::from_base(Arc::default(), 0, false)
    }

    fn from_base(base: Arc<LightroomImportIndex>, limit: usize, authoritative: bool) -> Self {
        Self {
            base,
            photos: BTreeMap::new(),
            collections: BTreeMap::new(),
            collection_owners: BTreeMap::new(),
            photo_owners: BTreeMap::new(),
            mirror_photos: BTreeMap::new(),
            mirror_charge: 0,
            charged: 0,
            limit,
            authoritative,
        }
    }

    pub fn photo(&self, key: &str) -> Option<u64> {
        get(&self.base.photos, &self.photos, key).copied()
    }
    pub fn collection(&self, key: &str) -> Option<u64> {
        get(&self.base.collections, &self.collections, key).copied()
    }
    pub fn collection_owner(&self, key: &str) -> Option<&str> {
        get(&self.base.collection_owners, &self.collection_owners, key).map(String::as_str)
    }
    pub fn photo_owner(&self, key: &str) -> Option<&str> {
        get(&self.base.photo_owners, &self.photo_owners, key).map(String::as_str)
    }
    pub fn set_photo_owner(&mut self, key: String, owner: String) -> Result<()> {
        if !self.authoritative {
            return Ok(());
        }
        stage(&self.base.photo_owners, &mut self.photo_owners, &mut self.charged, key, owner, self.limit)
    }
    /// A raw old-format image key is confined to the current diagnostic mirror.
    /// Never use it as a map lookup, and do not let it collide with scoped keys.
    pub fn set_mirror_photo(&mut self, key: String, id: u64) -> Result<()> {
        if !self.authoritative {
            return Ok(());
        }
        stage(&BTreeMap::new(), &mut self.mirror_photos, &mut self.mirror_charge, key, id, MAX_DELTA_PAYLOAD)
    }
    pub fn set_photo(&mut self, key: String, id: u64) -> Result<()> {
        if self.authoritative { stage(&self.base.photos, &mut self.photos, &mut self.charged, key, id, self.limit) } else { Ok(()) }
    }
    pub fn set_collection(&mut self, key: String, id: u64) -> Result<()> {
        if !self.authoritative {
            return Err(bad("transient import cannot stage collections"));
        }
        stage(&self.base.collections, &mut self.collections, &mut self.charged, key, id, self.limit)
    }
    pub fn set_collection_owner(&mut self, key: String, owner: String) -> Result<()> {
        if !self.authoritative {
            return Err(bad("transient import cannot stage collection owners"));
        }
        stage(&self.base.collection_owners, &mut self.collection_owners, &mut self.charged, key, owner, self.limit)
    }

    pub fn finish(self, want_mirror: bool) -> Result<LightroomFinished> {
        if !self.authoritative {
            return Ok(LightroomFinished { delta: None, mirror: None });
        }
        let delta = LightroomDelta {
            photos: materialize(&self.base.photos, self.photos),
            collections: materialize(&self.base.collections, self.collections),
            collection_owners: materialize(&self.base.collection_owners, self.collection_owners),
            photo_owners: materialize(&self.base.photo_owners, self.photo_owners),
        };
        // Cloning strings from the baseline can change their capacity; count actual terminal payload.
        if delta.charged_bytes()? > self.limit {
            return Err(bad("retained identity history budget exceeded"));
        }
        delta.validate(&self.base, false)?;
        let merged = MergedIndex::new(&self.base, &delta, false);
        merged.validate_owned_payload()?;
        // Validate the full authoritative map even when no compatibility mirror is wanted.
        encode(&merged, false)?;
        #[derive(Serialize)]
        struct Mirror<'a> {
            photos: &'a BTreeMap<String, u64>,
            collections: MergedMap<'a, u64>,
            collection_owners: MergedMap<'a, String>,
        }
        // Keep old raw photo keys only as current-source diagnostic information. An older
        // finalizer can overwrite this mirror, but no importer ever reads it as authority.
        let mirror = if want_mirror {
            encode(
                &Mirror {
                    photos: &self.mirror_photos,
                    collections: MergedMap { base: &self.base.collections, changes: &delta.collections, reverse: false },
                    collection_owners: MergedMap { base: &self.base.collection_owners, changes: &delta.collection_owners, reverse: false },
                },
                true,
            )?
        } else {
            None
        };
        // self drops the immutable base Arc here, before the owner applies the operation.
        Ok(LightroomFinished { delta: (!delta.is_empty()).then(|| Arc::new(delta)), mirror })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_delta_inverse_only_changes_own_entries_and_cannot_revive_retired_authority() -> Result<()> {
        let mut owner = LightroomIdentity::ready_empty();
        let mut first = LightroomStage::new(&owner, 0)?;
        first.set_photo("a".into(), 1)?;
        first.set_collection("a".into(), 2)?;
        let first = first.finish(true)?;
        let a = first.delta.ok_or_else(|| bad("missing first delta"))?;
        assert!(owner.apply_delta(&a, false)?);
        let mut second = LightroomStage::new(&owner, a.charged_bytes()?)?;
        second.set_photo("b".into(), 3)?;
        second.set_collection_owner("b".into(), "different source".into())?;
        let b = second.finish(false)?.delta.ok_or_else(|| bad("missing second delta"))?;
        assert!(owner.apply_delta(&b, false)?);
        let stale = owner.clone();
        assert!(owner.apply_delta(&a, false).is_err());
        assert_eq!(owner, stale);
        assert!(owner.apply_delta(&b, true)?);
        let mut check = LightroomStage::new(&owner, 0)?;
        assert_eq!(check.photo("a"), Some(1));
        assert_eq!(check.photo("b"), None);
        check.set_photo("a".into(), 1)?;
        assert!(check.finish(false)?.delta.is_none());
        owner = LightroomIdentity::Unavailable;
        assert!(!owner.apply_delta(&a, true)?);
        assert!(!owner.apply_delta(&b, false)?);
        assert_eq!(owner, LightroomIdentity::Unavailable);
        Ok(())
    }

    #[test]
    fn stage_charges_before_inserting_and_undo_does_not_clone_the_payload() -> Result<()> {
        let mut owner = LightroomIdentity::ready_empty();
        let base = match &owner {
            LightroomIdentity::Ready(base) => Arc::clone(base),
            _ => return Err(bad("test baseline")),
        };
        let mut limited = LightroomStage::from_base(base, ENTRY_OVERHEAD + 4, true);
        limited.set_photo("a".into(), 1)?;
        assert!(limited.set_photo("bbbb".into(), 2).is_err());
        assert_eq!(limited.photo("bbbb"), None);
        let a = limited.finish(false)?.delta.ok_or_else(|| bad("missing delta"))?;
        let same = Arc::clone(&a);
        assert!(Arc::ptr_eq(&a, &same));
        assert!(owner.apply_delta(&a, false)?);
        let bound = a.charged_bytes()?;
        for _ in 0..20 {
            assert!(owner.apply_delta(&a, true)?);
            assert!(owner.apply_delta(&a, false)?);
            assert_eq!(a.charged_bytes()?, bound);
        }
        Ok(())
    }

    #[test]
    fn scoped_keys_owner_alias_and_raw_current_mirror_are_separate() -> Result<()> {
        let mut owner = LightroomIdentity::ready_empty();
        let mut a = LightroomStage::new(&owner, 0)?;
        a.set_photo("stable-source-a-copy".into(), 1)?;
        a.set_photo_owner("shared-path".into(), "source-a".into())?;
        a.set_mirror_photo("same-uuid".into(), 1)?;
        let a = a.finish(true)?;
        let mirror: serde_json::Value =
            serde_json::from_slice(a.mirror.as_ref().ok_or_else(|| bad("missing mirror"))?).map_err(|e| bad(&e.to_string()))?;
        assert_eq!(mirror["photos"]["same-uuid"], 1);
        assert!(mirror["photos"]["stable-source-a-copy"].is_null());
        let a = a.delta.ok_or_else(|| bad("missing delta"))?;
        assert!(owner.apply_delta(&a, false)?);
        let mut b = LightroomStage::new(&owner, a.charged_bytes()?)?;
        assert_eq!(b.photo_owner("shared-path"), Some("source-a"));
        assert_eq!(b.photo("same-uuid"), None);
        b.set_photo("stable-source-b-copy".into(), 2)?;
        b.set_photo_owner("shared-path".into(), "source-b".into())?;
        b.set_mirror_photo("same-uuid".into(), 2)?;
        let b = b.finish(false)?.delta.ok_or_else(|| bad("missing delta"))?;
        assert!(owner.apply_delta(&b, false)?);
        let now = LightroomStage::new(&owner, 0)?;
        assert_eq!(now.photo("stable-source-a-copy"), Some(1));
        assert_eq!(now.photo("stable-source-b-copy"), Some(2));
        assert_eq!(now.photo_owner("shared-path"), Some("source-b"));
        drop(now);
        assert!(owner.apply_delta(&b, true)?);
        let now = LightroomStage::new(&owner, 0)?;
        assert_eq!(now.photo("stable-source-a-copy"), Some(1));
        assert_eq!(now.photo("stable-source-b-copy"), None);
        assert_eq!(now.photo_owner("shared-path"), Some("source-a"));
        Ok(())
    }

    #[test]
    fn duplicate_keys_or_stale_second_key_are_all_or_nothing() -> Result<()> {
        let mut owner = LightroomIdentity::ready_empty();
        let bad_delta = Arc::new(LightroomDelta {
            photos: vec![Change { key: "a".into(), before: None, after: Some(1) }, Change { key: "a".into(), before: None, after: Some(2) }],
            ..Default::default()
        });
        let unchanged = owner.clone();
        assert!(owner.apply_delta(&bad_delta, false).is_err());
        assert_eq!(owner, unchanged);
        let stale_delta = Arc::new(LightroomDelta {
            photos: vec![Change { key: "a".into(), before: None, after: Some(1) }, Change { key: "b".into(), before: Some(2), after: Some(3) }],
            ..Default::default()
        });
        assert!(owner.apply_delta(&stale_delta, false).is_err());
        assert_eq!(owner, unchanged);
        Ok(())
    }
}
