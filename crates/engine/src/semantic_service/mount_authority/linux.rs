//! Fixed procfs observer for Linux 6.8+ unique mount IDs; dormant qualification.
//!
//! /proc/thread-self/mounts is pollable for topology transitions. The kernel
//! acknowledges notifications as it delivers them, so only this owner polls,
//! and any event/error/uncertainty permanently retires the entire guard.
//! The namespace is pinned and checked against the current thread. Trusted
//! host code must not change thread namespaces; a setns-away-and-back is not
//! detectable by final namespace equality. No reading/parsing mount tables.
//! An fd from before arm, including a lazily detached mount, is not authority.
use super::state::Probe;
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fd::{AsFd, OwnedFd},
    fs::{self, AtFlags, Mode, OFlags, StatxFlags},
};
use std::{num::NonZeroU64, time::Instant};

const STATX_MNT_ID_UNIQUE: u32 = 0x4000; // Linux UAPI, since 6.8; not STATX_MNT_ID.
const NSFS_MAGIC: i64 = 0x6e736673;
const MOUNTS: &str = "/proc/thread-self/mounts";
const NAMESPACE: &str = "/proc/thread-self/ns/mnt";

fn namespace() -> Option<OwnedFd> {
    // This particular fixed procfs magic link intentionally resolves to a
    // retained kernel namespace object, not to a caller-supplied path.
    let fd = fs::open(NAMESPACE, OFlags::RDONLY | OFlags::CLOEXEC, Mode::empty()).ok()?;
    (fs::fstatfs(&fd).ok()?.f_type == NSFS_MAGIC).then_some(fd)
}

fn same_namespace(a: &OwnedFd, b: &OwnedFd) -> bool {
    match (fs::fstat(a), fs::fstat(b)) {
        (Ok(a), Ok(b)) => a.st_dev == b.st_dev && a.st_ino == b.st_ino,
        _ => false,
    }
}

fn quiet_poll(fd: &impl AsFd) -> bool {
    let mut fds = [PollFd::new(fd, PollFlags::PRI)];
    poll(&mut fds, Some(&Timespec { tv_sec: 0, tv_nsec: 0 })) == Ok(0) && fds[0].revents().is_empty()
}

pub(super) struct Topology {
    namespace: OwnedFd,
    mounts: OwnedFd,
    poisoned: bool,
}

impl Topology {
    /// Open the event observer before acquiring any root/source descriptors.
    /// No fallback to mountpoint path, filesystem UUID or legacy mount ID.
    pub(super) fn arm() -> Option<Self> {
        let ns = namespace()?;
        let mounts = fs::open(MOUNTS, OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW, Mode::empty()).ok()?;
        if fs::fstatfs(&mounts).ok()?.f_type != fs::PROC_SUPER_MAGIC || !same_namespace(&ns, &namespace()?) {
            return None;
        }
        Some(Self { namespace: ns, mounts, poisoned: false })
    }
}

impl Probe for Topology {
    type Anchor = OwnedFd;

    fn now(&self) -> Instant {
        Instant::now()
    }

    fn clear(&mut self) -> bool {
        if self.poisoned || !namespace().is_some_and(|current| same_namespace(&self.namespace, &current)) {
            self.poisoned = true;
            return false;
        }
        // Priority only: the mounts file is perpetually readable. Any
        // returned readiness, including ERR/HUP/NVAL, is unknown/changed.
        // EINTR and other errors are fail-closed, not re-armed/retried.
        let quiet = quiet_poll(&self.mounts);
        self.poisoned = !quiet;
        quiet
    }

    fn mount_of(&mut self, anchor: &Self::Anchor) -> Option<NonZeroU64> {
        if self.poisoned {
            return None;
        }
        let stat = fs::statx(
            anchor,
            "",
            AtFlags::EMPTY_PATH | AtFlags::STATX_DONT_SYNC | AtFlags::NO_AUTOMOUNT,
            // The pinned rustix 1.1.6 StatxFlags omits the 6.8 named bit.
            StatxFlags::from_bits_retain(STATX_MNT_ID_UNIQUE),
        )
        .ok()?;
        // Never accept fallback stx_mnt_id, which may be a recycled legacy ID.
        if stat.stx_mask & STATX_MNT_ID_UNIQUE == 0 {
            return None;
        }
        NonZeroU64::new(stat.stx_mnt_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic_service::mount_authority::state::{HostRequest, MountGuard};
    use lightcraft_catalog::PhotoId;
    use rustix::fs::{mkdir, open, openat};
    use std::time::Duration;
    use std::{os::unix::net::UnixStream, path::PathBuf};

    #[test]
    fn non_mount_poll_hangup_is_not_mistaken_for_quiet() {
        // A local kernel socket pair exercises actual HUP detection without
        // a mount change, privilege, path, network peer, or fake result.
        let (read, write) = UnixStream::pair().unwrap();
        assert!(quiet_poll(&read));
        drop(write);
        assert!(!quiet_poll(&read));
    }

    struct EmptyFixture(PathBuf);
    impl Drop for EmptyFixture {
        fn drop(&mut self) {
            // Never recursively delete a path; it must still be the empty fixture.
            let _ = std::fs::remove_dir(&self.0);
        }
    }

    #[test]
    #[ignore = "explicit Linux kernel capability probe; no mount/unmount exercise"]
    fn retained_owned_empty_directory_is_a_real_mount_observation() {
        let now = Instant::now();
        let mut h = HostRequest::new(now, now + Duration::from_secs(12)).unwrap();
        let observer = Topology::arm().expect("procfs topology observer");
        let mut g = MountGuard::begin(observer, h.take().unwrap(), [PhotoId(1)].into_iter().collect()).expect("quiet observer");
        let path = std::env::temp_dir().join(format!("teststrip-empty-mount-probe-{}", std::process::id()));
        mkdir(&path, Mode::RUSR | Mode::WUSR | Mode::XUSR).expect("exclusive private empty owned fixture");
        let dir = EmptyFixture(path);
        let flags = OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let root = open(&dir.0, flags, Mode::empty()).expect("owned fixture root");
        let sample = openat(&root, ".", flags, Mode::empty()).expect("owned fixture directory handle");
        g.bind(PhotoId(1), &root, &sample).expect("unique mount bit");
        g.seal().expect("whole cohort observed");
        let mut times = [0u128; 32];
        for ns in &mut times {
            let before = Instant::now();
            g.check().expect("owned fixture topology remains quiet");
            *ns = before.elapsed().as_nanos();
        }
        times.sort_unstable();
        // A scalar local syscall microbenchmark, not desktop-frame latency or
        // a hard bound on source-descriptor statx.
        eprintln!("mount-check ns: n=32 p50={} p95={} max={}", times[16], times[30], times[31]);
        g.consume(&h).expect("quiet final kernel observation");
        drop((root, sample));
        drop(dir);
        assert!(!h.current(Instant::now()));
    }
}
