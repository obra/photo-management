//! What can be measured about a photo and how the frames of a stack compare: focus, motion, exposure, look-alikes, verdicts (L1).
//!
//! [`measure`] turns a picture into a [`Frame`]; [`verdict`] compares the frames of a stack and says which one is best, or that it
//! is too close to call. [`Summary`] is what is stored for a photo; [`verdict_stored`] makes a weaker verdict from those alone.
//! [`words`] is the one place that says any of it in English. Nothing here decides about a photo. See docs/design.md, section 6.
#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

mod align;
mod cells;
mod compare;
mod exposure;
mod eyes;
mod face;
mod faces;
mod fft;
mod hash;
mod input;
mod kernels;
mod measure;
mod smear;
mod stack;
mod stats;
mod summary;
mod tone;
mod track;
mod verdict;
pub mod words;

pub use align::Shift;
pub use compare::{Around, Delta, Region, align, compare};
pub use faces::{FaceCard, Version};
pub use hash::{LOOK_ALIKE, apart};
pub use input::{FaceIn, Input, Rect, Source};
pub use measure::{Frame, SMALLEST, measure};
pub use smear::Softness;
pub use summary::{Damaged, FaceSummary, Summary, VERSION};
pub use verdict::{Best, Cue, FrameVerdict, Gap, Issue, Level, Person, Reading, Reason, Verdict, judge, verdict, verdict_stored};
