use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};

use lightcraft_cull::Key;
use lightcraft_cull::stops::{Hint, Rules, Shot, Stops, When, Why, looks_alike, restrict, split};
use proptest::prelude::{prop_assert, prop_assert_eq, proptest};

use crate::library::{Edit, Library, choice, edits, library, small_rules};

/// The partition as plain lists.
fn lists(stops: &Stops) -> Vec<(Vec<Key>, Why, Option<When>)> {
    (0..stops.len()).map(|stop| (stops.frames(stop).to_vec(), stops.why(stop), stops.when(stop))).collect()
}

/// Everything that can be asked about a partition agrees with its lists.
fn agrees_with_itself(stops: &Stops) {
    let lists = lists(stops);
    let stacks: Vec<_> = lists.iter().filter(|(frames, ..)| frames.len() > 1).collect();
    assert_eq!(stops.photos(), lists.iter().map(|(frames, ..)| frames.len()).sum::<usize>());
    assert_eq!((stops.stacks(), stops.photos_in_stacks()), (stacks.len(), stacks.iter().map(|(frames, ..)| frames.len()).sum()));
    let (mut pos, mut stacks) = (0, 0);
    for (stop, (frames, why, _)) in lists.iter().enumerate() {
        assert!(!frames.is_empty());
        assert_eq!(frames.len() == 1, *why == Why::Single);
        stacks += usize::from(frames.len() > 1);
        assert_eq!(stops.stacks_up_to(stop), stacks);
        for (frame, key) in frames.iter().enumerate() {
            assert_eq!((stops.locate(*key), stops.stop_of(*key), stops.position(*key)), (Some((stop, frame)), Some(stop), Some(pos)));
            assert_eq!((stops.all()[pos], stops.stop_at(pos)), (*key, stop));
            pos += 1;
        }
    }
    assert_eq!(stops.locate(u64::MAX - 1), None);
}

fn shot(key: Key, at_ms: i64) -> Shot {
    Shot { key, at_ms: Some(at_ms), number: Some(key as u32), ..Shot::default() }
}

fn plain(shots: &[Shot]) -> Stops {
    split(shots, &Rules::default(), &|_, _| None)
}

fn groups(stops: &Stops) -> Vec<Vec<Key>> {
    (0..stops.len()).map(|stop| stops.frames(stop).to_vec()).collect()
}

/// The photo just before one from the same camera and folder, if the clock tells them apart and it, or the hand-made stack it
/// is in, began within reach.
fn before(library: &Library, shot: &Shot) -> Option<Key> {
    let at = |other: &Shot| other.at_ms.filter(|_| (other.body, other.folder) == (shot.body, shot.folder));
    let times: Vec<(i64, &Shot)> = library.shots.values().filter_map(|other| Some((at(other)?, other))).collect();
    let (last, before) = times.iter().filter(|(at, _)| Some(*at) < shot.at_ms).max_by_key(|(at, _)| *at)?;
    let alone = |at: i64| times.iter().filter(|(other, _)| *other == at).count() == 1;
    let began = match before.hand {
        Some(_) => library.shots.values().filter(|other| other.hand == before.hand).filter_map(|other| other.at_ms).min()?,
        None => *last,
    };
    (alone(*last) && alone(shot.at_ms?) && shot.at_ms? - began <= small_rules().reshoot_ms).then_some(before.key)
}

proptest! {
    #[test]
    fn every_photo_is_in_exactly_one_stop_whatever_order_they_come_in(library in library(60), order in choice()) {
        let stops = library.split(&small_rules());
        agrees_with_itself(&stops);
        let all: BTreeSet<Key> = stops.all().iter().copied().collect();
        prop_assert_eq!(all.len(), stops.photos());
        prop_assert!(all.iter().eq(library.shots.keys()));

        let mut shuffled: Vec<Shot> = library.shots.values().copied().collect();
        shuffled.sort_by_key(|shot| order.of(shot.key, u64::MAX));
        let again = split(&shuffled, &small_rules(), &|a, b| library.alike(a, b));
        prop_assert_eq!(lists(&again), lists(&stops));
    }

    #[test]
    fn stops_and_their_photos_are_in_capture_order(library in library(60)) {
        let stops = library.split(&small_rules());
        let time = |key: &Key| library.shots[key].at_ms.unwrap_or(i64::MAX);
        prop_assert!((0..stops.len()).all(|stop| stops.frames(stop).is_sorted_by_key(time)));
        prop_assert!((0..stops.len()).map(|stop| stops.frames(stop)[0]).is_sorted_by_key(|key| time(&key)));
    }

    #[test]
    fn only_the_person_can_mix_cameras_or_pass_the_limits(library in library(60)) {
        let rules = small_rules();
        let stops = library.split(&rules);
        for stop in 0..stops.len() {
            let shots: Vec<Shot> = stops.frames(stop).iter().map(|key| library.shots[key]).collect();
            if stops.why(stop) == Why::ByHand {
                prop_assert!(shots.iter().any(|shot| shot.hand.is_some() || shot.hint == Hint::Join));
                continue;
            }
            prop_assert!(shots.iter().all(|shot| shot.body == shots[0].body));
            let offsets: BTreeSet<_> = shots.iter().filter_map(|shot| shot.recorded_offset_seconds).collect();
            prop_assert!(offsets.len() <= 1, "an inferred group mixed explicit clock bases: {offsets:?}");
            prop_assert!(shots.len() <= rules.max_frames);
            if let (Some(first), Some(last)) = (shots[0].at_ms, shots[shots.len() - 1].at_ms) {
                prop_assert!(last - first <= rules.max_span_ms);
            }
        }
    }

    #[test]
    fn a_stack_made_by_hand_is_one_stop(library in library(60)) {
        let stops = library.split(&small_rules());
        let mut stacks: BTreeMap<u32, BTreeSet<Option<usize>>> = BTreeMap::new();
        for shot in library.shots.values() {
            if let Some(hand) = shot.hand {
                stacks.entry(hand).or_default().insert(stops.stop_of(shot.key));
            }
        }
        prop_assert!(stacks.values().all(|stops| stops.len() == 1));
        let homes: BTreeSet<_> = stacks.values().flatten().collect();
        prop_assert_eq!(homes.len(), stacks.len());
    }

    #[test]
    fn a_hint_is_obeyed(library in library(40)) {
        let stops = library.split(&small_rules());
        for shot in library.shots.values().filter(|shot| shot.hand.is_none()) {
            let (stop, frame) = stops.locate(shot.key).unwrap();
            match shot.hint {
                // Only the very first photo of the walk has nothing before it to join.
                Hint::Join => {
                    prop_assert!(stops.frames(stop).len() > 1 || (stop, frame) == (0, 0));
                    let before = before(&library, shot);
                    prop_assert!(before.is_none_or(|before| stops.stop_of(before) == Some(stop)), "{shot:?} is not with {before:?}");
                }
                Hint::Break if stops.why(stop) != Why::ByHand => prop_assert_eq!(frame, 0),
                _ => {}
            }
        }
    }

    #[test]
    fn replacing_what_changed_is_as_good_as_starting_over(before in library(60), batches in proptest::collection::vec(edits(70, 1..6), 1..4)) {
        let rules = small_rules();
        let mut library = before;
        let mut stops = library.split(&rules);
        for batch in batches {
            let old = lists(&stops);
            let changed: Vec<Key> = batch.iter().map(|edit| library.apply(edit)).collect();
            let patches = stops.replace(&changed, &|key| library.shots.get(&key).copied(), &|a, b| library.alike(a, b));
            let fresh = library.split(&rules);
            prop_assert_eq!(lists(&stops), lists(&fresh));
            agrees_with_itself(&stops);

            // Outside the patches nothing moved but the numbers.
            let new = lists(&stops);
            let (mut was, mut is) = (0, 0);
            for patch in &patches {
                prop_assert_eq!(&old[was..was + patch.at - is], &new[is..patch.at]);
                was += patch.at - is + patch.removed;
                is = patch.at + patch.added;
            }
            prop_assert_eq!(&old[was..], &new[is..]);
            prop_assert_eq!(patches.is_empty(), old == new);
        }
    }

    #[test]
    fn a_search_sees_the_same_partition_through_a_sieve(library in library(60), sieve in choice()) {
        let stops = library.split(&small_rules());
        let keep = |key: Key| sieve.of(key, 3) > 0;
        let seen = restrict(&stops, &keep);
        agrees_with_itself(&seen);
        let mut next = 0;
        for stop in 0..stops.len() {
            let (kept, left): (Vec<Key>, Vec<Key>) = stops.frames(stop).iter().partition(|key| keep(**key));
            if kept.is_empty() {
                continue;
            }
            prop_assert_eq!(seen.frames(next), &kept);
            prop_assert_eq!(seen.left_out(next).collect::<Vec<_>>(), left);
            next += 1;
        }
        prop_assert_eq!(next, seen.len());

        let kept: Vec<Key> = stops.all().iter().copied().filter(|key| keep(*key)).rev().collect();
        let picked = stops.restrict_to(&kept);
        prop_assert_eq!(lists(&picked), lists(&seen));
        prop_assert!((0..seen.len()).all(|stop| picked.left_out(stop).eq(seen.left_out(stop))));
    }
}

#[test]
fn a_burst_is_a_stack_and_a_pause_ends_it() {
    let stops = plain(&[shot(1, 0), shot(2, 300), shot(3, 600), shot(4, 30_000), shot(5, 60_000), shot(6, 61_500)]);
    assert_eq!(groups(&stops), [vec![1, 2, 3], vec![4], vec![5, 6]]);
    assert_eq!((stops.why(0), stops.why(1)), (Why::Burst, Why::Single));
}

#[test]
fn a_slow_pace_carries_over_a_longer_pause_but_two_photos_have_no_pace() {
    // Every 1.8 seconds, then once 6: the same rhythm with a breath in it.
    let steady = [shot(1, 0), shot(2, 1_800), shot(3, 3_600), shot(4, 9_600)];
    assert_eq!(plain(&steady).len(), 1);
    let quick = [shot(1, 0), shot(2, 100), shot(3, 200), shot(4, 6_200)];
    assert_eq!(plain(&quick).len(), 2);
    assert_eq!(plain(&steady[1..]).len(), 2);
}

#[test]
fn photos_a_few_seconds_apart_all_day_are_not_one_burst() {
    let mut shots = vec![shot(0, 0), shot(1, 1_000), shot(2, 2_000)];
    shots.extend((3..40).map(|i| shot(i, 2_000 + (i as i64 - 2) * 3_500)));
    let stops = plain(&shots);
    assert!(stops.len() > 20, "{:?}", groups(&stops));
}

#[test]
fn two_cameras_at_once_give_two_stacks_walked_by_their_first_photo() {
    let a = (0..5).map(|i| Shot { body: 1, ..shot(10 + i, i as i64 * 400) });
    let b = (0..5).map(|i| Shot { body: 2, ..shot(20 + i, 200 + i as i64 * 400) });
    let alone = Shot { body: 1, ..shot(30, 1_000_000) };
    let stops = plain(&a.chain(b).chain([alone]).collect::<Vec<_>>());
    assert_eq!(groups(&stops), [vec![10, 11, 12, 13, 14], vec![20, 21, 22, 23, 24], vec![30]]);
}

#[test]
fn fractions_of_a_second_beat_file_numbers_and_numbers_beat_ids() {
    let of = |key, at, number| Shot { key, at_ms: Some(at), number: Some(number), ..Shot::default() };
    assert_eq!(plain(&[of(1, 900, 1), of(2, 100, 9), of(3, 500, 5)]).frames(0), [2, 3, 1]);
    assert_eq!(plain(&[of(1, 0, 3), of(2, 0, 1), of(3, 0, 2)]).frames(0), [2, 3, 1]);
}

#[test]
fn a_counter_that_starts_over_inside_a_second_keeps_shutter_order() {
    let of = |key, number| Shot { key, at_ms: Some(5_000), number: Some(number), ..Shot::default() };
    assert_eq!(plain(&[of(1, 1), of(2, 9_999), of(3, 2), of(4, 9_998)]).frames(0), [4, 2, 1, 3]);
    // Without any clock at all the same holds for a folder, but only where the counter really ran out.
    let undated = |key, number| Shot { key, number: Some(number), ..Shot::default() };
    let order = |numbers: [u32; 4]| plain(&numbers.map(|n| undated(u64::from(n), n))).all().to_vec();
    assert_eq!(order([1, 9_999, 2, 9_998]), [9_998, 9_999, 1, 2]);
    assert_eq!(order([100, 7_000, 101, 7_001]), [100, 101, 7_000, 7_001]);
}

#[test]
fn a_bracket_holds_together_at_the_pace_of_long_exposures() {
    let of = |key, at, bias| Shot { bias_thirds: Some(bias), ..shot(key, at) };
    let night = [of(1, 0, 0), of(2, 14_000, -6), of(3, 20_000, 6)];
    let stops = plain(&night);
    assert_eq!((stops.len(), stops.why(0)), (1, Why::Bracket));
    // Two brackets of a room each are two stacks, not one that goes back and forth.
    let rooms = [of(1, 0, 0), of(2, 500, -6), of(3, 1_000, 6), of(4, 9_000, 0), of(5, 9_500, -6), of(6, 10_000, 6)];
    assert_eq!(groups(&plain(&rooms)), [[1, 2, 3], [4, 5, 6]]);
    // The same exposure at that pace says nothing.
    assert_eq!(plain(&[of(1, 0, 0), of(2, 14_000, 0), of(3, 20_000, 0)]).len(), 3);
}

#[test]
fn a_burst_with_a_turn_of_the_exposure_dial_in_it_is_not_a_bracket() {
    let why = |biases: &[i8]| {
        let shots: Vec<Shot> = biases.iter().zip(1..).map(|(bias, key)| Shot { bias_thirds: Some(*bias), ..shot(key, key as i64 * 200) }).collect();
        let stops = plain(&shots);
        assert_eq!(stops.len(), 1);
        stops.why(0)
    };
    assert_eq!(why(&[0, 0, 0, 1, 1, 1]), Why::Burst);
    assert_eq!(why(&[0, 6]), Why::Burst);
    // A bracket, and then on with the burst.
    assert_eq!(why(&[0, -6, 6, 0, 0, 0]), Why::Burst);
    assert_eq!(why(&[0, -6, 6, 0, -6, 6]), Why::Bracket);
}

#[test]
fn the_same_picture_taken_again_joins_until_it_is_too_late() {
    let alike = |a: Key, b: Key| Some(a != 9 && b != 9);
    let again = |at| split(&[shot(1, 0), shot(2, 500), shot(3, at)], &Rules::default(), &alike);
    assert_eq!((again(100_000).len(), again(100_000).why(0)), (1, Why::LookAlike));
    assert_eq!(again(400_000).len(), 2);
    assert_eq!(split(&[shot(1, 0), shot(9, 60_000)], &Rules::default(), &alike).len(), 2);
    // Scans have no capture time: neighbours in a folder that look the same are tries at one print.
    let scan = |key, folder, number| Shot { key, folder, number: Some(number), ..Shot::default() };
    let scans = split(&[scan(1, 0, 1), scan(2, 0, 2), scan(9, 0, 3), scan(4, 0, 4), scan(5, 1, 5)], &Rules::default(), &alike);
    assert_eq!(groups(&scans), [vec![1, 2], vec![9], vec![4], vec![5]]);
}

#[test]
fn a_time_lapse_is_cut_into_pieces_of_a_fair_size() {
    let rules = Rules::default();
    // A little unsteady, as real ones are.
    let shots: Vec<Shot> = (0..5_000).map(|i| shot(i, i as i64 * 1_000 + (i as i64 * 7919) % 90)).collect();
    let stops = split(&shots, &rules, &|_, _| None);
    let sizes: Vec<usize> = (0..stops.len()).map(|stop| stops.frames(stop).len()).collect();
    assert!(sizes.iter().all(|size| *size <= rules.max_frames && *size > 50), "{sizes:?}");
}

#[test]
fn a_long_stack_is_cut_where_the_person_paused() {
    let rules = Rules { max_frames: 5, ..Rules::default() };
    let times = [0, 100, 200, 1_900, 2_000, 2_100, 2_200];
    let shots: Vec<Shot> = times.iter().zip(1..).map(|(at, key)| shot(key, *at)).collect();
    assert_eq!(groups(&split(&shots, &rules, &|_, _| None)), [vec![1, 2, 3], vec![4, 5, 6, 7]]);
}

#[test]
fn a_burst_runs_on_into_the_cameras_next_folder_but_copies_do_not() {
    let of = |key, folder, number, at| Shot { key, folder, number: Some(number), at_ms: Some(at), ..Shot::default() };
    let full = [of(1, 1, 9_998, 0), of(2, 1, 9_999, 200), of(3, 2, 1, 400), of(4, 2, 2, 600)];
    assert_eq!(groups(&plain(&full)), [[1, 2, 3, 4]]);
    let copied = [of(1, 1, 5, 0), of(2, 1, 6, 200), of(3, 2, 5, 0), of(4, 2, 6, 200)];
    assert_eq!(groups(&plain(&copied)), [[1, 2], [3, 4]]);
    // Folders of two days: the burst at midnight is two stops.
    let day = 86_400_000;
    assert_eq!(plain(&[of(1, 1, 7, day - 100), of(2, 2, 8, day + 100)]).len(), 2);
}

#[test]
fn what_the_person_says_wins_over_the_clock() {
    let with = |hint, hand| [shot(1, 0), shot(2, 200), Shot { hint, hand, ..shot(3, 400) }, shot(4, 600)];
    assert_eq!(groups(&plain(&with(Hint::Break, None))), [[1, 2], [3, 4]]);
    let mut made = with(Hint::None, Some(1)).to_vec();
    made.push(Shot { hand: Some(1), ..shot(5, 900_000) });
    assert_eq!(groups(&plain(&made)), [vec![1, 2, 4], vec![3, 5]]);
    let joined = plain(&[shot(1, 0), shot(2, 500_000), Shot { hint: Hint::Join, ..shot(3, 9_000_000) }]);
    assert_eq!((groups(&joined), joined.why(1)), (vec![vec![1], vec![2, 3]], Why::ByHand));
}

#[test]
fn a_photo_joined_to_a_stack_made_by_hand_goes_into_that_stack() {
    let hand = |key, at| Shot { hand: Some(1), ..shot(key, at) };
    let join = |key, at| Shot { hint: Hint::Join, ..shot(key, at) };
    // A photo of the same camera stands alone just before the stack.
    let stops = plain(&[shot(1, 0), hand(2, 60_000), hand(3, 61_000), join(4, 62_000), shot(5, 62_500)]);
    assert_eq!(groups(&stops), [vec![1], vec![2, 3, 4, 5]]);
    // Another camera, pressed between them, has no part in it.
    let other = Shot { body: 7, ..shot(9, 61_500) };
    let stops = plain(&[shot(1, 0), hand(2, 60_000), hand(3, 61_000), other, join(4, 62_000)]);
    assert_eq!(groups(&stops), [vec![1], vec![2, 3, 4], vec![9]]);
}

#[test]
fn a_date_somebody_typed_is_not_a_burst() {
    // A drawer of slides, all dated the same day in the album they were scanned from.
    let slides: Vec<Shot> = (1..=600).map(|key| shot(key, 0)).collect();
    let stops = split(&slides, &Rules::default(), &|a, b| Some((a, b) == (7, 8)));
    assert_eq!((stops.len(), stops.stacks()), (599, 1));
    assert_eq!((stops.frames(6), stops.why(6)), (&[7, 8][..], Why::LookAlike));
    // The fastest camera, on a clock that only knows seconds.
    assert_eq!(plain(&slides[..120]).len(), 1);
}

#[test]
fn joining_two_halves_of_a_cut_stack_undoes_that_cut_and_no_other() {
    let rules = Rules { max_frames: 4, ..Rules::default() };
    let shots: Vec<Shot> = (1..=16).map(|key| shot(key, key as i64 * 1_000)).collect();
    let halves = groups(&split(&shots, &rules, &|_, _| None));
    assert_eq!(halves.iter().map(Vec::len).collect::<Vec<_>>(), [4; 4]);
    let joined: Vec<Shot> = shots.iter().map(|shot| if shot.key == halves[2][0] { Shot { hint: Hint::Join, ..*shot } } else { *shot }).collect();
    let stops = split(&joined, &rules, &|_, _| None);
    assert_eq!(groups(&stops), [halves[0].clone(), [halves[1].clone(), halves[2].clone()].concat(), halves[3].clone()]);
    assert_eq!((stops.why(0), stops.why(1)), (Why::Burst, Why::ByHand));
}

#[test]
fn replacing_ends_when_an_undated_photo_asks_for_a_stop_that_is_going() {
    let mut library = Library::default();
    for key in 0..9 {
        library.apply(&Edit::Put(shot(key, 0), None));
    }
    library.apply(&Edit::Put(Shot { at_ms: None, hand: Some(0), ..shot(9, 0) }, None));
    let mut stops = library.split(&small_rules());
    let edits = [Shot { at_ms: None, number: Some(0), hint: Hint::Join, ..shot(24, 0) }, Shot { at_ms: None, folder: 1, ..shot(0, 0) }];
    let changed = edits.map(|shot| library.apply(&Edit::Put(shot, None)));
    let asked = Cell::new(0);
    let facts = |key: Key| {
        asked.set(asked.get() + 1);
        assert!(asked.get() < 1_000, "it goes on for ever");
        library.shots.get(&key).copied()
    };
    stops.replace(&changed, &facts, &|a, b| library.alike(a, b));
    assert_eq!(lists(&stops), lists(&library.split(&small_rules())));
}

#[test]
fn replacing_finds_the_photo_that_was_joined_to_a_stack_made_by_hand() {
    // Two stacks made by hand begin at the start of the day and hold a photo of the evening. A photo was joined to that one.
    const EVENING: i64 = 14_100_000;
    let hand = |stack, shot: Shot| Shot { hand: Some(stack), ..shot };
    let join = |shot: Shot| Shot { hint: Hint::Join, ..shot };
    let folder = |folder, shot: Shot| Shot { folder, ..shot };
    let morning = (0..40).map(|key| shot(key, 0));
    // The photo before the joined one is in a stack from long ago. Then another stack comes, near enough to join.
    let evening = [shot(50, EVENING + 3_000), hand(2, folder(1, shot(51, EVENING + 3_000))), join(folder(1, shot(52, EVENING + 3_000)))];
    let comes = (evening.to_vec(), hand(2, shot(20, 0)), hand(1, folder(1, shot(6, EVENING))), vec![6, 52]);
    // The stack loses its photo of the morning, and so begins near enough to join.
    let body = |body, shot: Shot| Shot { body, ..shot };
    let evening =
        [hand(1, shot(50, EVENING)), hand(1, body(1, shot(51, EVENING))), shot(52, EVENING + 1_000), join(body(1, shot(53, EVENING + 6_000)))];
    let moves = (evening.to_vec(), hand(1, shot(20, 0)), shot(20, 0), vec![50, 51, 53]);

    for (evening, first, edit, together) in [comes, moves] {
        let mut library = Library::default();
        for shot in morning.clone().chain(evening).chain([first]) {
            library.apply(&Edit::Put(shot, None));
        }
        let mut stops = library.split(&small_rules());
        let changed = library.apply(&Edit::Put(edit, None));
        stops.replace(&[changed], &|key| library.shots.get(&key).copied(), &|a, b| library.alike(a, b));
        assert!(groups(&stops).contains(&together), "{together:?}: {:?}", groups(&stops));
        assert_eq!(lists(&stops), lists(&library.split(&small_rules())));
    }
}

#[test]
fn a_photo_given_twice_counts_once() {
    let stops = plain(&[shot(1, 0), shot(2, 100), shot(1, 0), shot(1, 50_000)]);
    assert_eq!(groups(&stops), [[1, 2]]);
}

#[test]
fn times_at_the_ends_of_the_range_do_no_harm() {
    let shots =
        [shot(1, i64::MIN), shot(2, i64::MAX), shot(3, 0), Shot { key: 4, folder: u32::MAX, ..Shot::default() }, Shot { key: 5, ..Shot::default() }];
    let stops = plain(&shots);
    assert_eq!(stops.all(), [1, 3, 2, 5, 4]);
    let wild = Rules { gap_ms: i64::MAX, max_gap_ms: i64::MAX, max_frames: 0, max_span_ms: -5, reshoot_ms: i64::MIN, max_at_once: 0 };
    assert_eq!(split(&shots, &wild, &|_, _| Some(true)).photos(), 5);
}

#[test]
fn a_date_is_found_in_the_walk() {
    let stops = plain(&[shot(1, 1_000), shot(2, 100_000), Shot { key: 3, ..Shot::default() }]);
    assert_eq!([0, 1_000, 1_001, i64::MAX].map(|at| stops.from_time(at)), [0, 0, 1, 2]);
    assert_eq!((stops.when(1), stops.when(2), stops.when(3)), (Some(When::At(100_000)), Some(When::Undated { folder: 0 }), None));
}

#[test]
fn the_empty_library_has_nothing_and_says_so() {
    let mut stops = Library::default().split(&Rules::default());
    assert!(stops.is_empty() && stops.frames(0).is_empty() && stops.first(0).is_none() && stops.stacks_up_to(3) == 0);
    let new = shot(7, 5);
    assert_eq!(stops.replace(&[7], &|key| (key == 7).then_some(new), &|_, _| None).len(), 1);
    assert_eq!(groups(&stops), [[7]]);
}

#[test]
fn look_alike_hashes_need_something_to_look_at() {
    let picture = 0x3C5A_96F0_1234_BEEF;
    assert!(looks_alike(picture, picture ^ 0b1011));
    assert!(!looks_alike(picture, picture.rotate_left(9)));
    assert!(!looks_alike(0, 0) && !looks_alike(u64::MAX, u64::MAX));
}

#[test]
fn fallback_clock_dates_are_order_only_not_automatic_grouping_evidence() {
    let a = Shot { body: 1, folder: 1, ..shot(1, 100) };
    let b = Shot { body: 1, folder: 1, clock_untrusted: true, bias_thirds: Some(-3), ..shot(2, 250) };
    let c = Shot { body: 1, folder: 1, clock_untrusted: true, bias_thirds: Some(0), ..shot(3, 400) };
    let d = Shot { body: 1, folder: 2, clock_untrusted: true, bias_thirds: Some(3), ..shot(4, 550) };
    let partition = split(&[d, b, a, c], &Rules::default(), &|_, _| Some(true));
    assert_eq!(partition.len(), 4, "clock fallback does not create pace, bracket, look-alike timing or folder continuation");
    assert_eq!(partition.all(), &[1, 2, 3, 4], "the fallback still determines chronology");
    assert_eq!(partition.when(1), Some(lightcraft_cull::stops::When::At(250)));
    let by_hand = [Shot { hand: Some(4), ..b }, Shot { hand: Some(4), ..c }];
    let partition = split(&by_hand, &Rules::default(), &|_, _| None);
    assert_eq!(partition.len(), 1);
    assert_eq!(partition.why(0), Why::ByHand);
}

#[test]
fn fallback_rows_do_not_count_against_a_real_camera_seconds_tie() {
    let shots: Vec<_> = (1..=6).map(|id| Shot { clock_untrusted: id > 2, ..shot(id, 100) }).collect();
    let partition = split(&shots, &Rules { max_at_once: 2, ..Default::default() }, &|_, _| None);
    assert_eq!(partition.frames(0), &[1, 2], "only two photos actually have capture timing evidence");
    assert_eq!(partition.len(), 5);
}

#[test]
fn recorded_offset_barrier_applies_even_to_lookalike_ties() {
    let a = Shot { recorded_offset_seconds: Some(-7 * 3600), ..shot(1, 0) };
    let b = Shot { recorded_offset_seconds: Some(-8 * 3600), ..shot(2, 5_000) };
    let alike = |_, _| Some(true);
    let same = Shot { recorded_offset_seconds: a.recorded_offset_seconds, ..b };
    assert_eq!(groups(&split(&[a, same], &Rules::default(), &alike)), [vec![1, 2]]);
    assert_eq!(groups(&split(&[a, b], &Rules::default(), &alike)), [vec![1], vec![2]]);
}

#[test]
fn manually_joined_clock_bases_do_not_authorize_automatic_folder_continuation() {
    let a = Shot { folder: 1, recorded_offset_seconds: Some(-7 * 3600), ..shot(1, 100) };
    let b = Shot { folder: 1, hint: Hint::Join, recorded_offset_seconds: Some(-8 * 3600), ..shot(2, 200) };
    let c = Shot { folder: 2, recorded_offset_seconds: b.recorded_offset_seconds, ..shot(3, 300) };
    let stops = plain(&[a, b, c]);
    assert_eq!(groups(&stops), [vec![1, 2], vec![3]]);
    assert_eq!(stops.why(0), Why::ByHand);
    let same = Shot { recorded_offset_seconds: a.recorded_offset_seconds, ..b };
    let continued = Shot { recorded_offset_seconds: a.recorded_offset_seconds, ..c };
    assert_eq!(groups(&plain(&[a, same, continued])), [vec![1, 2, 3]]);
}

#[test]
fn recorded_offset_barrier_allows_a_valid_new_bracket_on_same_basis() {
    let shots: Vec<_> = [(100, -6), (200, -3), (650, 0), (750, 3), (20_000, 6)]
        .into_iter()
        .enumerate()
        .map(|(i, (at, bias))| Shot {
            recorded_offset_seconds: Some(if i < 2 { -7 * 3600 } else { -8 * 3600 }),
            bias_thirds: Some(bias),
            ..shot(i as u64 + 1, at)
        })
        .collect();
    let stops = plain(&shots);
    assert_eq!(groups(&stops), [vec![1, 2], vec![3, 4, 5]]);
    assert_eq!((stops.why(0), stops.why(1)), (Why::Burst, Why::Bracket));
}
