//! The one place that turns reads into words. Every text is an English template that the interface translates as it is and the
//! command line prints as it is. No numbers of the machine's own: what is shown is a word, or the reason why there is none.

use crate::compare::Region;
use crate::faces::Version;
use crate::verdict::{Best, Cue, Gap, Issue, Level, Reason, Verdict};
use std::fmt;

/// A template with gaps like `{n}`, and what goes into them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Phrase {
    /// The English template: the key to translate by.
    pub text: &'static str,
    pub args: Vec<(&'static str, usize)>,
}

impl Phrase {
    fn plain(text: &'static str) -> Self {
        Self { text, args: Vec::new() }
    }

    /// Puts the numbers into a translation of [`Phrase::text`].
    pub fn fill(&self, template: &str) -> String {
        self.args.iter().fold(template.to_owned(), |text, (name, value)| text.replace(&format!("{{{name}}}"), &value.to_string()))
    }
}

impl fmt::Display for Phrase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.fill(self.text))
    }
}

pub const NO_FACES: &str = "No faces in this photo";
/// Shown beside a verdict made from stored reads alone ([`Verdict::early`]).
pub const EARLY: &str = "Early read";

/// The verdict on a stack, in one line.
pub fn verdict(v: &Verdict) -> Phrase {
    reason(v.reason, v.frames.len().saturating_sub(1))
}

fn reason(reason: Reason, others: usize) -> Phrase {
    match reason {
        Reason::Sharper { over: 1, .. } if others == 1 => Phrase::plain("Sharper than the other one"),
        Reason::Sharper { over, .. } if over == others => Phrase { text: "Sharper than the other {n}", args: vec![("n", over)] },
        Reason::Sharper { over: 1, .. } => Phrase::plain("Sharper than one other, and the rest have problems"),
        Reason::Sharper { over, .. } => Phrase { text: "Sharper than {n} others, and the rest have problems", args: vec![("n", over)] },
        Reason::OthersHaveIssues { issue, .. } => Phrase::plain(match issue {
            Some(Issue::EyesClosed) => "Eyes may be closed in the others",
            Some(Issue::SoftSubject | Issue::SoftFrame) => "The others are soft",
            Some(Issue::BlownFace) => "Faces are blown out in the others",
            Some(Issue::BlownArea) => "More is blown out in the others",
            Some(Issue::TooDark) => "The others are too dark",
            Some(Issue::TooBright) => "The others are too bright",
            _ => "The others are softer or may have problems",
        }),
        Reason::TooClose { .. } => Phrase::plain("Too close to call"),
        Reason::FocusMoved { .. } => Phrase::plain("Sharp in different places"),
        Reason::NotAlike { tied: 0 } => Phrase::plain("Too different to compare"),
        Reason::NotAlike { .. } => Phrase::plain("Some are too different to compare"),
        Reason::NoDetail => Phrase::plain(gap(Gap::NoDetail)),
        Reason::Bracket => Phrase::plain("Exposure bracket"),
        Reason::StillReading { read: 0, .. } => Phrase::plain(gap(Gap::NoRead)),
        Reason::StillReading { read, of } => Phrase { text: "{n} of {total} read", args: vec![("n", read), ("total", of)] },
        Reason::OnlyOneRead => Phrase::plain(gap(Gap::Alone)),
    }
}

const BEST: &str = "Best";
const TIED: &str = "Tied";
const BRACKET: &str = "Bracket";
const DIFFERENT: &str = "Different";
const SOFTER: &str = "Softer";
const BEHIND: &str = "Behind";

/// One word for one photo of a stack: what is wrong with it, or how it stands.
pub fn standing(v: &Verdict, frame: usize) -> &'static str {
    let Some(f) = v.frames.get(frame) else { return gap(Gap::NoRead) };
    match &v.best {
        Best::Clear(best) if *best == frame => BEST,
        Best::Tied(tied) if tied.contains(&frame) && f.issues.is_empty() => match (v.reason, f.focus.gap) {
            (Reason::Bracket, _) => BRACKET,
            (_, Some(Gap::Different)) => DIFFERENT,
            _ => TIED,
        },
        _ => match (f.issues.first(), f.standing, f.focus.gap) {
            (Some(issue), ..) => short(*issue),
            (None, Some(s), _) if s < 1.0 => SOFTER,
            (None, Some(_), _) if v.best != Best::Unread => BEHIND,
            (None, _, Some(why)) => gap(why),
            _ => gap(Gap::Alone),
        },
    }
}

/// A problem in a word or two, for a badge.
pub fn short(issue: Issue) -> &'static str {
    match issue {
        Issue::SoftSubject | Issue::SoftFrame => "Soft",
        Issue::CameraShake => "Shake",
        Issue::SubjectMotion => "Motion",
        Issue::BlownFace | Issue::BlownArea => "Blown out",
        Issue::TooDark => "Dark",
        Issue::TooBright => "Bright",
        Issue::EyesClosed => "Eyes?",
    }
}

/// The same problem in full.
pub fn issue(issue: Issue) -> &'static str {
    match issue {
        Issue::SoftSubject => "The subject is soft",
        Issue::SoftFrame => "The photo is soft",
        Issue::CameraShake => "The camera moved",
        Issue::SubjectMotion => "Blurred by movement",
        Issue::BlownFace => "A face is blown out in the preview",
        Issue::BlownArea => "An area is blown out in the preview",
        Issue::TooDark => "Too dark",
        Issue::TooBright => "Too bright",
        Issue::EyesClosed => "Eyes may be closed",
    }
}

/// Why something could not be said.
pub fn gap(gap: Gap) -> &'static str {
    match gap {
        Gap::NoRead => "Not analyzed yet",
        Gap::Alone => "Nothing to compare it with",
        Gap::SmallPicture => "The preview is too small to judge",
        Gap::NoDetail => "Nothing to judge focus by",
        Gap::FocusMoved => "Sharp in a different place",
        Gap::Bracket => "Exposed differently on purpose",
        Gap::Different => "Too different from the others to compare",
        Gap::NeedsPixels => "Close; open the stack for a full read",
        Gap::Unclear => "Softer, but the cause is not clear",
        Gap::Moved => "Motion blur hides the focus",
        Gap::NoLandmarks => "Eyes not found",
        Gap::TooSmall => "Too small to read",
        Gap::TooSoft => "Too soft to read the eyes",
        Gap::TurnedAway => "Turned away",
        Gap::TooFewFrames => "Too few photos of this person",
        Gap::SameInAll => "Eyes look the same in every photo",
    }
}

/// What a cue is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum About {
    Focus,
    Motion,
    Light,
    Eyes,
    FaceSharpness,
    Facing,
    FaceLight,
}

impl About {
    pub const ALL: [Self; 7] = [Self::Focus, Self::Motion, Self::Light, Self::Eyes, Self::FaceSharpness, Self::Facing, Self::FaceLight];
}

/// A cue's name, for its tooltip and for screen readers.
pub fn name(about: About) -> &'static str {
    match about {
        About::Focus => "Focus",
        About::Motion => "Motion",
        About::Light | About::FaceLight => "Light",
        About::Eyes => "Eyes",
        About::FaceSharpness => "Sharpness",
        About::Facing => "Facing",
    }
}

/// A cue in words. Good focus is only ever the best of its stack, so that is all it says.
pub fn cue(about: About, cue: Cue) -> &'static str {
    let Some(level) = cue.level else { return gap(cue.gap.unwrap_or(Gap::NoRead)) };
    match (about, level) {
        (About::Focus | About::FaceSharpness, Level::Good) => "As sharp as the best",
        (About::Focus | About::FaceSharpness, Level::Fair) => "A little soft",
        (About::Focus | About::FaceSharpness, Level::Poor) => "Soft",
        (About::Motion, Level::Good) => "As steady as the best",
        (About::Motion, Level::Fair) => "A little motion blur",
        (About::Motion, Level::Poor) => "Motion blur",
        (About::Light, Level::Good) => "No major preview light problem detected; single-channel clipping not assessed",
        (About::Light, Level::Fair) => "Exposure is a little off",
        (About::Light, Level::Poor) => "Exposure is off",
        (About::Eyes, Level::Good) => "Eyes look open",
        (About::Eyes, Level::Fair) => "Eyes narrower than in the others",
        (About::Eyes, Level::Poor) => "Eyes may be closed",
        (About::Facing, Level::Good) => "Facing the camera",
        (About::Facing, Level::Fair) => "Turned a little",
        (About::Facing, Level::Poor) => "Turned away",
        (About::FaceLight, Level::Good) => "Light is fine",
        (About::FaceLight, Level::Fair) => "Light is a little off",
        (About::FaceLight, Level::Poor) => "Too dark or blown out",
    }
}

/// What a photo was judged by.
pub fn region(region: Region) -> &'static str {
    match region {
        Region::Eyes => "Judged at the eyes",
        Region::Face => "Judged at the faces",
        Region::FocusPoint => "Judged where the camera focused",
        Region::Sharpest => "Judged by the sharpest area; the subject is not known",
        Region::Whole => "Judged by the whole photo",
    }
}

/// How this version of a face compares with the others of the same person. `None` when there is nothing to say.
pub fn version(version: Version) -> Option<&'static str> {
    match version {
        Version::Best => Some("Best version of this face"),
        Version::Shared => Some("One of the best versions of this face"),
        Version::Behind => Some("There may be a better version of this face"),
        Version::Unknown => None,
    }
}

pub const BIGGER_SMILE: &str = "May be smiling more than in most others";

/// Every template there is, once each: what a translation has to cover.
pub fn all() -> Vec<&'static str> {
    const LEVELS: [Level; 3] = [Level::Good, Level::Fair, Level::Poor];
    let sharper = |over| Reason::Sharper { percent: None, over };
    let still = |read| Reason::StillReading { read, of: 3 };
    let ties = [Reason::TooClose { tied: 2 }, Reason::FocusMoved { tied: 2 }, Reason::NotAlike { tied: 0 }, Reason::NotAlike { tied: 2 }];
    let plain = ties.into_iter().chain([sharper(1), sharper(2), sharper(3), still(1), Reason::NoDetail, Reason::Bracket]);
    let problems = Issue::ALL.iter().map(|i| Some(*i)).chain([None]).map(|issue| Reason::OthersHaveIssues { issue, over: 3 });
    let mut out: Vec<&'static str> = plain.chain(problems).map(|r| reason(r, 3).text).collect();
    out.extend([reason(sharper(1), 1).text, NO_FACES, EARLY, BEST, TIED, BRACKET, DIFFERENT, SOFTER, BEHIND, BIGGER_SMILE]);
    out.extend(Issue::ALL.iter().flat_map(|i| [short(*i), issue(*i)]));
    out.extend(Gap::ALL.iter().map(|g| gap(*g)));
    out.extend(About::ALL.iter().flat_map(|a| LEVELS.map(|l| cue(*a, Cue::is(l))).into_iter().chain([name(*a)])));
    out.extend([Region::Eyes, Region::Face, Region::FocusPoint, Region::Sharpest, Region::Whole].map(region));
    out.extend([Version::Best, Version::Shared, Version::Behind].iter().filter_map(|v| version(*v)));
    out.sort_unstable();
    out.dedup();
    out
}
