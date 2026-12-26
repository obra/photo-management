//! Fault injection for the catalog's files (tests only: nothing in the product
//! installs a hook, and with none installed a check is one uncontended lock of an empty list).
//!
//! A test makes the drive under one library directory slow (a hook that sleeps) or failing (a
//! hook that returns an error) and proves that a flag never waits for it and that nothing handed
//! over is lost: `crates/catalog/src/tests_log_thread.rs`, `crates/engine/src/tests/slow_drive.rs`.
//! The log ([`Step`]) and the other files ([`FileStep`]) are hooked apart: a test of the log's
//! thread is not about the snapshot. `crates/catalog/src/tests_crash.rs` stops a snapshot, an
//! upgrade and a restore at every step.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

/// Where the log thread is about to touch the drive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Writing bytes to the log (or to the file that replaces it).
    Write,
    /// Syncing them.
    Sync,
}

/// What [`crate::FsStore`] is about to do to a file other than the log its thread writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileStep {
    CreateFolder,
    Create,
    Write,
    Sync,
    Rename,
    Link,
    Truncate,
    /// Making the names in a folder durable.
    SyncFolder,
    Remove,
}

/// Runs before each [`Step`] in the hooked directory: an error fails that step.
pub type Hook = Arc<dyn Fn(Step) -> io::Result<()> + Send + Sync>;
/// Runs before each [`FileStep`] in the hooked directory: an error fails that step.
pub type FileHook = Arc<dyn Fn(FileStep) -> io::Result<()> + Send + Sync>;

type Hooks<H> = Mutex<Vec<(PathBuf, H)>>;

static HOOKS: Hooks<Hook> = Mutex::new(Vec::new());
static FILE_HOOKS: Hooks<FileHook> = Mutex::new(Vec::new());

fn set<H>(hooks: &Hooks<H>, dir: &Path, hook: Option<H>) {
    let mut hooks = hooks.lock().unwrap_or_else(PoisonError::into_inner);
    hooks.retain(|(d, _)| d != dir);
    hooks.extend(hook.map(|h| (dir.to_path_buf(), h)));
}

fn find<H: Clone>(hooks: &Hooks<H>, dir: &Path) -> Option<H> {
    let hooks = hooks.lock().unwrap_or_else(PoisonError::into_inner);
    hooks.iter().find(|(d, _)| d == dir).map(|(_, h)| h.clone())
}

/// Run `hook` before every write and sync of the catalog log in `dir` (replacing an earlier one).
#[doc(hidden)]
pub fn install(dir: &Path, hook: Hook) {
    set(&HOOKS, dir, Some(hook));
}

/// Run `hook` before every step on the other files of the catalog in `dir` (replacing an earlier one).
#[doc(hidden)]
pub fn install_files(dir: &Path, hook: FileHook) {
    set(&FILE_HOOKS, dir, Some(hook));
}

/// Remove the hooks of `dir`.
#[doc(hidden)]
pub fn remove(dir: &Path) {
    set(&HOOKS, dir, None);
    set(&FILE_HOOKS, dir, None);
}

static ON_CALLER: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Write the log in `dir` on the caller's thread, syncing before each append returns, as builds
/// before PERF-STEP-STALL did: a test's "before" (stores opened afterwards; the hooks run there too).
#[doc(hidden)]
pub fn write_on_caller(dir: &Path, on: bool) {
    let mut dirs = ON_CALLER.lock().unwrap_or_else(PoisonError::into_inner);
    dirs.retain(|d| d != dir);
    if on {
        dirs.push(dir.to_path_buf());
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn on_caller(dir: &Path) -> bool {
    let dirs = ON_CALLER.lock().unwrap_or_else(PoisonError::into_inner);
    !dirs.is_empty() && dirs.iter().any(|d| d == dir)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn check(dir: &Path, step: Step) -> io::Result<()> {
    find(&HOOKS, dir).map_or(Ok(()), |h| h(step))
}

pub(crate) fn check_file(dir: &Path, step: FileStep) -> io::Result<()> {
    find(&FILE_HOOKS, dir).map_or(Ok(()), |h| h(step))
}
