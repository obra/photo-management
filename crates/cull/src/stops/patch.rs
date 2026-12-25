//! Keeping the partition right when a few photos change, without making it again.
//!
//! The walk has *clean* places: between two stops so far apart in time that nothing ties a photo on one side to a photo on
//! the other. Whatever changed, only the stops between the clean places around it can come out differently, so only their
//! photos are looked at. In a library that is minutes or hours of one day.

use std::collections::HashMap;
use std::ops::Range;

use super::index::Index;
use super::split::{partition, reach};
use super::{Hint, Notes, Parts, Shot, Stops, dated, moment};
use crate::Key;

/// A stretch of stops that came out differently: at `at` (counted in the new partition) `added` stops stand where
/// `removed` were.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Patch {
    pub at: usize,
    pub removed: usize,
    pub added: usize,
}

/// Stops that have to be looked at: those of a photo that changed, or an empty range where one goes in.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Touched {
    from: usize,
    to: usize,
    /// The changed photo that goes in there.
    shot: Option<usize>,
}

impl Touched {
    /// Whether it is inside stops that are looked at anyway. What goes in at the very edge can reach over it.
    fn is_within(&self, stops: &Range<usize>) -> bool {
        match self.shot {
            Some(_) => stops.start < self.from && self.to < stops.end,
            None => stops.start <= self.from && self.to <= stops.end && self.from < self.to,
        }
    }
}

/// Stops to work out again, with the photos that belong there now.
struct Stretch {
    stops: Range<usize>,
    /// Which of the changed photos.
    shots: Vec<usize>,
}

struct Change<'a> {
    /// The changed photos, sorted.
    keys: Vec<Key>,
    /// What is known of them now.
    shots: Vec<Shot>,
    facts: &'a dyn Fn(Key) -> Option<Shot>,
}

impl Change<'_> {
    /// Whether a photo asks to be in the stop before it.
    fn joins(&self, key: Option<Key>) -> bool {
        key.and_then(|key| (self.facts)(key)).is_some_and(|shot| shot.hint == Hint::Join && shot.hand.is_none())
    }
}

impl Stops {
    /// Works out again the stretches around photos that were added, removed or edited, or whose look-alike hash arrived,
    /// and gives the ones that came out differently, in order. No patches means the partition is what it was.
    ///
    /// The result is what [`split`](super::split) would make of the whole library by the same rules. `facts` knows every
    /// photo of the library as it is now, `None` for one that has gone. Folders and cameras must keep the numbers they had.
    /// Only for the library's own partition, not for a [`restrict`](super::restrict)ed or selected one.
    pub fn replace(&mut self, changed: &[Key], facts: &dyn Fn(Key) -> Option<Shot>, alike: &dyn Fn(Key, Key) -> Option<bool>) -> Vec<Patch> {
        let mut keys = changed.to_vec();
        keys.sort_unstable();
        keys.dedup();
        let shots = keys.iter().filter_map(|key| facts(*key).map(|shot| Shot { key: *key, ..shot })).collect();
        let change = Change { keys, shots, facts };
        let mut touched = self.touched(&change);
        loop {
            let stretches = self.stretches(&mut touched, &change);
            let known = touched.len();
            let mut parts = Vec::with_capacity(stretches.len());
            for stretch in &stretches {
                let (part, asks_for_more) = partition(&self.shots_in(stretch, &change), &self.rules, alike);
                let stops = &stretch.stops;
                if asks_for_more && stops.start > 0 {
                    touched.push(Touched { from: stops.start - 1, to: stops.start, shot: None });
                }
                // A hand-made stack that lost its first photo can belong much later in the walk, near other stops.
                let last = part.moments.last().map_or(0, |last| self.moments.partition_point(|other| other <= last || !self.far(*last, *other)));
                if last > stops.end {
                    touched.push(Touched { from: stops.start, to: last, shot: None });
                }
                parts.push(part);
            }
            if touched.len() == known {
                return self.splice(&stretches, parts);
            }
        }
    }

    /// Each stop that held a changed photo, and each place where one belongs now.
    fn touched(&self, change: &Change) -> Vec<Touched> {
        let mut touched: Vec<Touched> =
            change.keys.iter().filter_map(|key| self.stop_of(*key)).map(|stop| Touched { from: stop, to: stop + 1, shot: None }).collect();
        let place = |shot: &Shot| self.moments.partition_point(|other| *other <= moment(shot));
        // The photos of a hand-made stack are one stop however far apart they are, so everything between them is touched.
        let mut hands: HashMap<u32, Range<usize>> = HashMap::new();
        for shot in &change.shots {
            if let Some(hand) = shot.hand {
                let place = place(shot);
                let all = hands.entry(hand).or_insert(place..place);
                *all = all.start.min(place)..all.end.max(place);
            }
        }
        if !hands.is_empty() {
            for (stop, hand) in &self.hands {
                if let Some(all) = hands.get_mut(hand) {
                    *all = all.start.min(*stop as usize)..all.end.max(*stop as usize + 1);
                }
            }
        }
        touched.extend(change.shots.iter().enumerate().map(|(i, shot)| {
            let place = shot.hand.and_then(|hand| hands.get(&hand).cloned()).unwrap_or_else(|| place(shot)..place(shot));
            Touched { from: place.start, to: place.end, shot: Some(i) }
        }));
        touched
    }

    /// Grows each touched place to the nearest clean ones, and puts together what then meets: there is always a stop between
    /// two stretches.
    fn stretches(&self, touched: &mut [Touched], change: &Change) -> Vec<Stretch> {
        touched.sort_unstable();
        let mut stretches: Vec<Stretch> = Vec::new();
        for touch in touched {
            if let Some(last) = stretches.last_mut()
                && touch.is_within(&last.stops)
            {
                last.shots.extend(touch.shot);
                continue;
            }
            let (mut from, mut to) = (touch.from, touch.to);
            if let Some(shot) = touch.shot.map(|shot| change.shots[shot]) {
                let here = moment(&shot);
                if from > 0 && !self.apart(from - 1, here, shot.hint == Hint::Join) {
                    from -= 1;
                }
                if to < self.len() && (change.joins(self.first(to)) || !self.far(here, self.moments[to])) {
                    to += 1;
                }
            }
            while !self.clean(from, change) {
                from -= 1;
            }
            while !self.clean(to, change) {
                to += 1;
            }
            let mut stretch = Stretch { stops: from..to, shots: touch.shot.into_iter().collect() };
            // It can reach back over several. None may be left touching another, or `replace` would never be done.
            while let Some(before) = stretches.pop_if(|before| stretch.stops.start <= before.stops.end) {
                stretch.stops = before.stops.start.min(stretch.stops.start)..before.stops.end.max(stretch.stops.end);
                stretch.shots.extend(before.shots);
            }
            stretches.push(stretch);
        }
        stretches
    }

    /// Whether nothing can tie the stops before `place` to those from it on.
    fn clean(&self, place: usize, change: &Change) -> bool {
        place == 0 || place >= self.len() || self.apart(place - 1, self.moments[place], change.joins(self.first(place)))
    }

    /// Whether nothing ties a photo at `here`, and what comes after it, to the stops up to `before`.
    fn apart(&self, before: usize, here: i64, joins: bool) -> bool {
        let near = |until: i64| until >= if dated(here) { here.saturating_sub(reach(&self.rules)) } else { here };
        !joins && self.far(self.moments[before], here) && !self.wide.iter().any(|(stop, until)| *stop as usize <= before && near(*until))
    }

    /// Whether a stop that begins at `a` is over, and out of reach, at `b`.
    fn far(&self, a: i64, b: i64) -> bool {
        match (dated(a), dated(b)) {
            (true, true) => b.saturating_sub(a) > reach(&self.rules).saturating_add(self.rules.max_span_ms.max(0)),
            (false, false) => a != b,
            _ => true,
        }
    }

    fn shots_in(&self, stretch: &Stretch, change: &Change) -> Vec<Shot> {
        let from = self.range(stretch.stops.start).start;
        let to = if stretch.stops.is_empty() { from } else { self.range(stretch.stops.end - 1).end };
        let stayed = self.frames[from..to].iter().filter(|key| change.keys.binary_search(key).is_err());
        let mut shots: Vec<Shot> = stayed.filter_map(|key| (change.facts)(*key).map(|shot| Shot { key: *key, ..shot })).collect();
        shots.extend(stretch.shots.iter().map(|shot| change.shots[*shot]));
        shots
    }

    /// Puts what came out of each stretch in the place of what was there.
    fn splice(&mut self, stretches: &[Stretch], parts: Vec<Parts>) -> Vec<Patch> {
        self.wide = renewed(&self.wide, stretches, &parts, |part| &part.wide);
        self.hands = renewed(&self.hands, stretches, &parts, |part| &part.hands);
        let mut patches = Vec::new();
        let mut moved = Moved::default();
        let mut new = Parts::with_room(self.len() + parts.iter().map(Parts::len).sum::<usize>(), self.photos() + parts.len() * 16);
        let mut done = 0;
        for (stretch, part) in stretches.iter().zip(parts) {
            if self.same(&stretch.stops, &part) {
                continue;
            }
            self.copy(done..stretch.stops.start, &mut new);
            done = stretch.stops.end;
            patches.push(Patch { at: new.len(), removed: stretch.stops.len(), added: part.len() });
            let old = self.starts_of(&stretch.stops);
            let from = new.frames.len();
            new.append(part);
            moved.stretch(old, from..new.frames.len());
        }
        if patches.is_empty() {
            return patches;
        }
        self.copy(done..self.len(), &mut new);
        self.renew_index(&new.frames, &moved);
        (self.frames, self.starts, self.why, self.moments) = (new.frames, new.starts, new.why, new.moments);
        self.left_out.clear();
        self.tally();
        patches
    }

    /// The photos of some stops, as positions.
    fn starts_of(&self, stops: &Range<usize>) -> Range<usize> {
        let at = |stop: usize| self.starts.get(stop).map_or(0, |start| *start as usize);
        at(stops.start)..at(stops.end)
    }

    fn same(&self, stops: &Range<usize>, part: &Parts) -> bool {
        let photos = self.starts_of(stops);
        stops.len() == part.len()
            && self.frames[photos.clone()] == part.frames
            && self.why[stops.clone()] == part.why
            && self.moments[stops.clone()] == part.moments
            && stops.clone().zip(&part.starts).all(|(stop, start)| self.starts[stop] as usize - photos.start == *start as usize)
    }

    fn copy(&self, stops: Range<usize>, into: &mut Parts) {
        if stops.is_empty() {
            return;
        }
        let photos = self.starts_of(&stops);
        let shift = (into.frames.len() as u32).wrapping_sub(photos.start as u32);
        into.frames.extend_from_slice(&self.frames[photos]);
        into.starts.extend(self.starts[stops.start + 1..=stops.end].iter().map(|start| start.wrapping_add(shift)));
        into.why.extend_from_slice(&self.why[stops.clone()]);
        into.moments.extend_from_slice(&self.moments[stops]);
    }

    fn renew_index(&mut self, frames: &[Key], moved: &Moved) {
        // Past this, starting over is quicker.
        if moved.photos * 16 > frames.len() || !self.index.has_room_for(frames.len()) {
            self.index = Index::build(frames).0;
            return;
        }
        for (old, _) in &moved.stretches {
            for key in &self.frames[old.clone()] {
                self.index.remove(&self.frames, *key);
            }
        }
        self.index.renumber(&moved.shifts);
        for (_, new) in &moved.stretches {
            for pos in new.clone() {
                self.index.insert(frames, pos);
            }
        }
    }
}

/// The notes on the stops after each stretch was worked out again.
fn renewed<T: Copy>(old: &Notes<T>, stretches: &[Stretch], parts: &[Parts], of: impl Fn(&Parts) -> &Notes<T>) -> Notes<T> {
    let mut notes = Vec::with_capacity(old.len());
    let mut old = old.iter().peekable();
    let mut shift = 0i64;
    let moved = |(stop, note): &(u32, T), by: i64| ((i64::from(*stop) + by) as u32, *note);
    for (stretch, part) in stretches.iter().zip(parts) {
        while let Some(before) = old.next_if(|(stop, _)| (*stop as usize) < stretch.stops.start) {
            notes.push(moved(before, shift));
        }
        while old.next_if(|(stop, _)| (*stop as usize) < stretch.stops.end).is_some() {}
        let start = stretch.stops.start as i64 + shift;
        notes.extend(of(part).iter().map(|note| moved(note, start)));
        shift += part.len() as i64 - stretch.stops.len() as i64;
    }
    notes.extend(old.map(|note| moved(note, shift)));
    notes
}

/// Where photos went.
#[derive(Default)]
struct Moved {
    /// Positions that were worked out again: which they were and which they are.
    stretches: Vec<(Range<usize>, Range<usize>)>,
    /// From this old position on, photos moved by this much.
    shifts: Vec<(u32, i64)>,
    photos: usize,
}

impl Moved {
    fn stretch(&mut self, old: Range<usize>, new: Range<usize>) {
        self.photos += old.len() + new.len();
        self.shifts.push((old.end as u32, new.end as i64 - old.end as i64));
        self.stretches.push((old, new));
    }
}

impl Parts {
    /// Adds stops that were worked out on their own.
    fn append(&mut self, part: Parts) {
        let shift = self.frames.len() as u32;
        self.frames.extend(part.frames);
        self.starts.extend(part.starts.iter().skip(1).map(|start| start + shift));
        self.why.extend(part.why);
        self.moments.extend(part.moments);
    }
}
