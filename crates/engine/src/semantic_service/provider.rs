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
pub(super) enum Refusal {
    Consent,
    Unqualified,
    Memory,
    InvalidSource,
}

/// Handles must originate from the future *reviewed acquisition boundary*;
/// they cannot be supplied by Session, CLI, UI, manifest, or an arbitrary path.
struct InstalledFiles {
    weights: File,
    tokenizer: std::sync::Arc<[u8]>,
}
/// Unforgeable outside this module. Deliberately no public constructors and
/// no inference or byte/path getters until the next qualified integration.
pub(super) struct ApprovedInstalledSource {
    files: InstalledFiles,
    reviewed: ReviewedInstall,
    _stage: Option<std::sync::Arc<provision::Stage>>,
}

impl ApprovedInstalledSource {
    pub(super) fn load_tower(&self, kind: lightcraft_semantic::Tower) -> lightcraft_semantic::Result<lightcraft_semantic::QualificationTower> {
        let budget = memory_admission(
            crate::memory::total_ram().map(|n| n as u64),
            crate::memory::available_ram(),
            crate::memory::budget() as u64,
            cfg!(target_os = "linux"),
        )
        .map_err(|_| lightcraft_semantic::Error::Memory)?;
        lightcraft_semantic::QualificationTower::load_from_opened_file(
            self.files.weights.try_clone()?,
            self.reviewed.descriptor.revision,
            kind,
            budget,
        )
    }

    pub(super) fn prepare_query(&self, query: &str) -> lightcraft_semantic::Result<lightcraft_semantic::PreparedTokens> {
        lightcraft_semantic::QualificationTokenizer::from_approved_json(&self.files.tokenizer, self.reviewed.descriptor.revision)?.prepare(query)
    }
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

/// Test-only measured reclaimable-memory estimate. Apple XNU free_count
/// may include speculative pages, and Chromium's available approximation
/// subtracts them then adds file-backed. Subtract even if vm_stat already
/// excluded some speculative pages: conservative, no double-count; no
/// inactive/purgeable/compressed/swap addition.
#[cfg(test)]
fn mac_available_estimate(text: &str, total: u64) -> Option<u64> {
    let page = text.lines().next()?.split("page size of ").nth(1)?.split_whitespace().next()?.parse::<u64>().ok()?;
    if !matches!(page, 4096 | 16384) {
        return None;
    }
    let read = |name: &str| {
        let mut rows = text.lines().filter_map(|line| line.split_once(':')).filter(|(label, _)| label.trim() == name);
        let value = rows.next()?.1.trim().trim_end_matches('.').parse::<u64>().ok()?;
        rows.next().is_none().then_some(value)
    };
    let free = read("Pages free")?;
    let speculative = read("Pages speculative")?;
    let file = read("File-backed pages")?;
    let available = free.saturating_sub(speculative).checked_add(file)?.checked_mul(page)?;
    (available <= total).then_some(available)
}

#[cfg(test)]
fn mac_research_admission(total: Option<u64>, available: Option<u64>, cache: u64, pressure: Option<u64>) -> Option<u64> {
    let required = TWO_GIB.checked_add(cache.max(1 << 30))?;
    if total? < (6 << 30) || available? < required || pressure != Some(1) {
        return None;
    }
    Some(TWO_GIB)
}

#[cfg(all(test, target_os = "macos", target_arch = "aarch64"))]
fn mac_research_sample(total: Option<u64>) -> (Option<u64>, Option<u64>) {
    let vm = std::process::Command::new("/usr/bin/vm_stat").output().ok().filter(|o| o.status.success() && o.stdout.len() <= 16 * 1024);
    let available = vm.and_then(|o| mac_available_estimate(std::str::from_utf8(&o.stdout).ok()?, total?));
    let pressure = std::process::Command::new("/usr/sbin/sysctl")
        .args(["-n", "kern.memorystatus_vm_pressure_level"])
        .output()
        .ok()
        .filter(|o| o.status.success() && o.stdout.len() <= 32)
        .and_then(|o| std::str::from_utf8(&o.stdout).ok()?.trim().parse().ok());
    (available, pressure)
}

/// Model-free resource check for isolated authored research only. The
/// product authorization and EIGHT_GIB floor are unchanged. Explicitly
/// supervised retained Mac tests may use the existing paired research
/// host floor of six GiB, with measured current headroom and normal
/// pressure, because the supervisor separately caps native RSS at 2 GiB.
/// Unknown measurements refuse; no ordinary product caller reaches this.
#[cfg(test)]
pub(super) fn research_memory_admission() -> Option<u64> {
    let total = crate::memory::total_ram().map(|n| n as u64);
    let available = if cfg!(target_os = "linux") { crate::memory::available_ram() } else { None };
    let cache = crate::memory::budget() as u64;
    let product = memory_admission(total, available, cache, cfg!(target_os = "linux")).ok();
    let small = cfg!(all(target_os = "macos", target_arch = "aarch64"))
        && std::env::var("TESTSTRIP_SEMANTIC_QUALIFICATION_ONLY").ok().as_deref() == Some(DESCRIPTOR.revision)
        && std::env::var("TESTSTRIP_SEMANTIC_AUTHORED_RESEARCH").ok().as_deref() == Some("1")
        && std::env::var("TESTSTRIP_SEMANTIC_MAC_RETAINED_RESEARCH_CAP").ok().as_deref() == Some("1");
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    let (mac_available, pressure) = if small { mac_research_sample(total) } else { (None, None) };
    #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
    let (mac_available, pressure): (Option<u64>, Option<u64>) = (None, None);
    let result = if small { mac_research_admission(total, mac_available, cache, pressure) } else { product };
    if std::env::var("TESTSTRIP_SEMANTIC_AUTHORED_RESEARCH").ok().as_deref() == Some("1") {
        println!(
            "\nsemantic_authored_admission {}",
            serde_json::json!({
                "total_bytes":total,"available_bytes":if small {mac_available} else {available},
                "available_kind":if small {"conservative_mac_file_backed_estimate"} else if cfg!(target_os="linux") {"linux_effective_available"} else {"not_measured"},
                "pressure_level":pressure,"cache_bytes":cache,
                "research_floor_bytes":if small {6u64<<30}else{EIGHT_GIB},
                "product_floor_bytes":EIGHT_GIB,"required_headroom_bytes":TWO_GIB.checked_add(cache.max(1<<30)),
                "supervised_mac_research_only":small,"product_admitted":product.is_some(),"research_admitted":result.is_some()
            })
        );
    }
    result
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
    Ok(ApprovedInstalledSource { files, reviewed, _stage: None })
}

/// The current product path has no authoritative asset source. No callback,
/// path or externally supplied receipt can be passed through this boundary.
/// The optional model crate remains qualification-only.
pub(super) fn request_explicit_source(consent: bool) -> Result<ApprovedInstalledSource, Refusal> {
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

#[path = "provision.rs"]
pub(crate) mod provision;
