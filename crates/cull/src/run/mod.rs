//! The run: a walk over a batch of photos, stop by stop (docs/design.md section 5).
//!
//! The run holds where the person is and what they have done; it never touches the catalog. A caller asks what a key means
//! ([`Run::plan_commit`]), carries it out, and tells the run ([`Run::decided`], [`Run::committed`]). Decisions that were
//! made elsewhere, undo and redo come in through [`Run::sync`].

mod arm;
mod ledger;
mod saved;

use std::collections::HashMap;
use std::ops::Range;

use serde::{Deserialize, Serialize};

use crate::Key;
use crate::backlog::Work;
use crate::stops::{Stops, Why};
pub use arm::{Arm, Press};
use ledger::{Classes, Ledger, State};
pub use saved::{Saved, StateChange};

/// The person's decision about a photo, and nothing else's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Mark {
    #[default]
    None,
    Pick,
    Reject,
}

/// Which photos the walk visits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Scope {
    #[default]
    All,
    Undecided,
    /// Seen but neither flagged nor deliberately skipped (end-card bucket).
    Left,
    Picks,
    Rejects,
    Skipped,
    /// What had not been seen when this scope was chosen. A photo stays in it once it is seen, until it is decided or
    /// another scope is chosen, so that there is a way back to it.
    NeverSeen,
}

impl Scope {
    /// What the key that changes the scope goes to next. The two that only the end card offers lead back to everything.
    pub fn next(self) -> Scope {
        match self {
            Scope::All => Scope::Undecided,
            Scope::Undecided => Scope::Picks,
            Scope::Picks => Scope::Rejects,
            Scope::Rejects | Scope::Skipped | Scope::NeverSeen | Scope::Left => Scope::All,
        }
    }
}

/// A frame of a stop, both counted from 0.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Place {
    pub stop: u32,
    pub frame: u32,
}

/// How the photos of a run stand. Every photo is in exactly one of the last five, the first that fits in the order
/// picked, rejected, never seen, skipped, undecided, so they add up to `photos`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Counts {
    pub photos: usize,
    pub stops: usize,
    pub picked: usize,
    pub rejected: usize,
    /// Seen, and neither skipped nor decided.
    pub undecided: usize,
    pub skipped: usize,
    pub never_seen: usize,
}

impl Counts {
    /// Everything the person has not decided about: the "834 to go".
    pub fn to_go(&self) -> usize {
        self.undecided + self.skipped + self.never_seen
    }
}

/// What a key did to the walk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Moved {
    /// This is the place now. It can be the one it was.
    To(Place),
    /// There is nothing further that way. The place is what it was.
    Edge,
    /// Past the last stop, or everything is decided or skipped. The place is what it was.
    Finished,
}

/// What Return does to the stop: keep the photo on the stage, reject what is undecided beside it. The exposures of a bracket
/// are one picture, not tries at one: they are kept together.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Commit {
    pub stop: u32,
    pub keep: Key,
    /// `keep` was a reject until now.
    pub was_rejected: bool,
    /// Picked before, and still.
    pub also_kept: Vec<Key>,
    /// The other exposures of its bracket, undecided until now: picked with it.
    pub exposures: Vec<Key>,
    pub reject: Vec<Key>,
    /// Beside it in the library but not shown: outside the scope and undecided, or not in the run at all. They stay as
    /// they are.
    pub left_out: Vec<Key>,
    /// The photo stands alone: this is only a pick.
    pub single: bool,
    /// The engine preserved uncertain meaningful exposure variations.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub exposure_variation: bool,
    /// Prior or unavailable guard evidence prevents an implicit reject; no
    /// current positive exposure diagnosis is asserted.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub exposure_protection_uncertain: bool,
    /// The exact protected decision belongs to this open review partition.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protection_ticket: Option<String>,
}

impl Commit {
    /// Every photo that changes, with its new mark.
    pub fn marks(&self) -> impl Iterator<Item = (Key, Mark)> + '_ {
        let picks = std::iter::once(&self.keep).chain(&self.exposures).map(|key| (*key, Mark::Pick));
        picks.chain(self.reject.iter().map(|key| (*key, Mark::Reject)))
    }
}

/// "47 of 211 · stack 12 of 63 · frame 3 of 17", all counted from 1.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Position {
    pub photo: usize,
    pub photos: usize,
    pub stop: usize,
    pub stops: usize,
    /// `None` on a photo that stands alone.
    pub stack: Option<usize>,
    pub stacks: usize,
    pub frame: usize,
    pub frames: usize,
}

/// Where a mark was made.
#[derive(Clone, Copy, PartialEq, Eq)]
enum By {
    Stage,
    Board,
    /// In another view, or by undo and redo.
    Elsewhere,
}

/// How far back and forward a saved run remembers photos to fall back on.
const NEAR: usize = 48;

#[derive(Clone, Debug)]
pub struct Run {
    stops: Stops,
    ledger: Ledger,
    place: Place,
    scope: Scope,
    auto_advance: bool,
    land_on_best: bool,
    /// Legacy headless runs observe a stage immediately. Renderer-driven runs acknowledge real presentation instead.
    observed_only: bool,
    /// The recommended frame of the stops that have one.
    best: HashMap<u32, u32>,
    /// How many photos were left, all of them skipped, when the person was told that everything else is decided.
    told: Option<usize>,
    /// The stops with something undecided, by size.
    work: Work,
    /// Recently changed run-only facts, drained by a persistence caller.
    changed: std::collections::BTreeSet<Key>,
}

impl Run {
    /// A run from its first stop, with auto-advance and landing on the recommended frame.
    pub fn new(stops: Stops, marks: impl Fn(Key) -> Mark) -> Run {
        Self::new_observed(stops, marks, false)
    }
    /// A renderer-driven run leaves staged photos unseen until they are acknowledged.
    pub fn new_observed(stops: Stops, marks: impl Fn(Key) -> Mark, observed_only: bool) -> Run {
        let states = stops.all().iter().map(|key| State::default().marked(marks(*key))).collect();
        let mut run = Run::with_states(stops, states);
        run.observed_only = observed_only;
        if let Some(pos) = run.landing(0) {
            run.stage(pos);
        }
        run
    }

    fn with_states(stops: Stops, states: Vec<State>) -> Run {
        let mut work = Work::default();
        for stop in 0..stops.len() {
            let range = stops.range(stop);
            if states[range.clone()].iter().any(|state| state.mark() == Mark::None) {
                work.add(range.len());
            }
        }
        let ledger = Ledger::new(states, stops.len());
        let mut run = Run {
            stops,
            ledger,
            place: Place::default(),
            scope: Scope::All,
            auto_advance: true,
            land_on_best: true,
            observed_only: false,
            best: HashMap::new(),
            told: None,
            work,
            changed: Default::default(),
        };
        run.told = run.only_skipped_left();
        run
    }

    pub fn stops(&self) -> &Stops {
        &self.stops
    }

    pub fn place(&self) -> Place {
        self.place
    }

    /// True when only explicit renderer acknowledgments mark visited photos seen.
    pub fn observed_only(&self) -> bool {
        self.observed_only
    }
    /// Changes future navigation semantics; already observed photos retain their history.
    pub fn set_observed_only(&mut self, on: bool) {
        self.observed_only = on;
    }
    /// A frontend confirmed it actually showed this frame.
    pub fn acknowledge(&mut self, key: Key) -> bool {
        let Some(pos) = self.stops.position(key).filter(|pos| self.ledger.is(*pos, self.shown_classes())) else {
            return false;
        };
        self.saw(pos);
        true
    }

    /// The photo on the stage; `None` only when the run has no photos.
    pub fn staged(&self) -> Option<Key> {
        self.stops.all().get(self.pos()?).copied()
    }

    /// The staged photo's place in [`Stops::all`].
    fn pos(&self) -> Option<usize> {
        self.pos_of(self.place)
    }

    fn pos_of(&self, place: Place) -> Option<usize> {
        self.stops.range(place.stop as usize).nth(place.frame as usize)
    }

    /// The place, in numbers for people.
    pub fn position(&self) -> Position {
        let Some(pos) = self.pos() else { return Position::default() };
        let stop = self.place.stop as usize;
        let frames = self.stops.range(stop).len();
        Position {
            photo: pos + 1,
            photos: self.stops.photos(),
            stop: stop + 1,
            stops: self.stops.len(),
            stack: (frames > 1).then(|| self.stops.stacks_up_to(stop)),
            stacks: self.stops.stacks(),
            frame: self.place.frame as usize + 1,
            frames,
        }
    }

    /// Kept up to date with every key.
    pub fn counts(&self) -> &Counts {
        &self.ledger.counts
    }

    /// The counts of one stop.
    pub fn counts_of(&self, stop: usize) -> Counts {
        let range = self.stops.range(stop);
        let mut counts = Counts { photos: range.len(), stops: usize::from(!range.is_empty()), ..Counts::default() };
        for state in &self.ledger.states()[range] {
            let count = match state.mark() {
                Mark::Pick => &mut counts.picked,
                Mark::Reject => &mut counts.rejected,
                Mark::None if !state.has(State::SEEN) => &mut counts.never_seen,
                Mark::None if state.has(State::SKIPPED) => &mut counts.skipped,
                Mark::None => &mut counts.undecided,
            };
            *count += 1;
        }
        counts
    }

    /// How many of the decisions were made on the review board, from small pictures.
    pub fn decided_on_board(&self) -> usize {
        self.ledger.on_board
    }

    /// The stops that still have something undecided, by size: what [`Pace::left`](crate::backlog::Pace::left) turns into
    /// time.
    pub fn work_left(&self) -> &Work {
        &self.work
    }

    pub fn mark(&self, key: Key) -> Option<Mark> {
        self.stops.position(key).map(|pos| self.ledger.state(pos).mark())
    }

    pub fn is_seen(&self, key: Key) -> bool {
        self.stops.position(key).is_some_and(|pos| self.ledger.state(pos).has(State::SEEN))
    }

    /// Skipped, and not decided since.
    pub fn is_skipped(&self, key: Key) -> bool {
        self.stops.position(key).map(|pos| self.ledger.state(pos)).is_some_and(|state| state.has(State::SKIPPED) && state.mark() == Mark::None)
    }

    pub fn scope(&self) -> Scope {
        self.scope
    }

    fn shown_classes(&self) -> Classes {
        Classes::shown_by(self.scope)
    }

    /// Whether the scope shows a photo.
    pub fn shows(&self, key: Key) -> bool {
        self.stops.position(key).is_some_and(|pos| self.ledger.is(pos, self.shown_classes()))
    }

    /// How many photos the scope shows. The rest are hidden, which has to be said wherever this is.
    pub fn shown(&self) -> usize {
        self.how_many(self.scope)
    }

    /// How many photos a scope would show.
    pub fn how_many(&self, scope: Scope) -> usize {
        match scope {
            // What was seen since that scope was chosen would not be in it if it were chosen now.
            Scope::NeverSeen if self.scope != Scope::NeverSeen => self.ledger.counts.never_seen,
            _ => self.ledger.how_many(Classes::shown_by(scope)),
        }
    }

    /// Chooses what the walk visits. If that hides the photo on the stage, the nearest one that is shown comes on:
    /// in the same stop, else further on, else further back. [`Moved::Edge`] when it shows nothing at all.
    pub fn set_scope(&mut self, scope: Scope) -> Moved {
        self.change_scope(scope);
        let Some(pos) = self.pos() else { return Moved::Edge };
        if self.ledger.is(pos, self.shown_classes()) {
            return self.here();
        }
        self.shown_near(self.place.stop as usize).map_or(Moved::Edge, |pos| self.stage(pos))
    }

    /// Where the walk lands in a stop, else in the next one after it that shows anything, else in the last one before it.
    fn shown_near(&self, stop: usize) -> Option<usize> {
        let range = self.stops.range(stop);
        self.landing(stop).or_else(|| self.landing_from(range.end)).or_else(|| self.landing_before(range.start))
    }

    /// Chooses what the walk visits and begins it from the start, as the end card does ("look at the 12 you skipped").
    pub fn review(&mut self, scope: Scope) -> Moved {
        self.change_scope(scope);
        self.landing_from(0).map_or(Moved::Edge, |pos| self.stage(pos))
    }

    fn change_scope(&mut self, scope: Scope) {
        if self.scope == Scope::NeverSeen {
            for pos in 0..self.stops.photos() {
                let state = self.ledger.state(pos);
                if state.has(State::FRESH) {
                    self.set_state(pos, state.with(State::FRESH, false));
                }
            }
        }
        self.scope = scope;
    }

    pub fn auto_advance(&self) -> bool {
        self.auto_advance
    }

    pub fn set_auto_advance(&mut self, on: bool) {
        self.auto_advance = on;
    }

    pub fn land_on_best(&self) -> bool {
        self.land_on_best
    }

    pub fn set_land_on_best(&mut self, on: bool) {
        self.land_on_best = on;
    }

    /// The recommended frame of a stop, or that there is none. It only decides where the stop is entered: nothing moves
    /// now, and no photo is marked. A photo that is not in the stop is no recommendation.
    pub fn set_best(&mut self, stop: u32, best: Option<Key>) {
        let frame = best.and_then(|best| self.stops.frames(stop as usize).iter().position(|key| *key == best));
        match frame {
            Some(frame) => self.best.insert(stop, frame as u32),
            None => self.best.remove(&stop),
        };
    }

    /// Plain culling uses no machine guidance, including where a stop is entered.
    pub fn clear_best(&mut self) {
        self.best.clear();
    }

    pub fn best(&self, stop: u32) -> Option<Key> {
        self.stops.frames(stop as usize).get(*self.best.get(&stop)? as usize).copied()
    }

    /// Where a stop is entered: its recommended frame when that is wanted and shown, else its first that is shown.
    fn landing(&self, stop: usize) -> Option<usize> {
        let (range, shown) = (self.stops.range(stop), self.shown_classes());
        let best = self.best.get(&(stop as u32)).filter(|_| self.land_on_best).map(|frame| range.start + *frame as usize);
        best.filter(|pos| self.ledger.is(*pos, shown)).or_else(|| self.ledger.first_in(range, shown))
    }

    /// Where the walk lands in the first stop that shows anything at `from` or after it, given in photos.
    fn landing_from(&self, from: usize) -> Option<usize> {
        self.landing(self.stops.stop_at(self.ledger.next(from, self.shown_classes())?))
    }

    fn landing_before(&self, to: usize) -> Option<usize> {
        self.landing(self.stops.stop_at(self.ledger.previous(to, self.shown_classes())?))
    }

    /// Puts a photo on the stage; a renderer-driven run observes it only after acknowledgment.
    fn stage(&mut self, pos: usize) -> Moved {
        if pos >= self.stops.photos() {
            return Moved::Edge;
        }
        let stop = self.stops.stop_at(pos);
        self.place = Place { stop: stop as u32, frame: (pos - self.stops.range(stop).start) as u32 };
        if !self.observed_only {
            self.saw(pos);
        }
        self.here()
    }

    fn set_state(&mut self, pos: usize, state: State) {
        if self.ledger.state(pos) != state {
            self.changed.insert(self.stops.all()[pos]);
            self.ledger.set(pos, state);
        }
    }

    fn saw(&mut self, pos: usize) {
        let state = self.ledger.state(pos);
        if !state.has(State::SEEN) {
            self.set_state(pos, state.with(State::SEEN, true).with(State::FRESH, self.scope == Scope::NeverSeen));
        }
    }

    fn here(&self) -> Moved {
        if self.stops.is_empty() { Moved::Edge } else { Moved::To(self.place) }
    }

    /// The next stop that shows anything. Past the last one the run is finished.
    pub fn next_stop(&mut self) -> Moved {
        let end = self.stops.range(self.place.stop as usize).end;
        if let Some(pos) = self.landing_from(end) {
            return self.stage(pos);
        }
        self.told = self.only_skipped_left();
        Moved::Finished
    }

    pub fn prev_stop(&mut self) -> Moved {
        let start = self.stops.range(self.place.stop as usize).start;
        self.landing_before(start).map_or(Moved::Edge, |pos| self.stage(pos))
    }

    /// The next frame of the stack, up to its end. From a photo that stands alone, the next photo, so that the key always
    /// does something.
    pub fn next_frame(&mut self) -> Moved {
        let Some(pos) = self.pos() else { return Moved::Edge };
        let (range, shown) = (self.stops.range(self.place.stop as usize), self.shown_classes());
        let next = if range.len() > 1 { self.ledger.first_in(pos + 1..range.end, shown) } else { self.ledger.next(pos + 1, shown) };
        next.map_or(Moved::Edge, |pos| self.stage(pos))
    }

    pub fn prev_frame(&mut self) -> Moved {
        let Some(pos) = self.pos() else { return Moved::Edge };
        let (range, shown) = (self.stops.range(self.place.stop as usize), self.shown_classes());
        let before = if range.len() > 1 { self.ledger.last_in(range.start..pos, shown) } else { self.ledger.previous(pos, shown) };
        before.map_or(Moved::Edge, |pos| self.stage(pos))
    }

    /// Goes to a frame, shown or not: the person pointed at it. [`Moved::Edge`] when there is no such frame.
    pub fn go(&mut self, place: Place) -> Moved {
        self.pos_of(place).map_or(Moved::Edge, |pos| self.stage(pos))
    }

    pub fn go_to(&mut self, key: Key) -> Moved {
        self.stops.position(key).map_or(Moved::Edge, |pos| self.stage(pos))
    }

    /// Enters a stop as the walk would.
    pub fn go_to_stop(&mut self, stop: u32) -> Moved {
        let entry = self.landing(stop as usize).or_else(|| self.pos_of(Place { stop, frame: 0 }));
        entry.map_or(Moved::Edge, |pos| self.stage(pos))
    }

    /// Goes on without deciding: an undecided photo is noted as skipped, then the next frame of the stack, then the next
    /// stop. Skipping the last one that was open is an end like deciding it.
    pub fn skip(&mut self) -> Moved {
        let Some(pos) = self.pos() else {
            return Moved::Edge;
        };
        // An intentional Skip is a deliberate visit, not a decision-quality acknowledgment.
        self.saw(pos);
        let state = self.ledger.state(pos);
        if state.mark() == Mark::None {
            self.set_state(pos, state.with(State::SKIPPED, true));
            if self.has_run_out() {
                return Moved::Finished;
            }
        }
        let end = self.stops.range(self.place.stop as usize).end;
        match self.ledger.first_in(pos + 1..end, self.shown_classes()) {
            Some(pos) => self.stage(pos),
            None => self.next_stop(),
        }
    }

    /// What Return means here. Nothing changes yet: carry it out, then call [`Run::committed`].
    pub fn plan_commit(&self) -> Option<Commit> {
        Some(self.plan_commit_at(self.pos()?, self.place.stop as usize))
    }

    /// Read the same canonical commit plan for a shown frame on the current
    /// stop, without staging it, visiting it, or mutating any decisions.
    pub fn plan_commit_for_current_stop(&self, key: Key) -> Option<Commit> {
        let pos = self.stops.position(key)?;
        let stop = self.place.stop as usize;
        if self.stops.stop_at(pos) != stop || !self.shows(key) {
            return None;
        }
        Some(self.plan_commit_at(pos, stop))
    }

    fn plan_commit_at(&self, pos: usize, stop: usize) -> Commit {
        let range = self.stops.range(stop);
        let keep = self.stops.all()[pos];
        let mut commit = Commit {
            stop: stop as u32,
            keep,
            was_rejected: self.ledger.state(pos).mark() == Mark::Reject,
            also_kept: Vec::new(),
            exposures: Vec::new(),
            reject: Vec::new(),
            left_out: Vec::new(),
            single: range.len() == 1,
            exposure_variation: false,
            exposure_protection_uncertain: false,
            protection_ticket: None,
        };
        let (shown, is_bracket) = (self.shown_classes(), self.stops.why(stop) == Why::Bracket);
        for sibling in range.filter(|sibling| *sibling != pos) {
            let key = self.stops.all()[sibling];
            match self.ledger.state(sibling).mark() {
                Mark::Pick => commit.also_kept.push(key),
                Mark::Reject => {}
                Mark::None if self.ledger.is(sibling, shown) => if is_bracket { &mut commit.exposures } else { &mut commit.reject }.push(key),
                Mark::None => commit.left_out.push(key),
            }
        }
        commit.left_out.extend(self.stops.left_out(stop));
        commit
    }

    /// The planned commit has been carried out: takes it over and goes to the next stop.
    pub fn committed(&mut self) -> Moved {
        let Some(commit) = self.plan_commit() else { return Moved::Edge };
        self.committed_plan(&commit)
    }

    /// Apply exactly the decision plan approved by the engine, which may
    /// have left out automatic decisions on conflicting companion files.
    pub fn committed_plan(&mut self, commit: &Commit) -> Moved {
        for (key, mark) in commit.marks() {
            self.set_mark(key, mark, By::Stage);
        }
        if self.has_run_out() { Moved::Finished } else { self.next_stop() }
    }

    /// The person marked a photo, or cleared its mark. `advance` says that the key may move on: with auto-advance, and
    /// when it was the photo on the stage, that is to the next undecided frame of the stack, then to one before it, then to
    /// the next stop. Clearing a mark never moves on.
    ///
    /// When a scope shows only decided photos there is nothing undecided to look for: it goes to the next frame it shows.
    pub fn decided(&mut self, key: Key, mark: Mark, advance: bool) -> Moved {
        self.set_mark(key, mark, By::Stage);
        if mark == Mark::None || self.stops.position(key).is_none() {
            return self.here();
        }
        if self.has_run_out() {
            return Moved::Finished;
        }
        match self.pos() {
            Some(pos) if advance && self.auto_advance && self.staged() == Some(key) => self.advance(pos),
            _ => self.here(),
        }
    }

    fn advance(&mut self, pos: usize) -> Moved {
        let (range, shown) = (self.stops.range(self.place.stop as usize), self.shown_classes());
        let next = if matches!(self.scope, Scope::Picks | Scope::Rejects) {
            self.ledger.first_in(pos + 1..range.end, shown)
        } else {
            let open = shown.and(Classes::OPEN);
            self.ledger.first_in(pos + 1..range.end, open).or_else(|| self.ledger.first_in(range.start..pos, open))
        };
        match next {
            Some(pos) => self.stage(pos),
            None => self.next_stop(),
        }
    }

    /// How many photos were skipped, once nothing but those is left to decide.
    fn only_skipped_left(&self) -> Option<usize> {
        let counts = self.counts();
        (counts.undecided + counts.never_seen == 0).then_some(counts.skipped)
    }

    /// True once when everything is decided or skipped, and once more when the skipped photos are decided too. Nothing cuts
    /// short a second look at the picks, the rejects or the skipped photos: that ends with the last of them.
    fn has_run_out(&mut self) -> bool {
        let Some(left) = self.only_skipped_left() else { return false };
        let is_news = match (self.scope, self.told) {
            (Scope::Picks | Scope::Rejects, _) | (_, Some(0)) => false,
            (Scope::Skipped, _) | (_, Some(_)) => left == 0,
            _ => true,
        };
        if is_news {
            self.told = Some(left);
        }
        is_news
    }

    fn set_mark(&mut self, key: Key, mark: Mark, by: By) {
        let Some(pos) = self.stops.position(key) else { return };
        let old = self.ledger.state(pos);
        let new = match by {
            By::Board => old.marked_on_board(mark),
            By::Stage if mark != Mark::None => old.marked_on_board(Mark::None),
            _ => old,
        };
        self.set_state(pos, new.marked(mark));
        let (was_open, is_open) = (old.mark() == Mark::None, mark == Mark::None);
        if is_open {
            self.told = None;
        }
        if was_open != is_open {
            let range = self.stops.range(self.stops.stop_at(pos));
            let others = self.ledger.first_in(pos + 1..range.end, Classes::OPEN).or_else(|| self.ledger.last_in(range.start..pos, Classes::OPEN));
            match (others, is_open) {
                (Some(_), _) => {}
                (None, true) => self.work.add(range.len()),
                (None, false) => self.work.take(range.len()),
            }
        }
    }

    /// Takes over marks that were made elsewhere, by undo or by redo. The place stays: after an undo the caller puts it
    /// back with [`Run::go`].
    pub fn sync(&mut self, changed: &[Key], marks: impl Fn(Key) -> Mark) {
        for key in changed {
            self.set_mark(*key, marks(*key), By::Elsewhere);
        }
    }

    /// Takes over marks made on the review board, all at once. Those photos have been seen there. The place stays. True when
    /// that left nothing to decide but what was skipped, which is said once.
    pub fn marked_on_board(&mut self, marks: impl IntoIterator<Item = (Key, Mark)>) -> bool {
        for (key, mark) in marks {
            self.see(&[key]);
            self.set_mark(key, mark, By::Board);
        }
        self.has_run_out()
    }

    /// Photos the person has seen without the walk landing on them: a row of the review board, a stack shown as a grid.
    pub fn see(&mut self, photos: &[Key]) {
        for key in photos {
            if let Some(pos) = self.stops.position(*key) {
                self.saw(pos);
            }
        }
    }

    /// What to have ready, nearest need first: the photo on the stage, the rest of its stack forward then backward, where
    /// the next `stops_ahead` stops are entered, where the one before is, and the other frames of the next stop.
    pub fn warm(&self, stops_ahead: usize) -> Vec<Key> {
        self.warm_bounded(stops_ahead, usize::MAX)
    }

    /// Same walking priority as warm, without allocating a whole exceptionally long burst.
    pub fn warm_bounded(&self, stops_ahead: usize, limit: usize) -> Vec<Key> {
        let Some(pos) = self.pos().filter(|_| limit > 0) else { return Vec::new() };
        let shown = self.shown_classes();
        let range = self.stops.range(self.place.stop as usize);
        let in_scope = |pos: &usize| self.ledger.is(*pos, shown);
        let mut warm = vec![pos];
        warm.extend((pos + 1..range.end).filter(in_scope).take(limit.saturating_sub(warm.len())));
        warm.extend((range.start..pos).rev().filter(in_scope).take(limit.saturating_sub(warm.len())));
        let mut next = None;
        let mut from = range.end;
        for _ in 0..stops_ahead {
            if warm.len() >= limit {
                break;
            }
            let Some(landing) = self.landing_from(from) else { break };
            warm.push(landing);
            let stop = self.stops.range(self.stops.stop_at(landing));
            from = stop.end;
            next.get_or_insert((landing, stop));
        }
        if warm.len() < limit {
            warm.extend(self.landing_before(range.start));
        }
        if let Some((landing, stop)) = next {
            warm.extend(stop.filter(|pos| *pos != landing).filter(in_scope).take(limit.saturating_sub(warm.len())));
        }
        warm.into_iter().map(|pos| self.stops.all()[pos]).collect()
    }

    pub(crate) fn state(&self, pos: usize) -> State {
        self.ledger.state(pos)
    }

    /// Photos of a stop that are undecided and shown.
    pub(crate) fn open_and_shown(&self, stop: usize) -> bool {
        self.ledger.first_in(self.stops.range(stop), self.shown_classes().and(Classes::OPEN)).is_some()
    }

    pub(crate) fn is_shown(&self, pos: usize) -> bool {
        self.ledger.is(pos, self.shown_classes())
    }

    /// The staged photo, then what to fall back on should it be gone: its stack forward, then backward, then the walk after
    /// it and before it, up to `reach` photos of each.
    fn nearby(&self, reach: usize) -> impl Iterator<Item = usize> + '_ {
        let pos = self.pos().unwrap_or(0);
        let Range { start, end } = self.stops.range(self.place.stop as usize);
        let photos = self.stops.photos();
        let own = (pos..end).take(reach.saturating_add(1)).chain((start..pos).rev().take(reach));
        own.chain((end..photos).take(reach)).chain((0..start).rev().take(reach))
    }
}
