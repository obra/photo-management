//! What this person's keeps have in common, learned on this machine from the stacks they committed.
//!
//! It is a small model of pairs: for a photo that was kept and one of the same stack that was not, which measured
//! differences favoured the keep. It never scores a photo on its own, never overrules a clear verdict and never marks
//! anything. It may do one thing: where the verdict is that several frames are too close to call, name one of them. It has
//! to earn even that. Before it learns from a stack it says what it would have named, and only while that has been right
//! clearly more often than the plain rule may it speak ([`Taste::report`]).

mod record;

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

pub use record::Report;
use record::{Record, Trial};

/// Something that is measured about a frame, on any scale as long as it is always the same one. More is not better: what is
/// better is what is learned.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Trait {
    /// Focus where it matters: the eyes, the face, the subject.
    SubjectFocus,
    /// Focus over the whole frame.
    FrameFocus,
    /// How little the camera or the subject moved.
    Stillness,
    /// How bright the subject is.
    Brightness,
    /// How much is not blown out.
    Highlights,
    OpenEyes,
    /// How much faces are turned to the camera.
    FacesTurned,
    /// How large the faces are.
    FaceSize,
    /// Where the frame is in its stack: 0 the first, 1 the last.
    Lateness,
}

pub const TRAITS: usize = 9;
const ALL: [Trait; TRAITS] = [
    Trait::SubjectFocus,
    Trait::FrameFocus,
    Trait::Stillness,
    Trait::Brightness,
    Trait::Highlights,
    Trait::OpenEyes,
    Trait::FacesTurned,
    Trait::FaceSize,
    Trait::Lateness,
];

/// What was measured about one frame. What was not measured says nothing, neither for the frame nor against it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Traits([Option<f32>; TRAITS]);

impl Traits {
    pub fn with(mut self, what: Trait, value: f32) -> Traits {
        self.0[what as usize] = value.is_finite().then_some(value);
        self
    }

    pub fn get(&self, what: Trait) -> Option<f32> {
        self.0[what as usize]
    }
}

/// A stack the person committed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lesson {
    /// Every frame of the stack that was on screen, in capture order.
    pub frames: Vec<Traits>,
    /// Which of them were kept.
    pub kept: Vec<usize>,
    /// The frames the plain verdict could not tell apart: several for "too close to call", one for a clear best, none where
    /// nothing was read.
    pub tied: Vec<usize>,
    /// The frame that was recommended came from here ([`Taste::name`]).
    pub led: bool,
    /// The person looked at one frame only. Keeping the one that was in front of them says nothing about the others.
    pub only_one_seen: bool,
}

/// A frame named among several that are too close to call.
#[derive(Clone, Debug, PartialEq)]
pub struct Named {
    /// Index into the frames that were asked about.
    pub frame: usize,
    /// The one that came second.
    pub over: usize,
    /// What it has over that one, by the person's own habits, strongest first.
    pub because: Vec<Because>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Because {
    pub what: Trait,
    /// The named frame has more of it; otherwise less.
    pub more: bool,
    /// Its part in the decision, from 0 to 1.
    pub share: f32,
}

/// A habit that shows in the stacks so far: "in 41 of 52 stacks you kept a frame with more of it".
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Habit {
    pub what: Trait,
    /// The keeps had more of it than the rest of the stack in this many stacks, less in that many. Stacks where it hardly
    /// differed are in neither.
    pub more: u32,
    pub less: u32,
}

/// Lessons that can still be taken back.
const PENDING: usize = 12;
/// Frames of one lesson that are looked at: a burst of 400 teaches no more than one of 40.
const MAX_FRAMES: usize = 40;
const MAX_PAIRS: usize = 64;
/// How far one step of learning goes, at first and in the end. It never goes to nothing: taste changes.
const FIRST_STEP: f32 = 0.5;
const LEAST_STEP: f32 = 0.05;
const STEP_FADES_AFTER: f32 = 20.0;
/// Pulls every weight back to nothing, so that a habit has to keep showing.
const FORGET: f32 = 0.02;
const MAX_WEIGHT: f32 = 4.0;
/// A difference counts for no more than this many usual ones.
const MAX_DIFFERENCE: f32 = 3.0;
/// How quickly the usual difference follows.
const SPREAD_STEP: f32 = 0.05;
/// How sure it has to be of the first over the second to say anything, as a chance.
const SURE: f32 = 0.6;
/// Differences smaller than this share of the usual one are not counted as habits.
const HARDLY: f32 = 0.25;
/// Stacks a habit has to show in before it is one.
const FEW: u32 = 8;

/// What has been learned. This is all there is to it: a few dozen numbers, bounded, and readable in the file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Learned {
    /// How much each trait speaks for a keep, for one usual difference in it.
    weights: Vec<f32>,
    /// The usual difference between two frames of one stack.
    spreads: Vec<f32>,
    /// Stacks in which the keeps had more of each trait, and less.
    more: Vec<u32>,
    less: Vec<u32>,
    stacks: u32,
    record: Record,
}

/// See the module's own words. `Taste::default()` knows nothing; that is also how it is reset.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "Learned", into = "Learned")]
pub struct Taste {
    learned: Learned,
    /// Commits it has not learned from yet, oldest first, because they may be undone. They are not saved.
    pending: VecDeque<(u64, Lesson)>,
}

impl Default for Taste {
    fn default() -> Self {
        Taste::from(Learned::default())
    }
}

impl From<Taste> for Learned {
    fn from(taste: Taste) -> Learned {
        taste.learned
    }
}

/// Whatever a file holds: anything that is not a sound number counts as not learned.
impl From<Learned> for Taste {
    fn from(mut learned: Learned) -> Taste {
        learned.weights.resize(TRAITS, 0.0);
        learned.spreads.resize(TRAITS, 0.0);
        learned.more.resize(TRAITS, 0);
        learned.less.resize(TRAITS, 0);
        for weight in &mut learned.weights {
            *weight = if weight.is_finite() { weight.clamp(-MAX_WEIGHT, MAX_WEIGHT) } else { 0.0 };
        }
        for spread in &mut learned.spreads {
            *spread = if spread.is_finite() { spread.max(0.0) } else { 0.0 };
        }
        learned.record.make_sound();
        Taste { learned, pending: VecDeque::new() }
    }
}

impl Taste {
    /// Forgets everything.
    pub fn forget(&mut self) {
        *self = Taste::default();
    }

    /// The person committed a stack. `id` names the commit so that it can be taken back; the lesson is learned once a few
    /// more have followed.
    pub fn committed(&mut self, id: u64, lesson: Lesson) {
        self.pending.push_back((id, lesson));
        while self.pending.len() > PENDING {
            if let Some((_, lesson)) = self.pending.pop_front() {
                self.learn(&lesson);
            }
        }
    }

    /// The commit was undone. False when it was too long ago and has been learned from.
    pub fn take_back(&mut self, id: u64) -> bool {
        let before = self.pending.len();
        self.pending.retain(|(pending, _)| *pending != id);
        self.pending.len() < before
    }

    /// Learns what is pending: the run is over, or the taste is about to be saved for good.
    pub fn settle(&mut self) {
        for (_, lesson) in std::mem::take(&mut self.pending) {
            self.learn(&lesson);
        }
    }

    fn learn(&mut self, lesson: &Lesson) {
        let is_kept = |frame: usize| lesson.kept.contains(&frame);
        let (kept, rest): (Vec<usize>, Vec<usize>) = (0..lesson.frames.len()).partition(|frame| is_kept(*frame));
        if lesson.only_one_seen || kept.is_empty() || rest.is_empty() {
            return;
        }
        if let Some(trial) = self.trial(lesson) {
            self.learned.record.add(trial, lesson.led);
        }
        let frames = |of: &[usize]| -> Vec<Traits> { spread_out(of, MAX_FRAMES).map(|frame| lesson.frames[frame]).collect() };
        let (kept, rest) = (frames(&kept), frames(&rest));
        self.follow_spread(&kept, &rest);
        self.count_habits(&kept, &rest);
        self.step(&kept, &rest);
        self.learned.stacks = self.learned.stacks.saturating_add(1);
    }

    /// What it would have named among the tied frames, against what the plain rule can do there: nothing, so its chance is
    /// that of a blind pick. `None` where there was nothing to break or it would not have spoken.
    fn trial(&self, lesson: &Lesson) -> Option<Trial> {
        let tied: Vec<usize> = lesson.tied.iter().copied().filter(|frame| *frame < lesson.frames.len()).collect();
        let kept = tied.iter().filter(|frame| lesson.kept.contains(frame)).count();
        if kept == 0 || kept == tied.len() {
            return None;
        }
        let named = self.opinion(&lesson.frames, &tied)?;
        Some(Trial { right: lesson.kept.contains(&named.frame), plain: kept as f32 / tied.len() as f32 })
    }

    /// The usual difference in each trait, so that a weight means the same whatever a trait is measured in.
    fn follow_spread(&mut self, kept: &[Traits], rest: &[Traits]) {
        for what in ALL {
            let values: Vec<f32> = kept.iter().chain(rest).filter_map(|frame| frame.get(what)).collect();
            if values.len() < 2 {
                continue;
            }
            let mean = values.iter().sum::<f32>() / values.len() as f32;
            // Twice the mean distance from the middle is about the distance between two of them.
            let here = 2.0 * values.iter().map(|value| (value - mean).abs()).sum::<f32>() / values.len() as f32;
            let spread = &mut self.learned.spreads[what as usize];
            if here > 0.0 && here.is_finite() {
                *spread = if *spread > 0.0 { *spread + SPREAD_STEP * (here - *spread) } else { here };
            }
        }
    }

    fn count_habits(&mut self, kept: &[Traits], rest: &[Traits]) {
        for what in ALL {
            let mean = |frames: &[Traits]| {
                let values: Vec<f32> = frames.iter().filter_map(|frame| frame.get(what)).collect();
                (!values.is_empty()).then(|| values.iter().sum::<f32>() / values.len() as f32)
            };
            let (Some(kept), Some(rest)) = (mean(kept), mean(rest)) else { continue };
            let least = HARDLY * self.learned.spreads[what as usize];
            let count = match kept - rest {
                more if more > least => &mut self.learned.more[what as usize],
                less if less < -least => &mut self.learned.less[what as usize],
                _ => continue,
            };
            *count = count.saturating_add(1);
        }
    }

    /// One step of logistic regression on the pairs of this stack. A stack is one lesson however many pairs it has.
    fn step(&mut self, kept: &[Traits], rest: &[Traits]) {
        let every = (kept.len() * rest.len()).div_ceil(MAX_PAIRS);
        let pairs = kept.iter().flat_map(|keep| rest.iter().map(move |other| (keep, other))).step_by(every.max(1));
        let mut slope = [0.0f32; TRAITS];
        let mut count = 0.0f32;
        for (keep, other) in pairs {
            let difference = self.difference(keep, other);
            let surprise = 1.0 - chance(self.score(&difference));
            for (slope, difference) in slope.iter_mut().zip(difference) {
                *slope += surprise * difference;
            }
            count += 1.0;
        }
        let step = (FIRST_STEP / (1.0 + self.learned.stacks as f32 / STEP_FADES_AFTER).sqrt()).max(LEAST_STEP);
        for (weight, slope) in self.learned.weights.iter_mut().zip(slope) {
            *weight = (*weight + step * (slope / count.max(1.0) - FORGET * *weight)).clamp(-MAX_WEIGHT, MAX_WEIGHT);
        }
    }

    /// How two frames differ, in usual differences.
    fn difference(&self, a: &Traits, b: &Traits) -> [f32; TRAITS] {
        std::array::from_fn(|i| {
            let spread = self.learned.spreads[i];
            match (a.0[i], b.0[i]) {
                (Some(a), Some(b)) if spread > 0.0 => ((a - b) / spread).clamp(-MAX_DIFFERENCE, MAX_DIFFERENCE),
                _ => 0.0,
            }
        })
    }

    fn score(&self, difference: &[f32; TRAITS]) -> f32 {
        self.learned.weights.iter().zip(difference).map(|(weight, difference)| weight * difference).sum()
    }

    /// The frame among `tied` that this person would most likely keep, if that is likely enough to say, allowed or not.
    fn opinion(&self, frames: &[Traits], tied: &[usize]) -> Option<Named> {
        // Each against the average of the others would let one odd frame decide; a round of pairs does not.
        let beats = |a: usize, b: usize| self.score(&self.difference(&frames[a], &frames[b]));
        let mut order: Vec<(f32, usize)> = tied.iter().map(|frame| (tied.iter().map(|other| beats(*frame, *other)).sum(), *frame)).collect();
        order.sort_by(|a, b| b.0.total_cmp(&a.0));
        let (&(_, first), &(_, second)) = (order.first()?, order.get(1)?);
        if chance(beats(first, second)) < SURE {
            return None;
        }
        Some(Named { frame: first, over: second, because: self.because(&frames[first], &frames[second]) })
    }

    fn because(&self, first: &Traits, second: &Traits) -> Vec<Because> {
        let difference = self.difference(first, second);
        let speaks = |what: Trait| self.learned.weights[what as usize] * difference[what as usize];
        let all: f32 = ALL.into_iter().map(speaks).filter(|part| *part > 0.0).sum();
        let mut because: Vec<Because> = ALL
            .into_iter()
            .map(|what| Because { what, more: difference[what as usize] > 0.0, share: speaks(what) / all })
            .filter(|because| because.share >= 0.15)
            .collect();
        because.sort_by(|a, b| b.share.total_cmp(&a.share));
        because
    }

    /// Names one of several frames that are too close to call, with the reasons. `None` while it has not earned that, or
    /// when it is not sure: then they stay too close to call.
    pub fn name(&self, frames: &[Traits], tied: &[usize]) -> Option<Named> {
        let sound = tied.iter().all(|frame| *frame < frames.len());
        if self.learned.record.may_speak() && sound { self.opinion(frames, tied) } else { None }
    }

    /// How often it agreed with the person, and whether that lets it speak.
    pub fn report(&self) -> Report {
        self.learned.record.report(self.learned.stacks)
    }

    /// The habits that show clearly in what the person kept, clearest first.
    pub fn habits(&self) -> Vec<Habit> {
        let habit = |what: Trait| Habit { what, more: self.learned.more[what as usize], less: self.learned.less[what as usize] };
        // How far from an even split, in standard errors of one.
        let clear = |habit: &Habit| f64::from(habit.more.abs_diff(habit.less)) / f64::from(habit.more.saturating_add(habit.less)).max(1.0).sqrt();
        let mut habits: Vec<Habit> =
            ALL.into_iter().map(habit).filter(|habit| habit.more.saturating_add(habit.less) >= FEW && clear(habit) >= 2.0).collect();
        habits.sort_by(|a, b| clear(b).total_cmp(&clear(a)));
        habits
    }
}

/// How likely a frame is kept over another, given how much speaks for it.
fn chance(score: f32) -> f32 {
    1.0 / (1.0 + (-score).exp())
}

/// At most `most` of some frames, evenly from all of them.
fn spread_out(frames: &[usize], most: usize) -> impl Iterator<Item = usize> + '_ {
    frames.iter().copied().step_by(frames.len().div_ceil(most).max(1))
}
