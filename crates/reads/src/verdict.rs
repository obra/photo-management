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
    /// Not measured yet, or measured by another version. There is no verdict while one is missing: a file that cannot be read
    /// has to be left out.
    #[default]
    Missing,
    /// Only what was stored: good enough for a first word, too coarse for small differences.
    Stored(&'a Summary),
    Full(&'a Frame),
}

/// What is wrong with a frame. Seen against the other frames of its stack, or bad enough to be sure of on its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Issue {
    /// The subject is soft, and the rest of the picture is not or cannot show it.
    SoftSubject,
    SoftFrame,
    /// The whole picture is smeared in one direction.
    CameraShake,
    /// What the photo was judged by is smeared in one direction, and it cannot be said that the camera did it.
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
    /// The frames are sharp in different places.
    FocusMoved,
    /// The light was changed on purpose from frame to frame.
    Bracket,
    /// Another size, another source or another scene than the rest of the stack.
    Different,
    /// Only what was stored is at hand, and the difference is too small for it.
    NeedsPixels,
    /// Softer, but it cannot be told whether from movement or from focus.
    Unclear,
    /// Movement blurred it, so its focus cannot be seen.
    Moved,
    /// The detector gave no eyes, nose and mouth.
    NoLandmarks,
    /// The face is too small.
    TooSmall,
    /// The face is too soft.
    TooSoft,
    /// The face is turned too far to see both eyes.
    TurnedAway,
    /// Too few frames of this person to tell.
    TooFewFrames,
    /// The eyes look the same in every frame: open or closed, it cannot be said which.
    SameInAll,
}

impl Gap {
    pub const ALL: [Self; 16] = [
        Self::NoRead,
        Self::Alone,
        Self::SmallPicture,
        Self::NoDetail,
        Self::FocusMoved,
        Self::Bracket,
        Self::Different,
        Self::NeedsPixels,
        Self::Unclear,
        Self::Moved,
        Self::NoLandmarks,
        Self::TooSmall,
        Self::TooSoft,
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
    /// No frame does. These are left, in the order given: land on the first. It can be a single one, when it is no better than
    /// the others but their eyes may be closed.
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
    /// The others have problems this one has not; `issue` when that is the same one in all of them and decided alone.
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
    /// Frames that do not show the same scene, or not at the same size: `tied` are left, 0 when nothing could be compared.
    NotAlike {
        tied: usize,
    },
    /// The same scene, with nothing in it sharp-edged enough to judge by.
    NoDetail,
    /// The light was changed on purpose from frame to frame: which one is right is not for a machine to say.
    Bracket,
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
    /// The one frame with the best version of this face, when one is measurably best. Never because of a guess about eyes.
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
    let (best, reason) = Field { stack: &stack, lights: &lights, frames: &frames }.decide(&sharpness);
    if let Best::Clear(i) = best {
        frames[i].standing = Some(1.0);
    }
    Verdict { best, reason, frames, people, early: !stack.has_pixels() && stack.read() > 0 }
}

/// Every frame against the sharpest one.
struct Sharpness {
    leader: Option<usize>,
    /// The leader's lead over each frame.
    against: Vec<Option<Delta>>,
}

impl Sharpness {
    fn of(stack: &Stack) -> Self {
        let Some(start) = stack.base() else { return Self { leader: None, against: vec![None; stack.len()] } };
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
            return self.against.iter().any(Option::is_some).then_some(0.0);
        }
        self.against[i].map(|d| if d.sharper() == Ordering::Greater { d.detail } else { 0.0 })
    }

    /// Whether a frame is sharp somewhere else than those it was compared with.
    fn elsewhere(&self, i: usize) -> bool {
        match self.against[i] {
            Some(d) => d.elsewhere,
            None => self.leader == Some(i) && self.against.iter().flatten().all(|d| d.elsewhere),
        }
    }

    fn standing(&self, i: usize, issues: &[Issue]) -> Option<f32> {
        let focus = 1.0 - self.behind(i)?.min(0.9);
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
    let (mut focus, mut motion) = if let Some(gap) = too_little(summary) {
        (Cue::none(gap), Cue::none(gap))
    } else if let Some(behind) = sharpness.behind(i) {
        let kind = softness(delta, behind);
        issues.extend(kind);
        compared(behind, delta, kind, sharpness.elsewhere(i), stack.has_pixels())
    } else {
        let gap = if stack.read() > 1 { incomparable(stack, i) } else { Gap::Alone };
        (Cue::none(gap), Cue::none(gap))
    };
    // What a picture shows without any other outranks being the best of a bad lot.
    if let Some(own) = alone(summary, &stack.main[i]) {
        if !issues.iter().any(|i| matches!(i, Issue::CameraShake | Issue::SubjectMotion)) {
            issues.push(own);
        }
        focus = Cue::is(Level::Poor);
    }
    if stack.is_bracket() {
        if focus.gap == Some(Gap::FocusMoved) {
            focus = Cue::none(Gap::Bracket);
        }
        if motion.gap == Some(Gap::FocusMoved) {
            motion = Cue::none(Gap::Bracket);
        }
    }
    issues.sort_by_key(|i| *i as u8);
    issues.dedup();
    let region = delta.map(|d| d.region).or_else(|| sharpness.against.iter().flatten().map(|d| d.region).next());
    FrameVerdict { standing: None, issues, region, focus, motion, light: light.cue, faces }
}

fn too_little(s: &Summary) -> Option<Gap> {
    let (w, h) = s.size();
    if usize::from(w.max(h)) < crate::measure::SMALLEST { Some(Gap::SmallPicture) } else { s.detail().is_none().then_some(Gap::NoDetail) }
}

/// Why a frame was not compared with any other.
fn incomparable(stack: &Stack, i: usize) -> Gap {
    let others = (0..stack.len()).any(|j| j != i && stack.same_scene(j));
    if others && stack.same_scene(i) { Gap::NoDetail } else { Gap::Different }
}

/// The problem behind a large difference in sharpness.
fn softness(delta: Option<Delta>, behind: f32) -> Option<Issue> {
    let d = delta.filter(|_| behind >= SOFT)?;
    let subject = matches!(d.region, Region::Eyes | Region::Face | Region::FocusPoint);
    let only_subject = subject && d.around.is_none_or(|a| a.detail < behind * 0.4);
    let moved = |s: Softness| matches!(s, Softness::Motion { .. });
    let everywhere = if subject { d.around.is_some_and(|a| moved(a.softness)) } else { d.region == Region::Whole };
    Some(match (moved(d.softness), only_subject) {
        (true, false) if everywhere => Issue::CameraShake,
        (true, _) => Issue::SubjectMotion,
        (false, true) => Issue::SoftSubject,
        (false, false) => Issue::SoftFrame,
    })
}

/// Focus and motion of a frame that was compared.
fn compared(behind: f32, delta: Option<Delta>, issue: Option<Issue>, elsewhere: bool, pixels: bool) -> (Cue, Cue) {
    let softness = delta.filter(|_| behind > 0.0).map(|d| d.softness);
    let moved = matches!(issue, Some(Issue::CameraShake | Issue::SubjectMotion));
    let focus = match behind {
        _ if moved => Cue::none(Gap::Moved),
        b if b >= SOFT => Cue::is(Level::Poor),
        b if b > 0.0 => Cue::is(Level::Fair),
        _ if elsewhere => Cue::none(Gap::FocusMoved),
        _ if !pixels => Cue::none(Gap::NeedsPixels),
        _ => Cue::is(Level::Good),
    };
    let motion = match softness {
        _ if moved => Cue::is(Level::Poor),
        Some(Softness::Motion { .. }) => Cue::is(Level::Fair),
        Some(Softness::Unclear) => Cue::none(Gap::Unclear),
        _ if elsewhere => Cue::none(Gap::FocusMoved),
        _ if !pixels => Cue::none(Gap::NeedsPixels),
        _ => Cue::is(Level::Good),
    };
    (focus, motion)
}

/// What can be said of a picture's focus without any other: only the extremes.
fn alone(s: &Summary, main: &[bool]) -> Option<Issue> {
    if nothing_sharp(s) { Some(Issue::SoftFrame) } else { all_missed(s, main).then_some(Issue::SoftSubject) }
}

fn nothing_sharp(s: &Summary) -> bool {
    s.detail().is_some_and(|d| d < NOTHING_SHARP)
}

/// How one frame beats another.
#[derive(Clone, Copy, PartialEq)]
enum Won {
    ByIssue,
    BySharpness(f32),
}

/// All that a decision rests on.
struct Field<'a> {
    stack: &'a Stack<'a>,
    lights: &'a [Light],
    frames: &'a [FrameVerdict],
}

impl Field<'_> {
    fn shut(&self, i: usize) -> bool {
        self.frames[i].issues.contains(&Issue::EyesClosed)
    }

    fn better_lit(&self, i: usize, j: usize) -> bool {
        self.stack.compatible(i, j) && self.lights[i].against(&self.lights[j]) == Ordering::Greater
    }

    /// Whether frame `i` measurably beats frame `j`; `d` is its lead in sharpness.
    fn beats(&self, i: usize, j: usize, d: Option<Delta>) -> Option<Won> {
        if !self.stack.compatible(i, j) {
            return None;
        }
        let lead = d.filter(|d| d.sharper() != Ordering::Equal).map(|d| d.detail);
        match self.lights[i].against(&self.lights[j]) {
            // Better lit, but clearly softer: that is for the person to weigh.
            Ordering::Greater => lead.is_none_or(|l| l > -SOFT).then_some(Won::ByIssue),
            Ordering::Less => None,
            Ordering::Equal if (d.is_some() || self.stack.related(i, j)) && self.only_one_sharp(i, j) => Some(Won::ByIssue),
            Ordering::Equal => lead.filter(|l| *l > 0.0).map(Won::BySharpness),
        }
    }

    /// Blurred beyond recognition, a frame cannot be lined up with the others and still loses to every sharp one.
    fn only_one_sharp(&self, i: usize, j: usize) -> bool {
        let (Some(a), Some(b)) = (self.stack.summary(i), self.stack.summary(j)) else { return false };
        nothing_sharp(b) && a.detail().is_some_and(|d| d > NOTHING_SHARP + SOFT)
    }

    fn decide(&self, sharpness: &Sharpness) -> (Best, Reason) {
        let (read, of) = (self.stack.read(), self.stack.len());
        if read < of {
            return (Best::Unread, Reason::StillReading { read, of });
        }
        let Some(start) = sharpness.leader.filter(|_| read > 1) else { return (Best::Unread, Reason::OnlyOneRead) };
        if self.stack.is_bracket() {
            let sound: Vec<usize> = (0..of).filter(|i| self.frames[*i].issues.is_empty()).collect();
            return (Best::Tied(if sound.is_empty() { (0..of).collect() } else { sound }), Reason::Bracket);
        }
        let (leader, against, won) = self.climb(start, &sharpness.against);
        if against.iter().all(Option::is_none) && won.iter().all(Option::is_none) {
            let alike = incomparable(self.stack, leader) == Gap::NoDetail;
            return (Best::Unread, if alike { Reason::NoDetail } else { Reason::NotAlike { tied: 0 } });
        }
        let level = self.level(leader, &won);
        if level.len() == 1 {
            return self.one_left(leader, &won);
        }
        // Eyes that may be closed only narrow a tie down: what is left is still not measurably better.
        let open: Vec<usize> = level.iter().copied().filter(|i| !self.shut(*i)).collect();
        if open.len() == 1 {
            let issue = (level.len() == of).then_some(Issue::EyesClosed);
            return (Best::Tied(open), Reason::OthersHaveIssues { issue, over: of - 1 });
        }
        let tied = if open.is_empty() { level } else { open };
        let count = tied.len();
        let reason = if tied.iter().any(|i| *i != leader && against[*i].is_none()) {
            Reason::NotAlike { tied: count }
        } else if tied.iter().any(|i| against[*i].is_some_and(|d| d.elsewhere)) {
            Reason::FocusMoved { tied: count }
        } else {
            Reason::TooClose { tied: count }
        };
        (Best::Tied(tied), reason)
    }

    /// Starts from the sharpest frame and moves to any that beats it, until none does.
    fn climb(&self, start: usize, first: &[Option<Delta>]) -> (usize, Vec<Option<Delta>>, Vec<Option<Won>>) {
        let count = self.stack.len();
        let mut leader = start;
        let mut against = first.to_vec();
        let mut been = vec![leader];
        while let Some(next) = (0..count).filter(|i| *i != leader).find(|i| self.beats(*i, leader, against[*i].map(Delta::turned)).is_some()) {
            if been.contains(&next) || been.len() > 12 {
                // Going round in circles means that no frame is best.
                return (leader, against, vec![None; count]);
            }
            leader = next;
            been.push(next);
            against = self.stack.against(leader);
        }
        let won = (0..count).map(|i| if i == leader { None } else { self.beats(leader, i, against[i]) }).collect();
        (leader, against, won)
    }

    /// The frames nobody beats: the leader and those it does not beat, without any that has a problem another of them is far
    /// from having.
    fn level(&self, leader: usize, won: &[Option<Won>]) -> Vec<usize> {
        let level: Vec<usize> = (0..won.len()).filter(|i| *i == leader || won[*i].is_none()).collect();
        let kept: Vec<usize> = level.iter().copied().filter(|i| *i == leader || !level.iter().any(|j| self.better_lit(*j, *i))).collect();
        // Being the last one left is no proof of beating the others.
        if kept.len() == 1 { level } else { kept }
    }

    /// The leader beats every other frame.
    fn one_left(&self, leader: usize, won: &[Option<Won>]) -> (Best, Reason) {
        if self.shut(leader) {
            // The sharpest may have closed eyes. A frame that is only a little softer may be the better photo.
            let near = |i: usize| !self.shut(i) && matches!(won[i], Some(Won::BySharpness(d)) if d < SOFT);
            let tied: Vec<usize> = (0..won.len()).filter(|i| *i == leader || near(*i)).collect();
            if tied.len() > 1 {
                let count = tied.len();
                return (Best::Tied(tied), Reason::TooClose { tied: count });
            }
        }
        (Best::Clear(leader), self.why(leader, won))
    }

    fn why(&self, leader: usize, won: &[Option<Won>]) -> Reason {
        let leads: Vec<f32> = won.iter().filter_map(|w| if let Some(Won::BySharpness(d)) = w { Some(*d) } else { None }).collect();
        if let Some(least) = leads.iter().copied().reduce(f32::min) {
            let percent = (least >= SOFT / 2.0).then(|| (((least / 2.0).exp() - 1.0) * 100.0).round().min(99.0) as u8);
            return Reason::Sharper { percent, over: leads.len() };
        }
        let mut theirs = (0..won.len()).filter(|i| *i != leader).map(|i| self.lights[i].issues().next().or(self.frames[i].issues.first().copied()));
        let first = theirs.next().flatten();
        let issue = first.filter(|_| theirs.all(|i| i == first));
        Reason::OthersHaveIssues { issue, over: won.len() - 1 }
    }
}
