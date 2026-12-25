//! The backlog: everything nobody has decided about, in shoots, in an order that can say why, and in pieces that fit the
//! time a person has (docs/design.md, *The backlog*).

mod pace;

use std::collections::BTreeSet;
use std::ops::Range;

use serde::{Deserialize, Serialize};

use crate::Key;
use crate::run::Mark;
use crate::stops::{Stops, When};
pub use pace::{Left, Pace, SIZES, Work};

const DAY_MS: i64 = 86_400_000;

/// What the backlog has to know of a photo.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Fact {
    pub mark: Mark,
    /// What it takes on disk, everything that goes with it included.
    pub bytes: u64,
    /// The person did something with it: stars, a label, a keyword, an edit, an album, an export.
    pub worked_on: bool,
    /// Somebody the person has named is in it.
    pub named: bool,
}

/// How the library falls into shoots. Photos without a capture time are one for each folder either way.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum By {
    /// The days of the calendar.
    Day,
    /// Days, but a long pause makes two of one, and an evening that goes on past midnight stays whole.
    Shoot,
}

/// A pause that ends a shoot.
const LONG_PAUSE_MS: i64 = 3 * 3_600_000;
/// A pause over midnight that does.
const NIGHT_PAUSE_MS: i64 = 3_600_000;

impl By {
    fn splits(self, before: When, after: When) -> bool {
        match (before, after) {
            (When::At(a), When::At(b)) => {
                let other_day = a.div_euclid(DAY_MS) != b.div_euclid(DAY_MS);
                let pause = b.saturating_sub(a);
                match self {
                    By::Day => other_day,
                    By::Shoot => pause > LONG_PAUSE_MS || (other_day && pause > NIGHT_PAUSE_MS),
                }
            }
            _ => before != after,
        }
    }
}

/// Stops that belong to one occasion, and how they stand.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Shoot {
    /// Its stops in the library's partition.
    pub stops: Range<u32>,
    /// Its first photo: a name for it that lasts.
    pub first: Key,
    /// When its first and last stops began, on the camera's clock. `None` for a folder of photos without a capture time.
    pub from_ms: Option<i64>,
    pub to_ms: Option<i64>,
    #[serde(flatten)]
    pub tally: Tally,
}

impl Shoot {
    /// The day it began, in days since 1 January 1970.
    pub fn day(&self) -> Option<i64> {
        Some(self.from_ms?.div_euclid(DAY_MS))
    }
}

/// How some photos stand. The photos that are neither picked nor rejected are the undecided ones.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tally {
    pub photos: u32,
    pub stacks: u32,
    pub photos_in_stacks: u32,
    pub picked: u32,
    pub rejected: u32,
    /// Stops with something undecided, by size.
    pub to_go: Work,
    pub bytes: u64,
    /// What rejected photos take up. A cleanup gives that back now.
    pub rejected_bytes: u64,
    /// What would be rejected if every undecided stack kept one photo, its largest. An estimate of the most there is to
    /// gain, not a promise.
    pub spare_bytes: u64,
    pub worked_on: u32,
    pub named: u32,
}

impl Tally {
    pub fn undecided(&self) -> u32 {
        self.photos - self.picked - self.rejected
    }

    fn plus(&mut self, other: &Tally) {
        self.photos += other.photos;
        self.stacks += other.stacks;
        self.photos_in_stacks += other.photos_in_stacks;
        self.picked += other.picked;
        self.rejected += other.rejected;
        self.to_go.plus(&other.to_go);
        self.bytes = self.bytes.saturating_add(other.bytes);
        self.rejected_bytes = self.rejected_bytes.saturating_add(other.rejected_bytes);
        self.spare_bytes = self.spare_bytes.saturating_add(other.spare_bytes);
        self.worked_on += other.worked_on;
        self.named += other.named;
    }

    fn stop(&mut self, frames: &[Key], facts: &dyn Fn(Key) -> Fact) {
        let (mut open, mut open_bytes, mut largest, mut picked) = (0u32, 0u64, 0u64, false);
        for key in frames {
            let fact = facts(*key);
            self.bytes = self.bytes.saturating_add(fact.bytes);
            self.worked_on += u32::from(fact.worked_on);
            self.named += u32::from(fact.named);
            match fact.mark {
                Mark::Pick => {
                    self.picked += 1;
                    picked = true;
                }
                Mark::Reject => {
                    self.rejected += 1;
                    self.rejected_bytes = self.rejected_bytes.saturating_add(fact.bytes);
                }
                Mark::None => {
                    open += 1;
                    open_bytes = open_bytes.saturating_add(fact.bytes);
                    largest = largest.max(fact.bytes);
                }
            }
        }
        self.photos += frames.len() as u32;
        if open > 0 {
            self.to_go.add(frames.len());
        }
        if frames.len() > 1 {
            self.stacks += 1;
            self.photos_in_stacks += frames.len() as u32;
            self.spare_bytes = self.spare_bytes.saturating_add(if picked { open_bytes } else { open_bytes - largest });
        }
    }
}

/// What to do first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Order {
    #[default]
    Newest,
    Oldest,
    /// The most stacks nobody has decided about.
    MostStacks,
    /// The most bytes to win back ([`Tally::spare_bytes`]).
    MostSpace,
    /// The most signs that the person cares about it, which [`Ranked::reasons`] name.
    LikelyToMatter,
}

/// A sign that a shoot matters to the person. None of them is about how good the photos are: nothing here has looked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "sign")]
pub enum Sign {
    /// Photos with somebody the person has named.
    People { photos: u32 },
    /// Photos they rated, labelled, edited or used.
    WorkedOn { photos: u32 },
    /// They began to decide here, and left.
    Started { decided: u32, of: u32 },
    /// They tried again and again: this many of the photos are in stacks.
    ManyTries { photos: u32, stacks: u32 },
    /// Many more photos than they usually take on one occasion.
    BigDay { photos: u32, usual: u32 },
}

/// A sign and how much it counts for, from 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Reason {
    #[serde(flatten)]
    pub sign: Sign,
    pub weight: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ranked {
    /// Which of [`Backlog::shoots`].
    pub shoot: u32,
    /// Strongest first. Their weights added up are the order of [`Order::LikelyToMatter`]; for the others there are none, the
    /// order speaks for itself.
    pub reasons: Vec<Reason>,
}

/// Work for the time a person has.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sitting {
    /// The stops to walk, in the library's partition: [`Stops::select`] makes the run's of them.
    pub stops: Vec<u32>,
    pub photos: usize,
    pub stacks: usize,
    /// Which shoots they come from, in the order they are worked through.
    pub shoots: Vec<u32>,
    pub time: Left,
}

/// What a sitting is made for.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Wish {
    /// Infinite for the whole backlog in this order.
    pub minutes: f64,
    /// Leave photos that stand alone for another time.
    pub only_stacks: bool,
}

/// A sitting runs over by up to this share of its time when that finishes a shoot.
const TO_FINISH: f64 = 0.15;
/// Another shoot is begun only when this share of the time is still free.
const TO_BEGIN: f64 = 0.25;

/// The library in shoots. Built once, then kept right with [`Backlog::refresh`] as photos are decided; when the partition
/// changes ([`Stops::replace`]) it has to be built again.
#[derive(Clone, Debug)]
pub struct Backlog {
    shoots: Vec<Shoot>,
    total: Tally,
}

impl Backlog {
    pub fn new(stops: &Stops, by: By, facts: &dyn Fn(Key) -> Fact) -> Backlog {
        let mut shoots: Vec<Shoot> = Vec::new();
        let mut before = None;
        for stop in 0..stops.len() {
            let (Some(when), Some(first)) = (stops.when(stop), stops.first(stop)) else { continue };
            let at = if let When::At(at) = when { Some(at) } else { None };
            match shoots.last_mut().filter(|_| before.is_some_and(|before| !by.splits(before, when))) {
                Some(shoot) => {
                    shoot.stops.end = stop as u32 + 1;
                    shoot.to_ms = at;
                }
                None => shoots.push(Shoot { stops: stop as u32..stop as u32 + 1, first, from_ms: at, to_ms: at, tally: Tally::default() }),
            }
            before = Some(when);
        }
        let mut backlog = Backlog { shoots, total: Tally::default() };
        for shoot in &mut backlog.shoots {
            shoot.tally = tally(stops, &shoot.stops, facts);
        }
        backlog.add_up();
        backlog
    }

    fn add_up(&mut self) {
        self.total = Tally::default();
        for shoot in &self.shoots {
            self.total.plus(&shoot.tally);
        }
    }

    /// Photos were decided, rated or changed otherwise: counts their shoots again, and only those.
    pub fn refresh(&mut self, stops: &Stops, changed: &[Key], facts: &dyn Fn(Key) -> Fact) {
        let touched: BTreeSet<usize> = changed.iter().filter_map(|key| self.shoot_of(stops.stop_of(*key)?)).collect();
        for shoot in &touched {
            let shoot = &mut self.shoots[*shoot];
            shoot.tally = tally(stops, &shoot.stops, facts);
        }
        if !touched.is_empty() {
            self.add_up();
        }
    }

    /// In the order of the walk.
    pub fn shoots(&self) -> &[Shoot] {
        &self.shoots
    }

    /// The whole library.
    pub fn total(&self) -> &Tally {
        &self.total
    }

    /// How many shoots have something undecided.
    pub fn to_go(&self) -> usize {
        self.shoots.iter().filter(|shoot| shoot.tally.to_go.total() > 0).count()
    }

    /// The shoot a stop is in.
    pub fn shoot_of(&self, stop: usize) -> Option<usize> {
        let shoot = self.shoots.partition_point(|shoot| shoot.stops.end as usize <= stop);
        (shoot < self.shoots.len()).then_some(shoot)
    }

    /// The shoots with something undecided, what to do first at the front. Where the order says nothing, the newer comes
    /// first; shoots without a date come after those that have one.
    pub fn ranked(&self, order: Order) -> Vec<Ranked> {
        let usual = self.usual_size();
        let mut ranked: Vec<(f64, Ranked)> = Vec::new();
        for (number, shoot) in self.shoots.iter().enumerate().filter(|(_, shoot)| shoot.tally.to_go.total() > 0) {
            let reasons = if order == Order::LikelyToMatter { reasons(&shoot.tally, usual) } else { Vec::new() };
            let value = match order {
                Order::Newest | Order::Oldest => 0.0,
                Order::MostStacks => shoot.tally.to_go.stacks() as f64,
                Order::MostSpace => shoot.tally.spare_bytes as f64,
                Order::LikelyToMatter => reasons.iter().map(|reason| f64::from(reason.weight)).sum(),
            };
            ranked.push((value, Ranked { shoot: number as u32, reasons }));
        }
        let when = |ranked: &Ranked| self.shoots[ranked.shoot as usize].from_ms;
        ranked.sort_by(|(a_value, a), (b_value, b)| {
            let by_value = b_value.total_cmp(a_value);
            let (a_when, b_when) = (when(a), when(b));
            let undated_last = a_when.is_none().cmp(&b_when.is_none());
            let by_time = if order == Order::Oldest { a_when.cmp(&b_when) } else { b_when.cmp(&a_when) };
            by_value.then(undated_last).then(by_time).then(a.shoot.cmp(&b.shoot))
        });
        ranked.into_iter().map(|(_, ranked)| ranked).collect()
    }

    /// How many photos the middle one of the shoots has.
    fn usual_size(&self) -> u32 {
        let mut sizes: Vec<u32> = self.shoots.iter().map(|shoot| shoot.tally.photos).collect();
        let middle = sizes.len() / 2;
        if sizes.is_empty() { 0 } else { *sizes.select_nth_unstable(middle).1 }
    }

    /// The undecided stops to walk in the time there is: shoot by shoot in the given order, each in capture order. It
    /// always holds something if anything is left, runs a little over rather than leaving the last few stops of a shoot, and
    /// does not begin another shoot for the last minute.
    pub fn sitting(&self, stops: &Stops, is_open: &dyn Fn(Key) -> bool, order: &[Ranked], pace: &Pace, wish: Wish) -> Sitting {
        // `max` also turns a time that is no number into none.
        let budget = (wish.minutes * 60.0).max(0.0);
        let seconds = pace.table();
        let mut sitting = Sitting::default();
        let mut work = Work::default();
        let mut spent = 0.0;
        for ranked in order {
            let Some(shoot) = self.shoots.get(ranked.shoot as usize) else { continue };
            if !sitting.stops.is_empty() && budget - spent < budget * TO_BEGIN {
                break;
            }
            let open = shoot.stops.clone().filter(|stop| {
                let frames = stops.frames(*stop as usize);
                (frames.len() > 1 || !wish.only_stacks) && frames.iter().any(|key| is_open(*key))
            });
            let open: Vec<(u32, usize, f64)> =
                open.map(|stop| (stop, stops.range(stop as usize).len())).map(|(stop, frames)| (stop, frames, seconds(frames))).collect();
            let all: f64 = open.iter().map(|(.., seconds)| seconds).sum();
            let limit = if spent + all <= budget * (1.0 + TO_FINISH) { f64::INFINITY } else { budget };
            let before = sitting.stops.len();
            for (stop, frames, seconds) in open {
                if spent + seconds > limit && !sitting.stops.is_empty() {
                    break;
                }
                spent += seconds;
                sitting.stops.push(stop);
                sitting.photos += frames;
                work.add(frames);
            }
            if sitting.stops.len() > before {
                sitting.shoots.push(ranked.shoot);
            }
        }
        sitting.stacks = work.stacks();
        sitting.time = pace.left(&work);
        sitting
    }
}

fn tally(stops: &Stops, range: &Range<u32>, facts: &dyn Fn(Key) -> Fact) -> Tally {
    let mut tally = Tally::default();
    for stop in range.clone() {
        tally.stop(stops.frames(stop as usize), facts);
    }
    tally
}

/// The signs that a shoot matters, strongest first. Each counts by its share of the shoot, so that a long day does not win by
/// its length alone, and people count most.
fn reasons(tally: &Tally, usual: u32) -> Vec<Reason> {
    let share = |photos: u32| (photos as f32 / tally.photos.max(1) as f32).clamp(0.0, 1.0);
    let decided = tally.picked + tally.rejected;
    let mut reasons = Vec::new();
    let mut add = |sign: Sign, weight: f32| {
        if weight > 0.0 {
            reasons.push(Reason { sign, weight });
        }
    };
    // The first few say the most: ten photos of family among a hundred of landscape make it a family trip.
    add(Sign::People { photos: tally.named }, share(tally.named).sqrt());
    add(Sign::WorkedOn { photos: tally.worked_on }, 0.8 * share(tally.worked_on).sqrt());
    add(Sign::Started { decided, of: tally.photos }, 0.6 * share(decided).sqrt());
    let tries = if tally.stacks > 2 { 0.5 * share(tally.photos_in_stacks) } else { 0.0 };
    add(Sign::ManyTries { photos: tally.photos_in_stacks, stacks: tally.stacks }, tries);
    let times = tally.photos as f32 / usual.max(1) as f32;
    add(Sign::BigDay { photos: tally.photos, usual }, if times >= 3.0 { (0.1 * times.log2()).min(0.5) } else { 0.0 });
    reasons.sort_by(|a, b| b.weight.total_cmp(&a.weight));
    reasons
}
