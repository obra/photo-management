//! Where each photo is: a hash table that holds only positions, four bytes a slot, because the photo at the position is
//! the key. A million photos cost 8 MB, where a map from id to position would take three times that.

use crate::Key;

const EMPTY: u32 = u32::MAX;

#[derive(Clone, Debug, Default)]
pub(super) struct Index {
    /// A power of two of slots, at most half of them taken. No slots at all while there are no photos.
    slots: Vec<u32>,
}

impl Index {
    /// The table of `frames`, and whether a photo was in it twice (only its first place is kept).
    pub(super) fn build(frames: &[Key]) -> (Index, bool) {
        let mut index = Index { slots: vec![EMPTY; if frames.is_empty() { 0 } else { (frames.len() * 2).next_power_of_two().max(8) }] };
        let mut twice = false;
        for pos in 0..frames.len() {
            twice |= !index.insert(frames, pos);
        }
        (index, twice)
    }

    /// Whether one more photo still leaves half of the table free.
    pub(super) fn has_room_for(&self, photos: usize) -> bool {
        photos * 2 <= self.slots.len()
    }

    fn mask(&self) -> usize {
        self.slots.len().wrapping_sub(1)
    }

    /// The slot a photo would like best. Ids mostly count up, which this multiplier spreads almost evenly.
    fn home(&self, key: Key) -> usize {
        let bits = self.slots.len().trailing_zeros();
        (key.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> (64 - bits.clamp(1, 32))) as usize & self.mask()
    }

    pub(super) fn get(&self, frames: &[Key], key: Key) -> Option<usize> {
        if self.slots.is_empty() {
            return None;
        }
        let mut slot = self.home(key);
        loop {
            match self.slots[slot] {
                EMPTY => return None,
                pos if frames.get(pos as usize) == Some(&key) => return Some(pos as usize),
                _ => slot = (slot + 1) & self.mask(),
            }
        }
    }

    /// Puts the photo at `pos` in; false when it is there already. There must be room ([`Index::has_room_for`]).
    pub(super) fn insert(&mut self, frames: &[Key], pos: usize) -> bool {
        let key = frames[pos];
        let mut slot = self.home(key);
        loop {
            match self.slots[slot] {
                EMPTY => {
                    self.slots[slot] = pos as u32;
                    return true;
                }
                other if frames.get(other as usize) == Some(&key) => return false,
                _ => slot = (slot + 1) & self.mask(),
            }
        }
    }

    /// Takes a photo out, and moves back the ones that had to make way for it.
    pub(super) fn remove(&mut self, frames: &[Key], key: Key) {
        let Some(pos) = self.get(frames, key) else { return };
        let mask = self.mask();
        let mut hole = self.home(key);
        while self.slots[hole] != pos as u32 {
            hole = (hole + 1) & mask;
        }
        let mut slot = hole;
        loop {
            slot = (slot + 1) & mask;
            let other = self.slots[slot];
            if other == EMPTY {
                break;
            }
            let home = frames.get(other as usize).map_or(slot, |key| self.home(*key));
            // It may fill the hole only when the hole lies between where it wants to be and where it is.
            if (slot.wrapping_sub(home) & mask) >= (slot.wrapping_sub(hole) & mask) {
                self.slots[hole] = other;
                hole = slot;
            }
        }
        self.slots[hole] = EMPTY;
    }

    /// Moves every position at or past each `from` by the shift given with it (the last one that applies counts).
    pub(super) fn renumber(&mut self, shifts: &[(u32, i64)]) {
        match shifts {
            [] => {}
            [(from, by)] => {
                let (from, by) = (*from, *by as u32);
                for slot in &mut self.slots {
                    // Branch-free, so the compiler can do many slots at a time.
                    let moves = u32::from(*slot >= from) & u32::from(*slot != EMPTY);
                    *slot = slot.wrapping_add(by.wrapping_mul(moves));
                }
            }
            _ => {
                for slot in self.slots.iter_mut().filter(|slot| **slot != EMPTY) {
                    let after = shifts.partition_point(|(from, _)| from <= slot);
                    if after > 0 {
                        *slot = slot.wrapping_add(shifts[after - 1].1 as u32);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Index;

    #[test]
    fn taking_photos_out_never_loses_the_others() {
        // Few slots and many collisions: every removal has to close its gap properly.
        let frames: Vec<u64> = (0..60).map(|i| i * 7919 % 101).collect();
        let (mut index, twice) = Index::build(&frames);
        assert!(!twice);
        for gone in 0..frames.len() {
            index.remove(&frames, frames[gone]);
            for (pos, key) in frames.iter().enumerate() {
                assert_eq!(index.get(&frames, *key), (pos > gone).then_some(pos));
            }
        }
    }

    #[test]
    fn the_same_photo_twice_is_noticed() {
        assert!(Index::build(&[4, 5, 4]).1);
        assert!(!Index::build(&[4, 5, 6]).1);
    }
}
