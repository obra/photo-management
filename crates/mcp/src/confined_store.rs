//! A flat, descriptor-relative catalog journal store for restricted automation.
//! Existing libraries are read-only until the current-format catalog has been validated.
//! No segments, migrations, repairs, arbitrary preferences, or background file writers.

use std::fs::File;
use std::io::{self, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use lightcraft_engine::catalog::{
    Store,
    journal::{LOG, SNAPSHOT, VERSION},
    lock::LOCK,
};
use rustix::fd::OwnedFd;
use rustix::fs::{self, AtFlags, Dir, FileType, Mode, OFlags};
use serde::Deserialize;

use super::{MAX_FILE_BYTES, Root};

const SEGMENTS: &str = "segments";
const PRIVATE: Mode = Mode::RUSR.union(Mode::WUSR);

fn other(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(e.to_string())
}

fn flat(name: &str) -> io::Result<()> {
    let mut parts = Path::new(name).components();
    if !name.is_empty() && matches!(parts.next(), Some(Component::Normal(_))) && parts.next().is_none() && !name.contains(['/', '\\']) {
        Ok(())
    } else {
        Err(io::Error::new(io::ErrorKind::PermissionDenied, "confined store only supports flat file names"))
    }
}

struct LockedDirectory {
    fd: OwnedFd,
    path: PathBuf,
    lock: File,
    writable: AtomicBool,
}

impl Drop for LockedDirectory {
    fn drop(&mut self) {
        let _ = self.lock.unlock();
    }
}

/// A gate shared by the store and the validator. Writes cannot be enabled until the catalog's
/// sources have been checked. New, empty directories may receive their initial empty snapshot.
#[derive(Clone)]
pub(super) struct ConfinedStore {
    inner: Arc<LockedDirectory>,
    existing: bool,
}

fn entry(dir: &OwnedFd, name: &str) -> io::Result<Option<fs::Stat>> {
    flat(name)?;
    match fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(info) => Ok(Some(info)),
        Err(rustix::io::Errno::NOENT) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn regular(dir: &OwnedFd, name: &str) -> io::Result<bool> {
    match entry(dir, name)? {
        Some(info) if FileType::from_raw_mode(info.st_mode) == FileType::RegularFile && info.st_nlink == 1 => Ok(true),
        Some(_) => Err(other(format!("{name} is not a single-link regular file; symlinks, hard links, and special files are refused"))),
        None => Ok(false),
    }
}

fn open_regular(dir: &OwnedFd, name: &str, flags: OFlags) -> io::Result<File> {
    // Preflight denies devices and links before opening. The final open does not follow links,
    // and its actual descriptor is checked again before any data access.
    let _ = regular(dir, name)?;
    let fd = fs::openat(dir, name, flags | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK, PRIVATE)?;
    let file = File::from(fd);
    let info = file.metadata()?;
    if !info.is_file() || info.nlink() != 1 {
        return Err(other(format!("{name} is not a single-link regular file")));
    }
    Ok(file)
}

fn bounded_read(dir: &OwnedFd, name: &str) -> io::Result<Option<Vec<u8>>> {
    let file = match open_regular(dir, name, OFlags::RDONLY) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if file.metadata()?.len() > MAX_FILE_BYTES {
        return Err(other("confined catalog file exceeds 512 MiB"));
    }
    let mut data = Vec::new();
    file.take(MAX_FILE_BYTES + 1).read_to_end(&mut data)?;
    if data.len() as u64 > MAX_FILE_BYTES {
        return Err(other("confined catalog file exceeds 512 MiB"));
    }
    Ok(Some(data))
}

impl ConfinedStore {
    /// Open a directory that is reachable through *both* approved roots; use the write-root
    /// descriptor for operations and compare the actual opened directory identities.
    pub(super) fn open(read: &Root, write: &Root, path: &str) -> Result<Self, String> {
        if !Path::new(path).is_absolute() {
            return Err("confined --library requires an absolute existing directory within both roots".into());
        }
        let read_parts = read.components(path)?;
        let write_parts = write.components(path)?;
        let r = read.directory(&read_parts)?;
        let w = write.directory(&write_parts)?;
        let a = fs::fstat(&r).map_err(super::error)?;
        let b = fs::fstat(&w).map_err(super::error)?;
        if (a.st_dev, a.st_ino) != (b.st_dev, b.st_ino) {
            return Err("read/write roots do not reach the same library directory".into());
        }
        let display = PathBuf::from(write.path(&write_parts)?);
        // Use the native library's lock file and OS advisory lock, so an ordinary desktop/CLI
        // opener cannot race this catalog. Keep the descriptor for the journal's full lifetime.
        let lock = open_regular(&w, LOCK, OFlags::RDWR | OFlags::CREATE).map_err(super::error)?;
        lock.try_lock().map_err(|e| format!("cannot exclusively lock confined library: {e}"))?;
        let snapshot = bounded_read(&w, SNAPSHOT).map_err(super::error)?;
        let log = bounded_read(&w, LOG).map_err(super::error)?;
        if entry(&w, SEGMENTS).map_err(super::error)?.is_some() {
            return Err("segmented catalogs are not yet supported by confined automation".into());
        }
        let existing = snapshot.is_some();
        if let Some(bytes) = &snapshot {
            #[derive(Deserialize)]
            struct Header {
                format: String,
                version: u32,
            }
            let header: Header = serde_json::from_slice(bytes).map_err(|e| format!("catalog header: {e}"))?;
            if header.format != "lightcraft-catalog" || header.version != VERSION {
                return Err("confined mode refuses catalog migration; open it with the ordinary app first".into());
            }
        } else {
            if log.is_some() {
                return Err("confined mode refuses log-only catalogs; repair with the ordinary app first".into());
            }
            let mut entries = Dir::read_from(&w).map_err(super::error)?;
            while let Some(entry) = entries.read() {
                let entry = entry.map_err(super::error)?;
                if !matches!(entry.file_name().to_bytes(), b"." | b".." | b"catalog.lock") {
                    return Err("a new confined library requires an empty directory (other than the lock file)".into());
                }
            }
        }
        Ok(Self { inner: Arc::new(LockedDirectory { fd: w, path: display, lock, writable: AtomicBool::new(!existing) }), existing })
    }

    pub(super) fn path(&self) -> &Path {
        &self.inner.path
    }
    pub(super) fn existing(&self) -> bool {
        self.existing
    }
    pub(super) fn allow_writes(&self) {
        self.inner.writable.store(true, Ordering::SeqCst);
    }
    fn writable(&self) -> io::Result<()> {
        if self.inner.writable.load(Ordering::SeqCst) {
            Ok(())
        } else {
            Err(io::Error::new(io::ErrorKind::PermissionDenied, "catalog validation pending; migration and repair are not allowed"))
        }
    }

    // Write a complete private temporary file and atomically rename to the catalog name inside
    // the pinned directory. No direct file path or symlink-following operation is used.
    fn atomic(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        self.writable()?;
        flat(name)?;
        if bytes.len() as u64 > MAX_FILE_BYTES {
            return Err(other("confined catalog file exceeds 512 MiB"));
        }
        let dir = &self.inner.fd;
        let _ = regular(dir, name)?;
        static NEXT: AtomicU64 = AtomicU64::new(0);
        for _ in 0..64 {
            let temp = format!(".confined-{}-{}.tmp", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
            let mut file = match open_regular(dir, &temp, OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL) {
                Ok(f) => f,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            };
            let result = file
                .write_all(bytes)
                .and_then(|()| file.sync_all())
                .and_then(|()| regular(dir, name).map(drop))
                .and_then(|()| fs::renameat(dir, &temp, dir, name).map_err(io::Error::from))
                .and_then(|()| fs::fsync(dir).map_err(io::Error::from));
            if result.is_err() {
                let _ = fs::unlinkat(dir, &temp, AtFlags::empty());
            }
            return result;
        }
        Err(other("cannot allocate a temporary confined catalog file"))
    }
}

impl Store for ConfinedStore {
    fn read(&mut self, name: &str) -> io::Result<Option<Vec<u8>>> {
        bounded_read(&self.inner.fd, name)
    }
    fn len(&mut self, name: &str) -> io::Result<Option<u64>> {
        if !regular(&self.inner.fd, name)? {
            return Ok(None);
        }
        Ok(Some(open_regular(&self.inner.fd, name, OFlags::RDONLY)?.metadata()?.len()))
    }
    fn write_atomic(&mut self, name: &str, data: &[u8]) -> io::Result<()> {
        self.atomic(name, data)
    }
    fn append(&mut self, name: &str, data: &[u8]) -> io::Result<()> {
        self.writable()?;
        let mut f = open_regular(&self.inner.fd, name, OFlags::WRONLY | OFlags::APPEND | OFlags::CREATE)?;
        if f.metadata()?.len().saturating_add(data.len() as u64) > MAX_FILE_BYTES {
            return Err(other("confined catalog log exceeds 512 MiB"));
        }
        f.write_all(data)?;
        f.sync_all()?;
        fs::fsync(&self.inner.fd)?;
        Ok(())
    }
    fn truncate(&mut self, name: &str, len: u64) -> io::Result<()> {
        self.writable()?;
        let f = match open_regular(&self.inner.fd, name, OFlags::WRONLY) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        if len > f.metadata()?.len() {
            return Err(other("refusing to extend confined catalog while truncating"));
        }
        f.set_len(len)?;
        f.sync_all()
    }
    fn remove(&mut self, name: &str) -> io::Result<()> {
        self.writable()?;
        if regular(&self.inner.fd, name)? {
            fs::unlinkat(&self.inner.fd, name, AtFlags::empty())?;
        }
        fs::fsync(&self.inner.fd)?;
        Ok(())
    }
    fn describe(&self) -> String {
        format!("confined flat catalog at {}", self.inner.path.display())
    }
    fn has_folder(&mut self, name: &str) -> io::Result<bool> {
        match entry(&self.inner.fd, name)? {
            None => Ok(false),
            Some(info) => match FileType::from_raw_mode(info.st_mode) {
                FileType::Directory => Ok(true),
                FileType::RegularFile => Ok(false),
                _ => Err(other("a confined catalog cannot contain linked or special layout entries")),
            },
        }
    }
}
