//! Explicit, one-run authored staging-copy qualification. No product install,
//! network, reusable grant, path-based anonymous fallback, or provenance claim.
use rustix::fs::{self, Mode, OFlags};
use std::{
    fs::File,
    io::{Read, Write},
    os::{fd::AsRawFd, unix::fs::MetadataExt},
    time::{Duration, Instant},
};

pub(super) const COPY_TIME: Duration = Duration::from_secs(90);
const DISK_FLOOR: u64 = 3 << 30;
const CHUNK: usize = 64 * 1024;

pub(super) fn require_disk(root: &File, copy_bytes: u64) -> Result<(), String> {
    // Supported actual disk-backed runner filesystems only: ext2/3/4, XFS,
    // Btrfs. Do not infer disk capacity from a tmpfs/ramfs/overlay mount.
    // O_TMPFILE support is separately witnessed by the actual open below.
    let kind = fs::fstatfs(root).map_err(|_| "anonymous copy filesystem refused")?.f_type;
    if !matches!(kind, 0xef53 | 0x58465342 | 0x9123683e) {
        return Err("anonymous copy needs supported disk-backed scratch".into());
    }
    let stats = fs::fstatvfs(root).map_err(|_| "anonymous copy disk headroom unavailable")?;
    let free = stats.f_bavail.checked_mul(stats.f_frsize).ok_or("anonymous copy disk overflow")?;
    let required = DISK_FLOOR.checked_add(copy_bytes).ok_or("anonymous copy size overflow")?;
    if free < required {
        return Err("anonymous copy disk headroom refused".into());
    }
    Ok(())
}

fn current(deadline: Instant) -> Result<(), String> {
    if Instant::now() >= deadline {
        return Err("anonymous copy deadline refused".into());
    }
    Ok(())
}

/// Exactly one current-run bounded stream into an unlinked descriptor. Caller
/// owns the reviewed staged source and has checked total disk admission.
/// Blocking I/O is additionally bounded by the runner's process-group
/// supervisor; no app-level asynchronous acquisition is claimed.
pub(super) fn copy_asset(root: &File, expected: u64, mut reader: impl Read, deadline: Instant) -> Result<File, String> {
    if expected == 0 || expected > super::MODEL_BYTES {
        return Err("anonymous copy byte bound".into());
    }
    current(deadline)?;
    // EXCL with TMPFILE forbids later linking the writer. Never use a named
    // tempfile fallback. Failure drops every unnamed object and closes FDs.
    let mut writer = File::from(
        fs::openat(root, ".", OFlags::TMPFILE | OFlags::EXCL | OFlags::RDWR | OFlags::CLOEXEC, Mode::RUSR | Mode::WUSR)
            .map_err(|_| "anonymous copy writer refused")?,
    );
    let mut buffer = [0u8; CHUNK];
    let mut remaining = expected;
    while remaining > 0 {
        current(deadline)?;
        let cap = remaining.min(CHUNK as u64) as usize;
        let n = reader.read(&mut buffer[..cap]).map_err(|_| "anonymous copy stage read refused")?;
        if n == 0 || n > cap {
            return Err("anonymous copy short stream".into());
        }
        current(deadline)?;
        writer.write_all(&buffer[..n]).map_err(|_| "anonymous copy write refused")?;
        remaining -= n as u64;
    }
    current(deadline)?;
    if reader.read(&mut buffer[..1]).map_err(|_| "anonymous copy final read refused")? != 0 {
        return Err("anonymous copy excess stream".into());
    }
    current(deadline)?;
    fs::fchmod(&writer, Mode::RUSR).map_err(|_| "anonymous copy seal refused")?;
    reopen_read_only(writer, expected, deadline)
}

fn reopen_read_only(writer: File, expected: u64, deadline: Instant) -> Result<File, String> {
    let fd_dir = fs::open("/proc/self/fd", OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())
        .map_err(|_| "anonymous copy own descriptor directory refused")?;
    if fs::fstatfs(&fd_dir).map_err(|_| "anonymous copy procfs type refused")?.f_type != fs::PROC_SUPER_MAGIC {
        return Err("anonymous copy own descriptor directory refused".into());
    }
    // Fixed own-process numeric FD, retained writer, no stage pathname
    // lookup. Object/access admission, not byte authentication.
    let reader = File::from(
        fs::openat(&fd_dir, writer.as_raw_fd().to_string(), OFlags::RDONLY | OFlags::CLOEXEC, Mode::empty())
            .map_err(|_| "anonymous copy read-only reopen refused")?,
    );
    let w = writer.metadata().map_err(|_| "anonymous copy writer object refused")?;
    let r = reader.metadata().map_err(|_| "anonymous copy reader object refused")?;
    let flags = fs::fcntl_getfl(&reader).map_err(|_| "anonymous copy reader flags refused")?;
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
        return Err("anonymous copy new object/access refused".into());
    }
    drop(writer);
    current(deadline)?;
    Ok(reader)
}
