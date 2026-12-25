//! How long a stop takes this person, and so how long the rest will.

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

/// Stops are timed in four sizes: photos that stand alone, then stacks from 2, 5 and 13 photos up. A stack of 30 takes
/// longer than one of 3, but nothing like ten times as long.
pub const SIZES: usize = 4;
const FROM: [usize; SIZES] = [1, 2, 5, 13];

/// Seconds a stop of each size takes until the person has shown otherwise.
const USUAL: [f64; SIZES] = [1.5, 2.5, 4.5, 8.0];

fn size_of(frames: usize) -> usize {
    FROM.partition_point(|from| *from <= frames).saturating_sub(1)
}

/// How many stops of each size there are to decide.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Work {
    pub stops: [u32; SIZES],
}

impl Work {
    pub fn add(&mut self, frames: usize) {
        self.stops[size_of(frames)] += 1;
    }

    pub(crate) fn take(&mut self, frames: usize) {
        let stops = &mut self.stops[size_of(frames)];
        *stops = stops.saturating_sub(1);
    }

    pub fn total(&self) -> usize {
        self.stops.iter().map(|stops| *stops as usize).sum()
    }

    /// Those with more than one photo.
    pub fn stacks(&self) -> usize {
        self.total() - self.stops[0] as usize
    }

    pub(super) fn plus(&mut self, other: &Work) {
        for (stops, more) in self.stops.iter_mut().zip(other.stops) {
            *stops += more;
        }
    }
}

/// How many of the latest stops the pace is taken from.
const RECENT: usize = 240;
/// Whoever stops for longer than this is not looking at one stack any more.
const AWAY: f64 = 300.0;
/// A stop that took this many times as long as the person's stops of that size do was a break, if it was also longer than
/// `BRIEF` seconds.
const BREAK: f64 = 8.0;
const BRIEF: f64 = 10.0;
/// How many stops of the usual pace the person's own have to outweigh, for all sizes together and for each alone.
const DOUBT: f64 = 5.0;
const DOUBT_BY_SIZE: f64 = 8.0;
/// Fewer stops than this are no basis for a promise.
const ENOUGH: usize = 12;

/// The person's own pace, from their latest stops. Plain numbers, kept with the library's other small records.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "Vec<(u8, f32)>", into = "Vec<(u8, f32)>")]
pub struct Pace {
    /// The size of each stop and the seconds it took, oldest first.
    recent: VecDeque<(u8, f32)>,
}

/// How long some work will take.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Left {
    pub seconds: f64,
    /// How many of the person's own stops it is based on. Breaks are not among them.
    pub measured: usize,
    /// Too few to say it as if it were known.
    pub guess: bool,
}

impl Pace {
    /// A stop was finished: something in it was decided or skipped, `seconds` after the person came to it. Stops that were
    /// only passed by are not work, and should not be told.
    pub fn stop_done(&mut self, frames: usize, seconds: f64) {
        if frames == 0 || !seconds.is_finite() || seconds <= 0.0 || seconds > AWAY {
            return;
        }
        if self.recent.len() >= RECENT {
            self.recent.pop_front();
        }
        self.recent.push_back((size_of(frames) as u8, seconds as f32));
    }

    /// Seconds for a stop of each size, and how many stops say so.
    ///
    /// Every stop is taken as a multiple of what its size usually takes. The middle one of those tells breaks from work, and
    /// the mean of the rest is the pace: it has to be a mean, because the hard stacks take their time too.
    fn by_size(&self) -> ([f64; SIZES], usize) {
        let stops = || self.recent.iter().map(|(size, seconds)| ((*size as usize).min(SIZES - 1), f64::from(*seconds)));
        let mut multiples: Vec<f64> = stops().map(|(size, seconds)| seconds / USUAL[size]).collect();
        if multiples.is_empty() {
            return (USUAL, 0);
        }
        let middle = multiples.len() / 2;
        let typical = *multiples.select_nth_unstable_by(middle, f64::total_cmp).1;
        let (mut sums, mut counts) = ([0.0; SIZES], [0.0; SIZES]);
        for (size, seconds) in stops() {
            let multiple = seconds / USUAL[size];
            if multiple <= BREAK * typical || seconds <= BRIEF {
                sums[size] += multiple;
                counts[size] += 1.0;
            }
        }
        let measured: f64 = counts.iter().sum();
        let own = (sums.iter().sum::<f64>() + DOUBT) / (measured + DOUBT);
        let seconds = |size: usize| USUAL[size] * (sums[size] + DOUBT_BY_SIZE * own) / (counts[size] + DOUBT_BY_SIZE);
        (std::array::from_fn(seconds), measured as usize)
    }

    /// How long a stop with this many photos takes.
    pub fn seconds(&self, frames: usize) -> f64 {
        self.by_size().0[size_of(frames)]
    }

    /// Seconds for one stop of each size, for adding up many.
    pub(super) fn table(&self) -> impl Fn(usize) -> f64 + use<> {
        let seconds = self.by_size().0;
        move |frames| seconds[size_of(frames)]
    }

    pub fn left(&self, work: &Work) -> Left {
        let (seconds, measured) = self.by_size();
        let seconds = work.stops.iter().zip(seconds).map(|(stops, seconds)| f64::from(*stops) * seconds).sum();
        Left { seconds, measured, guess: measured < ENOUGH }
    }
}

impl From<Vec<(u8, f32)>> for Pace {
    fn from(stops: Vec<(u8, f32)>) -> Pace {
        let mut pace = Pace::default();
        for (size, seconds) in stops.into_iter().filter(|(size, _)| (*size as usize) < SIZES) {
            pace.stop_done(FROM[size as usize], f64::from(seconds));
        }
        pace
    }
}

impl From<Pace> for Vec<(u8, f32)> {
    fn from(pace: Pace) -> Vec<(u8, f32)> {
        pace.recent.into()
    }
}
