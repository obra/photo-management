//! Ordered photo store with bounded copy-on-write blocks. Queries, background
//! inventory and saves hold immutable catalog clones; a foreground edit should
//! copy only a single range of IDs rather than every Arc<Photo> in the library.
//! The serialized representation remains exactly the original flat sorted map.

use crate::{Photo, PhotoId};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de, ser::SerializeMap};
use std::{
    collections::BTreeMap,
    ops::{Bound, RangeBounds},
    sync::Arc,
};

// Align in-memory blocks with existing on-disk segment boundaries. No assumption
// of consecutive IDs: an empty range occupies no memory, and each block holds
// at most SPAN entries.
const SPAN: u64 = crate::segments::SPAN;
type Block = BTreeMap<PhotoId, Arc<Photo>>;

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PhotoMap {
    blocks: Arc<BTreeMap<u64, Arc<Block>>>,
    len: usize,
}

fn block(id: PhotoId) -> u64 {
    id.0 / SPAN
}

impl PhotoMap {
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn get(&self, id: &PhotoId) -> Option<&Arc<Photo>> {
        self.blocks.get(&block(*id))?.get(id)
    }

    pub fn contains_key(&self, id: &PhotoId) -> bool {
        self.get(id).is_some()
    }

    pub fn get_mut(&mut self, id: &PhotoId) -> Option<&mut Arc<Photo>> {
        if !self.contains_key(id) {
            return None;
        }
        Arc::make_mut(Arc::make_mut(&mut self.blocks).get_mut(&block(*id))?).get_mut(id)
    }

    pub fn insert(&mut self, id: PhotoId, photo: Arc<Photo>) -> Option<Arc<Photo>> {
        let entries = Arc::make_mut(&mut self.blocks).entry(block(id)).or_default();
        let old = Arc::make_mut(entries).insert(id, photo);
        self.len += usize::from(old.is_none());
        old
    }

    pub fn remove(&mut self, id: &PhotoId) -> Option<Arc<Photo>> {
        if !self.contains_key(id) {
            return None;
        }
        let blocks = Arc::make_mut(&mut self.blocks);
        let entries = Arc::make_mut(blocks.get_mut(&block(*id))?);
        let old = entries.remove(id)?;
        if entries.is_empty() {
            blocks.remove(&block(*id));
        }
        self.len -= 1;
        Some(old)
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = (&PhotoId, &Arc<Photo>)> {
        self.blocks.values().flat_map(|b| b.iter())
    }

    pub fn keys(&self) -> impl DoubleEndedIterator<Item = &PhotoId> {
        self.iter().map(|(id, _)| id)
    }

    pub fn values(&self) -> impl DoubleEndedIterator<Item = &Arc<Photo>> {
        self.iter().map(|(_, p)| p)
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = (&PhotoId, &mut Arc<Photo>)> {
        Arc::make_mut(&mut self.blocks).values_mut().flat_map(|b| Arc::make_mut(b).iter_mut())
    }

    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut Arc<Photo>> {
        self.iter_mut().map(|(_, p)| p)
    }

    pub fn first_key_value(&self) -> Option<(&PhotoId, &Arc<Photo>)> {
        self.blocks.first_key_value()?.1.first_key_value()
    }

    pub fn last_key_value(&self) -> Option<(&PhotoId, &Arc<Photo>)> {
        self.blocks.last_key_value()?.1.last_key_value()
    }

    /// Seek directly to the first/last occupied block, then to its exact ID
    /// bounds. Reverse walking is equally efficient and never visits missing IDs.
    pub fn range(&self, range: impl RangeBounds<PhotoId>) -> impl DoubleEndedIterator<Item = (&PhotoId, &Arc<Photo>)> {
        let first = range.start_bound().cloned();
        let last = range.end_bound().cloned();
        let block_bound = |bound| match bound {
            Bound::Included(id) | Bound::Excluded(id) => Bound::Included(block(id)),
            Bound::Unbounded => Bound::Unbounded,
        };
        self.blocks.range((block_bound(first), block_bound(last))).flat_map(move |(_, b)| b.range((first, last)))
    }
}

impl FromIterator<(PhotoId, Arc<Photo>)> for PhotoMap {
    fn from_iter<T: IntoIterator<Item = (PhotoId, Arc<Photo>)>>(iter: T) -> Self {
        let mut map = Self::default();
        for (id, p) in iter {
            map.insert(id, p);
        }
        map
    }
}

impl Serialize for PhotoMap {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.len))?;
        for (id, p) in self.iter() {
            map.serialize_entry(id, p)?;
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for PhotoMap {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Read;
        impl<'de> de::Visitor<'de> for Read {
            type Value = PhotoMap;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a map of photo IDs to photos")
            }

            fn visit_map<A: de::MapAccess<'de>>(self, mut access: A) -> Result<PhotoMap, A::Error> {
                let mut map = PhotoMap::default();
                while let Some((id, p)) = access.next_entry()? {
                    map.insert(id, p);
                }
                Ok(map)
            }
        }
        deserializer.deserialize_map(Read)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Source;
    use std::ops::Bound::{Excluded, Included, Unbounded};

    fn photo(id: PhotoId) -> Arc<Photo> {
        Arc::new(Photo::new(id, Source::Demo { scene: 1 }, "fixture.jpg", "JPEG", 4, 3, "2026-01-01"))
    }

    #[test]
    fn sparse_blocks_preserve_flat_map_order_and_exact_range_bounds() {
        let ids = [0, 1, SPAN - 1, SPAN, SPAN + 1, 7 * SPAN, u64::MAX].map(PhotoId);
        let old: Block = ids.into_iter().rev().map(|id| (id, photo(id))).collect();
        let mut map: PhotoMap = old.iter().map(|(id, p)| (*id, p.clone())).collect();
        assert_eq!(map.len(), old.len());
        assert_eq!(map.first_key_value(), old.first_key_value());
        assert_eq!(map.last_key_value(), old.last_key_value());
        assert_eq!(map.iter().collect::<Vec<_>>(), old.iter().collect::<Vec<_>>());
        let bounds = [
            (Unbounded, Unbounded),
            (Included(PhotoId(SPAN)), Included(PhotoId(SPAN))),
            (Excluded(PhotoId(SPAN - 1)), Excluded(PhotoId(SPAN + 1))),
            (Excluded(PhotoId(2 * SPAN)), Included(PhotoId(7 * SPAN))),
            (Excluded(PhotoId(u64::MAX)), Unbounded),
            (Unbounded, Excluded(PhotoId(0))),
        ];
        for bound in bounds {
            assert_eq!(map.range(bound).collect::<Vec<_>>(), old.range(bound).collect::<Vec<_>>());
            assert_eq!(map.range(bound).rev().collect::<Vec<_>>(), old.range(bound).rev().collect::<Vec<_>>());
        }
        let serialized = serde_json::to_string(&map).unwrap();
        assert_eq!(serialized, serde_json::to_string(&old).unwrap(), "same flat map format, not a block directory");
        let loaded: PhotoMap = serde_json::from_str(&serialized).unwrap();
        assert_eq!(map, loaded);
        let snap = map.clone();
        let boundary = PhotoId(SPAN);
        assert_eq!(map.remove(&boundary).unwrap().id, boundary);
        assert!(map.get(&boundary).is_none());
        assert!(snap.get(&boundary).is_some());
        assert!(map.remove(&PhotoId(u64::MAX)).is_some());
        assert_eq!(map.last_key_value().unwrap().0, &PhotoId(7 * SPAN));
        assert!(map.remove(&boundary).is_none());
        assert!(map.insert(boundary, photo(boundary)).is_none());
        assert!(map.insert(boundary, photo(boundary)).is_some());
        assert_eq!(map.len(), snap.len() - 1);
        assert!(map.insert(PhotoId(u64::MAX), photo(PhotoId(u64::MAX))).is_none());
        assert_eq!(map, snap);
    }
}
