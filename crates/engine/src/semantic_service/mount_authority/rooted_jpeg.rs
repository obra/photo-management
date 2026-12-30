//! Authored Linux fixture adapter only. This is not a resolver for catalog
//! imports, path authorization, persistent model trust, or production search.
//! The root is created exclusively by the worker test. No fallback is allowed.
use super::{
    linux::Topology,
    state::{HostRequest, MountGuard},
};
use lightcraft_catalog::PhotoId;
use rustix::{
    fd::OwnedFd,
    fs::{self, Mode, OFlags, ResolveFlags},
};
use std::{
    fs::File,
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
    time::{Duration, Instant},
};

pub(crate) struct FixtureHost(HostRequest);
impl FixtureHost {
    pub(crate) fn new() -> Result<Self, String> {
        let now = Instant::now();
        Self::with_deadline(now, now + Duration::from_secs(15))
    }
    pub(crate) fn with_deadline(now: Instant, deadline: Instant) -> Result<Self, String> {
        HostRequest::new(now, deadline).map(Self).ok_or_else(|| "fixture lease unavailable".into())
    }
    pub(crate) fn current(&self) -> bool {
        self.0.current(Instant::now())
    }
    pub(crate) fn retire(&mut self) {
        self.0.retire();
    }
}

fn is_nonempty_normal_relative(path: &Path) -> bool {
    !path.as_os_str().is_empty() && path.components().all(|c| matches!(c, Component::Normal(_)))
}

/// The exact root and read descriptor are retained until worker/owner
/// retirement. No second lookup or reopening of an input pathname.
pub(crate) struct RootedJpeg {
    member: PhotoId,
    path: PathBuf,
    _root: OwnedFd,
    file: File,
    guard: Option<MountGuard<Topology>>,
    read: bool,
}

impl RootedJpeg {
    pub(crate) fn open_fixture(host: &mut FixtureHost, member: PhotoId, root: &Path, relative: &Path) -> Result<Self, String> {
        let result = Self::open_inner(host, member, root, relative);
        if result.is_err() {
            host.retire();
        }
        result
    }

    fn open_inner(host: &mut FixtureHost, member: PhotoId, root: &Path, relative: &Path) -> Result<Self, String> {
        let root_relative = root.strip_prefix("/").map_err(|_| "fixture root not absolute")?;
        if !is_nonempty_normal_relative(root_relative) || !is_nonempty_normal_relative(relative) {
            return Err("fixture source not unambiguously rooted".into());
        }
        let observer = Topology::arm().ok_or("mount observer unavailable")?;
        let ticket = host.0.take().ok_or("fixture lease unavailable")?;
        let mut guard = MountGuard::begin(observer, ticket, [member].into_iter().collect()).map_err(|e| format!("{e:?}"))?;
        let dir_flags = OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let slash = fs::open("/", dir_flags, Mode::empty()).map_err(|e| e.to_string())?;
        let rooted = ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_MAGICLINKS;
        // The root itself may lie on a different mount from "/". Verify
        // source relative to the retained root with NO_XDEV instead.
        let root_fd = fs::openat2(&slash, root_relative, dir_flags, Mode::empty(), rooted).map_err(|e| e.to_string())?;
        let file_fd = fs::openat2(
            &root_fd,
            relative,
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
            Mode::empty(),
            rooted | ResolveFlags::NO_XDEV,
        )
        .map_err(|e| e.to_string())?;
        guard.bind(member, &root_fd, &file_fd).map_err(|e| format!("{e:?}"))?;
        let file = File::from(file_fd);
        // Metadata admission of the actual open file; no content comparison.
        // This authored fixture path is not an arbitrary device/path resolver.
        let meta = file.metadata().map_err(|e| e.to_string())?;
        if !meta.is_file() || meta.nlink() != 1 {
            return Err("not a single regular fixture source".into());
        }
        guard.seal().map_err(|e| format!("{e:?}"))?;
        Ok(Self { member, path: root.join(relative), _root: root_fd, file, guard: Some(guard), read: false })
    }

    pub(crate) fn matches_fixture(&self, member: PhotoId, path: &Path) -> bool {
        self.member == member && self.path == path
    }

    /// Used only by the private worker test adapter with the shared ordinary
    /// JPEG decoder. Returning a value here alone cannot publish a pair.
    pub(crate) fn read_once<T>(&mut self, decode: impl FnOnce(&mut File) -> Option<T>) -> Result<T, String> {
        if self.read {
            drop(self.guard.take());
            return Err("fixture descriptor already read".into());
        }
        self.guard.as_mut().ok_or("fixture guard unavailable")?.check().map_err(|e| format!("{e:?}"))?;
        let Some(image) = decode(&mut self.file) else {
            drop(self.guard.take());
            return Err("fixture JPEG decode refused".into());
        };
        self.guard.as_mut().ok_or("fixture guard unavailable")?.check().map_err(|e| format!("{e:?}"))?;
        self.read = true;
        Ok(image)
    }

    pub(crate) fn check_after_worker(&mut self) -> Result<(), String> {
        if !self.read {
            drop(self.guard.take());
            return Err("fixture descriptor never read".into());
        }
        self.guard.as_mut().ok_or("fixture guard unavailable")?.check().map_err(|e| format!("{e:?}"))
    }

    /// Single-use final owner observation. The worker's actual jointly
    /// published pair must be checked immediately before this by its wrapper.
    pub(crate) fn consume(mut self, host: &FixtureHost) -> Result<(), String> {
        self.check_after_worker()?;
        self.guard.as_mut().ok_or("fixture guard unavailable")?.consume(&host.0).map_err(|e| format!("{e:?}"))
    }
}
