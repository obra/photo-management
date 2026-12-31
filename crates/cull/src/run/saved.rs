//! Leaving a run and coming back to it, also when photos have come, gone or been stacked differently since.

use serde::{Deserialize, Serialize};

use super::ledger::State;
use super::{Mark, NEAR, Run, Scope};
use crate::stops::{Stops, When};
use crate::{Key, Keys};

/// Everything about a run except its photos and their marks. The marks are in the catalog. The photos are for the caller to
/// keep, in the order of the walk: [`Stops::select`] with the stops they are in now, then [`Stops::restrict_to`], makes the
/// same stops of them. Small enough to write after every stop.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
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
    /// Whether staging is only navigation, with seen state acknowledged by the renderer.
    pub observed_only: bool,
    /// The person has been told that everything is decided but this many photos, which they skipped.
    pub told: Option<usize>,
    pub seen: Keys,
    pub skipped: Keys,
    /// First seen in the scope of what was never seen.
    pub fresh: Keys,
    /// Decided on the review board.
    pub on_board: Keys,
}

/// Nothing is known: a run from its first stop.
impl Default for Saved {
    fn default() -> Self {
        let nothing = Keys::default;
        Saved {
            photo: None,
            near: Vec::new(),
            at_ms: None,
            scope: Scope::All,
            auto_advance: true,
            land_on_best: true,
            observed_only: false,
            told: None,
            seen: nothing(),
            skipped: nothing(),
            fresh: nothing(),
            on_board: nothing(),
        }
    }
}

/// One small change to run-only state (not a catalog flag).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StateChange {
    pub key: Key,
    pub seen: bool,
    pub skipped: bool,
    pub fresh: bool,
    pub on_board: bool,
}

impl Run {
    /// A small snapshot of navigation/settings, excluding per-photo sets.
    pub fn save_position(&self) -> Saved {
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
            observed_only: self.observed_only,
            told: self.told,
            ..Saved::default()
        }
    }

    /// Only photos whose run-only state changed since the last drain. The writer can
    /// maintain a compact set off the calling thread; catalog marks are never copied.
    pub fn drain_state_changes(&mut self) -> Vec<StateChange> {
        std::mem::take(&mut self.changed)
            .into_iter()
            .filter_map(|key| {
                let pos = self.stops.position(key)?;
                let state = self.ledger.state(pos);
                Some(StateChange {
                    key,
                    seen: state.has(State::SEEN),
                    skipped: state.has(State::SKIPPED),
                    fresh: state.has(State::FRESH),
                    on_board: state.decided_on_board(),
                })
            })
            .collect()
    }

    pub fn save(&self) -> Saved {
        let those = |is: &dyn Fn(&State) -> bool| {
            let states = self.stops.all().iter().zip(self.ledger.states());
            states.filter(|(_, state)| is(state)).map(|(key, _)| *key).collect()
        };
        Saved {
            seen: those(&|state| state.has(State::SEEN)),
            skipped: those(&|state| state.has(State::SKIPPED)),
            fresh: those(&|state| state.has(State::FRESH)),
            on_board: those(&|state| state.decided_on_board()),
            ..self.save_position()
        }
    }

    /// The run as it was left, over the photos it has now. It is back on the same photo, or on the nearest that is still
    /// there and in the scope. Recommendations are not kept: they come from what is measured, not from the run.
    pub fn restore(stops: Stops, saved: &Saved, marks: impl Fn(Key) -> Mark) -> Run {
        let state = |key: &Key| {
            let mark = marks(*key);
            let state = State::default().marked(mark).marked_on_board(if saved.on_board.contains(*key) { mark } else { Mark::None });
            let state = state.with(State::SEEN, saved.seen.contains(*key)).with(State::SKIPPED, saved.skipped.contains(*key));
            state.with(State::FRESH, saved.fresh.contains(*key))
        };
        let states = stops.all().iter().map(state).collect();
        let mut run = Run::with_states(stops, states);
        run.scope = saved.scope;
        run.auto_advance = saved.auto_advance;
        run.land_on_best = saved.land_on_best;
        run.observed_only = saved.observed_only;
        run.told = saved.told.filter(|_| run.only_skipped_left().is_some());
        let known = saved.photo.iter().chain(&saved.near).find_map(|key| run.stops.position(*key));
        let place = known.or_else(|| run.nearest_in_time(saved.at_ms?)).unwrap_or(0);
        run.come_back(saved.photo, place);
        run
    }

    /// Back to the photo that was on the stage, whether it is shown or not. What stands in for it has to be shown, if
    /// anything is: nobody asked for a hidden one.
    fn come_back(&mut self, was: Option<Key>, place: usize) {
        // Restoring or dropping the last photo leaves no place to stage.
        if self.stops.is_empty() {
            return;
        }
        let is_same = was.is_some() && self.stops.all().get(place).copied() == was;
        let stays = is_same || self.ledger.is(place, self.shown_classes());
        let place = if stays { place } else { self.shown_near(self.stops.stop_at(place)).unwrap_or(place) };
        self.stage(place);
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
    /// on the stage went, the nearest that is left and in the scope comes on.
    pub fn drop_photos(&mut self, gone: &dyn Fn(Key) -> bool) {
        if self.stops.any(gone) {
            self.carry_over(self.stops.without(gone));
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
        // A partition/membership replacement can retain the same stage and
        // scope. Carry the live revision and owner over, including exhaustion.
        // This is a mutation of one walk, not Run::clone or Run::restore.
        run.navigation_identity = super::NavigationIdentity(self.navigation_identity.0.clone());
        run.navigation_epoch = self.navigation_epoch;
        run.advance_navigation_epoch();
        run.best = best;
        run.scope = self.scope;
        run.auto_advance = self.auto_advance;
        run.land_on_best = self.land_on_best;
        run.observed_only = self.observed_only;
        run.told = self.told.filter(|_| run.only_skipped_left().is_some());
        run.come_back(self.staged(), place);
        run.changed.append(&mut self.changed);
        *self = run;
    }
}
