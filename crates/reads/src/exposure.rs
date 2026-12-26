//! What is wrong with the light of a frame. The subject is judged first; a white sky in every frame of a stack is not a problem.

use crate::stack::Stack;
use crate::stats::median;
use crate::summary::{Summary, unpack_level, unpack_share};
use crate::tone::stops;
use crate::verdict::{Cue, Gap, Issue, Level};
use std::cmp::Ordering;

/// Share of a face that is blown before it counts.
pub(crate) const BLOWN_FACE: f32 = 0.12;
/// The same for what the camera focused on.
const BLOWN_SUBJECT: f32 = 0.35;
/// Share of the picture blown in one piece here and well clear of it in another frame of the stack.
const BLOWN_MORE: f32 = 0.06;
/// Share of the whole picture blown before it is too bright whatever it shows: things are photographed on white on purpose.
const ALL_BLOWN: f32 = 0.9;
/// Share black at the focus point, or in the whole picture, beyond what is black in the least dark frame of the stack.
const CRUSHED_SUBJECT: f32 = 0.25;
const CRUSHED_MORE: f32 = 0.2;
/// Stops darker than the rest of the stack: a flash that did not fire.
pub(crate) const DARKER: f32 = 1.3;
/// With less than this share of the picture above a dark grey there is nothing to see. The moon or a few stars are more.
const LIT: f32 = 0.0005;
/// Even the skin of a face is this dark (sRGB-coded).
pub(crate) const FACE_DARK: f32 = 0.06;

const ISSUES: [Issue; 4] = [Issue::BlownFace, Issue::BlownArea, Issue::TooDark, Issue::TooBright];

/// How bad each problem of light is; 1 is where it gets its name.
#[derive(Clone, Copy)]
pub(crate) struct Light {
    bad: [f32; 4],
    pub cue: Cue,
}

impl Light {
    fn unread(gap: Gap) -> Self {
        Self { bad: [0.0; 4], cue: Cue::none(gap) }
    }

    pub fn issues(&self) -> impl Iterator<Item = Issue> + '_ {
        ISSUES.iter().zip(self.bad).filter(|(_, bad)| *bad >= 1.0).map(|(i, _)| *i)
    }

    /// `Greater` when this frame is clearly better lit. Two frames on either side of a threshold are not: one must have the
    /// problem and the other be far from it.
    pub fn against(&self, o: &Self) -> Ordering {
        let better = |a: &Self, b: &Self| a.bad.iter().zip(b.bad).any(|(a, b)| *a <= 0.5 && b >= 1.0);
        better(self, o).cmp(&better(o, self))
    }
}

pub(crate) fn lights(stack: &Stack) -> Vec<Light> {
    if stack.is_bracket() {
        return vec![Light::unread(Gap::Bracket); stack.len()];
    }
    let others = Others::of(stack);
    let one = |i: usize| match stack.summary(i).filter(|s| !s.is_empty()) {
        Some(s) => light(stack, i, s, others.as_ref().filter(|_| stack.same_scene(i))),
        None => Light::unread(Gap::NoRead),
    };
    (0..stack.len()).map(one).collect()
}

/// What the frames that show the same scene are like: the least that is lost in any of them, and the usual stops of the
/// picture, its subject and its brightest tenth.
struct Others {
    blown: f32,
    black: f32,
    subject_black: f32,
    usual: Option<[f32; 3]>,
}

impl Others {
    fn of(stack: &Stack) -> Option<Self> {
        let read: Vec<&Summary> = (0..stack.len()).filter(|i| stack.same_scene(*i)).filter_map(|i| stack.summary(i)).collect();
        let same_bias = read.windows(2).all(|w| w[0].bias() == w[1].bias());
        let usual = (read.len() >= 3 && same_bias).then(|| {
            let of = |level: fn(&Summary) -> u8| median(&mut read.iter().map(|s| stops(unpack_level(level(s)))).collect::<Vec<_>>());
            [of(|s| s.middle), of(|s| s.subject), of(|s| s.bright)]
        });
        let least = |of: fn(&Summary) -> u8| read.iter().map(|s| unpack_share(of(s))).reduce(f32::min);
        Some(Self {
            blown: least(|s| s.nearly_blown_area)?,
            // More light on purpose takes some black away on purpose.
            black: if same_bias { least(|s| s.black)? } else { 1.0 },
            subject_black: least(|s| s.subject_black)?,
            usual,
        })
    }

    /// How much more of this frame is blown, and how much darker it is.
    fn compared(&self, s: &Summary) -> (f32, f32) {
        // All of it: a face that moved into the shade is no wrong exposure, and where half of the picture is dark, the framing
        // decides which half the middle falls in. The brightest part may have been clipped before, so it has to follow only in part.
        let darker = self.usual.map_or(0.0, |[middle, subject, bright]| {
            let less = |usual: f32, level: u8| usual - stops(unpack_level(level));
            less(middle, s.middle).min(less(subject, s.subject)).min(less(bright, s.bright) * 2.5)
        });
        let crushed = (unpack_share(s.subject_black) - self.subject_black) / CRUSHED_SUBJECT;
        let crushed = crushed.max((unpack_share(s.black) - self.black) / CRUSHED_MORE);
        ((unpack_share(s.blown_area) - self.blown) / BLOWN_MORE, (darker / DARKER).max(crushed))
    }
}

fn light(stack: &Stack, i: usize, s: &Summary, others: Option<&Others>) -> Light {
    let main = || s.faces.iter().zip(&stack.main[i]).filter(|(_, m)| **m).map(|(f, _)| f);
    let (area, dark) = others.map_or((0.0, 0.0), |o| o.compared(s));
    let face = main().map(|f| unpack_share(f.blown)).fold(0.0, f32::max) / BLOWN_FACE;
    let unlit = (LIT / unpack_share(s.lit).max(1e-6)).sqrt();
    let black_face = main().map(|f| FACE_DARK / unpack_level(f.level).max(1e-3)).fold(0.0, f32::max);
    let bright = unpack_share(s.blown) / ALL_BLOWN;
    let bad = [face, area.max(unpack_share(s.subject_blown) / BLOWN_SUBJECT), dark.max(unlit).max(black_face), bright];
    let worst = bad[..3].iter().copied().fold(0.0, f32::max);
    let level = if worst >= 1.0 || bright >= 1.0 {
        Level::Poor
    } else if worst >= 0.6 {
        Level::Fair
    } else {
        Level::Good
    };
    Light { bad, cue: Cue::is(level) }
}
