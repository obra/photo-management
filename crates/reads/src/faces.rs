//! The card of each face: four levels, and whether this frame has the best version of it.

use crate::compare::{self, Delta};
use crate::exposure::{BLOWN_FACE, DARKER, FACE_DARK};
use crate::face::EYES_TO_JUDGE;
use crate::stack::Stack;
use crate::stats::median;
use crate::summary::{FaceSummary, Summary, unpack, unpack_level, unpack_share};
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
    /// Another one is measurably better, or as good and without eyes that may be closed.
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
const MISSED: f32 = 0.8;
/// Detail that no face in focus is without: sharp portraits have 0.7 to 1.1, blurred by 3 px in 2048 they have 0.25 to 0.35.
const FACE_BLURRED: f32 = 0.30;

/// One face of the track being looked at.
struct Seen<'a> {
    frame: usize,
    index: usize,
    note: &'a FaceSummary,
}

pub(crate) fn cards(stack: &Stack) -> (Vec<Vec<FaceCard>>, Vec<Person>) {
    let none = Cue::none(Gap::NoRead);
    let blank = FaceCard {
        person: None,
        prominent: false,
        version: Version::Unknown,
        eyes: none,
        sharpness: none,
        facing: none,
        light: none,
        bigger_smile: false,
    };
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
    let light = light(stack, &seen);
    let smile = smiles(&seen);
    let sharp = Sharp::of(stack, &seen);
    let sharpness: Vec<Cue> = seen.iter().enumerate().map(|(n, s)| sharp.cue(stack, s, n)).collect();
    let eyes = eyes(&seen, &sharpness);
    let mut cards: Vec<FaceCard> = seen
        .iter()
        .enumerate()
        .map(|(n, s)| FaceCard {
            person: None,
            prominent: false,
            version: Version::Unknown,
            eyes: eyes[n],
            sharpness: sharpness[n],
            facing: facing(s.note),
            light: light[n],
            bigger_smile: smile[n],
        })
        .collect();
    versions(stack, &seen, &mut cards);
    // A face's own clipped skin cannot support a positive sharpness meter,
    // even if the surviving edges compare well. Keep the existing raw
    // comparison, eye/pose cues, version and frame recommendation intact.
    for (s, card) in seen.iter().zip(&mut cards) {
        if card.light.level == Some(Level::Poor)
            && unpack_share(s.note.blown) >= BLOWN_FACE
            && matches!(card.sharpness.level, Some(Level::Good | Level::Fair))
        {
            card.sharpness = Cue::none(Gap::NoDetail);
        }
    }
    seen.into_iter().zip(cards).collect()
}

/// The same face in two frames: positive when `a`'s is sharper.
fn between(stack: &Stack, a: &Seen, b: &Seen) -> Option<(f32, f32)> {
    if let Some((p, q)) = stack.frame(a.frame).zip(stack.frame(b.frame)) {
        let Delta { detail, floor, .. } = compare::same_face(p.faces.get(a.index)?, q.faces.get(b.index)?, p.noise, q.noise)?;
        return Some((detail, floor));
    }
    Some((unpack(a.note.detail)? - unpack(b.note.detail)?, crate::stack::STORED_FACE_FLOOR))
}

/// How far every version of a face is behind the sharpest one; 0 when not measurably.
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
        let least = |v: &[Option<(f32, f32)>]| {
            (0..v.len()).filter(|i| v[*i].is_some()).min_by(|a, b| v[*a].map(|x| x.0).partial_cmp(&v[*b].map(|x| x.0)).unwrap_or(Ordering::Equal))
        };
        let lead = least(&first).unwrap_or(start);
        let behind = against(lead).into_iter().map(|d| d.map(|(d, floor)| if d > floor { d } else { 0.0 })).collect();
        Self { behind }
    }

    fn cue(&self, stack: &Stack, s: &Seen, n: usize) -> Cue {
        if small(stack, s) {
            return Cue::none(Gap::TooSmall);
        }
        if missed(s.note, stack.summary(s.frame).and_then(|f| f.detail())) {
            return Cue::is(Level::Poor);
        }
        match self.behind[n] {
            _ if unpack(s.note.detail).is_none() => Cue::none(Gap::NoDetail),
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
    stack.summary(s.frame).is_none_or(|f| too_small(s.note, f))
}

fn too_small(face: &FaceSummary, f: &Summary) -> bool {
    // Without landmarks the eyes are taken to be not quite half the box apart.
    let apart = face.eyes_apart().unwrap_or(face.rect().width() * 0.45);
    apart * f32::from(f.size().0.max(f.size().1)) < EYES_TO_JUDGE
}

/// Whether a face is out of focus by itself, with something else in the picture that is sharp.
fn missed(face: &FaceSummary, picture: Option<f32>) -> bool {
    unpack(face.detail).zip(picture).is_some_and(|(own, picture)| own < FACE_BLURRED && picture - own > MISSED)
}

/// Whether the focus went past everybody the photo is of; `main` says who they are.
pub(crate) fn all_missed(f: &Summary, main: &[bool]) -> bool {
    let mut of = f.faces.iter().zip(main).filter(|(_, m)| **m).peekable();
    of.peek().is_some() && of.all(|(face, _)| !too_small(face, f) && missed(face, f.detail()))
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
fn light(stack: &Stack, seen: &[Seen]) -> Vec<Cue> {
    if stack.is_bracket() {
        return vec![Cue::none(Gap::Bracket); seen.len()];
    }
    let own: Vec<f32> = seen.iter().map(|s| stops(unpack_level(s.note.level))).collect();
    let usual = (seen.len() >= ENOUGH_FRAMES).then(|| median(&mut own.clone()));
    seen.iter()
        .zip(own)
        .map(|(s, own)| {
            let off = usual.map_or(0.0, |u| (u - own).max((own - u) * 0.7)) / DARKER;
            let black = unpack_level(s.note.level) <= FACE_DARK;
            let bad = (unpack_share(s.note.blown) / BLOWN_FACE).max(off);
            Cue::is(if bad >= 1.0 || black {
                Level::Poor
            } else if bad >= 0.55 {
                Level::Fair
            } else {
                Level::Good
            })
        })
        .collect()
}

/// The openness of the eyes that can be seen: both, or only the near one of a turned face.
fn visible(f: &FaceSummary) -> Result<[Option<f32>; 2], Gap> {
    let pose = f.pose().ok_or(Gap::NoLandmarks)?;
    if pose.yaw.abs() > NO_EYES {
        return Err(Gap::TurnedAway);
    }
    match f.open() {
        // Turned to the right of the picture: the eye on that side is the far one.
        [Some(l), _] if pose.yaw > ONE_EYE => Ok([Some(l), None]),
        [_, Some(r)] if pose.yaw < -ONE_EYE => Ok([None, Some(r)]),
        [Some(l), Some(r)] => Ok([Some(l), Some(r)]),
        _ => Err(Gap::TooSmall),
    }
}

/// Eyes are perhaps closed when each is far less open than the same eye usually is in this stack. When all frames look alike
/// nothing is said: they may all be open, or all closed. Blur closes eyes too, so a soft face is not read.
fn eyes(seen: &[Seen], sharpness: &[Cue]) -> Vec<Cue> {
    let soft = |c: &Cue| if c.level == Some(Level::Poor) { Err(Gap::TooSoft) } else { Ok(()) };
    let open: Vec<Result<[Option<f32>; 2], Gap>> = seen.iter().zip(sharpness).map(|(s, c)| soft(c).and(visible(s.note))).collect();
    let usual = [0, 1].map(|side| {
        let mut visible: Vec<f32> = open.iter().filter_map(|o| o.ok()?[side]).collect();
        let at = ((visible.len().saturating_sub(1) as f32) * 0.65).ceil() as usize;
        if visible.is_empty() { 1e-3 } else { visible.select_nth_unstable_by(at, f32::total_cmp).1.max(1e-3) }
    });
    // How open each frame's eyes are against the usual: together, and the more open one.
    let share: Vec<Result<(f32, f32), Gap>> = open
        .iter()
        .map(|o| {
            o.map(|pair| {
                let part: Vec<f32> = pair.iter().zip(usual).filter_map(|(v, u)| v.map(|v| v / u)).collect();
                (part.iter().sum::<f32>() / part.len().max(1) as f32, part.iter().copied().fold(0.0, f32::max))
            })
        })
        .collect();
    let known: Vec<(f32, f32)> = share.iter().filter_map(|s| s.ok()).collect();
    let mut wide: Vec<f32> = known.iter().map(|s| s.0).filter(|v| *v >= NARROW).collect();
    let middle = median(&mut wide);
    wide.iter_mut().for_each(|v| *v = (*v - middle).abs());
    let spread = 1.4826 * median(&mut wide);
    let shut = |(both, one): (f32, f32)| both < SHUT && one < ONE_SHUT && middle - both > 4.0 * spread;
    let count = known.iter().filter(|s| shut(**s)).count();
    let some = count > 0 && count * 3 <= known.len() * 2;
    let few = known.len() < ENOUGH_FRAMES;
    share
        .into_iter()
        .map(|s| match s {
            Err(gap) => Cue::none(gap),
            Ok(_) if few => Cue::none(if seen.len() < 2 { Gap::Alone } else { Gap::TooFewFrames }),
            Ok(_) if !some => Cue::none(Gap::SameInAll),
            Ok(s) if shut(s) => Cue::is(Level::Poor),
            Ok((both, _)) if both < NARROW => Cue::is(Level::Fair),
            Ok(_) => Cue::is(Level::Good),
        })
        .collect()
}

/// Share of the usual openness under which both eyes together, and the more open one alone, look closed.
const SHUT: f32 = 0.62;
const ONE_SHUT: f32 = 0.80;
/// Under this they are narrower than usual.
const NARROW: f32 = 0.78;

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

/// Which frame has the best version: turned to the camera and well lit, then the sharpest, if it is measurably so. Eyes that may
/// be closed only decide between equals, and never make a version the best one.
fn versions(stack: &Stack, seen: &[Seen], cards: &mut [FaceCard]) {
    let poor = |c: Cue| c.level == Some(Level::Poor);
    let trouble: Vec<usize> = cards.iter().map(|c| usize::from(poor(c.facing)) + usize::from(poor(c.light))).collect();
    let least = trouble.iter().copied().min().unwrap_or(0);
    let lead = |i: usize, j: usize| between(stack, &seen[i], &seen[j]).map(|(d, floor)| if d.abs() > floor { d } else { 0.0 });
    let fine = (0..seen.len()).filter(|i| trouble[*i] == least);
    let sharpest = fine.reduce(|best, i| if lead(i, best).is_some_and(|d| d > 0.0) { i } else { best });
    let Some(best) = sharpest.filter(|_| seen.len() > 1) else { return };
    // How far each is behind; troubled ones are, by any amount.
    let behind = |i: usize| {
        if i == best {
            Some(0.0)
        } else if trouble[i] > least {
            Some(f32::MAX)
        } else {
            lead(best, i)
        }
    };
    let behind: Vec<Option<f32>> = (0..seen.len()).map(behind).collect();
    let shut = |i: usize| poor(cards[i].eyes);
    let open_within = |far: f32| (0..seen.len()).any(|i| !shut(i) && behind[i].is_some_and(|d| d <= far));
    let known = behind.iter().flatten().count();
    let alone = known == seen.len() && behind.iter().filter(|d| **d == Some(0.0)).count() == 1;
    let version = |i: usize| match behind[i] {
        Some(_) if known < 2 => Version::Unknown,
        None => Version::Unknown,
        Some(d) if d > 0.0 || shut(i) && open_within(0.0) => Version::Behind,
        // Sharpest with its eyes perhaps closed, while an open-eyed one is only a little softer: not for a machine to say.
        Some(_) if alone && !(shut(i) && open_within(SOFT)) => Version::Best,
        Some(_) => Version::Shared,
    };
    let versions: Vec<Version> = (0..seen.len()).map(version).collect();
    cards.iter_mut().zip(versions).for_each(|(card, version)| card.version = version);
}

#[cfg(test)]
mod clipping_validity_tests {
    use super::*;
    use crate::cells::Sums;
    use crate::face::{ACROSS, DOWN, Face, Pose};
    use crate::summary::{VERSION, pack, pack_level, pack_share};
    use crate::{Best, Frame, Issue, Reading, Rect, Source, judge, verdict};

    // Explicitly author measurement-domain inputs, not a fake detector or
    // an image-level proof. The tile evidence stays comparable even when
    // the same face's independently sampled skin is severely clipped.
    fn measured(detail: [f32; 2], blown: [f32; 2], level: [f32; 2]) -> Frame {
        let faces: Vec<Face> = (0..2)
            .map(|i| {
                let x = 0.18 + i as f32 * 0.44;
                Face {
                    rect: Rect::new(x, 0.3, x + 0.2, 0.6),
                    eyes_apart: Some(80.0),
                    pose: Some(Pose { yaw: 0.0, pitch: 0.0 }),
                    open: [Some(1.0); 2],
                    mouth: Some(0.8),
                    level: level[i],
                    blown: blown[i],
                    tiles: vec![Sums { n: 100.0, fine: [detail[i].exp(), 0.0, detail[i].exp()], coarse: [1.0, 0.0, 1.0] }; ACROSS * DOWN],
                    look: if i == 0 { vec![1.0, 0.0] } else { vec![0.0, 1.0] },
                    ..Face::default()
                }
            })
            .collect();
        let mut summary = Summary {
            version: VERSION,
            source: Source::File,
            size: [1024, 768],
            look: 1,
            middle: pack_level(0.5),
            bright: pack_level(0.7),
            subject: pack_level(0.5),
            lit: pack_share(1.0),
            detail: pack(Some(detail[0].max(detail[1]))),
            faces: faces.iter().map(|f| FaceSummary::of(f, 0.0, 1024.0)).collect(),
            ..Summary::default()
        };
        summary.set_bias(None);
        Frame { summary, width: 1024, height: 768, faces, ..Frame::default() }
    }

    fn valid() -> Frame {
        measured([0.8, 0.8], [0.0; 2], [0.5; 2])
    }

    #[test]
    fn clipped_face_sharpness_abstains_after_full_refinement_without_changing_other_face_or_best() {
        let reference = valid();
        let clipped = measured([0.98, 0.8], [0.75, 0.0], [0.98, 0.5]);
        let soft = measured([0.40, 0.40], [0.0; 2], [0.5; 2]);
        let v = verdict(&[&reference, &clipped, &soft]);
        assert!(!v.early);
        let f = &v.frames[1];
        // We have sharp-looking edges, a known severe specific face loss,
        // a completely valid sibling, and an independent exposure warning.
        assert!(unpack(clipped.summary.faces[0].detail) > unpack(reference.summary.faces[0].detail));
        assert!(unpack_share(clipped.summary.faces[0].blown) >= BLOWN_FACE);
        assert!(f.issues.contains(&Issue::BlownFace));
        assert_eq!(f.faces[0].light, Cue::is(Level::Poor));
        assert_eq!(f.faces[0].version, Version::Behind);
        assert_eq!(f.faces[0].facing, Cue::is(Level::Good));
        assert_eq!(f.faces[0].sharpness, Cue::none(Gap::NoDetail));
        assert_eq!(f.faces[1].light, Cue::is(Level::Good));
        assert_eq!(f.faces[1].sharpness, Cue::is(Level::Good));
        assert_eq!(v.frames[2].faces[0].sharpness, Cue::is(Level::Poor));
        assert_eq!(v.best, Best::Clear(0));
        // No whole-frame claim is inferred from a clipped individual face.
        assert_eq!(f.focus, Cue::is(Level::Good));
    }

    #[test]
    fn clipped_stored_comparison_never_publishes_fair_and_keeps_existing_needs_pixels() {
        let reference = valid();
        let clipped = measured([0.98, 0.8], [0.75, 0.0], [0.98, 0.5]);
        let fair_clipped = measured([0.56, 0.8], [0.75, 0.0], [0.98, 0.5]);
        let v = crate::verdict_stored(&[Some(reference.summary()), Some(clipped.summary())]);
        assert!(v.early);
        assert_eq!(v.frames[1].faces[0].sharpness, Cue::none(Gap::NeedsPixels));
        let v = crate::verdict_stored(&[Some(reference.summary()), Some(fair_clipped.summary())]);
        assert!(v.early);
        assert_eq!(v.frames[1].faces[0].light, Cue::is(Level::Poor));
        assert_eq!(v.frames[1].faces[0].sharpness, Cue::none(Gap::NoDetail));
        assert_eq!(v.frames[1].faces[1].sharpness, Cue::none(Gap::NeedsPixels));
    }

    #[test]
    fn scene_clipping_dark_faces_and_below_threshold_highlights_do_not_mask_valid_sharpness() {
        let reference = valid();
        let mut scene_clip = valid();
        scene_clip.summary.blown_area = pack_share(0.7);
        scene_clip.summary.nearly_blown_area = pack_share(0.7);
        scene_clip.summary.subject_blown = pack_share(0.7);
        let dark = measured([0.8; 2], [0.0; 2], [0.04, 0.5]);
        let highlight = measured([0.8; 2], [0.10, 0.0], [0.5; 2]);
        let v = verdict(&[&reference, &scene_clip, &dark, &highlight]);
        assert!(v.frames[1].issues.contains(&Issue::BlownArea));
        assert_eq!(v.frames[2].faces[0].light, Cue::is(Level::Poor));
        assert_eq!(v.frames[3].faces[0].light, Cue::is(Level::Fair));
        for frame in &v.frames {
            assert!(frame.faces.iter().all(|c| c.sharpness == Cue::is(Level::Good)));
        }
    }

    #[test]
    fn intentional_exposure_bracket_retains_existing_independent_face_cues() {
        let mut low = valid();
        let mut high = measured([0.8; 2], [0.75, 0.0], [0.98, 0.5]);
        let mut mid = valid();
        low.summary.set_bias(Some(-3));
        mid.summary.set_bias(Some(0));
        high.summary.set_bias(Some(3));
        let v = verdict(&[&low, &mid, &high]);
        assert_eq!(v.frames[2].faces[0].light, Cue::none(Gap::Bracket));
        assert_eq!(v.frames[2].faces[0].sharpness, Cue::is(Level::Good));
    }

    #[test]
    fn quantized_face_clipping_threshold_is_local_and_does_not_mask_just_below() {
        let reference = valid();
        // Existing light threshold 0.12 is between the two adjacent
        // representable sqrt-share codes 88 and 89.
        let below = measured([0.8; 2], [unpack_share(88), 0.0], [0.5; 2]);
        let above = measured([0.8; 2], [unpack_share(89), 0.0], [0.5; 2]);
        assert_eq!(below.summary.faces[0].blown, 88);
        assert_eq!(above.summary.faces[0].blown, 89);
        assert!(unpack_share(88) < BLOWN_FACE && unpack_share(89) >= BLOWN_FACE);
        let v = verdict(&[&reference, &below, &above]);
        assert_eq!(v.frames[1].faces[0].light, Cue::is(Level::Fair));
        assert_eq!(v.frames[1].faces[0].sharpness, Cue::is(Level::Good));
        assert_eq!(v.frames[2].faces[0].light, Cue::is(Level::Poor));
        assert_eq!(v.frames[2].faces[0].sharpness, Cue::none(Gap::NoDetail));
        assert_eq!(v.frames[2].faces[1].sharpness, Cue::is(Level::Good));
    }

    #[test]
    fn clipped_background_face_cannot_mask_main_face_or_claim_whole_photo_loss() {
        let demote = |mut f: Frame| {
            f.faces[0].rect = Rect::new(0.18, 0.3, 0.26, 0.43);
            f.faces[0].eyes_apart = Some(36.0);
            f.summary.faces[0] = FaceSummary::of(&f.faces[0], f.noise, 1024.0);
            f
        };
        let reference = demote(valid());
        let clipped_background = demote(measured([0.8; 2], [0.7, 0.0], [0.5; 2]));
        let v = verdict(&[&reference, &clipped_background, &reference]);
        let frame = &v.frames[1];
        assert!(!frame.faces[0].prominent && frame.faces[1].prominent);
        assert_eq!(frame.faces[0].light, Cue::is(Level::Poor));
        assert_eq!(frame.faces[0].sharpness, Cue::none(Gap::NoDetail));
        assert_eq!(frame.faces[1].light, Cue::is(Level::Good));
        assert_eq!(frame.faces[1].sharpness, Cue::is(Level::Good));
        assert!(!frame.issues.contains(&Issue::BlownFace));
        assert_eq!(frame.light, Cue::is(Level::Good));
    }

    #[test]
    fn cropped_landmarkless_guessed_seat_uses_its_own_measured_clipping_not_a_sibling() {
        use crate::{FaceIn, Input, measure};
        let (w, h) = (1024, 768);
        let faces = [
            FaceIn { rect: Rect::new(-0.1, 0.25, 0.30, 0.65), ..FaceIn::default() },
            FaceIn { rect: Rect::new(0.62, 0.25, 0.85, 0.65), ..FaceIn::default() },
        ];
        // Authored pixels: a clipped stripe through the *cropped* face's
        // guessed central seat, with no clipping near the second face.
        let mut rgb = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            for x in 0..w {
                let value = if x < 150 && (230..510).contains(&y) {
                    255
                } else if (x / 6 + y / 6) % 2 == 0 {
                    90
                } else {
                    150
                };
                rgb.extend([value; 3]);
            }
        }
        let mut f = measure(&Input { rgb: &rgb, width: w, height: h, faces: &faces, source: Source::File, ..Input::default() });
        assert_eq!(f.summary.faces.len(), 2);
        assert_eq!(f.summary.faces[0].rect().x0, 0.0);
        assert!(f.faces.iter().all(|f| f.eyes_apart.is_none()));
        assert!(unpack_share(f.summary.faces[0].blown) >= BLOWN_FACE);
        assert!(unpack_share(f.summary.faces[1].blown) < BLOWN_FACE);
        let measured_blown = [f.summary.faces[0].blown, f.summary.faces[1].blown];
        // Keep the actual measured face-local clipping, box and absence of
        // landmarks; author **comparison-domain** tiles and finite appearance
        // vectors so this witness isolates the positive-meter projection.
        // The separate actual NASA gate qualifies image-domain refinement.
        let comparison = valid();
        f.noise = 0.0;
        for (face, signal) in f.faces.iter_mut().zip(&comparison.faces) {
            face.tiles = signal.tiles.clone();
            face.look = signal.look.clone();
        }
        f.summary.detail = pack(Some(0.8));
        f.summary.faces = f.faces.iter().map(|face| FaceSummary::of(face, 0.0, 1024.0)).collect();
        assert_eq!([f.summary.faces[0].blown, f.summary.faces[1].blown], measured_blown);
        let v = verdict(&[&f, &f, &f]);
        assert!(!v.early);
        assert_eq!(v.frames[0].faces[0].light, Cue::is(Level::Poor));
        assert_eq!(v.frames[0].faces[0].sharpness, Cue::none(Gap::NoDetail));
        assert_eq!(v.frames[0].faces[0].eyes, Cue::none(Gap::NoLandmarks));
        assert_eq!(v.frames[0].faces[1].sharpness, Cue::is(Level::Good));
    }

    #[test]
    fn sharpness_abstention_follows_exact_current_summary_and_recovers_without_sticky_state() {
        let reference = valid();
        let clipped = measured([0.8; 2], [0.75, 0.0], [0.98, 0.5]);
        let recovered = valid();
        let v = verdict(&[&reference, &clipped, &recovered]);
        assert_eq!(v.frames[1].faces[0].sharpness, Cue::none(Gap::NoDetail));
        let mut stale = clipped.clone();
        stale.summary.version = VERSION + 1;
        for unavailable in [Reading::Stored(stale.summary()), Reading::Full(&stale), Reading::Missing] {
            let v = judge(&[Reading::Full(&reference), unavailable, Reading::Full(&recovered)]);
            assert!(v.frames[1].faces.is_empty());
            assert_eq!(v.frames[1].focus, Cue::none(Gap::NoRead));
            assert_eq!(v.best, Best::Unread);
        }
        let v = verdict(&[&reference, &recovered, &recovered]);
        assert_eq!(v.frames[1].faces[0].sharpness, Cue::is(Level::Good));
        assert_eq!(v.frames[1].faces[0].light, Cue::is(Level::Good));
    }
}
