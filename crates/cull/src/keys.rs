//! A set of photos that is small on disk: ids count up as photos are added, so a set is mostly a few long rows of them.

use serde::{Deserialize, Serialize};

use crate::Key;

/// A set of photos, kept as rows of ids that follow each other: `[[120, 40], [200, 1]]` is 120 to 159, and 200.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Vec<(Key, u64)>", into = "Vec<(Key, u64)>")]
pub struct Keys(Vec<(Key, u64)>);

impl Keys {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len(&self) -> usize {
        self.0.iter().fold(0u64, |sum, (_, count)| sum.saturating_add(*count)) as usize
    }

    pub fn contains(&self, key: Key) -> bool {
        let after = self.0.partition_point(|(from, _)| *from <= key);
        after > 0 && key - self.0[after - 1].0 < self.0[after - 1].1
    }

    pub fn iter(&self) -> impl Iterator<Item = Key> + '_ {
        self.0.iter().flat_map(|(from, count)| (0..*count).map(move |i| from + i))
    }
}

impl FromIterator<Key> for Keys {
    fn from_iter<T: IntoIterator<Item = Key>>(keys: T) -> Keys {
        let mut keys: Vec<Key> = keys.into_iter().collect();
        keys.sort_unstable();
        keys.dedup();
        Keys(keys.chunk_by(|a, b| a + 1 == *b).filter_map(|row| Some((*row.first()?, row.len() as u64))).collect())
    }
}

/// Whatever a file holds: rows out of order, on top of each other, empty or running past the last id.
impl From<Vec<(Key, u64)>> for Keys {
    fn from(mut rows: Vec<(Key, u64)>) -> Keys {
        rows.sort_unstable();
        let mut keys: Vec<(Key, u64)> = Vec::with_capacity(rows.len());
        for (from, count) in rows {
            let count = count.min(Key::MAX - from);
            match keys.last_mut() {
                _ if count == 0 => {}
                Some((start, long)) if from - *start <= *long => *long = (*long).max(from - *start + count),
                _ => keys.push((from, count)),
            }
        }
        Keys(keys)
    }
}

impl From<Keys> for Vec<(Key, u64)> {
    fn from(keys: Keys) -> Vec<(Key, u64)> {
        keys.0
    }
}

#[cfg(test)]
mod tests {
    use super::Keys;

    #[test]
    fn a_set_holds_what_was_put_in_and_nothing_else() {
        let keys: Keys = [9, 3, 4, 5, 9, 12, 11].into_iter().collect();
        assert_eq!(keys.iter().collect::<Vec<_>>(), [3, 4, 5, 9, 11, 12]);
        assert_eq!((0..15).filter(|key| keys.contains(*key)).collect::<Vec<_>>(), [3, 4, 5, 9, 11, 12]);
        let written = serde_json::to_string(&keys).unwrap();
        assert_eq!(serde_json::from_str::<Keys>(&written).unwrap(), keys);
    }

    #[test]
    fn a_damaged_set_is_read_for_what_it_is_worth() {
        let keys: Keys = serde_json::from_str("[[50,2],[10,5],[12,1],[14,4],[3,0],[18446744073709551615,9]]").unwrap();
        assert_eq!(keys.iter().collect::<Vec<_>>(), [10, 11, 12, 13, 14, 15, 16, 17, 50, 51]);
    }
}
