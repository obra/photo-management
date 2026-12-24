use std::collections::{BTreeMap, BTreeSet};

use lightcraft_cull::Key;
use lightcraft_cull::run::{Arm, Counts, Mark, Moved, Place, Press, Run, Saved, Scope};
use lightcraft_cull::stops::{Rules, Shot, Stops, restrict, split};
use proptest::prelude::{Just, Strategy, any, prop, prop_assert, prop_assert_eq, prop_oneof, proptest};

use crate::library::{Choice, Library, choice, library, small_rules};

const SCOPES: [Scope; 6] = [Scope::All, Scope::Undecided, Scope::Picks, Scope::Rejects, Scope::Skipped, Scope::NeverSeen];

/// Stops with these many photos, whose ids are 10, 11, … for the first stop, 20, 21, … for the second.
pub fn stops_of(sizes: &[usize]) -> Stops {
    let shots = sizes.iter().enumerate().flat_map(|(stop, size)| {
        (0..*size).map(move |frame| Shot {
            key: (stop as u64 + 1) * 10 + frame as u64,
            at_ms: Some(stop as i64 * 3_600_000 + frame as i64 * 100),
            ..Shot::default()
        })
    });
    split(&shots.collect::<Vec<_>>(), &Rules::default(), &|_, _| None)
}

pub fn run_of(sizes: &[usize]) -> Run {
    Run::new(stops_of(sizes), |_| Mark::None)
}

#[derive(Clone, Debug)]
enum Key_ {
    NextStop,
    PrevStop,
    NextFrame,
    PrevFrame,
    Skip,
    Commit,
    Decide(Mark),
    Scope(Scope),
    Review(Scope),
    Go(u8, u8),
    Elsewhere(u8, Mark),
    Best(u8, u8),
    AutoAdvance(bool),
}

fn keys() -> impl Strategy<Value = Vec<Key_>> {
    let mark = prop_oneof![Just(Mark::None), Just(Mark::Pick), Just(Mark::Reject)];
    let scope = prop::sample::select(SCOPES.to_vec());
    let key = prop_oneof![
        4 => Just(Key_::NextStop),
        2 => Just(Key_::PrevStop),
        3 => Just(Key_::NextFrame),
        2 => Just(Key_::PrevFrame),
        2 => Just(Key_::Skip),
        3 => Just(Key_::Commit),
        4 => mark.clone().prop_map(Key_::Decide),
        1 => scope.clone().prop_map(Key_::Scope),
        1 => scope.prop_map(Key_::Review),
        1 => any::<(u8, u8)>().prop_map(|(stop, frame)| Key_::Go(stop, frame % 8)),
        1 => (any::<u8>(), mark).prop_map(|(photo, mark)| Key_::Elsewhere(photo, mark)),
        2 => any::<(u8, u8)>().prop_map(|(stop, frame)| Key_::Best(stop, frame % 6)),
        1 => any::<bool>().prop_map(Key_::AutoAdvance),
    ];
    prop::collection::vec(key, 0..60)
}

/// The run beside a plain list of what the catalog holds, which is worked out without the run's help.
struct Both {
    run: Run,
    marks: BTreeMap<Key, Mark>,
    seen: BTreeSet<Key>,
    skipped: BTreeSet<Key>,
}

impl Both {
    fn new(stops: Stops, choice: Choice) -> Both {
        let marks: BTreeMap<Key, Mark> =
            stops.all().iter().map(|key| (*key, [Mark::None, Mark::None, Mark::Pick, Mark::Reject][choice.of(*key, 4) as usize])).collect();
        let run = Run::new(stops, |key| marks[&key]);
        let seen = run.staged().into_iter().collect();
        Both { run, marks, seen, skipped: BTreeSet::new() }
    }

    fn press(&mut self, key: &Key_) -> Moved {
        let stops = self.run.stops().len().max(1);
        let staged = self.run.staged();
        let moved = match *key {
            Key_::NextStop => self.run.next_stop(),
            Key_::PrevStop => self.run.prev_stop(),
            Key_::NextFrame => self.run.next_frame(),
            Key_::PrevFrame => self.run.prev_frame(),
            Key_::Scope(scope) => self.run.set_scope(scope),
            Key_::Review(scope) => self.run.review(scope),
            Key_::Go(stop, frame) => self.run.go(Place { stop: u32::from(stop) % stops as u32, frame: u32::from(frame) }),
            Key_::Skip => {
                self.skipped.extend(staged.filter(|key| self.marks[key] == Mark::None));
                self.run.skip()
            }
            Key_::Commit => {
                if let Some(commit) = self.run.plan_commit() {
                    self.marks.extend(commit.marks());
                }
                self.run.committed()
            }
            Key_::Decide(mark) => match staged {
                Some(key) => {
                    self.marks.insert(key, mark);
                    self.run.decided(key, mark, true)
                }
                None => Moved::Edge,
            },
            Key_::Elsewhere(photo, mark) => {
                if let Some(key) = self.run.stops().all().get(usize::from(photo)).copied() {
                    self.marks.insert(key, mark);
                    self.run.sync(&[key], |key| self.marks[&key]);
                }
                Moved::Edge
            }
            Key_::Best(stop, frame) => {
                let stop = u32::from(stop) % stops as u32;
                self.run.set_best(stop, self.run.stops().frames(stop as usize).get(usize::from(frame)).copied());
                Moved::Edge
            }
            Key_::AutoAdvance(on) => {
                self.run.set_auto_advance(on);
                Moved::Edge
            }
        };
        self.seen.extend(self.run.staged());
        moved
    }

    /// The counts, by looking at every photo.
    fn recount(&self) -> Counts {
        let mut counts = Counts { photos: self.marks.len(), stops: self.run.stops().len(), ..Counts::default() };
        for (key, mark) in &self.marks {
            *match mark {
                Mark::Pick => &mut counts.picked,
                Mark::Reject => &mut counts.rejected,
                Mark::None if !self.seen.contains(key) => &mut counts.never_seen,
                Mark::None if self.skipped.contains(key) => &mut counts.skipped,
                Mark::None => &mut counts.undecided,
            } += 1;
        }
        counts
    }

    fn work(&self) -> usize {
        let stops = self.run.stops();
        (0..stops.len()).filter(|stop| stops.frames(*stop).iter().any(|key| self.marks[key] == Mark::None)).count()
    }
}

proptest! {
    #[test]
    fn counts_always_match_a_recount(library in library(50), choice in choice(), keys in keys()) {
        let mut both = Both::new(library.split(&small_rules()), choice);
        for key in keys {
            both.press(&key);
            let counts = *both.run.counts();
            prop_assert_eq!(counts, both.recount(), "after {:?}", key);
            prop_assert_eq!(counts.picked + counts.rejected + counts.never_seen + counts.skipped + counts.undecided, counts.photos);
            prop_assert_eq!(both.run.work_left().total(), both.work());
            let by_stop = (0..both.run.stops().len()).map(|stop| both.run.counts_of(stop));
            prop_assert_eq!(by_stop.map(|stop| stop.to_go()).sum::<usize>(), counts.to_go());
            prop_assert_eq!(both.run.shown(), both.run.stops().all().iter().filter(|key| both.run.shows(**key)).count());
        }
    }

    #[test]
    fn no_scope_can_trap_the_walk(library in library(50), choice in choice(), keys in keys(), scope in prop::sample::select(SCOPES.to_vec())) {
        let mut both = Both::new(library.split(&small_rules()), choice);
        for key in keys {
            both.press(&key);
        }
        if both.run.stops().is_empty() {
            return Ok(());
        }
        // Every key that goes forward comes to the end, whatever is decided on the way.
        for forward in [Key_::NextStop, Key_::Skip, Key_::Decide(Mark::Pick), Key_::Commit] {
            both.run.set_auto_advance(true);
            both.run.review(scope);
            let mut steps = 0;
            while both.press(&forward) != Moved::Finished {
                steps += 1;
                prop_assert!(steps <= both.marks.len() + 1, "{forward:?} goes round in {scope:?}");
            }
        }
    }

    #[test]
    fn next_then_previous_returns(library in library(50), choice in choice(), keys in keys(), scope in prop::sample::select(SCOPES.to_vec())) {
        let mut both = Both::new(library.split(&small_rules()), choice);
        for key in keys {
            both.press(&key);
        }
        both.run.review(scope);
        while both.run.staged().is_some_and(|key| both.run.shows(key)) {
            let (place, stack) = (both.run.place(), both.run.stops().is_stack(both.run.place().stop as usize));
            if stack && matches!(both.run.next_frame(), Moved::To(_)) {
                prop_assert_eq!(both.run.prev_frame(), Moved::To(place));
            }
            if both.run.next_stop() == Moved::Finished {
                prop_assert_eq!(both.run.place(), place);
                break;
            }
            // Back is into the same stop, entered the way it always is.
            let back = both.run.prev_stop();
            prop_assert_eq!(back, Moved::To(both.run.place()));
            prop_assert_eq!(both.run.place().stop, place.stop);
            both.run.next_stop();
        }
    }

    #[test]
    fn a_walk_over_everything_enters_every_stop_once_in_order(library in library(50)) {
        let mut run = Run::new(library.split(&small_rules()), |_| Mark::None);
        let mut entered: Vec<u32> = run.staged().map(|_| run.place().stop).into_iter().collect();
        while let Moved::To(place) = run.next_stop() {
            entered.push(place.stop);
        }
        prop_assert!(entered.into_iter().eq(0..run.stops().len() as u32));
    }

    #[test]
    fn a_commit_touches_its_own_stop_and_nothing_that_is_hidden(
        library in library(50), choice in choice(), keys in keys(), sieve in choice(), scope in prop::sample::select(SCOPES.to_vec()),
    ) {
        let all = library.split(&small_rules());
        let stops = restrict(&all, &|key| sieve.of(key, 4) > 0);
        let mut both = Both::new(stops, choice);
        for key in keys {
            both.press(&key);
        }
        both.run.set_scope(scope);
        let Some(commit) = both.run.plan_commit() else { return Ok(()) };
        let own: BTreeSet<Key> = both.run.stops().frames(commit.stop as usize).iter().copied().collect();
        prop_assert_eq!(Some(commit.keep), both.run.staged());
        for (key, mark) in commit.marks() {
            prop_assert!(own.contains(&key));
            prop_assert!(key == commit.keep || (mark == Mark::Reject && both.marks[&key] == Mark::None && both.run.shows(key)));
        }
        prop_assert!(commit.also_kept.iter().all(|key| both.marks[key] == Mark::Pick));

        // Everything that was undecided in the library's stop is accounted for: kept, rejected or left out.
        let whole: BTreeSet<Key> = all.frames(all.stop_of(commit.keep).unwrap()).iter().copied().collect();
        let mut told: BTreeSet<Key> = commit.reject.iter().chain(&commit.also_kept).chain(&commit.left_out).copied().collect();
        told.insert(commit.keep);
        let silent: Vec<_> = whole.difference(&told).collect();
        prop_assert!(silent.iter().all(|key| both.marks[*key] == Mark::Reject));

        let before = both.marks.clone();
        both.press(&Key_::Commit);
        for (key, mark) in &both.marks {
            prop_assert!(own.contains(key) || before[key] == *mark);
            prop_assert_eq!(both.run.mark(*key), Some(*mark));
        }
    }

    #[test]
    fn a_saved_run_comes_back_as_it_was(library in library(50), choice in choice(), before in keys(), after in keys()) {
        let mut both = Both::new(library.split(&small_rules()), choice);
        for key in before {
            both.press(&key);
        }
        let written = serde_json::to_string(&both.run.save()).unwrap();
        let saved: Saved = serde_json::from_str(&written).unwrap();
        let marks = both.marks.clone();
        let mut back = Run::restore(both.run.stops().clone(), &saved, |key| marks[&key]);
        // Recommendations are measured again, not kept.
        for stop in 0..both.run.stops().len() as u32 {
            back.set_best(stop, both.run.best(stop));
        }
        let mut other = Both { run: back, marks: both.marks.clone(), seen: both.seen.clone(), skipped: both.skipped.clone() };
        prop_assert_eq!(other.run.save(), saved);
        // Nobody can tell the two apart from here on.
        for key in after {
            prop_assert_eq!(both.press(&key), other.press(&key));
            prop_assert_eq!(both.run.staged(), other.run.staged());
            prop_assert_eq!(both.run.counts(), other.run.counts());
            prop_assert_eq!(both.run.warm(3), other.run.warm(3));
        }
    }

    #[test]
    fn a_run_survives_what_happened_to_its_photos(
        library in library(50), choice in choice(), keys in keys(), gone in choice(), regroup in choice(),
    ) {
        let mut both = Both::new(library.split(&small_rules()), choice);
        for key in keys {
            both.press(&key);
        }
        let saved = both.run.save();
        let is_gone = |key: Key| gone.of(key, 3) == 0;
        // While the run was closed some photos went, some came, and stacks were made and undone by hand.
        let mut now = Library::default();
        for (key, shot) in &library.shots {
            if !is_gone(*key) {
                now.shots.insert(*key, Shot { hand: (regroup.of(*key, 5) == 0).then_some(1), ..*shot });
            }
        }
        for new in 1_000..1_004 {
            now.shots.insert(new, Shot { key: new, at_ms: Some(new as i64 * 60_000), ..Shot::default() });
        }
        let run = Run::restore(now.split(&small_rules()), &saved, |key| both.marks.get(&key).copied().unwrap_or_default());
        match saved.photo {
            Some(photo) if now.shots.contains_key(&photo) => prop_assert_eq!(run.staged(), Some(photo)),
            _ => prop_assert!(run.staged().is_some()),
        }
        for key in now.shots.keys() {
            prop_assert!(!both.run.is_seen(*key) || run.is_seen(*key));
            prop_assert_eq!(both.run.is_skipped(*key), run.is_skipped(*key));
        }

        // The same while it is open.
        let stops = both.run.stops().clone();
        let staged = both.run.staged();
        both.run.drop_photos(&is_gone);
        prop_assert!(both.run.stops().all().iter().eq(stops.all().iter().filter(|key| !is_gone(**key))));
        both.marks.retain(|key, _| !is_gone(*key));
        both.seen.extend(both.run.staged());
        prop_assert_eq!(*both.run.counts(), both.recount());
        let own = stops.frames(staged.and_then(|key| stops.stop_of(key)).unwrap_or(0));
        let left: Vec<Key> = own.iter().copied().filter(|key| !is_gone(*key)).collect();
        if let Some(staged) = staged.filter(|key| !is_gone(*key)) {
            prop_assert_eq!(both.run.staged(), Some(staged));
        } else if !left.is_empty() {
            prop_assert!(left.contains(&both.run.staged().unwrap()));
        }
    }
}

fn place(stop: u32, frame: u32) -> Moved {
    Moved::To(Place { stop, frame })
}

#[test]
fn a_stop_is_entered_at_its_recommended_frame_unless_that_is_hidden_or_not_wanted() {
    let mut run = run_of(&[1, 4, 4]);
    run.set_best(1, Some(22));
    assert_eq!(run.next_stop(), place(1, 2));
    run.decided(22, Mark::Reject, false);
    run.set_scope(Scope::Undecided);
    run.prev_stop();
    assert_eq!(run.next_stop(), place(1, 0));
    run.set_scope(Scope::All);
    run.prev_stop();
    run.set_land_on_best(false);
    assert_eq!(run.next_stop(), place(1, 0));
    // A photo of another stop is no recommendation, and a verdict that is taken back is gone.
    run.set_best(2, Some(22));
    assert_eq!(run.best(2), None);
    run.set_best(1, None);
    assert_eq!(run.best(1), None);
}

#[test]
fn frames_stop_at_the_ends_of_a_stack_but_single_photos_walk_on() {
    let mut run = run_of(&[1, 1, 3, 1]);
    assert_eq!([run.next_frame(), run.next_frame(), run.next_frame(), run.next_frame()], [place(1, 0), place(2, 0), place(2, 1), place(2, 2)]);
    assert_eq!(run.next_frame(), Moved::Edge);
    assert_eq!(run.next_stop(), place(3, 0));
    assert_eq!(run.next_frame(), Moved::Edge);
    assert_eq!(run.prev_frame(), place(2, 2));
}

#[test]
fn deciding_goes_on_to_what_is_undecided_in_the_stack_then_wraps_then_leaves() {
    let mut run = run_of(&[4, 1]);
    run.go_to(12);
    assert_eq!(run.decided(12, Mark::Pick, true), place(0, 3));
    assert_eq!(run.decided(13, Mark::Reject, true), place(0, 0));
    assert_eq!(run.decided(10, Mark::Reject, true), place(0, 1));
    assert_eq!(run.decided(11, Mark::None, true), place(0, 1), "clearing never moves on");
    assert_eq!(run.decided(11, Mark::Reject, true), place(1, 0));
    run.set_auto_advance(false);
    assert_eq!(run.decided(20, Mark::Pick, true), Moved::Finished, "nothing is left to decide");
    assert_eq!(run.decided(20, Mark::Reject, true), place(1, 0), "and that is said once");
}

#[test]
fn a_mark_on_another_photo_does_not_move_the_stage() {
    let mut run = run_of(&[3, 1]);
    assert_eq!(run.decided(12, Mark::Reject, true), place(0, 0));
    assert_eq!(run.mark(12), Some(Mark::Reject));
}

#[test]
fn return_keeps_the_staged_frame_and_earlier_picks_and_rejects_the_rest() {
    let mut run = run_of(&[5, 1]);
    run.sync(&[10, 11, 14], |key| if key == 14 { Mark::Pick } else { Mark::Reject });
    run.go_to(11);
    let commit = run.plan_commit().unwrap();
    assert_eq!((commit.keep, commit.was_rejected, commit.single), (11, true, false));
    assert_eq!((commit.also_kept, commit.reject, commit.left_out), (vec![14], vec![12, 13], vec![]), "a photo rejected before is no news");
    assert_eq!(run.committed(), place(1, 0));
    assert_eq!((run.counts().picked, run.counts().rejected), (2, 3));
    // A photo on its own: pick and go on.
    let commit = run.plan_commit().unwrap();
    assert!(commit.single && commit.reject.is_empty());
    assert_eq!(run.committed(), Moved::Finished);
}

#[test]
fn return_leaves_alone_what_the_person_cannot_see() {
    // Reviewing the skipped ones: the others of the stack are hidden, and stay undecided.
    let mut run = run_of(&[4, 1]);
    run.skip();
    run.skip();
    run.review(Scope::Skipped);
    let commit = run.plan_commit().unwrap();
    assert_eq!((commit.keep, commit.reject, commit.left_out), (10, vec![11], vec![12, 13]));
    // A search left part of the stack out of the run.
    let stops = restrict(&stops_of(&[3, 2]), &|key| key != 11);
    let commit = Run::new(stops, |_| Mark::None).plan_commit().unwrap();
    assert_eq!((commit.reject, commit.left_out), (vec![12], vec![11]));
}

#[test]
fn skipping_never_decides_and_a_skipped_photo_can_be_looked_at_again() {
    let mut run = run_of(&[2, 1, 1]);
    assert_eq!([run.skip(), run.skip()], [place(0, 1), place(1, 0)]);
    run.decided(20, Mark::Pick, true);
    assert_eq!(run.skip(), Moved::Finished);
    assert_eq!((run.counts().skipped, run.counts().picked), (3, 1));
    assert_eq!(run.review(Scope::Skipped), place(0, 0));
    assert_eq!(run.decided(10, Mark::Reject, true), place(0, 1));
    // A decided photo that is passed with Space is not skipped.
    run.go_to(20);
    run.skip();
    assert!(!run.is_skipped(20));
}

#[test]
fn what_was_never_seen_can_be_walked_back_and_forth() {
    let mut run = run_of(&[1, 3, 1, 1]);
    run.go_to(40);
    assert_eq!(run.review(Scope::NeverSeen), place(1, 0));
    assert_eq!((run.shown(), run.counts().never_seen), (4, 3));
    assert_eq!(run.next_stop(), place(2, 0));
    assert_eq!(run.prev_stop(), place(1, 0), "seeing it does not take it away");
    run.set_scope(Scope::All);
    assert_eq!(run.how_many(Scope::NeverSeen), 2, "but the next look starts from what is left");
}

#[test]
fn choosing_a_scope_brings_on_the_nearest_photo_it_shows() {
    let mut run = run_of(&[2, 2, 2]);
    run.sync(&[10, 31], |_| Mark::Pick);
    run.go_to(20);
    assert_eq!(run.set_scope(Scope::Picks), place(2, 1));
    run.decided(31, Mark::None, true);
    assert_eq!(run.set_scope(Scope::Picks), place(0, 0));
    assert_eq!(run.set_scope(Scope::Rejects), Moved::Edge);
    assert_eq!((run.shown(), run.next_stop(), run.prev_stop()), (0, Moved::Finished, Moved::Edge));
    assert_eq!(run.set_scope(Scope::All), place(0, 0));
}

#[test]
fn reviewing_picks_goes_from_pick_to_pick() {
    let mut run = run_of(&[4, 2]);
    run.sync(&[10, 12, 13, 21], |_| Mark::Pick);
    run.review(Scope::Picks);
    assert_eq!(run.decided(10, Mark::Pick, true), place(0, 2));
    assert_eq!(run.decided(12, Mark::Reject, true), place(0, 3));
    assert_eq!(run.decided(13, Mark::Reject, true), place(1, 1));
}

#[test]
fn undo_from_outside_puts_back_marks_counts_and_place() {
    let mut run = run_of(&[3, 1]);
    let (counts, place) = (*run.counts(), run.place());
    let changed: Vec<Key> = run.plan_commit().unwrap().marks().map(|(key, _)| key).collect();
    run.committed();
    run.sync(&changed, |_| Mark::None);
    assert_eq!(run.go(place), Moved::To(place));
    // The photo that came on after the commit has been seen since; nothing else is different.
    assert_eq!(*run.counts(), Counts { never_seen: counts.never_seen - 1, undecided: counts.undecided + 1, ..counts });
}

#[test]
fn what_is_made_ready_is_what_is_needed_soonest() {
    let mut run = run_of(&[3, 5, 2, 4, 1, 1]);
    run.set_best(2, Some(31));
    run.set_best(0, Some(11));
    run.go_to(22);
    assert_eq!(run.warm(3), [22, 23, 24, 21, 20, 31, 40, 50, 11, 30]);
    // What the scope hides is not visited, so it is not made.
    run.sync(&[23, 31, 50], |_| Mark::Reject);
    run.set_scope(Scope::Undecided);
    assert_eq!(run.warm(3), [22, 24, 21, 20, 30, 40, 60, 11]);
}

#[test]
fn the_position_reads_as_people_count() {
    let mut run = run_of(&[1, 3, 1, 4]);
    run.go_to(42);
    let at = run.position();
    assert_eq!((at.photo, at.photos, at.stop, at.stops), (8, 9, 4, 4));
    assert_eq!((at.stack, at.stacks, at.frame, at.frames), (Some(2), 2, 3, 4));
    run.go_to(30);
    assert_eq!((run.position().stack, run.position().frames), (None, 1));
}

#[test]
fn splitting_a_stack_in_the_middle_of_a_run_keeps_everything_else() {
    let mut run = run_of(&[4, 2]);
    run.set_best(1, Some(21));
    run.decided(10, Mark::Pick, true);
    run.skip();
    run.go_to(12);
    let mut shots: Vec<Shot> =
        run.stops().all().iter().map(|key| Shot { key: *key, at_ms: Some(*key as i64), hand: Some(*key as u32 / 10), ..Shot::default() }).collect();
    for shot in &mut shots {
        shot.hand = if shot.key == 12 || shot.key == 13 { Some(9) } else { shot.hand };
    }
    run.restack(split(&shots, &Rules::default(), &|_, _| None));
    assert_eq!((run.staged(), run.place()), (Some(12), Place { stop: 1, frame: 0 }));
    assert!(run.mark(10) == Some(Mark::Pick) && run.is_skipped(11) && run.best(2) == Some(21));
}

#[test]
fn a_run_without_photos_does_nothing_and_does_it_safely() {
    let mut run = Run::new(Stops::default(), |_| Mark::None);
    assert_eq!((run.staged(), run.plan_commit(), run.warm(3)), (None, None, vec![]));
    assert_eq!(
        [run.next_stop(), run.prev_stop(), run.next_frame(), run.committed(), run.go_to(1)],
        [Moved::Finished, Moved::Edge, Moved::Edge, Moved::Edge, Moved::Edge]
    );
    let mut run = run_of(&[1]);
    run.drop_photos(&|_| true);
    assert_eq!((run.staged(), run.counts().photos), (None, 0));
}

#[test]
fn a_run_whose_neighbourhood_is_gone_comes_back_to_the_nearest_time() {
    let mut run = run_of(&[1; 200]);
    run.go(Place { stop: 100, frame: 0 });
    let saved = run.save();
    let left = restrict(run.stops(), &|key| !(100..=1_800).contains(&key));
    let back = Run::restore(left, &saved, |_| Mark::None);
    assert_eq!(back.staged(), Some(1_810));
}

#[test]
fn return_waits_for_the_photo_it_was_pressed_on_and_for_no_other() {
    let mut arm = Arm::default();
    assert_eq!(arm.press(7, true), Press::Fire);
    assert_eq!(arm.press(7, false), Press::Armed);
    assert!(!arm.landed(8), "another photo landing is nothing to it");
    assert!(arm.landed(7) && !arm.landed(7), "it fires once");
    arm.press(7, false);
    assert!(arm.disarm() && !arm.landed(7));
    arm.press(7, false);
    assert!(!arm.staged(Some(7)) && arm.staged(Some(8)) && !arm.landed(7));
}
