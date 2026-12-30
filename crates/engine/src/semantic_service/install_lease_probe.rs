//! Linux-only authored acquisition/owner capability probe. No production
//! constructor, transport, Session command, model activation, or user file.
//! This is NOT an ApprovedInstalledSource and never escapes this test module.
use lightcraft_catalog::PhotoId;
use rustix::fs::{self, Mode, OFlags};
use std::{
    fs::File,
    io::{Read, Write},
    os::{fd::AsRawFd, unix::fs::MetadataExt},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use super::{Refusal, memory_admission};

const SELECTION_AGE: Duration = Duration::from_secs(15);

#[derive(Debug, PartialEq, Eq)]
enum InstallRefusal {
    Consent,
    Cancelled,
    Scope,
    File,
    Size,
    Memory,
    Busy,
    Stale,
    Worker,
}

struct FixtureDir(PathBuf);
impl FixtureDir {
    fn new() -> Result<Self, InstallRefusal> {
        use std::os::unix::fs::DirBuilderExt;
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!("teststrip-install-probe-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        std::fs::DirBuilder::new().mode(0o700).create(&path).map_err(|_| InstallRefusal::File)?;
        Ok(Self(path))
    }

    fn open(&self) -> Result<File, InstallRefusal> {
        let dir = File::from(
            fs::open(&self.0, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())
                .map_err(|_| InstallRefusal::File)?,
        );
        let m = dir.metadata().map_err(|_| InstallRefusal::File)?;
        if !m.is_dir() || m.uid() != rustix::process::geteuid().as_raw() || m.mode() & 0o077 != 0 {
            return Err(InstallRefusal::File);
        }
        Ok(dir)
    }

    fn is_empty(&self) -> bool {
        std::fs::read_dir(&self.0).is_ok_and(|mut entries| entries.next().is_none())
    }
}
impl Drop for FixtureDir {
    fn drop(&mut self) {
        // O_TMPFILE is never linked, including failure. Remove only empty
        // authored private root, never recursively delete a caller path.
        let _ = std::fs::remove_dir(&self.0);
    }
}

fn current(cancel: &AtomicBool) -> Result<(), InstallRefusal> {
    if cancel.load(Ordering::Acquire) { Err(InstallRefusal::Cancelled) } else { Ok(()) }
}

/// Owns a read-only anonymous regular disk object born during this private
/// acquisition request, not a path or a digest. The proof doesn't assert
/// cryptographic authenticity, same-uid hostile-process resistance, or
/// unchanged content. Actual HTTPS authority must be supplied by a reviewed
/// transport within the future acquisition module, not by a caller's reader.
struct AnonymousAsset(File);

fn stream_fixture_asset(root: &File, expected: u64, mut reader: impl Read, cancel: &AtomicBool) -> Result<AnonymousAsset, InstallRefusal> {
    if expected == 0 || expected > 64 * 1024 {
        return Err(InstallRefusal::Size);
    }
    current(cancel)?;
    // EXCL with TMPFILE forbids linking this anonymous inode later.
    // Do not substitute tempfile() (which may fall back to named creation).
    let mut writer = File::from(
        fs::openat(root, ".", OFlags::TMPFILE | OFlags::EXCL | OFlags::RDWR | OFlags::CLOEXEC, Mode::RUSR | Mode::WUSR)
            .map_err(|_| InstallRefusal::File)?,
    );
    let mut buf = [0u8; 16 * 1024];
    let mut remaining = expected;
    while remaining != 0 {
        current(cancel)?;
        let cap = remaining.min(buf.len() as u64) as usize;
        let n = reader.read(&mut buf[..cap]).map_err(|_| InstallRefusal::File)?;
        if n == 0 || n > cap {
            return Err(InstallRefusal::Size);
        }
        current(cancel)?;
        writer.write_all(&buf[..n]).map_err(|_| InstallRefusal::File)?;
        remaining -= n as u64;
    }
    current(cancel)?;
    if reader.read(&mut buf[..1]).map_err(|_| InstallRefusal::File)? != 0 {
        return Err(InstallRefusal::Size);
    }
    current(cancel)?;
    fs::fchmod(&writer, Mode::RUSR).map_err(|_| InstallRefusal::File)?;
    reopen_own_read_only(writer, expected, cancel)
}

fn reopen_own_read_only(writer: File, expected: u64, cancel: &AtomicBool) -> Result<AnonymousAsset, InstallRefusal> {
    // Only the fixed process-owned descriptor directory, never an input
    // pathname or a symlink from the model download directory.
    let own_fd_dir = fs::open("/proc/self/fd", OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())
        .map_err(|_| InstallRefusal::File)?;
    if fs::fstatfs(&own_fd_dir).map_err(|_| InstallRefusal::File)?.f_type != fs::PROC_SUPER_MAGIC {
        return Err(InstallRefusal::File);
    }
    let reader = File::from(
        fs::openat(&own_fd_dir, writer.as_raw_fd().to_string(), OFlags::RDONLY | OFlags::CLOEXEC, Mode::empty()).map_err(|_| InstallRefusal::File)?,
    );
    let w = writer.metadata().map_err(|_| InstallRefusal::File)?;
    let r = reader.metadata().map_err(|_| InstallRefusal::File)?;
    let flags = fs::fcntl_getfl(&reader).map_err(|_| InstallRefusal::File)?;
    // Object/access admission of this actual anonymous file descriptor,
    // not a byte-content comparison or model provenance by metadata.
    if !r.is_file()
        || r.uid() != rustix::process::geteuid().as_raw()
        || r.mode() & 0o7777 != 0o400
        || r.nlink() != 0
        || w.nlink() != 0
        || r.dev() != w.dev()
        || r.ino() != w.ino()
        || r.len() != expected
        || flags.contains(OFlags::PATH)
        || flags & OFlags::ACCMODE != OFlags::RDONLY
    {
        return Err(InstallRefusal::File);
    }
    drop(writer);
    current(cancel)?;
    Ok(AnonymousAsset(reader))
}

/// Unpublished capability for two small *fixture* responses. Production
/// acquisition must own the fixed approved HTTPS request and decoder metadata;
/// neither a path nor these authored fixture bytes can grant approval.
struct FixtureInstall {
    identity: Arc<()>,
    weights_fixture: AnonymousAsset,
    tokenizer_fixture: AnonymousAsset,
}

impl FixtureInstall {
    fn acquire(root: &FixtureDir, consent: bool, cancel: &AtomicBool, a: &[u8], b: &[u8]) -> Result<Self, InstallRefusal> {
        Self::acquire_fixed::<8>(root, consent, cancel, a, b)
    }

    #[cfg(feature = "local-semantic-anonymous-install-qualification")]
    fn acquire_malformed_math(root: &FixtureDir, consent: bool, cancel: &AtomicBool) -> Result<Self, InstallRefusal> {
        // One separate authored fixture acquisition, not a replacement under
        // the identity of an earlier two-object receipt.
        Self::acquire_fixed::<10>(root, consent, cancel, &[0; 10], &[0; 4])
    }

    fn acquire_fixed<const WEIGHTS: u64>(root: &FixtureDir, consent: bool, cancel: &AtomicBool, a: &[u8], b: &[u8]) -> Result<Self, InstallRefusal> {
        if !consent {
            return Err(InstallRefusal::Consent);
        }
        current(cancel)?;
        let root = root.open()?;
        // Fixed authored acquisition response schema, not a caller-specified
        // file identifier or size in the future public API.
        let weights_fixture = stream_fixture_asset(&root, WEIGHTS, a, cancel)?;
        let tokenizer_fixture = stream_fixture_asset(&root, 4, b, cancel)?;
        current(cancel)?;
        Ok(Self { identity: Arc::new(()), weights_fixture, tokenizer_fixture })
    }
}

#[derive(Clone)]
struct SelectionRequest {
    members: [PhotoId; 2],
    identity: Arc<()>,
    deadline: Instant,
    cancelled: Arc<AtomicBool>,
}

impl SelectionRequest {
    fn begin(members: [PhotoId; 2], now: Instant) -> Result<Self, InstallRefusal> {
        if members[0] == members[1] {
            return Err(InstallRefusal::Scope);
        }
        Ok(Self { members, identity: Arc::new(()), deadline: now + SELECTION_AGE, cancelled: Arc::new(AtomicBool::new(false)) })
    }

    fn live(&self, now: Instant) -> bool {
        now < self.deadline && !self.cancelled.load(Ordering::Acquire)
    }

    fn retire(&self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

/// Only this owner's private, joined worker can publish a single synthetic
/// scalar. The production host would hold rooted receipts and real rank
/// instead; selected PhotoIds alone never establish source/pixel authority.
struct WorkerInput {
    request: SelectionRequest,
    installed: Arc<()>,
    weights: File,
    tokenizer: File,
}
struct Flight {
    request: SelectionRequest,
    installed: Arc<()>,
    worker: JoinHandle<Result<(), InstallRefusal>>,
}
struct Owner {
    installed: Option<FixtureInstall>,
    flight: Option<Flight>,
}

impl Owner {
    fn new(install: FixtureInstall) -> Self {
        Self { installed: Some(install), flight: None }
    }

    fn start(
        &mut self,
        request: &SelectionRequest,
        consent: bool,
        admission: Result<u64, Refusal>,
        work: impl FnOnce(WorkerInput) -> Result<(), InstallRefusal> + Send + 'static,
    ) -> Result<(), InstallRefusal> {
        if !consent {
            return Err(InstallRefusal::Consent);
        }
        if self.flight.is_some() {
            return Err(InstallRefusal::Busy);
        }
        if !request.live(Instant::now()) {
            return Err(InstallRefusal::Stale);
        }
        if admission != Ok(2 << 30) {
            return Err(InstallRefusal::Memory);
        }
        let install = self.installed.as_ref().ok_or(InstallRefusal::Stale)?;
        let input = WorkerInput {
            request: request.clone(),
            installed: install.identity.clone(),
            weights: install.weights_fixture.0.try_clone().map_err(|_| InstallRefusal::File)?,
            tokenizer: install.tokenizer_fixture.0.try_clone().map_err(|_| InstallRefusal::File)?,
        };
        let worker = thread::Builder::new()
            .name("authored-semantic-lease-probe".into())
            .spawn(move || {
                if !input.request.live(Instant::now()) {
                    return Err(InstallRefusal::Stale);
                }
                work(input)
            })
            .map_err(|_| InstallRefusal::Worker)?;
        self.flight = Some(Flight { request: request.clone(), installed: install.identity.clone(), worker });
        Ok(())
    }

    fn cancel(&mut self) {
        if let Some(flight) = &self.flight {
            flight.request.retire();
        }
        // Deliberately retain flight/permit until worker actually joined.
    }

    fn withdraw(&mut self) {
        self.cancel();
        self.installed = None;
    }

    fn finish(&mut self, current: &SelectionRequest) -> Result<(), InstallRefusal> {
        let flight = self.flight.as_ref().ok_or(InstallRefusal::Stale)?;
        if !flight.worker.is_finished() {
            return Err(InstallRefusal::Busy);
        }
        let flight = self.flight.take().ok_or(InstallRefusal::Stale)?;
        let worker = flight.worker.join().map_err(|_| InstallRefusal::Worker);
        let valid = flight.request.live(Instant::now())
            && current.live(Instant::now())
            && Arc::ptr_eq(&current.identity, &flight.request.identity)
            && current.members == flight.request.members
            && self.installed.as_ref().is_some_and(|install| Arc::ptr_eq(&install.identity, &flight.installed));
        // Even an accepted result consumes this exact selection request; do
        // not store it as a validity flag for another answer or later paint.
        flight.request.retire();
        if !valid {
            return Err(InstallRefusal::Stale);
        }
        worker?
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        self.withdraw();
        if let Some(flight) = self.flight.take() {
            // Test-only teardown joins the actual finite fixture worker.
            // Product must retire first, defer UI teardown to a host outside
            // the frame, and never release a real permit before actual join.
            let _ = flight.worker.join();
        }
    }
}

#[path = "install_lease_probe_tests.rs"]
mod tests;
