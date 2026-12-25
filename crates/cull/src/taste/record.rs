//! Whether taste has earned a say.

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

/// One stack where the plain rule had a tie and taste had an opinion, before it learned from it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Trial {
    pub(super) right: bool,
    /// The chance of a blind pick among the tied frames.
    pub(super) plain: f32,
}

impl Trial {
    fn gain(&self) -> f64 {
        f64::from(u8::from(self.right)) - f64::from(self.plain)
    }
}

/// Trials looked back on.
const RECENT: usize = 120;
/// What it takes to be allowed to speak: this many trials, right this much more often than the plain rule, and by this many
/// standard errors. It is asked again after every stack, which is why three and not two.
const ENOUGH: usize = 40;
const BETTER_BY: f64 = 0.08;
const ERRORS: f64 = 3.0;
/// Once it speaks, a person who follows its star agrees with it for that alone. So those stacks can never speak for it, only
/// against it: when it is right hardly more often than a blind pick even then, it has to earn its say again.
const ENOUGH_AGAINST: usize = 24;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct Record {
    /// Stacks where the person decided without a word from it.
    alone: VecDeque<Trial>,
    /// Stacks where the star was its own.
    led: VecDeque<Trial>,
    speaks: bool,
}

/// How often taste would have named a frame the person kept, on stacks it had not learned from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    /// Committed stacks it has learned from.
    pub stacks: u32,
    /// Of the latest of those, the ones the plain rule could not decide and taste had an opinion on, without the person
    /// seeing it.
    pub asked: usize,
    pub right: usize,
    /// How many of them the plain rule gets right by picking blindly.
    pub plain_right: f32,
    /// It is allowed to name one of several frames that are too close to call.
    pub speaks: bool,
}

impl Record {
    pub(super) fn add(&mut self, trial: Trial, led: bool) {
        let trials = if led { &mut self.led } else { &mut self.alone };
        if trials.len() >= RECENT {
            trials.pop_front();
        }
        trials.push_back(trial);
        let (mean, error) = gain(&self.alone);
        if self.speaks {
            if mean < BETTER_BY || (self.led.len() >= ENOUGH_AGAINST && gain(&self.led).0 < BETTER_BY) {
                *self = Record::default();
            }
        } else {
            self.speaks = self.alone.len() >= ENOUGH && mean >= BETTER_BY && mean >= ERRORS * error;
        }
    }

    pub(super) fn may_speak(&self) -> bool {
        self.speaks
    }

    pub(super) fn report(&self, stacks: u32) -> Report {
        Report {
            stacks,
            asked: self.alone.len(),
            right: self.alone.iter().filter(|trial| trial.right).count(),
            plain_right: self.alone.iter().map(|trial| trial.plain).sum(),
            speaks: self.speaks,
        }
    }

    pub(super) fn make_sound(&mut self) {
        for trials in [&mut self.alone, &mut self.led] {
            trials.retain(|trial| (0.0..=1.0).contains(&trial.plain));
            trials.drain(..trials.len().saturating_sub(RECENT));
        }
        self.speaks &= self.alone.len() >= ENOUGH;
    }
}

/// How much more often it was right than the plain rule: the mean, and its standard error.
fn gain(trials: &VecDeque<Trial>) -> (f64, f64) {
    let count = trials.len().max(1) as f64;
    let mean = trials.iter().map(Trial::gain).sum::<f64>() / count;
    let scatter = trials.iter().map(|trial| (trial.gain() - mean).powi(2)).sum::<f64>() / count;
    (mean, (scatter / count).sqrt())
}
