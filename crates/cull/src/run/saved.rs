//! Leaving a run and coming back to it, also when photos have come, gone or been stacked differently since.

use serde::{Deserialize, Serialize};

use super::ledger::State;
use super::{Classes, Mark, NEAR, Place, Run, Scope};
use crate::stops::{Stops, When};
use crate::{Key, Keys};

/// Everything about a run except its photos and their marks: which photos are in it is for the caller to keep, and the
/// marks are in the catalog. Small enough to write after every stop.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Saved {
    /// The photo on the stage.
    pub photo: Option<Key>,
    /// Photos around it, best stand-in first.
    pub near: Vec<Key>,
    /// When its stop began, if all of those are gone.
    pub at_ms: Option<i64>,
    pub scope: Scope,
    pub auto_advance: bool,
    pub land_on_best: bool,
    /// The person has been told that nothing was left to decide.
    pub told: bool,
    pub seen: Keys,
    pub skipped: Keys,
    /// First seen in the scope of what was never seen.
    pub fresh: Keys,
    pub on_board: Keys,
}

impl Run {
    pub fn save(&self) -> Saved {
        let with = |bit: u8| {
            let states = self.stops.all().iter().zip(self.ledger.states());
            states.filter(|(_, state)| state.has(bit)).map(|(key, _)| *key).collect()
        };
        let at_ms = match self.stops.when(self.place.stop as usize) {
            Some(When::At(at)) => Some(at),
            _ => None,
        };
        Saved {
            photo: self.staged(),
            near: self.nearby(NEAR).skip(1).filter_map(|pos| self.stops.all().get(pos).copied()).collect(),
            at_ms,
            scope: self.scope,
            auto_advance: self.auto_advance,
            land_on_best: self.land_on_best,
            told: self.told,
            seen: with(State::SEEN),
            skipped: with(State::SKIPPED),
            fresh: with(State::FRESH),
            on_board: with(State::BOARD),
        }
    }

    /// The run as it was left, over the photos it has now. It is back on the same photo, or on the nearest that is still
    /// there. Recommendations are not kept: they come from what is measured, not from the run.
    pub fn restore(stops: Stops, saved: &Saved, marks: impl Fn(Key) -> Mark) -> Run {
        let state = |key: &Key| {
            let bit = |state: State, bit: u8, keys: &Keys| state.with(bit, keys.contains(*key));
            let state = bit(State::default().marked(marks(*key)), State::SEEN, &saved.seen);
            let state = bit(state, State::SKIPPED, &saved.skipped);
            bit(bit(state, State::FRESH, &saved.fresh), State::BOARD, &saved.on_board)
        };
        let states = stops.all().iter().map(state).collect();
        let mut run = Run::with_states(stops, states);
        run.scope = saved.scope;
        run.auto_advance = saved.auto_advance;
        run.land_on_best = saved.land_on_best;
        run.told = saved.told && run.ledger.how_many(Classes::OPEN) == 0;
        let known = saved.photo.iter().chain(&saved.near).find_map(|key| run.stops.position(*key));
        let place = known.or_else(|| run.nearest_in_time(saved.at_ms?)).unwrap_or(0);
        run.stage(place);
        run
    }

    /// The first photo of the stop that began nearest to a time. Looks at them all, because the stops of a run can be in
    /// another order than time.
    fn nearest_in_time(&self, at: i64) -> Option<usize> {
        let apart = |stop: usize| match self.stops.when(stop) {
            Some(When::At(other)) => other.abs_diff(at),
            _ => u64::MAX,
        };
        (0..self.stops.len()).min_by_key(|stop| apart(*stop)).map(|stop| self.stops.range(stop).start)
    }

    /// Photos have gone from the library, or left the run: they are out of the stops, the counts and the scopes. If the one
    /// on the stage went, the nearest that is left comes on.
    pub fn drop_photos(&mut self, gone: &dyn Fn(Key) -> bool) {
        let left: Vec<Key> = self.stops.all().iter().copied().filter(|key| !gone(*key)).collect();
        if left.len() < self.stops.photos() {
            let stops = self.stops.without(gone);
            self.carry_over(stops);
        }
    }

    /// Takes over other stops, after a stack was split or joined by hand. What was seen, skipped and decided stays with the
    /// photos, and so does the place. A photo that is new to the run is undecided until [`Run::sync`] says otherwise.
    pub fn restack(&mut self, stops: Stops) {
        self.carry_over(stops);
    }

    fn carry_over(&mut self, stops: Stops) {
        let states = stops.all().iter().map(|key| self.stops.position(*key).map_or(State::default(), |pos| self.ledger.state(pos))).collect();
        let place = self.nearby(usize::MAX).find_map(|pos| stops.position(*self.stops.all().get(pos)?)).unwrap_or(0);
        // A verdict is about the frames it was made from.
        let still_best = |(stop, frame): (&u32, &u32)| {
            let (now, _) = stops.locate(*self.stops.frames(*stop as usize).get(*frame as usize)?)?;
            (stops.frames(now) == self.stops.frames(*stop as usize)).then_some((now as u32, *frame))
        };
        let best = self.best.iter().filter_map(still_best).collect();
        let mut run = Run::with_states(stops, states);
        run.best = best;
        run.scope = self.scope;
        run.auto_advance = self.auto_advance;
        run.land_on_best = self.land_on_best;
        run.told = self.told && run.ledger.how_many(Classes::OPEN) == 0;
        run.place = Place::default();
        run.stage(place);
        *self = run;
    }
}
