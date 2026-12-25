//! Culling without pixels or a screen (L1): how photos fall into stops, the walk over them, the review board, the
//! backlog, and what a person's own keeps teach. See docs/design.md.
//!
//! Everything here is plain data in and plain data out: no files, no clock, no threads. A caller hands in the time that
//! passed and the decisions the catalog holds, and carries out what comes back.
#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

/// A photo, by its id in the library.
pub type Key = u64;

pub mod backlog;
pub mod board;
mod keys;
pub mod run;
pub mod stops;
pub mod taste;

pub use keys::Keys;
