//! A descriptor-relative catalog journal store for restricted automation.
//! Existing libraries are read-only until the current-format catalog has been validated.
//! Only the native generated segment namespace; no migration/repair, arbitrary preferences,
//! or background file writers.

use std::fs::File;
use std::io::{self, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use lightcraft_engine::catalog::{
    SEGMENTS_FOLDER, Store,
    journal::{LOG, SNAPSHOT, VERSION},
    lock::LOCK,
};
use rustix::fd::OwnedFd;
use rustix::fs::{self, AtFlags, Dir, FileType, Mode, OFlags};
use serde::Deserialize;

use super::{MAX_FILE_BYTES, Root};

const DIR_FLAGS: OFlags = OFlags::RDONLY.union(OFlags::DIRECTORY).union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);
const MAX_SEGMENT_ENTRIES: usize = 100_000;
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
    segments: Mutex<Option<Arc<OwnedFd>>>,
    writable: AtomicBool,
    tainted: AtomicBool,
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

// Native writer emits <index>-<seq>[-<copy>].seg, tables-<seq>, point-<seq>
// and kept-<seq>. Arbitrary names in a manifest are not capabilities.
fn segment_name(name: &str) -> io::Result<()> {
    let valid = || {
        if name.len() > 128 {
            return false;
        }
        let Some(stem) = name.strip_suffix(".seg") else { return false };
        let mut fields = stem.split('-');
        let Some(first) = fields.next() else { return false };
        let number = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) && s.parse::<u64>().is_ok();
        if !(number(first) || matches!(first, "tables" | "point" | "kept")) {
            return false;
        }
        if !fields.next().is_some_and(number) {
            return false;
        }
        if let Some(copy) = fields.next()
            && !number(copy)
        {
            return false;
        }
        fields.next().is_none()
    };
    if valid() { Ok(()) } else { Err(other("invalid native segment file name")) }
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

fn named_file(dir: &OwnedFd, name: &str, held: &File) -> io::Result<()> {
    let md = held.metadata()?;
    let named = entry(dir, name)?;
    if md.is_file()
        && md.nlink() == 1
        && named.is_some_and(|i| {
            FileType::from_raw_mode(i.st_mode) == FileType::RegularFile
                && i.st_nlink == 1
                && i128::from(i.st_dev) == i128::from(md.dev())
                && i128::from(i.st_ino) == i128::from(md.ino())
        })
    {
        Ok(())
    } else {
        Err(other(format!("confined {name} was replaced or linked")))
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
        if entry(&w, "catalog.backup-owner").map_err(super::error)?.is_some() {
            return Err("a catalog archive backup is not an editable library".into());
        }
        // Use the native library's lock file and OS advisory lock, so an ordinary desktop/CLI
        // opener cannot race this catalog. Keep the descriptor for the journal's full lifetime.
        let lock = open_regular(&w, LOCK, OFlags::RDWR | OFlags::CREATE).map_err(super::error)?;
        lock.try_lock().map_err(|e| format!("cannot exclusively lock confined library: {e}"))?;
        named_file(&w, LOCK, &lock).map_err(super::error)?;
        if entry(&w, "catalog.backup-owner").map_err(super::error)?.is_some() {
            return Err("a catalog archive backup is not an editable library".into());
        }
        let snapshot = bounded_read(&w, SNAPSHOT).map_err(super::error)?;
        let log = bounded_read(&w, LOG).map_err(super::error)?;
        if entry(&w, "segments").map_err(super::error)?.is_some() {
            return Err("unknown legacy segments layout".into());
        }
        let segments = match entry(&w, SEGMENTS_FOLDER).map_err(super::error)? {
            None => None,
            Some(info) if FileType::from_raw_mode(info.st_mode) == FileType::Directory => {
                Some(Arc::new(fs::openat(&w, SEGMENTS_FOLDER, DIR_FLAGS, Mode::empty()).map_err(super::error)?))
            }
            _ => return Err("linked or invalid catalog segment directory".into()),
        };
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
        let mut store = Self {
            inner: Arc::new(LockedDirectory {
                fd: w,
                path: display,
                lock,
                segments: Mutex::new(segments),
                writable: AtomicBool::new(!existing),
                tainted: AtomicBool::new(false),
            }),
            existing,
        };
        // Reject linked segment entries even if not named by the current manifest.
        store.list(SEGMENTS_FOLDER).map_err(super::error)?;
        Ok(store)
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
    fn taint(&self, e: io::Error) -> io::Error {
        self.inner.tainted.store(true, Ordering::SeqCst);
        e
    }
    fn checked_named(&self, dir: &OwnedFd, name: &str, held: &File) -> io::Result<()> {
        named_file(dir, name, held).map_err(|e| self.taint(e))
    }
    fn writable(&self) -> io::Result<()> {
        if self.inner.tainted.load(Ordering::SeqCst) {
            return Err(other("confined catalog ownership changed; close the session"));
        }
        if self.inner.writable.load(Ordering::SeqCst) {
            self.checked_named(&self.inner.fd, LOCK, &self.inner.lock)
        } else {
            Err(io::Error::new(io::ErrorKind::PermissionDenied, "catalog validation pending; migration and repair are not allowed"))
        }
    }

    // Preserve the segment directory descriptor for the life of the journal. Its name must
    // still identify the same directory; refuse after a move or replacement.
    fn segment_dir(&self, create: bool) -> io::Result<Option<Arc<OwnedFd>>> {
        let mut held = self.inner.segments.lock().map_err(|_| other("confined segment lock poisoned"))?;
        let parent = &self.inner.fd;
        let info = entry(parent, SEGMENTS_FOLDER)?;
        if let Some(existing) = held.as_ref() {
            let pinned = fs::fstat(existing.as_ref())?;
            if !info
                .is_some_and(|i| FileType::from_raw_mode(i.st_mode) == FileType::Directory && (i.st_dev, i.st_ino) == (pinned.st_dev, pinned.st_ino))
            {
                return Err(self.taint(other("confined segment directory was replaced or moved")));
            }
            return Ok(Some(Arc::clone(existing)));
        }
        if info.is_some() {
            return Err(self.taint(other("unexpected segment directory appeared")));
        }
        if !create {
            return Ok(None);
        }
        self.writable()?;
        fs::mkdirat(parent, SEGMENTS_FOLDER, PRIVATE | Mode::XUSR)?;
        fs::fsync(parent)?;
        let dir = Arc::new(fs::openat(parent, SEGMENTS_FOLDER, DIR_FLAGS, Mode::empty())?);
        *held = Some(Arc::clone(&dir));
        Ok(Some(dir))
    }
    fn segment_path<'a>(&self, name: &'a str) -> io::Result<Option<(&'a str, Arc<OwnedFd>)>> {
        let Some((folder, file)) = name.split_once('/') else { return Ok(None) };
        if folder != SEGMENTS_FOLDER {
            return Err(other("unsupported catalog subdirectory"));
        }
        segment_name(file)?;
        let dir = self.segment_dir(false)?.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "segment directory is missing"))?;
        Ok(Some((file, dir)))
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
                .and_then(|()| self.writable())
                .and_then(|()| self.checked_named(dir, &temp, &file))
                .and_then(|()| regular(dir, name).map(drop))
                .and_then(|()| fs::renameat(dir, &temp, dir, name).map_err(io::Error::from))
                .and_then(|()| self.checked_named(dir, name, &file))
                .and_then(|()| fs::fsync(dir).map_err(io::Error::from))
                .and_then(|()| self.writable());
            if result.is_err() && !self.inner.tainted.load(Ordering::SeqCst) && self.checked_named(dir, &temp, &file).is_ok() {
                let _ = fs::unlinkat(dir, &temp, AtFlags::empty());
            }
            return result;
        }
        Err(other("cannot allocate a temporary confined catalog file"))
    }
}

impl Store for ConfinedStore {
    fn read(&mut self, name: &str) -> io::Result<Option<Vec<u8>>> {
        self.checked_named(&self.inner.fd, LOCK, &self.inner.lock)?;
        match self.segment_path(name) {
            Ok(Some((file, dir))) => bounded_read(dir.as_ref(), file),
            Ok(None) => bounded_read(&self.inner.fd, name),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }
    fn len(&mut self, name: &str) -> io::Result<Option<u64>> {
        self.checked_named(&self.inner.fd, LOCK, &self.inner.lock)?;
        let segment = match self.segment_path(name) {
            Ok(s) => s,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let (dir, file) = segment.as_ref().map_or((&self.inner.fd, name), |(file, dir)| (dir.as_ref(), *file));
        if !regular(dir, file)? {
            return Ok(None);
        }
        Ok(Some(open_regular(dir, file, OFlags::RDONLY)?.metadata()?.len()))
    }
    fn write_atomic(&mut self, name: &str, data: &[u8]) -> io::Result<()> {
        self.atomic(name, data)
    }
    fn appends_in_place(&self) -> bool {
        false
    }
    fn append(&mut self, name: &str, data: &[u8]) -> io::Result<()> {
        self.writable()?;
        // Replace, never append through an extant inode that may be linked elsewhere.
        let mut old = bounded_read(&self.inner.fd, name)?.unwrap_or_default();
        if (old.len() as u64).saturating_add(data.len() as u64) > MAX_FILE_BYTES {
            return Err(other("confined catalog log exceeds 512 MiB"));
        }
        old.extend_from_slice(data);
        self.atomic(name, &old)
    }
    fn truncate(&mut self, name: &str, len: u64) -> io::Result<()> {
        self.writable()?;
        let Some(mut old) = bounded_read(&self.inner.fd, name)? else { return Ok(()) };
        if len > old.len() as u64 {
            return Err(other("refusing to extend confined catalog while truncating"));
        }
        old.truncate(len as usize);
        self.atomic(name, &old)
    }
    fn remove(&mut self, name: &str) -> io::Result<()> {
        self.writable()?;
        let segment = match self.segment_path(name) {
            Ok(s) => s,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        let (dir, file) = segment.as_ref().map_or((&self.inner.fd, name), |(file, dir)| (dir.as_ref(), *file));
        if regular(dir, file)? {
            fs::unlinkat(dir, file, AtFlags::empty())?;
        }
        fs::fsync(dir)?;
        Ok(())
    }
    fn describe(&self) -> String {
        format!("confined catalog at {}", self.inner.path.display())
    }
    fn supports_folders(&self) -> bool {
        true
    }
    fn create_folder(&mut self, folder: &str) -> io::Result<()> {
        self.writable()?;
        if folder != SEGMENTS_FOLDER {
            return Err(other("unsupported catalog subdirectory"));
        }
        let _ = self.segment_dir(true)?;
        Ok(())
    }
    fn list(&mut self, folder: &str) -> io::Result<Vec<(String, u64)>> {
        if folder != SEGMENTS_FOLDER {
            return Err(other("unsupported catalog subdirectory"));
        }
        let Some(dir) = self.segment_dir(false)? else { return Ok(Vec::new()) };
        let mut result = Vec::new();
        let mut entries = Dir::read_from(dir.as_ref())?;
        let mut count = 0usize;
        while let Some(e) = entries.read() {
            let e = e?;
            count += 1;
            if count > MAX_SEGMENT_ENTRIES {
                return Err(other("confined segment directory contains too many entries"));
            }
            let bytes = e.file_name().to_bytes();
            if bytes.starts_with(b"backup-pin-") {
                return Err(self.taint(other("a backup pin needs ordinary app/recovery handling before confined edits")));
            }
            if !bytes.ends_with(b".seg") {
                continue;
            }
            let name = e.file_name().to_str().map_err(other)?;
            segment_name(name)?;
            if regular(dir.as_ref(), name)? {
                let length = open_regular(dir.as_ref(), name, OFlags::RDONLY)?.metadata()?.len();
                if length > MAX_FILE_BYTES {
                    return Err(other("confined segment exceeds 512 MiB"));
                }
                result.push((name.to_owned(), length));
            }
        }
        Ok(result)
    }
    fn write_new_file(&mut self, name: &str, data: &[u8]) -> io::Result<()> {
        self.writable()?;
        if data.len() as u64 > MAX_FILE_BYTES {
            return Err(other("confined segment exceeds 512 MiB"));
        }
        let (name, dir) = self.segment_path(name)?.ok_or_else(|| other("an immutable segment path is required"))?;
        let mut f = open_regular(dir.as_ref(), name, OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL)?;
        // A crash may leave an unreferenced partial file, but the journal never publishes
        // its manifest before all referenced segment files are durable.
        let result = self
            .checked_named(dir.as_ref(), name, &f)
            .and_then(|()| f.write_all(data))
            .and_then(|()| f.sync_all())
            .and_then(|()| self.checked_named(dir.as_ref(), name, &f))
            .and_then(|()| self.writable());
        if result.is_err() && !self.inner.tainted.load(Ordering::SeqCst) && self.checked_named(dir.as_ref(), name, &f).is_ok() {
            let _ = fs::unlinkat(dir.as_ref(), name, AtFlags::empty());
        }
        result
    }
    fn sync_folder(&mut self, folder: &str) -> io::Result<()> {
        self.writable()?;
        if folder != SEGMENTS_FOLDER {
            return Err(other("unsupported catalog subdirectory"));
        }
        let dir = self.segment_dir(false)?.ok_or_else(|| other("segment directory is missing"))?;
        fs::fsync(dir.as_ref())?;
        Ok(())
    }
    fn has_folder(&mut self, name: &str) -> io::Result<bool> {
        if name == SEGMENTS_FOLDER {
            return Ok(self.segment_dir(false)?.is_some());
        }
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
