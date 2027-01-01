//! The run as docs/design.md section 5 describes it, the slow way: plain lists, and every answer found by looking at every
//! photo. [`Both`] presses the same keys on it and on the real one.

use std::collections::{BTreeMap, BTreeSet};

use lightcraft_cull::Key;
use lightcraft_cull::board::{Choice as Keep, plan};
use lightcraft_cull::run::{Commit, Counts, Mark, Moved, Place, Run, Saved, Scope};
use lightcraft_cull::stops::{Stops, Why};
use proptest::prelude::{Just, Strategy, any, prop, prop_oneof};

use crate::library::Choice;

pub const SCOPES: [Scope; 7] = [Scope::All, Scope::Undecided, Scope::Picks, Scope::Rejects, Scope::Skipped, Scope::NeverSeen, Scope::Left];

/// Something that happens to a run. Photos and stops are given as numbers that are brought into range.
#[derive(Clone, Copy, Debug)]
pub enum Input {
    NextStop,
    PrevStop,
    NextFrame,
    PrevFrame,
    Skip,
    Commit,
    Decide(Mark),
    /// The person points at another photo and marks it.
    Mark(u8, Mark),
    Scope(Scope),
    Review(Scope),
    Go(u8, u8),
    GoToStop(u8),
    /// Decided in another window.
    Elsewhere(u8, Mark),
    /// The last decisions are taken back, or made again.
    Undo,
    Redo,
    Best(u8, u8),
    AutoAdvance(bool),
    LandOnBest(bool),
    /// A stack is shown as a grid.
    See(u8),
    /// A row of the review board: this frame is kept.
    Board(u8, u8),
    /// Every photo that divides into this went.
    Drop(u8),
    /// The run is left and taken up again.
    Leave,
}

pub fn inputs(count: usize) -> impl Strategy<Value = Vec<Input>> {
    let mark = prop_oneof![Just(Mark::None), Just(Mark::Pick), Just(Mark::Reject)];
    let scope = prop::sample::select(SCOPES.to_vec());
    let input = prop_oneof![
        8 => Just(Input::NextStop),
        4 => Just(Input::PrevStop),
        6 => Just(Input::NextFrame),
        4 => Just(Input::PrevFrame),
        5 => Just(Input::Skip),
        6 => Just(Input::Commit),
        8 => mark.clone().prop_map(Input::Decide),
        2 => (any::<u8>(), mark.clone()).prop_map(|(photo, mark)| Input::Mark(photo, mark)),
        2 => scope.clone().prop_map(Input::Scope),
        2 => scope.prop_map(Input::Review),
        2 => any::<(u8, u8)>().prop_map(|(stop, frame)| Input::Go(stop, frame % 8)),
        1 => any::<u8>().prop_map(Input::GoToStop),
        2 => (any::<u8>(), mark).prop_map(|(photo, mark)| Input::Elsewhere(photo, mark)),
        2 => Just(Input::Undo),
        1 => Just(Input::Redo),
        4 => any::<(u8, u8)>().prop_map(|(stop, frame)| Input::Best(stop, frame % 6)),
        1 => any::<bool>().prop_map(Input::AutoAdvance),
        1 => any::<bool>().prop_map(Input::LandOnBest),
        1 => any::<u8>().prop_map(Input::See),
        2 => any::<(u8, u8)>().prop_map(|(stop, frame)| Input::Board(stop, frame)),
        1 => (2..6u8).prop_map(Input::Drop),
        1 => Just(Input::Leave),
    ];
    prop::collection::vec(input, 0..count)
}

pub struct Model {
    stops: Vec<Vec<Key>>,
    is_bracket: Vec<bool>,
    left_out: Vec<Vec<Key>>,
    pub marks: BTreeMap<Key, Mark>,
    seen: BTreeSet<Key>,
    skipped: BTreeSet<Key>,
    /// First seen while the scope was what was never seen.
    fresh: BTreeSet<Key>,
    /// Marks made on the board.
    board: BTreeMap<Key, Mark>,
    best: BTreeMap<usize, Key>,
    at: Option<(usize, usize)>,
    scope: Scope,
    auto_advance: bool,
    land_on_best: bool,
    /// How many skipped photos were left when the person was told that nothing else was.
    told: Option<usize>,
}

impl Model {
    fn new(stops: &Stops, marks: BTreeMap<Key, Mark>) -> Model {
        let mut model = Model {
            stops: (0..stops.len()).map(|stop| stops.frames(stop).to_vec()).collect(),
            is_bracket: (0..stops.len()).map(|stop| stops.why(stop) == Why::Bracket).collect(),
            left_out: (0..stops.len()).map(|stop| stops.left_out(stop).collect()).collect(),
            marks,
            seen: BTreeSet::new(),
            skipped: BTreeSet::new(),
            fresh: BTreeSet::new(),
            board: BTreeMap::new(),
            best: BTreeMap::new(),
            at: None,
            scope: Scope::All,
            auto_advance: true,
            land_on_best: true,
            told: None,
        };
        model.told = model.nothing_is_left().then(|| model.counts().skipped);
        if !model.stops.is_empty() {
            model.stage((0, 0));
        }
        model
    }

    fn staged(&self) -> Option<Key> {
        self.at.map(|(stop, frame)| self.stops[stop][frame])
    }

    fn is_open(&self, key: Key) -> bool {
        self.marks[&key] == Mark::None
    }

    fn shows_in(&self, key: Key, scope: Scope) -> bool {
        match scope {
            Scope::All => true,
            Scope::Undecided => self.is_open(key),
            Scope::Left => self.is_open(key) && self.seen.contains(&key) && !self.skipped.contains(&key),
            Scope::Picks => self.marks[&key] == Mark::Pick,
            Scope::Rejects => self.marks[&key] == Mark::Reject,
            Scope::Skipped => self.is_open(key) && self.seen.contains(&key) && self.skipped.contains(&key),
            Scope::NeverSeen => self.is_open(key) && (!self.seen.contains(&key) || (self.scope == scope && self.fresh.contains(&key))),
        }
    }

    fn shows(&self, key: Key) -> bool {
        self.shows_in(key, self.scope)
    }

    fn photos(&self) -> impl Iterator<Item = Key> + '_ {
        self.stops.iter().flatten().copied()
    }

    fn see(&mut self, key: Key) {
        if self.seen.insert(key) && self.scope == Scope::NeverSeen {
            self.fresh.insert(key);
        }
    }

    fn stage(&mut self, at: (usize, usize)) -> Moved {
        self.at = Some(at);
        self.see(self.stops[at.0][at.1]);
        self.here()
    }

    fn here(&self) -> Moved {
        self.at.map_or(Moved::Edge, |(stop, frame)| Moved::To(Place { stop: stop as u32, frame: frame as u32 }))
    }

    fn landing(&self, stop: usize) -> Option<(usize, usize)> {
        let frames = &self.stops[stop];
        let best = self.best.get(&stop).filter(|best| self.land_on_best && self.shows(**best));
        let frame = match best {
            Some(best) => frames.iter().position(|key| key == best),
            None => frames.iter().position(|key| self.shows(*key)),
        };
        frame.map(|frame| (stop, frame))
    }

    fn next_landing(&self, after: usize) -> Option<(usize, usize)> {
        (after + 1..self.stops.len()).find_map(|stop| self.landing(stop))
    }

    fn landing_before(&self, before: usize) -> Option<(usize, usize)> {
        (0..before).rev().find_map(|stop| self.landing(stop))
    }

    /// The nearest that is shown: in the same stop, else further on, else further back.
    fn near(&self, stop: usize) -> Option<(usize, usize)> {
        self.landing(stop).or_else(|| self.next_landing(stop)).or_else(|| self.landing_before(stop))
    }

    fn next_stop(&mut self) -> Moved {
        let next = self.at.and_then(|(stop, _)| self.next_landing(stop));
        if let Some(at) = next {
            return self.stage(at);
        }
        // The end card says how much is left.
        self.told = self.nothing_is_left().then(|| self.counts().skipped);
        Moved::Finished
    }

    fn walk(&mut self, forward: bool) -> Moved {
        let Some((stop, frame)) = self.at else { return Moved::Edge };
        let alone = self.stops[stop].len() == 1;
        let mut places: Vec<(usize, usize)> = self.places().filter(|at| if alone { at.0 != stop } else { at.0 == stop }).collect();
        places.retain(|at| if forward { *at > (stop, frame) } else { *at < (stop, frame) });
        places.retain(|(stop, frame)| self.shows(self.stops[*stop][*frame]));
        let to = if forward { places.first() } else { places.last() };
        to.copied().map_or(Moved::Edge, |at| self.stage(at))
    }

    fn places(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        self.stops.iter().enumerate().flat_map(|(stop, frames)| (0..frames.len()).map(move |frame| (stop, frame)))
    }

    fn set_scope(&mut self, scope: Scope, from_the_start: bool) -> Moved {
        self.fresh.clear();
        self.scope = scope;
        let Some((stop, frame)) = self.at else { return Moved::Edge };
        if !from_the_start && self.shows(self.stops[stop][frame]) {
            return self.here();
        }
        let to = if from_the_start { (0..self.stops.len()).find_map(|stop| self.landing(stop)) } else { self.near(stop) };
        to.map_or(Moved::Edge, |at| self.stage(at))
    }

    fn plan_commit(&self) -> Option<Commit> {
        let (stop, frame) = self.at?;
        let keep = self.stops[stop][frame];
        let beside = || self.stops[stop].iter().copied().filter(|key| *key != keep);
        let open: Vec<Key> = beside().filter(|key| self.is_open(*key) && self.shows(*key)).collect();
        let (exposures, reject) = if self.is_bracket[stop] { (open, Vec::new()) } else { (Vec::new(), open) };
        let hidden = beside().filter(|key| self.is_open(*key) && !self.shows(*key));
        Some(Commit {
            stop: stop as u32,
            keep,
            was_rejected: self.marks[&keep] == Mark::Reject,
            also_kept: beside().filter(|key| self.marks[key] == Mark::Pick).collect(),
            exposures,
            reject,
            left_out: hidden.chain(self.left_out[stop].iter().copied()).collect(),
            single: self.stops[stop].len() == 1,
            exposure_variation: false,
            exposure_protection_uncertain: false,
            clock_protection: None,
            protection_ticket: None,
        })
    }

    fn mark(&mut self, key: Key, mark: Mark) {
        self.marks.insert(key, mark);
        if mark == Mark::None {
            self.told = None;
        }
    }

    fn nothing_is_left(&self) -> bool {
        self.photos().all(|key| !self.is_open(key) || (self.seen.contains(&key) && self.skipped.contains(&key)))
    }

    /// The person is told once that everything is decided or skipped, and once more when the skipped ones are decided too. Not
    /// while they look through what they picked or rejected, nor about the skipped ones while they go through those.
    fn has_run_out(&mut self) -> bool {
        let skipped = self.counts().skipped;
        if matches!(self.scope, Scope::Picks | Scope::Rejects) || !self.nothing_is_left() || self.told == Some(0) {
            return false;
        }
        if skipped > 0 && (self.told.is_some() || self.scope == Scope::Skipped) {
            return false;
        }
        self.told = Some(skipped);
        true
    }

    fn decide(&mut self, key: Key, mark: Mark) -> Moved {
        self.mark(key, mark);
        if mark == Mark::None {
            return self.here();
        }
        self.board.remove(&key);
        if self.has_run_out() {
            return Moved::Finished;
        }
        if !self.auto_advance || self.staged() != Some(key) {
            return self.here();
        }
        let Some((stop, frame)) = self.at else { return Moved::Edge };
        let reviewing = matches!(self.scope, Scope::Picks | Scope::Rejects);
        let wanted = |frame: &usize| {
            let key = self.stops[stop][*frame];
            self.shows(key) && (reviewing || self.is_open(key))
        };
        let later = (frame + 1..self.stops[stop].len()).find(wanted);
        let next = if reviewing { later } else { later.or_else(|| (0..frame).find(wanted)) };
        self.go_on(stop, next)
    }

    /// To that frame of the stop, or to the next stop.
    fn go_on(&mut self, stop: usize, frame: Option<usize>) -> Moved {
        match frame {
            Some(frame) => self.stage((stop, frame)),
            None => self.next_stop(),
        }
    }

    fn commit(&mut self) -> Moved {
        let Some(commit) = self.plan_commit() else { return Moved::Edge };
        for (key, mark) in commit.marks() {
            self.mark(key, mark);
            self.board.remove(&key);
        }
        if self.has_run_out() { Moved::Finished } else { self.next_stop() }
    }

    fn skip(&mut self) -> Moved {
        let Some((stop, frame)) = self.at else { return Moved::Edge };
        let key = self.stops[stop][frame];
        if self.is_open(key) {
            self.skipped.insert(key);
            if self.has_run_out() {
                return Moved::Finished;
            }
        }
        let next = (frame + 1..self.stops[stop].len()).find(|frame| self.shows(self.stops[stop][*frame]));
        self.go_on(stop, next)
    }

    fn warm(&self, stops_ahead: usize) -> Vec<Key> {
        let Some((stop, frame)) = self.at else { return Vec::new() };
        let mut warm = vec![(stop, frame)];
        let shown = |at: &(usize, usize)| self.shows(self.stops[at.0][at.1]);
        warm.extend((frame + 1..self.stops[stop].len()).map(|frame| (stop, frame)).filter(shown));
        warm.extend((0..frame).rev().map(|frame| (stop, frame)).filter(shown));
        let ahead: Vec<_> = (stop + 1..self.stops.len()).filter_map(|stop| self.landing(stop)).take(stops_ahead).collect();
        warm.extend(&ahead);
        warm.extend(self.landing_before(stop));
        if let Some((next, landing)) = ahead.first() {
            warm.extend((0..self.stops[*next].len()).filter(|frame| frame != landing).map(|frame| (*next, frame)).filter(shown));
        }
        warm.into_iter().map(|(stop, frame)| self.stops[stop][frame]).collect()
    }

    fn drop_photos(&mut self, gone: impl Fn(Key) -> bool) {
        let staged = self.staged();
        let (mut fallbacks, mut order): (Vec<Key>, Vec<(usize, usize)>) = (Vec::new(), Vec::new());
        if let Some((stop, frame)) = self.at {
            order.extend((frame..self.stops[stop].len()).map(|frame| (stop, frame)));
            order.extend((0..frame).rev().map(|frame| (stop, frame)));
            order.extend(self.places().filter(|at| at.0 > stop));
            order.extend(self.places().filter(|at| at.0 < stop).collect::<Vec<_>>().into_iter().rev());
            fallbacks.extend(order.iter().map(|(stop, frame)| self.stops[*stop][*frame]).filter(|key| !gone(*key)));
        }
        let old = std::mem::take(&mut self.stops);
        let best = std::mem::take(&mut self.best);
        let left_out = std::mem::take(&mut self.left_out);
        let is_bracket = std::mem::take(&mut self.is_bracket);
        for (number, frames) in old.into_iter().enumerate() {
            let left: Vec<Key> = frames.iter().copied().filter(|key| !gone(*key)).collect();
            if left.is_empty() {
                continue;
            }
            // A verdict is about the frames it was made from.
            if left == frames {
                self.best.extend(best.get(&number).map(|best| (self.stops.len(), *best)));
            }
            self.left_out.push(left_out[number].iter().copied().filter(|key| !gone(*key)).collect());
            self.stops.push(left);
            self.is_bracket.push(is_bracket[number]);
        }
        self.told = self.told.filter(|_| self.nothing_is_left());
        self.come_back(staged, fallbacks.first().copied());
    }

    /// Back on the photo that was on the stage, or on what stands in for it, which has to be one that is shown.
    fn come_back(&mut self, staged: Option<Key>, to: Option<Key>) {
        self.at = None;
        let Some(to) = to else { return };
        let Some(at) = self.places().find(|(stop, frame)| self.stops[*stop][*frame] == to) else { return };
        let at = if staged == Some(to) || self.shows(to) { at } else { self.near(at.0).unwrap_or(at) };
        self.stage(at);
    }

    fn counts(&self) -> Counts {
        self.count(self.photos(), self.stops.len())
    }

    fn count(&self, photos: impl Iterator<Item = Key>, stops: usize) -> Counts {
        let mut counts = Counts { stops, ..Counts::default() };
        for key in photos {
            counts.photos += 1;
            *match self.marks[&key] {
                Mark::Pick => &mut counts.picked,
                Mark::Reject => &mut counts.rejected,
                Mark::None if !self.seen.contains(&key) => &mut counts.never_seen,
                Mark::None if self.skipped.contains(&key) => &mut counts.skipped,
                Mark::None => &mut counts.undecided,
            } += 1;
        }
        counts
    }
}

/// The run and the model of it, with what the catalog would keep: the marks before and after each gesture.
pub struct Both {
    pub run: Run,
    pub model: Model,
    undo: Vec<BTreeMap<Key, Mark>>,
    redo: Vec<BTreeMap<Key, Mark>>,
}

impl Both {
    pub fn new(stops: Stops, choice: Choice) -> Both {
        Both::with_marks(stops, |key| [Mark::None, Mark::None, Mark::Pick, Mark::Reject][choice.of(key, 4) as usize])
    }

    pub fn with_marks(stops: Stops, mark: impl Fn(Key) -> Mark) -> Both {
        let marks: BTreeMap<Key, Mark> = stops.all().iter().map(|key| (*key, mark(*key))).collect();
        let model = Model::new(&stops, marks.clone());
        Both { run: Run::new(stops, |key| marks[&key]), model, undo: Vec::new(), redo: Vec::new() }
    }

    /// The marks as the catalog holds them.
    pub fn marks(&self) -> &BTreeMap<Key, Mark> {
        &self.model.marks
    }

    fn photo(&self, number: u8) -> Option<Key> {
        let photos = self.run.stops().photos();
        self.run.stops().all().get(usize::from(number) % photos.max(1)).copied()
    }

    pub fn press(&mut self, input: Input) -> Moved {
        let stops = self.model.stops.len().max(1);
        let stop = |number: u8| usize::from(number) % stops;
        let before = self.model.marks.clone();
        let (real, model) = match input {
            Input::NextStop => (self.run.next_stop(), self.model.next_stop()),
            Input::PrevStop => {
                let to = self.model.at.and_then(|(stop, _)| self.model.landing_before(stop));
                (self.run.prev_stop(), to.map_or(Moved::Edge, |at| self.model.stage(at)))
            }
            Input::NextFrame => (self.run.next_frame(), self.model.walk(true)),
            Input::PrevFrame => (self.run.prev_frame(), self.model.walk(false)),
            Input::Skip => (self.run.skip(), self.model.skip()),
            Input::Commit => (self.run.committed(), self.model.commit()),
            Input::Decide(mark) => match self.model.staged() {
                Some(key) => (self.run.decided(key, mark, true), self.model.decide(key, mark)),
                None => return Moved::Edge,
            },
            Input::Mark(photo, mark) => match self.photo(photo) {
                Some(key) => (self.run.decided(key, mark, true), self.model.decide(key, mark)),
                None => return Moved::Edge,
            },
            Input::Scope(scope) => (self.run.set_scope(scope), self.model.set_scope(scope, false)),
            Input::Review(scope) => (self.run.review(scope), self.model.set_scope(scope, true)),
            Input::Go(number, frame) => {
                let (stop, frame) = (stop(number), usize::from(frame));
                let real = self.run.go(Place { stop: stop as u32, frame: frame as u32 });
                let there = self.model.stops.get(stop).is_some_and(|frames| frame < frames.len());
                (real, if there { self.model.stage((stop, frame)) } else { Moved::Edge })
            }
            Input::GoToStop(number) => {
                let stop = stop(number);
                let to = (stop < self.model.stops.len()).then(|| self.model.landing(stop).unwrap_or((stop, 0)));
                (self.run.go_to_stop(stop as u32), to.map_or(Moved::Edge, |at| self.model.stage(at)))
            }
            Input::Elsewhere(photo, mark) => {
                if let Some(key) = self.photo(photo) {
                    self.sync(BTreeMap::from([(key, mark)]));
                }
                self.nothing()
            }
            Input::Undo => {
                if let Some(marks) = self.undo.pop() {
                    self.redo.push(marks.keys().map(|key| (*key, before[key])).collect());
                    self.sync(marks);
                }
                self.agree(input);
                return Moved::Edge;
            }
            Input::Redo => {
                if let Some(marks) = self.redo.pop() {
                    self.undo.push(marks.keys().map(|key| (*key, before[key])).collect());
                    self.sync(marks);
                }
                self.agree(input);
                return Moved::Edge;
            }
            Input::Best(number, frame) => {
                let stop = stop(number);
                let best = self.model.stops.get(stop).and_then(|frames| frames.get(usize::from(frame))).copied();
                self.run.set_best(stop as u32, best);
                self.model.best.remove(&stop);
                self.model.best.extend(best.map(|best| (stop, best)));
                self.nothing()
            }
            Input::AutoAdvance(on) => {
                self.run.set_auto_advance(on);
                self.model.auto_advance = on;
                self.nothing()
            }
            Input::LandOnBest(on) => {
                self.run.set_land_on_best(on);
                self.model.land_on_best = on;
                self.nothing()
            }
            Input::See(number) => {
                let photos = self.model.stops.get(stop(number)).cloned().unwrap_or_default();
                self.run.see(&photos);
                photos.iter().for_each(|key| self.model.see(*key));
                self.nothing()
            }
            Input::Board(number, frame) => {
                let stop = stop(number);
                let Some(frames) = self.model.stops.get(stop).cloned() else { return Moved::Edge };
                let keep = frames[usize::from(frame) % frames.len()];
                let commit = plan(&self.run, &[Keep { stop: stop as u32, keep: vec![keep] }]);
                let real = self.run.marked_on_board(commit.marks());
                for key in frames {
                    let mark = match self.model.marks[&key] {
                        Mark::Pick => continue,
                        _ if key == keep => Mark::Pick,
                        Mark::None if self.model.shows(key) => Mark::Reject,
                        _ => continue,
                    };
                    self.model.see(key);
                    self.model.mark(key, mark);
                    self.model.board.insert(key, mark);
                }
                let told = |finished| if finished { Moved::Finished } else { Moved::Edge };
                (told(real), told(self.model.has_run_out()))
            }
            Input::Drop(each) => {
                let gone = |key: Key| key.is_multiple_of(u64::from(each));
                self.run.drop_photos(&gone);
                self.model.drop_photos(gone);
                self.undo.clear();
                self.redo.clear();
                self.nothing()
            }
            Input::Leave => {
                let written = serde_json::to_string(&self.run.save()).unwrap();
                let saved: Saved = serde_json::from_str(&written).unwrap();
                self.run = Run::restore(self.run.stops().clone(), &saved, |key| self.model.marks[&key]);
                assert_eq!(self.run.save(), saved);
                // Recommendations are measured again, not kept, and there is nothing to undo.
                self.model.best.clear();
                self.model.board.retain(|key, mark| self.model.marks[key] == *mark);
                self.undo.clear();
                self.redo.clear();
                self.nothing()
            }
        };
        assert_eq!(real, model, "{input:?}");
        let changed: BTreeMap<Key, Mark> = before.into_iter().filter(|(key, mark)| self.model.marks[key] != *mark).collect();
        if !changed.is_empty() {
            self.undo.push(changed);
            self.redo.clear();
        }
        self.agree(input);
        real
    }

    fn sync(&mut self, marks: BTreeMap<Key, Mark>) {
        self.run.sync(&marks.keys().copied().collect::<Vec<_>>(), |key| marks[&key]);
        for (key, mark) in marks {
            // A note of the board counts only while the mark is the one that was made there.
            self.model.mark(key, mark);
        }
    }

    /// Inputs that do not move.
    fn nothing(&self) -> (Moved, Moved) {
        (Moved::Edge, Moved::Edge)
    }

    /// Whatever can be asked, both say the same.
    fn agree(&self, after: Input) {
        let (run, model) = (&self.run, &self.model);
        assert_eq!((run.staged(), run.scope()), (model.staged(), model.scope), "{after:?}");
        assert_eq!(model.at.unwrap_or_default(), (run.place().stop as usize, run.place().frame as usize));
        assert_eq!(*run.counts(), model.counts(), "{after:?}");
        assert_eq!(run.plan_commit(), model.plan_commit(), "{after:?}");
        assert_eq!((run.warm(3), run.warm(0)), (model.warm(3), model.warm(0)), "{after:?}");
        for limit in [0, 1, 7] {
            assert_eq!(run.warm_bounded(3, limit), model.warm(3).into_iter().take(limit).collect::<Vec<_>>(), "{after:?}");
        }
        for key in model.photos() {
            let known = (model.marks[&key], model.seen.contains(&key), model.is_open(key) && model.skipped.contains(&key), model.shows(key));
            assert_eq!((run.mark(key).unwrap(), run.is_seen(key), run.is_skipped(key), run.shows(key)), known, "{key} after {after:?}");
        }
        for (stop, frames) in model.stops.iter().enumerate() {
            assert_eq!(run.stops().frames(stop), frames);
            assert_eq!(run.counts_of(stop), model.count(frames.iter().copied(), 1));
            assert_eq!(run.best(stop as u32), model.best.get(&stop).copied());
        }
        for scope in SCOPES {
            assert_eq!(run.how_many(scope), model.photos().filter(|key| model.shows_in(*key, scope)).count(), "{scope:?} after {after:?}");
        }
        assert_eq!(run.shown(), run.how_many(run.scope()));
        let open = |stop: &&Vec<Key>| stop.iter().any(|key| model.is_open(*key));
        let work = (model.stops.iter().filter(open).count(), model.stops.iter().filter(open).filter(|stop| stop.len() > 1).count());
        assert_eq!((run.work_left().total(), run.work_left().stacks()), work, "{after:?}");
        let on_board = model.photos().filter(|key| !model.is_open(*key) && model.board.get(key) == Some(&model.marks[key])).count();
        assert_eq!(run.decided_on_board(), on_board, "{after:?}");
    }
}
