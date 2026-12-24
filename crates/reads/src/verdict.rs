//! What the reads of a stack say when compared with each other. Problems come first, then focus; there is no score that adds
//! them up, because a sum hides which read decided.

use crate::compare::{Delta, Region};
use crate::exposure::{self, Light};
use crate::faces::{FaceCard, all_missed, cards};
use crate::measure::Frame;
use crate::smear::Softness;
use crate::stack::Stack;
use crate::summary::Summary;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

/// What is known about one frame of a stack.
#[derive(Clone, Copy, Default)]
pub enum Reading<'a> {
    /// Not measured yet, or measured by another version.
    #[default]
    Missing,
    /// Only what was stored: good enough for a first word, too coarse for small differences.
    Stored(&'a Summary),
    Full(&'a Frame),
}

/// What is wrong with a frame. Seen against the other frames of its stack, or bad enough to be sure of on its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Issue {
    /// The subject is out of focus while the rest of the picture is not.
    SoftSubject,
    SoftFrame,
    /// Everything is smeared in one direction.
    CameraShake,
    /// The subject is smeared and its surroundings are not.
    SubjectMotion,
    BlownFace,
    BlownArea,
    TooDark,
    TooBright,
    /// Somebody's eyes may be closed. Never certain.
    EyesClosed,
}

impl Issue {
    pub const ALL: [Self; 9] = [
        Self::SoftSubject,
        Self::SoftFrame,
        Self::CameraShake,
        Self::SubjectMotion,
        Self::BlownFace,
        Self::BlownArea,
        Self::TooDark,
        Self::TooBright,
        Self::EyesClosed,
    ];

    /// Whether this is a guess. A guess never makes a frame lose to a softer one, and is worded with "may".
    pub fn is_tentative(self) -> bool {
        self == Self::EyesClosed
    }
}

/// Three bands, because nothing here is measured finely enough for more.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Level {
    Poor,
    Fair,
    Good,
}

/// Why there is no level.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Gap {
    /// Not measured yet.
    NoRead,
    /// The only frame that was read: there is nothing to compare it with.
    Alone,
    /// The picture is too small to judge.
    SmallPicture,
    /// There is nothing sharp-edged enough to judge by.
    NoDetail,
    /// Another size, another source or another scene than the rest of the stack.
    Different,
    /// Only what was stored is at hand, and the difference is too small for it.
    NeedsPixels,
    /// Softer, but it cannot be told whether from movement or from focus.
    Unclear,
    /// The detector gave no eyes, nose and mouth.
    NoLandmarks,
    /// The face is too small.
    TooSmall,
    /// The face is turned too far to see both eyes.
    TurnedAway,
    /// Too few frames of this person to tell.
    TooFewFrames,
    /// The eyes look the same in every frame: open or closed, it cannot be said which.
    SameInAll,
}

impl Gap {
    pub const ALL: [Self; 12] = [
        Self::NoRead,
        Self::Alone,
        Self::SmallPicture,
        Self::NoDetail,
        Self::Different,
        Self::NeedsPixels,
        Self::Unclear,
        Self::NoLandmarks,
        Self::TooSmall,
        Self::TurnedAway,
        Self::TooFewFrames,
        Self::SameInAll,
    ];
}

/// One small cue: a level, or the reason why there is none. Never both, never neither.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cue {
    pub level: Option<Level>,
    pub gap: Option<Gap>,
}

impl Cue {
    pub const fn is(level: Level) -> Self {
        Self { level: Some(level), gap: None }
    }

    pub const fn none(gap: Gap) -> Self {
        Self { level: None, gap: Some(gap) }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Best {
    /// One frame measurably beats every other.
    Clear(usize),
    /// Too close to call between these, in the order given. Land on the first.
    Tied(Vec<usize>),
    /// Nothing can be said: not read yet, or nothing to compare.
    Unread,
}

impl Best {
    /// The frame to land on.
    pub fn first(&self) -> Option<usize> {
        match self {
            Self::Clear(i) => Some(*i),
            Self::Tied(tied) => tied.first().copied(),
            Self::Unread => None,
        }
    }
}

/// What decided.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Reason {
    /// Sharper than `over` others; `percent` stronger in fine detail than the next best, when the lead is far beyond chance.
    Sharper {
        percent: Option<u8>,
        over: usize,
    },
    /// The others have problems this one has not; `issue` when it is the same one in all of them.
    OthersHaveIssues {
        issue: Option<Issue>,
        over: usize,
    },
    TooClose {
        tied: usize,
    },
    /// The focus is on different things, and nobody said which is the subject.
    FocusMoved {
        tied: usize,
    },
    /// The frames do not show the same scene closely enough to compare.
    NotAlike,
    /// `read` of `of` frames are read. There is no verdict before all are.
    StillReading {
        read: usize,
        of: usize,
    },
    OnlyOneRead,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FrameVerdict {
    /// 1 for the best frames, falling towards 0 the further behind one is. `None` when it could not be compared.
    pub standing: Option<f32>,
    /// Worst first.
    pub issues: Vec<Issue>,
    /// What it was judged by, when compared.
    pub region: Option<Region>,
    pub focus: Cue,
    pub motion: Cue,
    pub light: Cue,
    /// One card for each face given to [`crate::measure`], in the same order.
    pub faces: Vec<FaceCard>,
}

/// One person followed through the stack.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Person {
    /// Which of each frame's faces it is, frame by frame.
    pub faces: Vec<Option<usize>>,
    /// Not just somebody in the background.
    pub prominent: bool,
    /// The one frame with the best version of this face, when one is measurably best.
    pub best: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Verdict {
    pub best: Best,
    pub reason: Reason,
    /// In the order given.
    pub frames: Vec<FrameVerdict>,
    /// Everybody in the stack. [`FaceCard::person`] points here.
    pub people: Vec<Person>,
    /// Made from stored numbers alone, so it may still change when the pictures are read again.
    pub early: bool,
}

/// A difference in detail this large (natural logarithm) is plain to see at full size.
pub(crate) const SOFT: f32 = 0.30;
/// Detail of the sharpest tenth of a picture under which nothing in it is in focus, whatever it shows. Sharp photographs have
/// 1.2 to 2.9; blurred by 5 px in 2048 they have 0.2 to 0.35.
const NOTHING_SHARP: f32 = 0.35;
/// Evenness under which a picture is smeared, seen on its own. Rows of roof tiles alone bring a sharp one down to 0.54.
const SMEARED: f32 = 0.42;

pub fn verdict(frames: &[&Frame]) -> Verdict {
    judge(&frames.iter().map(|f| Reading::Full(f)).collect::<Vec<_>>())
}

/// The same from stored numbers: weaker, and it says so (`early`).
pub fn verdict_stored(frames: &[Option<&Summary>]) -> Verdict {
    judge(&frames.iter().map(|f| f.map_or(Reading::Missing, Reading::Stored)).collect::<Vec<_>>())
}

/// A verdict on whatever is at hand. Pixels are used only when every frame that was read still has them.
pub fn judge(readings: &[Reading]) -> Verdict {
    let stack = Stack::new(readings);
    let lights = exposure::lights(&stack);
    let sharpness = Sharpness::of(&stack);
    let (faces, people) = cards(&stack);
    let mut frames: Vec<FrameVerdict> = faces.into_iter().enumerate().map(|(i, faces)| frame(&stack, i, faces, &lights[i], &sharpness)).collect();
    for (i, f) in frames.iter_mut().enumerate() {
        let blink = f.faces.iter().any(|c| c.prominent && c.eyes.level == Some(Level::Poor));
        if blink {
            f.issues.push(Issue::EyesClosed);
        }
        f.standing = sharpness.standing(i, &f.issues);
    }
    let (best, reason) = decide(&stack, &lights, &sharpness, &frames);
    if let Best::Clear(i) = best {
        frames[i].standing = Some(1.0);
    }
    Verdict { best, reason, frames, people, early: !stack.has_pixels() && stack.read() > 0 }
}

/// Every frame against the sharpest one.
struct Sharpness {
    /// The sharpest frame, in the stack's own numbering of comparable frames.
    leader: Option<usize>,
    against: Vec<Option<Delta>>,
}

impl Sharpness {
    fn of(stack: &Stack) -> Self {
        let Some(start) = stack.middle() else { return Self { leader: None, against: vec![None; stack.len()] } };
        let mut leader = start;
        let mut against = stack.against(leader);
        // Differences do not add up exactly, so climb until nobody is ahead of the leader.
        for _ in 0..6 {
            let ahead = |d: &Option<Delta>| d.filter(|d| !d.elsewhere).map_or(0.0, |d| -d.detail);
            let Some(next) = (0..against.len()).max_by(|a, b| ahead(&against[*a]).total_cmp(&ahead(&against[*b]))) else { break };
            if ahead(&against[next]) <= 0.0 {
                break;
            }
            leader = next;
            against = stack.against(leader);
        }
        Self { leader: Some(leader), against }
    }

    /// How far a frame is behind the sharpest: 0 when it is not measurably behind.
    fn behind(&self, i: usize) -> Option<f32> {
        if self.leader == Some(i) {
            return Some(0.0);
        }
        self.against[i].map(|d| if d.sharper() == Ordering::Greater { d.detail } else { 0.0 })
    }

    fn standing(&self, i: usize, issues: &[Issue]) -> Option<f32> {
        let behind = self.behind(i)?;
        let focus = 1.0 - (behind / 1.0).min(0.9);
        let trouble = issues.iter().any(|x| !x.is_tentative());
        let doubt = issues.iter().any(|x| x.is_tentative());
        Some(if trouble {
            focus.min(0.3)
        } else if doubt {
            focus.min(0.7)
        } else {
            focus
        })
    }
}

fn frame(stack: &Stack, i: usize, faces: Vec<FaceCard>, light: &Light, sharpness: &Sharpness) -> FrameVerdict {
    let Some(summary) = stack.summary(i) else {
        let none = Cue::none(Gap::NoRead);
        return FrameVerdict { standing: None, issues: Vec::new(), region: None, focus: none, motion: none, light: none, faces };
    };
    let mut issues: Vec<Issue> = light.issues().collect();
    let delta = sharpness.against[i];
    let (focus, motion) = if let Some(gap) = too_little(summary) {
        (Cue::none(gap), Cue::none(gap))
    } else if let Some(behind) = sharpness.behind(i).filter(|_| stack.read() > 1) {
        let others = sharpness.against.iter().any(Option::is_some);
        let kind = softness(delta, behind);
        issues.extend(kind);
        compared(behind, delta, kind, others, stack.has_pixels())
    } else {
        let gap = if stack.read() > 1 { Gap::Different } else { Gap::Alone };
        (Cue::none(gap), Cue::none(gap))
    };
    let missed = all_missed(summary, &stack.main[i]);
    let (focus, motion) = alone(summary, missed, (focus, motion), &mut issues);
    issues.sort_by_key(|i| *i as u8);
    issues.dedup();
    let region = delta.map(|d| d.region).or_else(|| sharpness.against.iter().flatten().map(|d| d.region).next());
    FrameVerdict { standing: None, issues, region, focus, motion, light: light.cue, faces }
}

fn too_little(s: &Summary) -> Option<Gap> {
    let (w, h) = s.size();
    if usize::from(w.max(h)) < crate::measure::SMALLEST { Some(Gap::SmallPicture) } else { s.detail().is_none().then_some(Gap::NoDetail) }
}

/// The problem behind a large difference in sharpness.
fn softness(delta: Option<Delta>, behind: f32) -> Option<Issue> {
    let d = delta.filter(|_| behind >= SOFT)?;
    let subject = matches!(d.region, Region::Eyes | Region::Face | Region::FocusPoint);
    let only_subject = subject && d.around.is_some_and(|v| v < behind * 0.4);
    Some(match (d.softness, only_subject) {
        (Softness::Motion { .. }, true) => Issue::SubjectMotion,
        (Softness::Motion { .. }, false) => Issue::CameraShake,
        (_, true) => Issue::SoftSubject,
        (_, false) => Issue::SoftFrame,
    })
}

fn compared(behind: f32, delta: Option<Delta>, issue: Option<Issue>, others: bool, pixels: bool) -> (Cue, Cue) {
    if !others {
        return (Cue::none(Gap::Different), Cue::none(Gap::Different));
    }
    let moved = matches!(issue, Some(Issue::CameraShake | Issue::SubjectMotion));
    let unclear = behind > 0.0 && delta.is_some_and(|d| d.softness == Softness::Unclear);
    let focus = match behind {
        _ if moved => Cue::none(Gap::Unclear),
        b if b >= SOFT => Cue::is(Level::Poor),
        b if b > 0.0 => Cue::is(Level::Fair),
        _ if !pixels => Cue::none(Gap::NeedsPixels),
        _ => Cue::is(Level::Good),
    };
    let motion = if moved {
        Cue::is(Level::Poor)
    } else if behind > 0.0 && delta.is_some_and(|d| matches!(d.softness, Softness::Motion { .. })) {
        Cue::is(Level::Fair)
    } else if unclear {
        Cue::none(Gap::Unclear)
    } else if !pixels {
        Cue::none(Gap::NeedsPixels)
    } else {
        Cue::is(Level::Good)
    };
    (focus, motion)
}

/// What can be said of a picture without any other: only the extremes, and they outrank being the best of a bad lot.
fn alone(s: &Summary, missed: bool, (focus, motion): (Cue, Cue), issues: &mut Vec<Issue>) -> (Cue, Cue) {
    let nothing_sharp = s.detail().is_some_and(|d| d < NOTHING_SHARP);
    let smeared = s.smear().is_some_and(|(evenness, _)| evenness < SMEARED);
    if smeared {
        issues.push(Issue::CameraShake);
        return (Cue::none(Gap::Unclear), Cue::is(Level::Poor));
    }
    if nothing_sharp {
        if !issues.contains(&Issue::CameraShake) {
            issues.push(Issue::SoftFrame);
        }
        return (Cue::is(Level::Poor), motion);
    }
    if missed {
        if !issues.contains(&Issue::SubjectMotion) {
            issues.push(Issue::SoftSubject);
        }
        return (Cue::is(Level::Poor), motion);
    }
    (focus, motion)
}

/// How two frames stand to each other, and what decided.
#[derive(Clone, Copy, PartialEq)]
enum Won {
    ByIssue,
    BySharpness(f32),
}

/// Whether frame `i` measurably beats frame `j`; `d` is their difference in sharpness.
fn beats(i: usize, j: usize, d: Option<&Delta>, lights: &[Light]) -> Option<Won> {
    let lead = d.filter(|d| d.sharper() != Ordering::Equal).map(|d| d.detail);
    match lights[i].against(&lights[j]) {
        // Better lit, but clearly softer: that is for the person to weigh.
        Ordering::Greater => lead.is_none_or(|l| l > -SOFT).then_some(Won::ByIssue),
        Ordering::Less => None,
        Ordering::Equal => lead.filter(|l| *l > 0.0).map(Won::BySharpness),
    }
}

fn decide(stack: &Stack, lights: &[Light], sharpness: &Sharpness, frames: &[FrameVerdict]) -> (Best, Reason) {
    let read = stack.read();
    if read < stack.len() {
        return (Best::Unread, Reason::StillReading { read, of: stack.len() });
    }
    let Some(start) = sharpness.leader.filter(|_| read > 1) else { return (Best::Unread, Reason::OnlyOneRead) };
    let (leader, against, won) = climb(stack, lights, start, &sharpness.against);
    let mut tied: Vec<usize> = (0..stack.len()).filter(|i| *i == leader || won[*i].is_none()).collect();
    // One can be too close to the leader and still have a problem that another of them is far from having.
    let outdone = |i: usize| tied.iter().any(|j| lights[*j].against(&lights[i]) == Ordering::Greater);
    let worse: Vec<usize> = tied.iter().copied().filter(|i| *i != leader && outdone(*i)).collect();
    tied.retain(|i| !worse.contains(i));
    if against.iter().all(Option::is_none) && won.iter().all(Option::is_none) {
        return (Best::Unread, Reason::NotAlike);
    }
    let shut = |i: &usize| frames[*i].issues.contains(&Issue::EyesClosed);
    if tied.len() > 1 {
        let open: Vec<usize> = tied.iter().copied().filter(|i| !shut(i)).collect();
        if let [only] = open[..] {
            let same = tied.len() == stack.len();
            return (Best::Clear(only), Reason::OthersHaveIssues { issue: same.then_some(Issue::EyesClosed), over: stack.len() - 1 });
        }
        let moved = tied.iter().any(|i| against[*i].is_some_and(|d| d.elsewhere));
        let tied_count = tied.len();
        let reason = if moved { Reason::FocusMoved { tied: tied_count } } else { Reason::TooClose { tied: tied_count } };
        return (Best::Tied(tied), reason);
    }
    if shut(&leader) {
        // The sharpest may have closed eyes. A frame that is only a little softer may be the better photo.
        tied.extend((0..stack.len()).filter(|i| *i != leader && !shut(i) && matches!(won[*i], Some(Won::BySharpness(d)) if d < SOFT)));
        if tied.len() > 1 {
            tied.sort_unstable();
            let count = tied.len();
            return (Best::Tied(tied), Reason::TooClose { tied: count });
        }
    }
    (Best::Clear(leader), why(leader, &won, frames))
}

/// Starts from the sharpest frame and moves to any that beats it, until none does.
fn climb(stack: &Stack, lights: &[Light], start: usize, first: &[Option<Delta>]) -> (usize, Vec<Option<Delta>>, Vec<Option<Won>>) {
    let mut leader = start;
    let mut against = first.to_vec();
    let mut been = vec![leader];
    loop {
        let better = (0..stack.len()).filter(|i| *i != leader).find(|&i| {
            let d = against[i].map(Delta::turned);
            beats(i, leader, d.as_ref(), lights).is_some()
        });
        match better {
            Some(next) if !been.contains(&next) && been.len() < 12 => {
                leader = next;
                been.push(next);
                against = stack.against(leader);
            }
            // Going round in circles means that no frame is best.
            Some(_) => return (leader, against, vec![None; stack.len()]),
            None => break,
        }
    }
    let won = (0..stack.len()).map(|i| if i == leader { None } else { beats(leader, i, against[i].as_ref(), lights) }).collect();
    (leader, against, won)
}

fn why(leader: usize, won: &[Option<Won>], frames: &[FrameVerdict]) -> Reason {
    let leads: Vec<f32> = won.iter().filter_map(|w| if let Some(Won::BySharpness(d)) = w { Some(*d) } else { None }).collect();
    if let Some(least) = leads.iter().copied().reduce(f32::min) {
        let percent = (least >= SOFT / 2.0).then(|| (((least / 2.0).exp() - 1.0) * 100.0).round().min(99.0) as u8);
        return Reason::Sharper { percent, over: leads.len() };
    }
    let mut theirs = frames.iter().enumerate().filter(|(i, _)| *i != leader).map(|(_, f)| f.issues.first().copied());
    let first = theirs.next().flatten();
    let issue = first.filter(|_| theirs.all(|i| i == first));
    Reason::OthersHaveIssues { issue, over: won.iter().flatten().count() }
}
