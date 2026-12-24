//! The card of each face: four levels, and whether this frame has the best version of it.

use crate::compare::{self, Delta};
use crate::exposure::{BLOWN_FACE, DARKER};
use crate::face::EYES_TO_JUDGE;
use crate::stack::Stack;
use crate::stats::{median, rank};
use crate::summary::{FaceSummary, unpack, unpack_level, unpack_share};
use crate::tone::stops;
use crate::track::Track;
use crate::verdict::{Cue, Gap, Level, Person, SOFT};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

/// How this frame's version of a face compares with the same face in the other frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Version {
    /// Measurably the best of all of them.
    Best,
    /// Among the best; too close to call.
    Shared,
    Behind,
    /// The face was not found in another frame, or could not be read.
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FaceCard {
    /// Whose face it is: a place in [`crate::Verdict::people`]. `None` for a box that is not a face's.
    pub person: Option<usize>,
    /// Not just somebody in the background.
    pub prominent: bool,
    pub version: Version,
    /// Open or perhaps closed. Always tentative.
    pub eyes: Cue,
    pub sharpness: Cue,
    pub facing: Cue,
    pub light: Cue,
    /// A bigger smile than this person has in most other frames. Tentative, and never a reason to prefer a frame.
    pub bigger_smile: bool,
}

/// Distance between the eyes in the 640 px picture the detector sees, which sets how exact its landmarks are.
const DETECTED_AT: f32 = 640.0;
const EYES_TO_SEE_FACING: f32 = 12.0;
/// Turns, in degrees, up to which a face looks at the camera, and from which it looks away.
const FACING: f32 = 20.0;
const AWAY: f32 = 38.0;
/// Turn from which the far eye is hidden or squeezed, and from which neither can be judged.
const ONE_EYE: f32 = 28.0;
const NO_EYES: f32 = 55.0;
/// Frames of a person needed before one of them can stand out.
const ENOUGH_FRAMES: usize = 3;
/// How far a face's own detail must fall behind the sharpest part of the picture before it is out of focus by itself.
const MISSED: f32 = 1.5;
const FACE_BLURRED: f32 = -0.45;

/// One face of the track being looked at.
struct Seen<'a> {
    frame: usize,
    index: usize,
    note: &'a FaceSummary,
}

pub(crate) fn cards(stack: &Stack) -> (Vec<Vec<FaceCard>>, Vec<Person>) {
    let none = Cue::none(Gap::NoRead);
    let blank = FaceCard { person: None, prominent: false, version: Version::Unknown, eyes: none, sharpness: none, facing: none, light: none, bigger_smile: false };
    let mut out: Vec<Vec<FaceCard>> = (0..stack.len()).map(|i| vec![blank; stack.summary(i).map_or(0, |s| s.faces.len())]).collect();
    let mut people = Vec::with_capacity(stack.tracks.len());
    for (person, track) in stack.tracks.iter().enumerate() {
        let cards = one(stack, track);
        let shown = cards.iter().filter(|(s, _)| stack.main[s.frame][s.index]).count();
        let prominent = shown * 2 >= cards.len() && shown > 0;
        let best = cards.iter().find(|(_, c)| c.version == Version::Best).map(|(s, _)| s.frame);
        people.push(Person { faces: track.faces.clone(), prominent, best });
        for (s, card) in cards {
            out[s.frame][s.index] = FaceCard { person: Some(person), prominent, ..card };
        }
    }
    (out, people)
}

fn one<'a>(stack: &Stack<'a>, track: &Track) -> Vec<(Seen<'a>, FaceCard)> {
    let seen: Vec<Seen> = track
        .faces
        .iter()
        .enumerate()
        .filter_map(|(frame, index)| {
            let index = (*index)?;
            Some(Seen { frame, index, note: stack.summary(frame)?.faces.get(index)? })
        })
        .collect();
    let eyes = eyes(&seen);
    let light = light(&seen);
    let smile = smiles(&seen);
    let sharp = Sharp::of(stack, &seen);
    let mut cards: Vec<FaceCard> = seen
        .iter()
        .enumerate()
        .map(|(n, s)| FaceCard {
            person: None,
            prominent: false,
            version: Version::Unknown,
            eyes: eyes[n],
            sharpness: sharp.cue(stack, s, n),
            facing: facing(s.note),
            light: light[n],
            bigger_smile: smile[n],
        })
        .collect();
    versions(stack, &seen, &mut cards);
    seen.into_iter().zip(cards).collect()
}

/// The same face in two frames: positive when `a`'s is sharper.
fn between(stack: &Stack, a: &Seen, b: &Seen) -> Option<(f32, f32)> {
    if let Some((p, q)) = stack.frame(a.frame).zip(stack.frame(b.frame)) {
        let Delta { detail, floor, .. } = compare::face(p.faces.get(a.index)?, q.faces.get(b.index)?, p.noise, q.noise)?;
        return Some((detail, floor));
    }
    Some((unpack(a.note.detail)? - unpack(b.note.detail)?, crate::stack::STORED_FACE_FLOOR))
}

/// Every version of a face against the sharpest one.
struct Sharp {
    behind: Vec<Option<f32>>,
}

impl Sharp {
    fn of(stack: &Stack, seen: &[Seen]) -> Self {
        let against = |lead: usize| -> Vec<Option<(f32, f32)>> { seen.iter().map(|s| between(stack, &seen[lead], s)).collect() };
        let Some(start) = (0..seen.len()).find(|i| seen.len() > 1 && between(stack, &seen[*i], &seen[*i]).is_some()) else {
            return Self { behind: vec![None; seen.len()] };
        };
        let first = against(start);
        let least = |v: &[Option<(f32, f32)>]| (0..v.len()).filter(|i| v[*i].is_some()).min_by(|a, b| v[*a].map(|x| x.0).partial_cmp(&v[*b].map(|x| x.0)).unwrap_or(Ordering::Equal));
        let lead = least(&first).unwrap_or(start);
        let behind = against(lead).into_iter().map(|d| d.map(|(d, floor)| if d > floor { d } else { 0.0 })).collect();
        Self { behind }
    }

    fn cue(&self, stack: &Stack, s: &Seen, n: usize) -> Cue {
        let Some(own) = unpack(s.note.detail) else { return Cue::none(if small(stack, s) { Gap::TooSmall } else { Gap::NoDetail }) };
        if small(stack, s) {
            return Cue::none(Gap::TooSmall);
        }
        let picture = stack.summary(s.frame).and_then(|f| f.detail()).unwrap_or(own);
        if own < FACE_BLURRED && picture - own > MISSED {
            return Cue::is(Level::Poor);
        }
        match self.behind[n] {
            _ if self.behind.iter().flatten().count() < 2 => Cue::none(Gap::Alone),
            None => Cue::none(Gap::NoDetail),
            Some(b) if b >= SOFT => Cue::is(Level::Poor),
            Some(b) if b > 0.0 => Cue::is(Level::Fair),
            Some(_) if !stack.has_pixels() => Cue::none(Gap::NeedsPixels),
            Some(_) => Cue::is(Level::Good),
        }
    }
}

fn small(stack: &Stack, s: &Seen) -> bool {
    let long = stack.summary(s.frame).map_or(0, |f| f.size().0.max(f.size().1));
    // Without landmarks the eyes are taken to be not quite half the box apart.
    let apart = s.note.eyes_apart().unwrap_or(s.note.rect().width() * 0.45);
    apart * f32::from(long) < EYES_TO_JUDGE
}

fn facing(f: &FaceSummary) -> Cue {
    let Some((pose, apart)) = f.pose().zip(f.eyes_apart()) else { return Cue::none(Gap::NoLandmarks) };
    let apart = apart * DETECTED_AT;
    if apart < EYES_TO_SEE_FACING && pose.yaw.abs() < NO_EYES {
        return Cue::none(Gap::TooSmall);
    }
    // Landmarks of a small face are off by several degrees more.
    let slack = if apart < 20.0 { 8.0 } else { 0.0 };
    let turned = pose.yaw.abs().max(pose.pitch.abs() - 8.0);
    Cue::is(if turned > AWAY + slack {
        Level::Poor
    } else if turned > FACING + slack {
        Level::Fair
    } else {
        Level::Good
    })
}

/// The light on a face: burnt out by itself, or much darker or brighter than the same face mostly is.
fn light(seen: &[Seen]) -> Vec<Cue> {
    let own: Vec<f32> = seen.iter().map(|s| stops(unpack_level(s.note.level))).collect();
    let usual = (seen.len() >= ENOUGH_FRAMES).then(|| median(&mut own.clone()));
    seen.iter()
        .zip(own)
        .map(|(s, own)| {
            let off = usual.map_or(0.0, |u| (u - own).max((own - u) * 0.7)) / DARKER;
            // Too dark to make anything out, whatever the skin.
            let black = 0.10 / unpack_level(s.note.level).max(0.01);
            let bad = (unpack_share(s.note.blown) / BLOWN_FACE).max(off).max(if black >= 1.0 { black } else { 0.0 });
            Cue::is(if bad >= 1.0 { Level::Poor } else if bad >= 0.55 { Level::Fair } else { Level::Good })
        })
        .collect()
}

/// How open a face's eyes are: the more open of the two, or only the near one of a turned face. Low only when both are shut.
fn openness(f: &FaceSummary) -> Result<f32, Gap> {
    let pose = f.pose().ok_or(Gap::NoLandmarks)?;
    if pose.yaw.abs() > NO_EYES {
        return Err(Gap::TurnedAway);
    }
    let [left, right] = f.open();
    let seen = match (left, right) {
        // Turned to the right of the picture: the eye on that side is the far one.
        (l, _) if pose.yaw > ONE_EYE => l,
        (_, r) if pose.yaw < -ONE_EYE => r,
        (Some(l), Some(r)) => Some(l.max(r)),
        _ => None,
    };
    seen.ok_or(Gap::TooSmall)
}

/// A pair of eyes is perhaps closed when it is far less open than the same eyes usually are in this stack. When all frames look
/// alike nothing is said: they may all be open, or all closed.
fn eyes(seen: &[Seen]) -> Vec<Cue> {
    let open: Vec<Result<f32, Gap>> = seen.iter().map(|s| openness(s.note)).collect();
    let mut known: Vec<f32> = open.iter().filter_map(|o| o.ok()).collect();
    let few = known.len() < ENOUGH_FRAMES;
    let usual = rank(&mut known, 0.65);
    let mut upper: Vec<f32> = known.iter().filter(|v| **v >= usual * 0.75).map(|v| (v - usual).abs()).collect();
    let spread = 1.4826 * median(&mut upper);
    let shut = |v: f32| v < usual * SHUT && usual - v > (4.0 * spread).max(SHUT_BY);
    let count = known.iter().filter(|v| shut(**v)).count();
    let some = count > 0 && count * 3 <= known.len() * 2;
    open.into_iter()
        .map(|o| match o {
            Err(gap) => Cue::none(gap),
            Ok(_) if few => Cue::none(if seen.len() < 2 { Gap::Alone } else { Gap::TooFewFrames }),
            Ok(_) if !some => Cue::none(Gap::SameInAll),
            Ok(v) if shut(v) => Cue::is(Level::Poor),
            Ok(v) if v < usual * NARROW => Cue::is(Level::Fair),
            Ok(_) => Cue::is(Level::Good),
        })
        .collect()
}

const SHUT: f32 = 0.55;
const SHUT_BY: f32 = 0.25;
const NARROW: f32 = 0.75;

/// Whose mouth is clearly wider than it mostly is. Only faces turned the same way are compared: turning narrows a mouth too.
fn smiles(seen: &[Seen]) -> Vec<bool> {
    let straight = |s: &Seen| s.note.pose().is_some_and(|p| p.yaw.abs() < 22.0);
    let wide: Vec<Option<f32>> = seen.iter().map(|s| s.note.mouth().filter(|_| straight(s))).collect();
    let mut known: Vec<f32> = wide.iter().flatten().copied().collect();
    if known.len() < ENOUGH_FRAMES {
        return vec![false; seen.len()];
    }
    let usual = median(&mut known);
    seen.iter()
        .zip(wide)
        .map(|(s, wide)| {
            // Two mouth corners, each about a pixel off where the detector looks.
            let chance = 3.0 * 1.4 / (s.note.eyes_apart().unwrap_or(0.0) * DETECTED_AT).max(1.0);
            wide.is_some_and(|w| w - usual > (usual * 0.12).max(chance))
        })
        .collect()
}

/// Which frame has the best version: the one with the fewest problems, then the sharpest, if it is measurably so.
fn versions(stack: &Stack, seen: &[Seen], cards: &mut [FaceCard]) {
    let trouble = |c: &FaceCard| [c.eyes, c.sharpness, c.facing, c.light].iter().filter(|q| q.level == Some(Level::Poor)).count();
    let troubles: Vec<usize> = cards.iter().map(trouble).collect();
    let Some(least) = troubles.iter().copied().min().filter(|_| seen.len() > 1) else { return };
    let good: Vec<usize> = (0..seen.len()).filter(|i| troubles[*i] == least).collect();
    let lead = |i: usize, j: usize| between(stack, &seen[i], &seen[j]).map(|(d, floor)| if d.abs() > floor { d } else { 0.0 });
    let Some(first) = good.first() else { return };
    let best = good.iter().copied().fold(*first, |b, i| if lead(i, b).unwrap_or(0.0) > 0.0 { i } else { b });
    let behind: Vec<bool> = (0..seen.len()).map(|i| i != best && (troubles[i] > least || lead(best, i).unwrap_or(0.0) > 0.0)).collect();
    let alone = behind.iter().filter(|b| !**b).count() == 1;
    for (card, behind) in cards.iter_mut().zip(behind) {
        card.version = if behind {
            Version::Behind
        } else if alone {
            Version::Best
        } else {
            Version::Shared
        };
    }
}
