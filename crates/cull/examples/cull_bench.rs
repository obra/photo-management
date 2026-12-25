//! What culling costs in a large library.
//!
//! `cargo run --release -p lightcraft-cull --example cull_bench [photos]` (a million when not said).

use std::hint::black_box;
use std::time::{Duration, Instant};

use lightcraft_cull::Key;
use lightcraft_cull::backlog::{Backlog, By, Fact, Order, Pace, Wish};
use lightcraft_cull::board::Board;
use lightcraft_cull::run::{Mark, Moved, Run, Scope};
use lightcraft_cull::stops::{Hint, Rules, Shot, Stops, looks_alike, restrict, split};

/// A small, repeatable source of chance.
struct Chance(u64);

impl Chance {
    fn below(&mut self, count: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % count.max(1)
    }
}

/// Two cameras over many days: a third of the presses are bursts, a folder for each day and camera.
fn library(photos: usize) -> Vec<Shot> {
    let mut chance = Chance(0x9E37_79B9_7F4A_7C15);
    let mut shots = Vec::with_capacity(photos);
    let (mut at, mut folder, mut today) = (1_000_000_000_000i64, 0u32, 0u32);
    let mut numbers = [1u32, 5_000];
    while shots.len() < photos {
        if today > 600 {
            (at, folder, today) = (at + 86_400_000, folder + 1, 0);
        }
        at += 1_000 + chance.below(90_000) as i64;
        let body = chance.below(2) as u32;
        let frames = if chance.below(3) == 0 { 2 + chance.below(14) } else { 1 };
        for frame in 0..frames {
            let number = &mut numbers[body as usize];
            *number = *number % 9_999 + 1;
            // One camera writes fractions of a second, the other does not.
            let time = at + frame as i64 * 130;
            let time = if body == 0 { time } else { time / 1_000 * 1_000 };
            shots.push(Shot {
                key: shots.len() as Key + 1,
                at_ms: Some(time),
                body,
                folder: folder * 2 + body,
                number: Some(*number),
                ..Shot::default()
            });
        }
        at += frames as i64 * 130;
        today += frames as u32;
    }
    shots.truncate(photos);
    shots
}

/// One photo in ten looks like the one before it.
fn hash(key: Key) -> u64 {
    (key - u64::from(key.is_multiple_of(10))).wrapping_mul(0xD6E8_FEB8_6659_FD93).rotate_left(17)
}

fn alike(a: Key, b: Key) -> Option<bool> {
    Some(looks_alike(hash(a), hash(b)))
}

/// The best of a few goes.
fn time<T>(what: &str, mut work: impl FnMut() -> T) -> T {
    let mut best = Duration::MAX;
    let mut last = None;
    for _ in 0..5 {
        let start = Instant::now();
        last = Some(work());
        best = best.min(start.elapsed());
    }
    println!("{what:<58} {:>10.3} ms", best.as_secs_f64() * 1e3);
    last.unwrap_or_else(work)
}

/// The mean and the worst of many small things.
fn each(what: &str, count: usize, mut work: impl FnMut(usize)) {
    let (mut all, mut worst) = (Duration::ZERO, Duration::ZERO);
    for i in 0..count {
        let start = Instant::now();
        work(i);
        let took = start.elapsed();
        all += took;
        worst = worst.max(took);
    }
    println!("{what:<58} {:>10.3} us each, worst {:.1} us", all.as_secs_f64() * 1e6 / count.max(1) as f64, worst.as_secs_f64() * 1e6);
}

fn bench_stops(shots: &[Shot], rules: &Rules) -> Stops {
    let mut shuffled = shots.to_vec();
    let mut chance = Chance(7);
    for i in (1..shuffled.len()).rev() {
        shuffled.swap(i, chance.below(i as u64 + 1) as usize);
    }
    let mut stops = time("split, in the order the photos were added", || split(shots, rules, &alike));
    time("split, in no order", || split(&shuffled, rules, &alike));
    println!("    {} photos, {} stops, {} stacks holding {} photos", stops.photos(), stops.len(), stops.stacks(), stops.photos_in_stacks());
    time("restrict to half the library", || restrict(&stops, &|key| key % 2 == 0).len());
    let some: Vec<Key> = (0..500).map(|_| 1 + chance.below(shots.len() as u64)).collect();
    time("restrict to 500 photos", || stops.restrict_to(&some).len());
    each("the stop of a photo", 100_000, |_| {
        black_box(stops.locate(1 + chance.below(shots.len() as u64)));
    });

    let mut now = shots.to_vec();
    each("replace: one photo gets a break, then loses it", 100, |i| {
        let key = 1 + (i / 2 * 9_973) % now.len();
        now[key - 1].hint = if i % 2 == 0 { Hint::Break } else { Hint::None };
        black_box(stops.replace(&[key as Key], &|key| now.get(key as usize - 1).copied(), &alike));
    });
    let batch: Vec<Key> = (0..200).map(|i| (1 + i * 4_999 % now.len()) as Key).collect();
    each("replace: 200 look-alike hashes that change nothing", 20, |_| {
        black_box(stops.replace(&batch, &|key| now.get(key as usize - 1).copied(), &alike));
    });
    let end = now.last().map_or(0, |shot| shot.at_ms.unwrap_or(0));
    each("replace: 100 photos arrive at the end", 20, |_| {
        let from = now.len();
        now.extend((0..100).map(|i| Shot { key: (from + i + 1) as Key, at_ms: Some(end + (from + i) as i64 * 700), ..Shot::default() }));
        let new: Vec<Key> = (from..now.len()).map(|i| i as Key + 1).collect();
        black_box(stops.replace(&new, &|key| now.get(key as usize - 1).copied(), &alike));
    });
    split(shots, rules, &alike)
}

fn bench_run(stops: &Stops) {
    let copy = || stops.clone();
    let mut run = time("start a run over everything (with a copy of the stops)", || Run::new(copy(), |_| Mark::None));
    for stop in (0..stops.len()).filter(|stop| stops.is_stack(*stop)) {
        run.set_best(stop as u32, stops.frames(stop).last().copied());
    }
    each("next stop", 100_000, |_| {
        black_box(run.next_stop());
    });
    each("Return: plan and take over", 50_000, |_| {
        black_box(run.plan_commit());
        black_box(run.committed());
    });
    each("pick with auto-advance", 50_000, |_| {
        if let Some(key) = run.staged() {
            black_box(run.decided(key, Mark::Pick, true));
        }
    });
    each("what to have ready", 10_000, |_| {
        black_box(run.warm(3));
        run.next_stop();
    });
    each("position and counts", 10_000, |_| {
        black_box((run.position(), *run.counts()));
    });
    run.review(Scope::All);
    each("next stop that was skipped, when there is none", 1_000, |_| {
        run.review(Scope::Skipped);
        assert_eq!(run.next_stop(), Moved::Finished);
    });
    run.set_scope(Scope::All);
    let saved = time("save", || run.save());
    println!("    {} bytes as JSON", serde_json::to_string(&saved).map_or(0, |text| text.len()));
    let marks: Vec<Mark> = (0..=stops.photos() as Key).map(|key| run.mark(key).unwrap_or_default()).collect();
    time("restore (with a copy of the stops)", || Run::restore(copy(), &saved, |key| marks[key as usize]));

    let mut board = time("open the board", || Board::open(&run, 12));
    each("turn a page", 1_000, |i| board.turn_to(&run, i * 7));
    each("commit a page", 1_000, |_| {
        for stop in board.rows().iter().map(|row| row.stop).collect::<Vec<_>>() {
            board.on_screen(&mut run, stop);
        }
        let commit = board.plan_commit(&run);
        board.committed(&mut run, &commit);
    });
}

fn bench_backlog(stops: &Stops) {
    let fact = |key: Key| Fact { bytes: 25_000_000 + key % 1_000, named: key.is_multiple_of(40), ..Fact::default() };
    let mut backlog = time("backlog: all shoots", || Backlog::new(stops, By::Shoot, &fact));
    println!("    {} shoots", backlog.shoots().len());
    let mut chance = Chance(9);
    each("backlog: one photo is decided", 10_000, |_| backlog.refresh(stops, &[1 + chance.below(stops.photos() as u64)], &fact));
    let ranked = time("backlog: what is likely to matter", || backlog.ranked(Order::LikelyToMatter));
    let wish = Wish { minutes: 30.0, only_stacks: false };
    let sitting = time("backlog: a sitting of 30 minutes", || backlog.sitting(stops, &|_| true, &ranked, &Pace::default(), wish));
    println!("    {} stops from {} shoots, {:.0} s", sitting.stops.len(), sitting.shoots.len(), sitting.time.seconds);
}

fn main() {
    let photos = std::env::args().nth(1).and_then(|count| count.parse().ok()).unwrap_or(1_000_000);
    let shots = library(photos);
    let stops = bench_stops(&shots, &Rules::default());
    bench_run(&stops);
    bench_backlog(&stops);
}
