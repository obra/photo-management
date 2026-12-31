use std::collections::BTreeSet;

use lightcraft_cull::Key;
use lightcraft_cull::run::{Arm, Counts, Mark, Moved, Place, Press, Run, Scope};
use lightcraft_cull::stops::{Rules, Shot, Stops, Why, restrict, split};
use proptest::prelude::{prop, prop_assert, prop_assert_eq, proptest};

use crate::library::{Library, choice, library, small_rules};
use crate::model::{Both, Input, SCOPES, inputs};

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

/// A stop of so many photos at the exposures of `biases`, over and over, then a photo that stands alone. The ids go from 1.
pub fn at_exposures(biases: &[i8], count: usize) -> Stops {
    let of = |key: u64, at_ms, bias| Shot { key, at_ms: Some(at_ms), bias_thirds: Some(bias), ..Shot::default() };
    let mut shots: Vec<Shot> = (0..count).map(|i| of(i as u64 + 1, i as i64 * 200, biases[i % biases.len()])).collect();
    shots.push(of(count as u64 + 1, 3_600_000, 0));
    split(&shots, &Rules::default(), &|_, _| None)
}

proptest! {
    #[test]
    fn whatever_happens_the_run_is_as_the_design_says(
        library in library(50), choice in choice(), sieve in choice(), inputs in inputs(60),
    ) {
        let stops = restrict(&library.split(&small_rules()), &|key| sieve.of(key, 6) > 0);
        let mut both = Both::new(stops, choice);
        for input in inputs {
            both.press(input);
            let counts = both.run.counts();
            prop_assert_eq!(counts.picked + counts.rejected + counts.never_seen + counts.skipped + counts.undecided, counts.photos);
        }
    }

    #[test]
    fn no_scope_can_trap_the_walk(library in library(50), choice in choice(), inputs in inputs(30), scope in prop::sample::select(SCOPES.to_vec())) {
        let mut both = Both::new(library.split(&small_rules()), choice);
        for input in inputs {
            both.press(input);
        }
        if both.run.stops().is_empty() {
            return Ok(());
        }
        // Every key that goes forward comes to the end, whatever is decided on the way.
        for forward in [Input::NextStop, Input::Skip, Input::Decide(Mark::Pick), Input::Commit] {
            both.press(Input::AutoAdvance(true));
            both.press(Input::Review(scope));
            let mut steps = 0;
            while both.press(forward) != Moved::Finished {
                steps += 1;
                prop_assert!(steps <= both.marks().len() + 1, "{forward:?} goes round in {scope:?}");
            }
        }
    }

    #[test]
    fn next_then_previous_returns(library in library(50), choice in choice(), inputs in inputs(30), scope in prop::sample::select(SCOPES.to_vec())) {
        let mut both = Both::new(library.split(&small_rules()), choice);
        for input in inputs {
            both.press(input);
        }
        both.press(Input::Review(scope));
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
        library in library(50), choice in choice(), inputs in inputs(30), sieve in choice(), scope in prop::sample::select(SCOPES.to_vec()),
    ) {
        let all = library.split(&small_rules());
        let stops = restrict(&all, &|key| sieve.of(key, 4) > 0);
        let mut both = Both::new(stops, choice);
        for input in inputs.into_iter().filter(|input| !matches!(input, Input::Drop(_))) {
            both.press(input);
        }
        both.press(Input::Scope(scope));
        let Some(commit) = both.run.plan_commit() else { return Ok(()) };
        let own: BTreeSet<Key> = both.run.stops().frames(commit.stop as usize).iter().copied().collect();
        prop_assert_eq!(Some(commit.keep), both.run.staged());
        // (a bracket is kept whole)
        let beside = if both.run.stops().why(commit.stop as usize) == Why::Bracket { Mark::Pick } else { Mark::Reject };
        for (key, mark) in commit.marks() {
            prop_assert!(own.contains(&key));
            prop_assert!(key == commit.keep || (mark == beside && both.marks()[&key] == Mark::None && both.run.shows(key)));
        }
        prop_assert!(commit.also_kept.iter().all(|key| both.marks()[key] == Mark::Pick));

        // Everything that was undecided in the library's stop is accounted for: kept, kept with its bracket, rejected or left out.
        let whole: BTreeSet<Key> = all.frames(all.stop_of(commit.keep).unwrap()).iter().copied().collect();
        let told: BTreeSet<Key> = commit.marks().map(|(key, _)| key).chain(commit.also_kept.iter().chain(&commit.left_out).copied()).collect();
        prop_assert!(whole.difference(&told).all(|key| both.marks()[key] == Mark::Reject));

        let before = both.marks().clone();
        both.press(Input::Commit);
        for (key, mark) in both.marks() {
            prop_assert!(own.contains(key) || before[key] == *mark);
        }
    }

    #[test]
    fn a_run_survives_what_happened_to_its_photos_while_it_was_closed(
        library in library(50), choice in choice(), inputs in inputs(40), gone in choice(), regroup in choice(),
    ) {
        let mut both = Both::new(library.split(&small_rules()), choice);
        for input in inputs.into_iter().filter(|input| !matches!(input, Input::Drop(_))) {
            both.press(input);
        }
        let saved = both.run.save();
        // Some photos went, some came, and stacks were made and undone by hand.
        let mut now = Library::default();
        for (key, shot) in library.shots.iter().filter(|(key, _)| gone.of(**key, 2) > 0) {
            now.shots.insert(*key, Shot { hand: (regroup.of(*key, 5) == 0).then_some(1), ..*shot });
        }
        for new in 1_000..1_004 {
            now.shots.insert(new, Shot { key: new, at_ms: Some(new as i64 * 60_000), ..Shot::default() });
        }
        let run = Run::restore(now.split(&small_rules()), &saved, |key| both.marks().get(&key).copied().unwrap_or_default());
        match saved.photo {
            Some(photo) if now.shots.contains_key(&photo) => prop_assert_eq!(run.staged(), Some(photo)),
            _ => prop_assert!(run.shown() == 0 || run.shows(run.staged().unwrap()), "what stands in for it is one of those that are shown"),
        }
        for key in now.shots.keys().filter(|key| Some(**key) != run.staged()) {
            prop_assert_eq!(both.run.is_seen(*key), run.is_seen(*key));
            prop_assert_eq!(both.run.is_skipped(*key), run.is_skipped(*key));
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
fn what_is_left_is_found_however_far_away_it_is() {
    // Photos that stand alone around a stack made by hand of a whole folder, nearly all of them decided.
    let shots: Vec<Shot> = (0..5_000)
        .map(|key| Shot { key, at_ms: Some(key as i64 * 60_000), hand: (1_500..4_000).contains(&key).then_some(1), ..Shot::default() })
        .collect();
    let open = [3, 1_023, 1_024, 1_600, 3_900, 3_901, 4_999];
    let stops = split(&shots, &Rules::default(), &|_, _| None);
    let mut both = Both::with_marks(stops, |key| if open.contains(&key) { Mark::None } else { Mark::Reject });
    both.press(Input::Scope(Scope::Undecided));
    let there: Vec<Key> = std::iter::from_fn(|| (both.press(Input::NextStop) != Moved::Finished).then(|| both.run.staged().unwrap())).collect();
    assert_eq!(there, [1_023, 1_024, 1_600, 4_999]);
    for input in
        [Input::PrevStop, Input::NextFrame, Input::NextFrame, Input::PrevFrame, Input::PrevFrame, Input::Skip, Input::Commit, Input::PrevStop]
    {
        both.press(input);
    }
    both.press(Input::Review(Scope::Skipped));
    both.press(Input::Decide(Mark::Pick));
    both.press(Input::Review(Scope::Picks));
    both.press(Input::NextStop);
    both.press(Input::PrevStop);
}

#[test]
fn the_end_comes_when_everything_is_decided_or_skipped() {
    let mut run = run_of(&[1, 1, 1, 1, 1]);
    assert_eq!([run.skip(), run.skip()], [place(1, 0), place(2, 0)]);
    run.sync(&[40, 50], |_| Mark::Reject);
    assert_eq!(run.decided(30, Mark::Pick, true), Moved::Finished, "what was skipped does not hold up the end");
    // Going on from the end card: the last of the skipped ones is another end, the one before it is not.
    run.go_to(10);
    assert_eq!(run.decided(10, Mark::Pick, true), place(1, 0));
    run.go_to(20);
    run.set_auto_advance(false);
    assert_eq!(run.decided(20, Mark::Pick, true), Moved::Finished);
}

#[test]
fn skipping_the_last_photo_that_is_open_is_an_end_wherever_it_is() {
    let mut run = run_of(&[1, 1, 1]);
    run.sync(&[20, 30], |_| Mark::Pick);
    assert_eq!(run.skip(), Moved::Finished);
    assert_eq!((run.staged(), run.is_skipped(10)), (Some(10), true));
    assert_eq!(run.next_stop(), place(1, 0), "the rest can still be looked at");
}

#[test]
fn a_second_look_at_what_was_skipped_is_not_cut_short() {
    // The rest was decided in another window: walking past the last stop shows the end card, or the person goes straight on.
    for walks_past_the_end in [true, false] {
        let mut run = run_of(&[1, 1, 1, 1]);
        assert_eq!([run.skip(), run.skip()], [place(1, 0), place(2, 0)]);
        run.sync(&[30, 40], |_| Mark::Reject);
        if walks_past_the_end {
            assert_eq!([run.next_stop(), run.next_stop()], [place(3, 0), Moved::Finished]);
        }
        assert_eq!(run.review(Scope::Skipped), place(0, 0));
        assert_eq!(run.decided(10, Mark::Pick, true), place(1, 0), "there is another one to look at");
        assert_eq!(run.decided(20, Mark::Pick, true), Moved::Finished);
    }
}

#[test]
fn a_second_look_at_the_picks_is_not_cut_short() {
    let mut run = run_of(&[1, 1, 1]);
    run.sync(&[10, 20, 30], |_| Mark::Pick);
    assert_eq!(run.review(Scope::Picks), place(0, 0));
    run.decided(10, Mark::None, true);
    assert_eq!(run.decided(10, Mark::Reject, true), place(1, 0), "there are more picks to look at");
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
    for limit in 0..=12 {
        assert_eq!(run.warm_bounded(3, limit), run.warm(3).into_iter().take(limit).collect::<Vec<_>>());
    }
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
        [run.next_stop(), run.prev_stop(), run.next_frame(), run.committed(), run.go_to(1), run.skip()],
        [Moved::Finished, Moved::Edge, Moved::Edge, Moved::Edge, Moved::Edge, Moved::Edge]
    );
    let mut run = run_of(&[1]);
    run.drop_photos(&|_| true);
    assert_eq!((run.staged(), run.counts().photos), (None, 0));
    for observed in [false, true] {
        let mut run = Run::new_observed(stops_of(&[1]), |_| Mark::None, observed);
        let saved = run.save();
        run.restack(Stops::default());
        assert_eq!((run.staged(), run.counts().photos, run.skip()), (None, 0, Moved::Edge));
        let mut restored = Run::restore(Stops::default(), &saved, |_| Mark::None);
        assert_eq!((restored.staged(), restored.counts().photos, restored.skip()), (None, 0, Moved::Edge));
        assert!(restored.drain_state_changes().is_empty());
        assert_eq!(restored.observed_only(), observed);
    }
}

#[test]
fn what_stands_in_for_a_photo_that_went_is_one_the_scope_shows() {
    let mut run = run_of(&[2, 2, 2]);
    run.sync(&[11, 20, 21, 30], |_| Mark::Reject);
    run.set_scope(Scope::Undecided);
    let saved = run.save();
    let left = restrict(run.stops(), &|key| key != 10);
    let marks = |key| run.mark(key).unwrap();
    assert_eq!(Run::restore(left, &saved, marks).staged(), Some(31));
    run.drop_photos(&|key| key == 10);
    assert_eq!(run.staged(), Some(31));
}

#[test]
fn a_record_that_was_lost_is_a_run_from_the_start() {
    let stops = stops_of(&[2, 1]);
    let (new, back) = (Run::new(stops.clone(), |_| Mark::None), Run::restore(stops, &serde_json::from_str("{}").unwrap(), |_| Mark::None));
    assert_eq!(back.save(), new.save());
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

#[test]
fn return_keeps_every_exposure_of_a_bracket_but_not_one_that_was_turned_down() {
    let mut run = Run::new(at_exposures(&[0, -6, 6], 6), |key| if key == 5 { Mark::Reject } else { Mark::None });
    run.go_to(2);
    let commit = run.plan_commit().unwrap();
    assert_eq!((commit.keep, &commit.exposures, &commit.reject), (2, &vec![1, 3, 4, 6], &vec![]));
    run.committed();
    assert_eq!((run.mark(3), run.mark(5), run.staged()), (Some(Mark::Pick), Some(Mark::Reject), Some(7)));
}

#[test]
fn renderer_driven_navigation_does_not_claim_unpresented_photos_were_seen() {
    let mut run = Run::new_observed(stops_of(&[3, 1]), |_| Mark::None, true);
    assert!(run.observed_only());
    assert_eq!(run.counts().never_seen, 4);
    assert_eq!(run.staged(), Some(10));
    run.next_frame();
    assert_eq!(run.staged(), Some(11));
    assert_eq!(run.counts().never_seen, 4);
    assert!(run.acknowledge(11));
    assert_eq!(run.counts().never_seen, 3);
    assert!(!run.is_seen(10));
    run.next_frame();
    assert_eq!(run.staged(), Some(12));
    assert!(!run.is_seen(12));
    run.skip();
    assert!(run.is_skipped(12));
    assert_eq!(run.counts().skipped, 1);
    assert_eq!(run.staged(), Some(20));
    assert!(!run.is_seen(20));
    let saved = run.save();
    let restored = Run::restore(stops_of(&[3, 1]), &saved, |_| Mark::None);
    assert!(restored.observed_only());
    assert_eq!(restored.staged(), Some(20));
    assert!(!restored.is_seen(20));
    assert_eq!(*restored.counts(), *run.counts());
}

#[test]
fn navigation_epoch_distinguishes_stage_and_scope_aba_without_paint_ticks() {
    let mut run = run_of(&[3, 1]);
    run.go_to(11);
    run.go_to(10);
    let opening = run.navigation_epoch().unwrap();
    let before = run.save();
    run.go_to(10);
    assert!(run.acknowledge(10));
    run.see(&[10, 11]);
    run.set_best(0, Some(11));
    run.clear_best();
    assert_eq!(run.navigation_epoch(), Some(opening));
    assert_eq!(run.save(), before);
    run.go_to(11);
    let away = run.navigation_epoch().unwrap();
    assert!(away > opening);
    run.go_to(10);
    let back = run.navigation_epoch().unwrap();
    assert!(back > away);
    assert_eq!(run.save(), before, "the same saved facts are not an opening epoch");

    run.set_scope(Scope::Undecided);
    let other_scope = run.navigation_epoch().unwrap();
    assert!(other_scope > back);
    assert_eq!(run.staged(), Some(10));
    run.set_scope(Scope::All);
    let same_scope = run.navigation_epoch().unwrap();
    assert!(same_scope > other_scope);
    assert_eq!(run.save(), before);
    // A deliberate scope request is a new presentation, even when the value is unchanged.
    run.set_scope(Scope::All);
    let reopened = run.navigation_epoch().unwrap();
    assert!(reopened > same_scope);
    run.review(Scope::All);
    assert!(run.navigation_epoch().unwrap() > reopened);
}

#[test]
fn navigation_epoch_survives_partition_aba_and_finish_without_entering_saved_format() {
    let mut run = run_of(&[3, 1]);
    run.go_to(11);
    let opening = run.navigation_epoch().unwrap();
    let original = run.stops().clone();
    let before = run.save();
    run.drop_photos(&|key| key == 12);
    let reduced = run.navigation_epoch().unwrap();
    assert!(reduced > opening);
    assert_eq!(run.staged(), Some(11));
    run.restack(original);
    let restored = run.navigation_epoch().unwrap();
    assert!(restored > reduced, "reconstructing Run must not reset its live epoch");
    assert_eq!(run.save(), before);
    run.drop_photos(&|_| false);
    assert_eq!(run.navigation_epoch(), Some(restored), "no-op membership polling");
    run.go_to(20);
    let last = run.navigation_epoch().unwrap();
    assert_eq!(run.next_stop(), Moved::Finished);
    assert!(run.navigation_epoch().unwrap() > last);
    // Saved is the old format; restoring is a new Run instance, not a continuation
    // of a transient owner. Future authorization must bind the owning instance too.
    let saved = run.save();
    let resumed = Run::restore(run.stops().clone(), &saved, |_| Mark::None);
    assert_eq!(resumed.save(), saved);
}

#[test]
fn navigation_epoch_follows_effective_left_scope_membership_at_a_fixed_place() {
    let mut run = run_of(&[3, 1]);
    run.set_scope(Scope::Left);
    let place = run.place();
    assert_eq!(run.staged(), Some(10));
    assert!(run.shows(10));
    assert!(!run.shows(11));
    let hidden = run.navigation_epoch().unwrap();
    assert!(!run.acknowledge(11), "a hidden frame cannot acquire a scoped acknowledgment");
    assert_eq!(run.navigation_epoch(), Some(hidden));

    run.see(&[11]);
    assert!(run.shows(11));
    assert_eq!(run.place(), place);
    let shown = run.navigation_epoch().unwrap();
    assert!(shown > hidden, "the first actual observation adds a Left member");
    let saved = run.save();
    run.see(&[11]);
    assert_eq!(run.navigation_epoch(), Some(shown), "repeat observation does not alter membership");
    run.sync(&[11], |_| Mark::Pick);
    assert!(!run.shows(11));
    let removed = run.navigation_epoch().unwrap();
    assert!(removed > shown);
    run.sync(&[11], |_| Mark::None);
    assert!(run.shows(11));
    assert_eq!(run.place(), place);
    assert_eq!(run.mark(11), Some(Mark::None));
    assert_eq!(run.save(), saved);
    assert!(run.navigation_epoch().unwrap() > removed, "the same visible membership cannot revive the old opening");
}

#[test]
fn navigation_epoch_ignores_state_changes_that_do_not_change_effective_scope() {
    let mut run = Run::new_observed(stops_of(&[3, 1]), |_| Mark::None, true);
    let place = run.place();
    let all = run.navigation_epoch();
    assert!(run.acknowledge(10));
    run.see(&[11]);
    run.sync(&[11], |_| Mark::Reject);
    run.sync(&[11], |_| Mark::None);
    assert_eq!(run.navigation_epoch(), all, "All never changes shown membership through observations or flags");

    run.set_scope(Scope::Undecided);
    let open = run.navigation_epoch().unwrap();
    assert!(run.acknowledge(12));
    assert_eq!(run.navigation_epoch(), Some(open));
    run.sync(&[11], |_| Mark::Pick);
    assert!(!run.shows(11));
    let removed = run.navigation_epoch().unwrap();
    assert!(removed > open);
    run.sync(&[11], |_| Mark::Reject);
    assert_eq!(run.navigation_epoch(), Some(removed), "Pick to Reject remains hidden from Undecided");
    run.sync(&[11], |_| Mark::None);
    assert!(run.shows(11));
    assert!(run.navigation_epoch().unwrap() > removed);
    assert_eq!(run.place(), place);
}

#[test]
fn navigation_epoch_tracks_actual_decided_and_skipped_scope_membership() {
    for (scope, visible, hidden) in [(Scope::Picks, Mark::Pick, Mark::Reject), (Scope::Rejects, Mark::Reject, Mark::Pick)] {
        let mut run = run_of(&[3, 1]);
        run.sync(&[10], |_| visible);
        run.set_scope(scope);
        let place = run.place();
        let opening = run.navigation_epoch().unwrap();
        run.see(&[11]);
        run.sync(&[11], |_| hidden);
        assert_eq!(run.navigation_epoch(), Some(opening));
        run.sync(&[11], |_| visible);
        let added = run.navigation_epoch().unwrap();
        assert!(added > opening);
        assert!(run.shows(11));
        run.sync(&[11], |_| hidden);
        assert!(run.navigation_epoch().unwrap() > added);
        assert!(!run.shows(11));
        assert_eq!(run.place(), place);
    }

    let mut run = run_of(&[3, 1]);
    run.skip();
    run.set_scope(Scope::Skipped);
    let place = run.place();
    assert!(run.shows(10));
    let opening = run.navigation_epoch().unwrap();
    run.sync(&[10], |_| Mark::Pick);
    let removed = run.navigation_epoch().unwrap();
    assert!(removed > opening);
    assert!(!run.shows(10));
    run.sync(&[10], |_| Mark::None);
    assert!(run.navigation_epoch().unwrap() > removed);
    assert!(run.shows(10));
    assert_eq!(run.place(), place);
}

#[test]
fn navigation_epoch_retains_fresh_never_seen_members_until_a_real_scope_change() {
    let mut run = Run::new_observed(stops_of(&[3, 1]), |_| Mark::None, true);
    run.set_scope(Scope::NeverSeen);
    let place = run.place();
    let opening = run.navigation_epoch().unwrap();
    assert!(run.acknowledge(10));
    run.see(&[11]);
    assert!(run.shows(10) && run.shows(11));
    assert_eq!(run.navigation_epoch(), Some(opening), "freshly seen frames remain in NeverSeen");
    run.sync(&[11], |_| Mark::Pick);
    let removed = run.navigation_epoch().unwrap();
    assert!(removed > opening);
    assert!(!run.shows(11));
    run.sync(&[11], |_| Mark::None);
    let restored = run.navigation_epoch().unwrap();
    assert!(restored > removed);
    assert!(run.shows(11));
    assert_eq!(run.place(), place);
    run.set_scope(Scope::NeverSeen);
    assert!(!run.shows(10) && !run.shows(11));
    assert!(run.navigation_epoch().unwrap() > restored);
}

#[test]
fn navigation_witness_is_instance_local_across_clone_restore_and_replacement() {
    let mut run = run_of(&[3, 1]);
    run.go_to(11);
    let opened = run.navigation_witness().unwrap();
    assert_eq!(run.navigation_witness().as_ref(), Some(&opened));
    assert_eq!(opened.clone(), opened, "copying a witness does not make a new owner");

    let clone = run.clone();
    assert_eq!(clone.save(), run.save());
    assert_eq!(clone.navigation_epoch(), run.navigation_epoch());
    assert_ne!(clone.navigation_witness().as_ref(), Some(&opened));

    let restored = Run::restore(run.stops().clone(), &run.save(), |_| Mark::None);
    assert_eq!(restored.save(), run.save());
    assert_ne!(restored.navigation_witness().as_ref(), Some(&opened));

    let other = clone.navigation_witness().unwrap();
    run = clone;
    assert_eq!(run.navigation_witness().as_ref(), Some(&other));
    assert_ne!(run.navigation_witness().as_ref(), Some(&opened));
}

#[test]
fn navigation_witness_retires_run_local_policy_aba_without_moving_or_marking() {
    let mut run = run_of(&[3, 1]);
    let saved = run.save();
    let opening = run.navigation_witness().unwrap();
    run.set_auto_advance(true);
    run.set_land_on_best(true);
    run.set_observed_only(false);
    assert_eq!(run.navigation_witness().as_ref(), Some(&opening));

    run.set_auto_advance(false);
    let first = run.navigation_witness().unwrap();
    assert_ne!(first, opening);
    run.set_auto_advance(true);
    let second = run.navigation_witness().unwrap();
    assert_ne!(second, opening);
    assert_ne!(second, first);
    run.set_land_on_best(false);
    let third = run.navigation_witness().unwrap();
    assert_ne!(third, second);
    run.set_land_on_best(true);
    let fourth = run.navigation_witness().unwrap();
    assert_ne!(fourth, second);
    assert_ne!(fourth, third);
    run.set_observed_only(true);
    let fifth = run.navigation_witness().unwrap();
    assert_ne!(fifth, fourth);
    run.set_observed_only(false);
    let sixth = run.navigation_witness().unwrap();
    assert_ne!(sixth, fourth);
    assert_ne!(sixth, fifth);
    assert_eq!(run.save(), saved, "policy ABA changes no saved facts, stage or marks");
}
