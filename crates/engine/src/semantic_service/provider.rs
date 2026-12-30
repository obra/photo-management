//! Optional native provider authorization boundary. No installed source has
//! been approved for product use yet, even though native parity passed.
//! No filesystem path, network, Session, or production activation API.
#![allow(dead_code, reason = "pilot A: no reviewed installed source or Session activation yet")]

use lightcraft_semantic::{DESCRIPTOR, DIM, Descriptor};
use std::fs::File;
use std::os::unix::fs::MetadataExt;

const TWO_GIB: u64 = 2 << 30;
const EIGHT_GIB: u64 = 8 << 30;
const MAX_WEIGHTS: u64 = 1_600_000_000;
const MAX_TOKENIZER: usize = 36_000_000;

/// Reviewed fixed source identity, not supplied by a manifest or command.
/// A future approved acquisition stage must own the only constructor and
/// provide its fixed asset provenance; numerical parity alone is insufficient.
struct ReviewedInstall {
    descriptor: Descriptor,
    source_commit: &'static str,
    qualification_run: u64,
}
const REVIEWED: Option<ReviewedInstall> = None;
const QUALIFIED_COMMIT: &str = "aefbfaf9f6377fb0c1865b5d76f4e2bbb3d328d1";
const QUALIFICATION_RUN: u64 = 52372659213;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Refusal {
    Consent,
    Unqualified,
    Memory,
    InvalidSource,
}

/// Handles must originate from the future *reviewed acquisition boundary*;
/// they cannot be supplied by Session, CLI, UI, manifest, or an arbitrary path.
struct InstalledFiles {
    weights: File,
    tokenizer: Vec<u8>,
}
/// Unforgeable outside this module. Deliberately no public constructors and
/// no inference or byte/path getters until the next qualified integration.
pub(super) struct ApprovedInstalledSource {
    files: InstalledFiles,
    reviewed: ReviewedInstall,
}

fn reviewed_identity(review: &ReviewedInstall) -> bool {
    review.descriptor == DESCRIPTOR
        && review.descriptor.width == DIM
        && review.descriptor.preprocess_revision == 2
        && review.descriptor.tokenizer_revision == 2
        && review.source_commit == QUALIFIED_COMMIT
        && review.qualification_run == QUALIFICATION_RUN
}

/// These are metadata/admission bounds, not asset authentication or proof of
/// unchanged content. The future acquisition must establish authority first.
fn bounded_files(files: &InstalledFiles) -> bool {
    files.weights.metadata().is_ok_and(|m| m.is_file() && m.nlink() == 1 && (9..=MAX_WEIGHTS).contains(&m.len()))
        && !files.tokenizer.is_empty()
        && files.tokenizer.len() <= MAX_TOKENIZER
}
/// Linux available is cgroup-aware; macOS currently only reports total RAM.
/// Unknown effective total refuses; no arithmetic overflow or work-gate
/// oversized-idle exception. Not an OS-enforced RSS limit.
fn memory_admission(total: Option<u64>, linux_available: Option<u64>, cache_budget: u64, linux: bool) -> Result<u64, Refusal> {
    let total = total.ok_or(Refusal::Memory)?;
    let reserve = cache_budget.max(1 << 30);
    let required = TWO_GIB.checked_add(reserve).ok_or(Refusal::Memory)?;
    if total < EIGHT_GIB || total < required || (linux && linux_available.is_none_or(|available| available < required)) {
        return Err(Refusal::Memory);
    }
    Ok(TWO_GIB)
}

/// Model-free resource check for the isolated authored research test. The
/// production authorization and REVIEWED=None are unchanged.
#[cfg(test)]
pub(super) fn research_memory_admission() -> Option<u64> {
    memory_admission(
        crate::memory::total_ram().map(|n| n as u64),
        crate::memory::available_ram(),
        crate::memory::budget() as u64,
        cfg!(target_os = "linux"),
    )
    .ok()
}

fn authorize(
    consent: bool,
    reviewed: Option<ReviewedInstall>,
    admission: impl FnOnce() -> Result<u64, Refusal>,
    acquire: impl FnOnce() -> Result<InstalledFiles, Refusal>,
) -> Result<ApprovedInstalledSource, Refusal> {
    if !consent {
        return Err(Refusal::Consent);
    }
    let reviewed = reviewed.filter(reviewed_identity).ok_or(Refusal::Unqualified)?;
    let _budget = admission()?;
    let files = acquire()?;
    if !bounded_files(&files) {
        return Err(Refusal::InvalidSource);
    }
    Ok(ApprovedInstalledSource { files, reviewed })
}

/// The current product path has no authoritative asset source. No callback,
/// path or externally supplied receipt can be passed through this boundary.
/// The optional model crate remains qualification-only.
fn request_explicit_source(consent: bool) -> Result<ApprovedInstalledSource, Refusal> {
    authorize(
        consent,
        REVIEWED,
        || {
            memory_admission(
                crate::memory::total_ram().map(|n| n as u64),
                crate::memory::available_ram(),
                crate::memory::budget() as u64,
                cfg!(target_os = "linux"),
            )
        },
        || Err(Refusal::Unqualified),
    )
}

#[cfg(test)]
#[path = "provider_tests.rs"]
mod tests;

// Linux authored capability only. No provider installed-source constructor
// is reachable from this probe or from ordinary application builds.
#[cfg(all(test, target_os = "linux", target_arch = "x86_64"))]
#[path = "install_lease_probe.rs"]
mod install_lease_probe;
