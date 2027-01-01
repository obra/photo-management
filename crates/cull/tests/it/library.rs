//! Made-up libraries for the laws to be checked on.

use std::collections::BTreeMap;
use std::fmt;

use lightcraft_cull::Key;
use lightcraft_cull::stops::{Hint, Rules, Shot, Stops, split};
use proptest::prelude::{BoxedStrategy, Just, Strategy, any, prop, prop_oneof};

/// Photos and what they look like: the same number, the same picture.
#[derive(Clone, Default)]
pub struct Library {
    pub shots: BTreeMap<Key, Shot>,
    pub looks: BTreeMap<Key, u8>,
}

impl fmt::Debug for Library {
    /// One line for each photo, so that a failing library can be read.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.shots.iter().try_for_each(|(key, shot)| writeln!(f, "    {} looks {:?}", line(shot), self.looks.get(key)))
    }
}

fn line(shot: &Shot) -> String {
    let Shot { key, at_ms, clock_untrusted, recorded_offset_seconds, body, folder, number, bias_thirds, hint, hand } = shot;
    format!(
        "#{key} at {at_ms:?} untrusted {clock_untrusted} offset {recorded_offset_seconds:?} body {body} folder {folder} number {number:?} bias {bias_thirds:?} {hint:?} hand {hand:?}"
    )
}

impl Library {
    pub fn alike(&self, a: Key, b: Key) -> Option<bool> {
        Some(self.looks.get(&a)? == self.looks.get(&b)?)
    }

    pub fn split(&self, rules: &Rules) -> Stops {
        let shots: Vec<Shot> = self.shots.values().copied().collect();
        split(&shots, rules, &|a, b| self.alike(a, b))
    }

    pub fn apply(&mut self, edit: &Edit) -> Key {
        match *edit {
            Edit::Put(shot, look) => {
                self.shots.insert(shot.key, shot);
                match look {
                    Some(look) => self.looks.insert(shot.key, look),
                    None => self.looks.remove(&shot.key),
                };
                shot.key
            }
            Edit::Remove(key) => {
                self.shots.remove(&key);
                self.looks.remove(&key);
                key
            }
        }
    }
}

#[derive(Clone)]
pub enum Edit {
    Put(Shot, Option<u8>),
    Remove(Key),
}

impl fmt::Debug for Edit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Edit::Put(shot, look) => write!(f, "put {} looks {look:?}", line(shot)),
            Edit::Remove(key) => write!(f, "remove #{key}"),
        }
    }
}

/// Rules small enough that every limit is met.
pub fn small_rules() -> Rules {
    Rules { max_frames: 6, max_span_ms: 60_000, max_at_once: 4, ..Rules::default() }
}

/// A time made of a stretch of the library and a small step in it, so that photos meet and stretches stay apart.
fn time() -> BoxedStrategy<Option<i64>> {
    const MINUTE: i64 = 60_000;
    let step = prop_oneof![
        4 => (0..12i64).prop_map(|n| n * 1_000),
        3 => (0..200i64).prop_map(|n| n * 97),
        2 => (0..12i64).prop_map(|n| n * 9_000),
        1 => (0..20i64).prop_map(|n| n * MINUTE),
    ];
    let far = prop_oneof![5 => (0..6i64).prop_map(|n| n * 47 * MINUTE), 1 => Just(1_439 * MINUTE + 55_000)];
    prop_oneof![9 => (far, step).prop_map(|(far, step)| Some(far + step)), 1 => Just(None)].boxed()
}

fn shot(keys: u64) -> impl Strategy<Value = Shot> {
    let number = prop_oneof![3 => (0..30u32).prop_map(|n| Some(9_985 + n)), 3 => (0..40u32).prop_map(Some), 1 => Just(None)];
    let bias = prop_oneof![6 => Just(None), 2 => Just(Some(0)), 1 => Just(Some(-6)), 1 => Just(Some(6))];
    let hint = prop_oneof![16 => Just(Hint::None), 1 => Just(Hint::Break), 1 => Just(Hint::Join)];
    let hand = prop_oneof![14 => Just(None), 1 => (0..3u32).prop_map(Some)];
    let offset = prop_oneof![8 => Just(None), 1 => Just(Some(0)), 1 => Just(Some(-7 * 3600)), 1 => Just(Some(-8 * 3600))];
    (0..keys, time(), 0..2u32, 0..2u32, number, bias, hint, hand, prop_oneof![8 => Just(false), 1 => Just(true)], offset).prop_map(
        |(key, at_ms, body, folder, number, bias_thirds, hint, hand, clock_untrusted, offset)| Shot {
            key,
            at_ms,
            clock_untrusted: clock_untrusted && at_ms.is_some(),
            recorded_offset_seconds: if clock_untrusted || at_ms.is_none() { None } else { offset },
            body,
            folder,
            number: number.map(|n| if n > 9_999 { n - 10_000 } else { n }),
            bias_thirds,
            hint,
            hand,
        },
    )
}

fn look() -> impl Strategy<Value = Option<u8>> {
    prop_oneof![2 => Just(None), 3 => (0..4u8).prop_map(Some)]
}

pub fn edits(keys: u64, count: std::ops::Range<usize>) -> impl Strategy<Value = Vec<Edit>> {
    let edit = prop_oneof![4 => (shot(keys), look()).prop_map(|(shot, look)| Edit::Put(shot, look)), 1 => (0..keys).prop_map(Edit::Remove)];
    prop::collection::vec(edit, count)
}

pub fn library(size: usize) -> impl Strategy<Value = Library> {
    prop::collection::vec((shot(u64::MAX), look()), 0..size).prop_map(|photos| {
        let mut library = Library::default();
        for (i, (shot, look)) in photos.into_iter().enumerate() {
            library.apply(&Edit::Put(Shot { key: i as u64, ..shot }, look));
        }
        library
    })
}

/// A choice for each photo, made from its id so that it does not depend on the order of anything.
pub fn choice() -> impl Strategy<Value = Choice> {
    any::<u64>().prop_map(Choice)
}

#[derive(Clone, Copy, Debug)]
pub struct Choice(u64);

impl Choice {
    pub fn of(&self, key: Key, among: u64) -> u64 {
        (key ^ self.0).wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(23).wrapping_mul(0xD6E8_FEB8_6659_FD93) % among
    }
}
