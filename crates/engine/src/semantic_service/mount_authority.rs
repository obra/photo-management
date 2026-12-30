//! Test-only host/mount evidence qualification. No production admission,
//! persistent installed trust, source reads, catalog hooks, or platform enable.
mod state;

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod linux;

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod macos;

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub(crate) mod rooted_jpeg;
