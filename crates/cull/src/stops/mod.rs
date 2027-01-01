//! Stops: the one partition of a library into the things a walk stops at (docs/design.md, *Stops*).
//!
//! [`split`] makes it from plain facts, [`Stops::replace`] keeps it right when a few photos change, and [`restrict`] is
//! the same partition seen through a search. The grid, the run, the board and every count read this one partition.

mod index;
mod patch;
mod split;

use std::ops::Range;

use serde::{Deserialize, Serialize};

use crate::Key;
use index::Index;
pub use patch::Patch;
pub use split::split;

/// The plain facts of one photo that decide which stop it belongs to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Shot {
    pub key: Key,
    /// When it was taken, in milliseconds on the camera's own clock. `None` when the file does not say.
    pub at_ms: Option<i64>,
    /// The stated time places this shot in the walk, but is not capture-clock evidence.
    pub clock_untrusted: bool,
    /// Explicit validated offset of a recorded capture clock, in seconds.
    /// Unknown is not evidence that two clocks disagree.
    pub recorded_offset_seconds: Option<i32>,
    /// Which camera: one number for each serial, or make and model where there is no serial.
    pub body: u32,
    pub folder: u32,
    /// The counter in the file's name (`IMG_0412` is 412). Orders photos the clock cannot tell apart.
    pub number: Option<u32>,
    /// Exposure compensation in thirds of a stop, when the file says.
    pub bias_thirds: Option<i8>,
    pub hint: Hint,
    /// The hand-made stack it is in. The numbers only have to differ between stacks.
    pub hand: Option<u32>,
}

/// The person's word on where a stack begins.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Hint {
    #[default]
    None,
    /// A stop starts here, whatever the clock says.
    Break,
    /// It belongs with the one before: the photo before it from the same camera and folder when that is within reach of a
    /// stack at all, in a hand-made stack or not, else the stop just before it in the walk.
    Join,
}

/// When photos belong together.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Rules {
    /// The same camera pressed again within this long is the same stack.
    pub gap_ms: i64,
    /// A stack with a pace of its own may pause for up to four times that pace, but never longer than this.
    pub max_gap_ms: i64,
    /// A stack longer than this many photos, or than `max_span_ms`, is cut at its longest pause.
    pub max_frames: usize,
    pub max_span_ms: i64,
    /// The same picture taken again sooner than this is another try at it.
    pub reshoot_ms: i64,
    /// More photos than this from one camera at the very same time have a date that somebody typed, as scans do: no camera
    /// takes so many in a second. Their time then says nothing about what belongs together.
    pub max_at_once: usize,
}

impl Default for Rules {
    fn default() -> Self {
        Rules { gap_ms: 2_000, max_gap_ms: 10_000, max_frames: 400, max_span_ms: 300_000, reshoot_ms: 300_000, max_at_once: 120 }
    }
}

/// Why photos are one stop. Where several things hold a stack together, the least certain of them is named.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Why {
    #[default]
    Single,
    Burst,
    /// The same picture at different exposures, in even steps: one bracket, or one after another. A stack in which the
    /// exposure was changed in any other way is a burst.
    Bracket,
    /// Taken again within minutes, and it looks the same.
    LookAlike,
    /// The person said so.
    ByHand,
}

/// Where a stop is in the walk.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum When {
    /// Its first photo was taken then (milliseconds, the camera's own clock).
    At(i64),
    /// No capture time: after everything that has one, folder by folder.
    Undated { folder: u32 },
}

/// Moments from here on are folders of photos without a capture time, in the order of their numbers.
const UNDATED: i64 = i64::MAX - u32::MAX as i64;

/// A photo's place in time as one number that sorts like the walk does.
fn moment(shot: &Shot) -> i64 {
    match shot.at_ms {
        Some(at) => at.clamp(-UNDATED, UNDATED - 1),
        None => UNDATED + i64::from(shot.folder),
    }
}

fn dated(moment: i64) -> bool {
    moment < UNDATED
}

/// Something about a few of the stops: the stop, and the thing.
type Notes<T> = Vec<(u32, T)>;

/// The stops, in the order of the walk. Frames of a stop are in capture order.
///
/// Flat, so that a million photos cost about 25 MB, the way from a photo to its stop included.
#[derive(Clone, Debug, Default)]
pub struct Stops {
    /// The photos of stop `i` are `frames[starts[i]..starts[i + 1]]`.
    frames: Vec<Key>,
    /// One more than there are stops, or nothing at all.
    starts: Vec<u32>,
    why: Vec<Why>,
    moments: Vec<i64>,
    index: Index,
    /// How many stacks come before stop `RANK * i`.
    ranks: Vec<u32>,
    stacks: usize,
    in_stacks: usize,
    /// What [`restrict`] left out of a stop that kept something, by stop.
    left_out: Notes<Key>,
    /// Stops with photos far from their first one, which only the person's hand can make, and the moment of the last.
    /// This and `hands` are what [`Stops::replace`] has to know beyond what is near a change.
    wide: Notes<i64>,
    /// Hand-made stacks, by the number the caller gave them.
    hands: Notes<u32>,
    rules: Rules,
}

/// A frozen run's partition. The index and tallies are derived and never serialized.
/// File contents are validated before they can be used as a partition.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrozenStops {
    frames: Vec<Key>,
    starts: Vec<u32>,
    why: Vec<Why>,
    moments: Vec<i64>,
    left_out: Notes<Key>,
    rules: Rules,
}

impl FrozenStops {
    pub fn keys(&self) -> &[Key] {
        &self.frames
    }

    pub fn into_stops(self) -> Option<Stops> {
        let empty = self.frames.is_empty() && self.starts.is_empty() && self.why.is_empty() && self.moments.is_empty() && self.left_out.is_empty();
        if empty {
            return Some(Stops::default());
        }
        let valid = self.starts.first() == Some(&0)
            && self.starts.last().copied().map(|n| n as usize) == Some(self.frames.len())
            && self.starts.len() == self.why.len().checked_add(1)?
            && self.why.len() == self.moments.len()
            && self.starts.windows(2).all(|ends| ends[0] < ends[1])
            && self.left_out.iter().all(|(stop, _)| (*stop as usize) < self.why.len())
            && self.left_out.windows(2).all(|notes| notes[0].0 <= notes[1].0);
        if !valid {
            return None;
        }
        let (stops, duplicate) = Stops::assemble(
            Parts { frames: self.frames, starts: self.starts, why: self.why, moments: self.moments, left_out: self.left_out, ..Parts::default() },
            self.rules,
        );
        if duplicate || stops.left_out.iter().any(|(_, key)| stops.position(*key).is_some()) { None } else { Some(stops) }
    }
}

const RANK: usize = 1024;

/// What a partition is made of, before the ways into it are.
#[derive(Default)]
struct Parts {
    frames: Vec<Key>,
    starts: Vec<u32>,
    why: Vec<Why>,
    moments: Vec<i64>,
    left_out: Notes<Key>,
    wide: Notes<i64>,
    hands: Notes<u32>,
}

impl Parts {
    fn with_room(stops: usize, photos: usize) -> Parts {
        let mut starts = Vec::with_capacity(stops + 1);
        starts.push(0);
        Parts { frames: Vec::with_capacity(photos), starts, why: Vec::with_capacity(stops), moments: Vec::with_capacity(stops), ..Parts::default() }
    }

    fn len(&self) -> usize {
        self.why.len()
    }

    /// Ends the stop that the frames since the last end make.
    fn end_stop(&mut self, why: Why, moment: i64) {
        let from = self.starts.last().copied().unwrap_or(0) as usize;
        self.starts.push(self.frames.len() as u32);
        self.why.push(if self.frames.len() - from > 1 { why } else { Why::Single });
        self.moments.push(moment);
    }
}

impl Stops {
    /// Membership, order and stop kind are frozen together, not reconstructed from
    /// a later search or from a later set of look-alike measurements.
    pub fn freeze(&self) -> FrozenStops {
        FrozenStops {
            frames: self.frames.clone(),
            starts: self.starts.clone(),
            why: self.why.clone(),
            moments: self.moments.clone(),
            left_out: self.left_out.clone(),
            rules: self.rules,
        }
    }

    /// The partition, and whether some photo was in it twice.
    fn assemble(parts: Parts, rules: Rules) -> (Stops, bool) {
        let (index, twice) = Index::build(&parts.frames);
        let Parts { frames, starts, why, moments, left_out, wide, hands } = parts;
        let mut stops = Stops { frames, starts, why, moments, index, left_out, wide, hands, rules, ..Stops::default() };
        stops.tally();
        (stops, twice)
    }

    /// Counts the stacks again.
    fn tally(&mut self) {
        self.ranks.clear();
        (self.stacks, self.in_stacks) = (0, 0);
        for (stop, ends) in self.starts.windows(2).enumerate() {
            if stop % RANK == 0 {
                self.ranks.push(self.stacks as u32);
            }
            let frames = (ends[1] - ends[0]) as usize;
            if frames > 1 {
                self.stacks += 1;
                self.in_stacks += frames;
            }
        }
    }

    pub fn len(&self) -> usize {
        self.why.len()
    }

    pub fn is_empty(&self) -> bool {
        self.why.is_empty()
    }

    pub fn photos(&self) -> usize {
        self.frames.len()
    }

    /// How many stops hold more than one photo.
    pub fn stacks(&self) -> usize {
        self.stacks
    }

    pub fn photos_in_stacks(&self) -> usize {
        self.in_stacks
    }

    /// The rules it was made with.
    pub fn rules(&self) -> &Rules {
        &self.rules
    }

    /// Where the photos of a stop are in [`Stops::all`]; empty past the last stop.
    pub fn range(&self, stop: usize) -> Range<usize> {
        match (self.starts.get(stop), self.starts.get(stop + 1)) {
            (Some(from), Some(to)) => *from as usize..*to as usize,
            _ => self.frames.len()..self.frames.len(),
        }
    }

    /// The photos of a stop in capture order; empty past the last stop.
    pub fn frames(&self, stop: usize) -> &[Key] {
        &self.frames[self.range(stop)]
    }

    /// Every photo, in the order of the walk.
    pub fn all(&self) -> &[Key] {
        &self.frames
    }

    /// The name of a stop that lasts: its first photo. Its number changes whenever something is added before it.
    pub fn first(&self, stop: usize) -> Option<Key> {
        self.frames(stop).first().copied()
    }

    pub fn why(&self, stop: usize) -> Why {
        self.why.get(stop).copied().unwrap_or_default()
    }

    pub fn is_stack(&self, stop: usize) -> bool {
        self.range(stop).len() > 1
    }

    pub fn when(&self, stop: usize) -> Option<When> {
        let moment = *self.moments.get(stop)?;
        Some(if dated(moment) { When::At(moment) } else { When::Undated { folder: (moment - UNDATED) as u32 } })
    }

    /// The first stop at or after a moment: where a date is in the walk. Only for stops in the order of the walk.
    pub fn from_time(&self, at_ms: i64) -> usize {
        self.moments.partition_point(|moment| *moment < at_ms.min(UNDATED))
    }

    /// The stop a photo is in.
    pub fn stop_of(&self, key: Key) -> Option<usize> {
        self.position(key).map(|pos| self.stop_at(pos))
    }

    /// The stop a photo is in, and which of its frames it is.
    pub fn locate(&self, key: Key) -> Option<(usize, usize)> {
        let pos = self.position(key)?;
        let stop = self.stop_at(pos);
        Some((stop, pos - self.range(stop).start))
    }

    /// Where a photo is in [`Stops::all`].
    pub fn position(&self, key: Key) -> Option<usize> {
        self.index.get(&self.frames, key)
    }

    /// The stop that holds position `pos` of [`Stops::all`].
    pub fn stop_at(&self, pos: usize) -> usize {
        self.starts.partition_point(|start| *start as usize <= pos).saturating_sub(1).min(self.len().saturating_sub(1))
    }

    /// How many stacks there are up to and including a stop: the 12 of "stack 12 of 63".
    pub fn stacks_up_to(&self, stop: usize) -> usize {
        if self.is_empty() {
            return 0;
        }
        let stop = stop.min(self.len() - 1);
        let block = stop / RANK;
        let near = &self.starts[block * RANK..stop + 2];
        self.ranks.get(block).map_or(0, |n| *n as usize) + near.windows(2).filter(|ends| ends[1] - ends[0] > 1).count()
    }

    /// The photos of the library's stop that [`restrict`] left out of this one.
    pub fn left_out(&self, stop: usize) -> impl Iterator<Item = Key> + '_ {
        let from = self.left_out.partition_point(|(of, _)| (*of as usize) < stop);
        self.left_out[from..].iter().take_while(move |(of, _)| *of as usize == stop).map(|(_, key)| *key)
    }

    /// Exact omitted sibling count without iterating the potentially huge
    /// complement of a restricted run. The notes are sorted by stop.
    pub fn left_out_count(&self, stop: usize) -> usize {
        let from = self.left_out.partition_point(|(of, _)| (*of as usize) < stop);
        self.left_out[from..].partition_point(|(of, _)| *of as usize == stop)
    }

    /// The stops with these numbers, in the order given (a stop named twice comes once).
    pub fn select(&self, stops: &[u32]) -> Stops {
        let mut parts = Parts::with_room(stops.len(), stops.len());
        let mut taken = vec![false; self.len()];
        for stop in stops.iter().map(|stop| *stop as usize).filter(|stop| *stop < self.len()) {
            if !std::mem::replace(&mut taken[stop], true) {
                self.take(stop, &mut |_| true, &mut parts);
            }
        }
        Stops::assemble(parts, self.rules).0
    }

    /// The stops these photos are in, with everything else left out, as [`restrict`] does. Costs what the photos cost, not
    /// what the library does.
    pub fn restrict_to(&self, keys: &[Key]) -> Stops {
        let mut kept: Vec<usize> = keys.iter().filter_map(|key| self.position(*key)).collect();
        kept.sort_unstable();
        kept.dedup();
        let mut parts = Parts::with_room(kept.len(), kept.len());
        let mut kept = kept.into_iter().peekable();
        while let Some(stop) = kept.peek().map(|pos| self.stop_at(*pos)) {
            let mut here = self.range(stop);
            self.take(stop, &mut |_| here.next().is_some_and(|pos| kept.next_if_eq(&pos).is_some()), &mut parts);
        }
        Stops::assemble(parts, self.rules).0
    }

    /// Whether any photo is so, those that were left out included.
    pub(crate) fn any(&self, is: &dyn Fn(Key) -> bool) -> bool {
        self.frames.iter().any(|key| is(*key)) || self.left_out.iter().any(|(_, key)| is(*key))
    }

    /// These stops without some photos, which are gone: unlike with [`restrict`], nothing is left out.
    pub(crate) fn without(&self, gone: &dyn Fn(Key) -> bool) -> Stops {
        let mut stops = restrict(self, &|key| !gone(key));
        stops.left_out.retain(|(_, key)| !gone(*key));
        stops
    }

    /// Adds what is kept of a stop, if anything is. `keep` is asked about each photo in order.
    fn take(&self, stop: usize, keep: &mut dyn FnMut(Key) -> bool, parts: &mut Parts) {
        let (as_stop, from) = (parts.len() as u32, parts.frames.len());
        let hidden = parts.left_out.len();
        for key in self.frames(stop) {
            if keep(*key) {
                parts.frames.push(*key);
            } else {
                parts.left_out.push((as_stop, *key));
            }
        }
        if parts.frames.len() == from {
            parts.left_out.truncate(hidden);
            return;
        }
        if !self.left_out.is_empty() {
            parts.left_out.extend(self.left_out(stop).map(|key| (as_stop, key)));
        }
        parts.end_stop(self.why(stop), self.moments[stop]);
    }
}

/// The stops of a subset, keeping the library's partition: a stop with some photos left out keeps the rest together, and
/// says which were left out ([`Stops::left_out`]).
pub fn restrict(stops: &Stops, keep: &dyn Fn(Key) -> bool) -> Stops {
    let mut parts = Parts::with_room(0, 0);
    for stop in 0..stops.len() {
        stops.take(stop, &mut |key| keep(key), &mut parts);
    }
    Stops::assemble(parts, stops.rules).0
}

/// How many of the 64 bits two look-alike hashes of the same picture may differ in.
const ALIKE_BITS: u32 = 10;
/// A hash with almost no bits set, or almost all, comes from a picture without any structure (a lens cap, a white wall).
const EMPTY_BITS: u32 = 4;

/// Whether two look-alike hashes are of the same picture taken again. Unrelated pictures differ in about half of the 64
/// bits, so ten is far from chance, and enough for a person who moved or a small reframing. A picture with nothing in it
/// looks like no other.
pub fn looks_alike(a: u64, b: u64) -> bool {
    let has_structure = |hash: u64| (EMPTY_BITS..=64 - EMPTY_BITS).contains(&hash.count_ones());
    has_structure(a) && has_structure(b) && (a ^ b).count_ones() <= ALIKE_BITS
}
