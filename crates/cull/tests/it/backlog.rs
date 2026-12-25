use std::collections::BTreeMap;

use lightcraft_cull::Key;
use lightcraft_cull::backlog::{Backlog, By, Fact, Order, Pace, Sign, Tally, Wish, Work};
use lightcraft_cull::run::{Mark, Run};
use lightcraft_cull::stops::{Rules, Shot, Stops, split};
use proptest::prelude::{prop_assert, prop_assert_eq, proptest};

use crate::library::{choice, library, small_rules};

const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;

/// Bursts of three photos, ids 10, 11, 12 for the first, at these times.
fn bursts(at: &[i64]) -> Stops {
    let shots = at
        .iter()
        .zip(1..)
        .flat_map(|(at, burst)| (0..3).map(move |i| Shot { key: burst * 10 + i, at_ms: Some(at + i as i64 * 100), ..Shot::default() }));
    split(&shots.collect::<Vec<_>>(), &Rules::default(), &|_, _| None)
}

fn undecided(_: Key) -> Fact {
    Fact { bytes: 10, ..Fact::default() }
}

fn order(backlog: &Backlog, order: Order) -> Vec<u32> {
    backlog.ranked(order).iter().map(|ranked| ranked.shoot).collect()
}

proptest! {
    #[test]
    fn shoots_add_up_to_the_library_and_stay_right_as_it_is_culled(library in library(60), marks in choice(), by_day in proptest::bool::ANY) {
        let stops = library.split(&small_rules());
        let by = if by_day { By::Day } else { By::Shoot };
        let mut known: BTreeMap<Key, Fact> = stops.all().iter().map(|key| (*key, Fact { bytes: marks.of(*key, 100), named: marks.of(*key, 7) == 0, ..Fact::default() })).collect();
        let mut backlog = Backlog::new(&stops, by, &|key| known[&key]);
        for (stop, frames) in (0..stops.len()).map(|stop| (stop, stops.frames(stop).to_vec())).collect::<Vec<_>>() {
            let shoot = &backlog.shoots()[backlog.shoot_of(stop).unwrap()];
            prop_assert!(shoot.stops.contains(&(stop as u32)));
            for key in &frames {
                known.get_mut(key).unwrap().mark = [Mark::None, Mark::Pick, Mark::Reject][marks.of(*key, 3) as usize];
            }
            backlog.refresh(&stops, &frames, &|key| known[&key]);
        }
        let again = Backlog::new(&stops, by, &|key| known[&key]);
        prop_assert_eq!(backlog.shoots(), again.shoots());
        prop_assert_eq!(backlog.total(), again.total());

        let total = backlog.total();
        let run = Run::new(stops.clone(), |key| known[&key].mark);
        prop_assert_eq!((total.photos as usize, total.stacks as usize, total.photos_in_stacks as usize), (stops.photos(), stops.stacks(), stops.photos_in_stacks()));
        prop_assert_eq!((total.undecided() as usize, &total.to_go), (run.counts().to_go(), run.work_left()));
        prop_assert!(total.rejected_bytes + total.spare_bytes <= total.bytes);
        let ends = backlog.shoots().iter().flat_map(|shoot| [shoot.stops.start, shoot.stops.end]).collect::<Vec<_>>();
        prop_assert!(ends.is_sorted() && ends.first().is_none_or(|start| *start == 0) && ends.last().is_none_or(|end| *end as usize == stops.len()));
    }
}

#[test]
fn a_shoot_ends_with_a_long_pause_but_not_at_midnight() {
    let evening = 20 * HOUR;
    let stops = bursts(&[9 * HOUR, 10 * HOUR, evening, evening + 3 * HOUR + HOUR / 2, evening + 4 * HOUR + HOUR / 4, DAY + 12 * HOUR]);
    let shoots = |by| Backlog::new(&stops, by, &undecided).shoots().iter().map(|shoot| (shoot.stops.clone(), shoot.day())).collect::<Vec<_>>();
    assert_eq!(shoots(By::Day), [(0..4, Some(0)), (4..6, Some(1))]);
    // Before 1970 days still count forward.
    assert_eq!(Backlog::new(&bursts(&[-1]), By::Day, &undecided).shoots()[0].day(), Some(-1));
    let with_party = bursts(&[9 * HOUR, 10 * HOUR, 21 * HOUR, 23 * HOUR, 23 * HOUR + HOUR / 2, DAY + HOUR / 4, DAY + 12 * HOUR]);
    let shoots = Backlog::new(&with_party, By::Shoot, &undecided).shoots().iter().map(|shoot| shoot.stops.clone()).collect::<Vec<_>>();
    assert_eq!(shoots, [0..2, 2..6, 6..7]);
}

#[test]
fn photos_without_a_date_are_a_shoot_for_each_folder_and_come_last() {
    let scan = |key, folder| Shot { key, folder, number: Some(key as u32), ..Shot::default() };
    let shots = [scan(1, 3), scan(2, 3), scan(3, 4), Shot { key: 4, at_ms: Some(5), ..Shot::default() }];
    let backlog = Backlog::new(&split(&shots, &Rules::default(), &|_, _| None), By::Day, &undecided);
    assert_eq!(backlog.shoots().iter().map(|shoot| (shoot.tally.photos, shoot.day())).collect::<Vec<_>>(), [(1, Some(0)), (2, None), (1, None)]);
    assert_eq!(order(&backlog, Order::Newest)[0], 0);
    assert_eq!(order(&backlog, Order::Oldest)[0], 0);
}

#[test]
fn each_order_puts_first_what_it_says() {
    let stops = bursts(&[0, DAY, 2 * DAY, 2 * DAY + HOUR, 3 * DAY]);
    let heavy = |key: Key| Fact {
        bytes: if key / 10 == 1 { 1_000 } else { 10 },
        // The last day is done.
        mark: if key / 10 == 5 { Mark::Pick } else { Mark::None },
        named: key == 20,
        ..Fact::default()
    };
    let backlog = Backlog::new(&stops, By::Day, &heavy);
    assert_eq!((backlog.shoots().len(), backlog.to_go()), (4, 3));
    assert_eq!(order(&backlog, Order::Newest), [2, 1, 0]);
    assert_eq!(order(&backlog, Order::Oldest), [0, 1, 2]);
    assert_eq!(order(&backlog, Order::MostStacks), [2, 1, 0]);
    assert_eq!(order(&backlog, Order::MostSpace), [0, 2, 1]);
    let matters = &backlog.ranked(Order::LikelyToMatter)[0];
    assert_eq!(matters.shoot, 1);
    assert_eq!(matters.reasons[0].sign, Sign::People { photos: 1 });
}

#[test]
fn what_could_be_won_back_never_counts_the_photo_that_would_be_kept() {
    let of = |marks: [Mark; 3]| {
        let bytes = [10, 30, 20];
        Backlog::new(&bursts(&[0]), By::Day, &|key| Fact { bytes: bytes[key as usize % 10], mark: marks[key as usize % 10], ..Fact::default() })
            .total()
            .to_owned()
    };
    let bytes = |tally: Tally| (tally.rejected_bytes, tally.spare_bytes);
    assert_eq!(bytes(of([Mark::None; 3])), (0, 30));
    assert_eq!(bytes(of([Mark::Pick, Mark::None, Mark::None])), (0, 50));
    assert_eq!(bytes(of([Mark::Reject, Mark::Reject, Mark::None])), (40, 0));
}

#[test]
fn the_pace_is_the_persons_own_and_breaks_are_not_part_of_it() {
    let mut pace = Pace::default();
    let mut work = Work::default();
    (0..100).for_each(|_| work.add(3));
    let before = pace.left(&work);
    assert!(before.guess && before.seconds > 0.0);
    for i in 0..60 {
        pace.stop_done(3, if i % 2 == 0 { 0.8 } else { 1.2 });
    }
    let quick = pace.left(&work);
    assert!(!quick.guess && (100.0..140.0).contains(&quick.seconds), "{quick:?}");
    // Coffee, a phone call and a night's sleep.
    [90.0, 250.0, 30_000.0, f64::NAN, -3.0].iter().for_each(|seconds| pace.stop_done(3, *seconds));
    assert!((pace.left(&work).seconds - quick.seconds).abs() < 1.0);
    // But hard stacks that take a while are work, and slower days count.
    (0..240).for_each(|_| pace.stop_done(3, 6.0));
    assert!(pace.seconds(3) > 5.0);
    // Big stacks take longer than small ones even before one was timed.
    assert!(pace.seconds(30) > pace.seconds(3) && pace.seconds(1) < pace.seconds(3));
}

#[test]
fn the_pace_is_kept_and_a_damaged_one_does_no_harm() {
    let mut pace = Pace::default();
    (1..500).for_each(|i| pace.stop_done(i % 20 + 1, i as f64 % 9.0));
    let written = serde_json::to_string(&pace).unwrap();
    assert!(written.len() < 10_000, "it does not grow with use");
    assert_eq!(serde_json::from_str::<Pace>(&written).unwrap(), pace);
    let odd: Pace = serde_json::from_str("[[9, 3.0], [1, -4.0], [0, 1e30], [2, 2.0]]").unwrap();
    assert_eq!(odd.left(&Work::default()).measured, 1);
}

#[test]
fn a_sitting_fills_the_time_in_the_order_given_and_finishes_what_it_can() {
    let hours: Vec<i64> = (0..40).map(|i| i / 20 * DAY + i % 20 * HOUR / 2).collect();
    let stops = bursts(&hours);
    let backlog = Backlog::new(&stops, By::Day, &undecided);
    let pace = Pace::default();
    let of = |minutes, order| backlog.sitting(&stops, &|_| true, &backlog.ranked(order), &pace, Wish { minutes, only_stacks: true });
    let short = of(0.2, Order::Oldest);
    assert!(!short.stops.is_empty() && short.time.seconds <= 12.0 && short.stops.is_sorted());
    assert_eq!((short.shoots.clone(), short.stacks, short.photos), (vec![0], short.stops.len(), short.stops.len() * 3));
    // One day takes 50 seconds: 45 are enough to finish it, and leave nothing to begin the next with.
    assert_eq!(of(0.75, Order::Newest).shoots, [1]);
    assert_eq!(of(0.75, Order::Newest).stops.len(), 20);
    assert_eq!(of(60.0, Order::Newest).stops.len(), 40);
    assert_eq!(of(f64::INFINITY, Order::Newest).stops[..20], *of(0.75, Order::Newest).stops);
    assert_eq!(of(0.0, Order::Newest).stops.len(), 1, "there is always something to do");
    assert_eq!(of(f64::NAN, Order::Newest).stops.len(), 1);
    // It is a run like any other.
    let run = Run::new(stops.select(&of(60.0, Order::Newest).stops), |_| Mark::None);
    assert_eq!(run.staged(), stops.first(20));
    // The photos in their order are all that has to be kept of it.
    let kept = run.stops().all().to_vec();
    let numbers: Vec<u32> = kept.iter().filter_map(|key| stops.stop_of(*key)).map(|stop| stop as u32).collect();
    assert_eq!(stops.select(&numbers).restrict_to(&kept).all(), kept);
}

#[test]
fn a_sitting_leaves_out_what_is_decided_and_what_is_not_wanted() {
    let mut shots: Vec<Shot> =
        bursts(&[0, HOUR]).all().iter().map(|key| Shot { key: *key, at_ms: Some(*key as i64 / 10 * HOUR), ..Shot::default() }).collect();
    shots.push(Shot { key: 99, at_ms: Some(5 * HOUR), ..Shot::default() });
    let stops = split(&shots, &Rules::default(), &|_, _| None);
    let is_open = |key: Key| key >= 20;
    let backlog = Backlog::new(&stops, By::Day, &|key| Fact { mark: if is_open(key) { Mark::None } else { Mark::Reject }, ..Fact::default() });
    let of = |only_stacks| {
        let wish = Wish { minutes: 9.0, only_stacks };
        backlog.sitting(&stops, &is_open, &backlog.ranked(Order::Newest), &Pace::default(), wish).stops
    };
    assert_eq!((of(true), of(false)), (vec![1], vec![1, 2]));
}
