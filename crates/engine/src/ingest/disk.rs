//! What adding an archive in place asks of a drive: where a folder is, what is in it, how old a file is and what it is.
//! [`Files`] is the computer's own file system; a test puts another in its place.

use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use serde::{Deserialize, Serialize};

use super::lanes::Reading;
use super::volume::{Volume, Volumes};
use crate::files::{HeaderError, ReadAt};
use crate::media::ProbeInfo;
use crate::walk::{LeaveOut, Streamed};

/// Why a file found in a folder was not added.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Why {
    /// It was there when its folder was listed, and not any more.
    Gone,
    Permission,
    /// The drive or the network answered with an error.
    Unreadable,
    /// The drive did not answer at all.
    NoAnswer,
    /// It holds nothing.
    Empty,
    /// Its name is not text this computer can show.
    Name,
    /// The photo exists in Recently Deleted, rather than being in the active library.
    Deleted,
    /// A file's size or modification time changed during its header read.
    ChangedDuringRead,
    /// A kind of photo this build can't open.
    Unsupported,
    /// It is not the photo its name says, or part of it is missing.
    Damaged,
}

impl Why {
    /// The reason in words (English; the window translates it).
    pub fn text(self) -> &'static str {
        match self {
            Why::Gone => "The file is not there any more",
            Why::Permission => "This computer is not allowed to read the file",
            Why::Unreadable => "The drive could not read the file",
            Why::NoAnswer => "The drive did not answer",
            Why::Empty => "The file is empty",
            Why::Name => "The file's name can't be read",
            Why::Deleted => "The photo is in Recently Deleted; restore it before retrying",
            Why::ChangedDuringRead => "The file changed while it was being read; try again",
            Why::Unsupported => "This kind of file can't be opened",
            Why::Damaged => "The file is damaged or not a photo",
        }
    }
}

/// A lossless native path/name representation in the JSON ledger. NUL cannot occur in a
/// filesystem name, so the prefix cannot collide with an ordinary UTF-8 path.
pub(super) fn record_name(name: &std::ffi::OsStr) -> String {
    if let Some(text) = name.to_str() {
        return text.to_owned();
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let mut out = String::from("\0unix:");
        use std::fmt::Write;
        for byte in name.as_bytes() {
            let _ = write!(out, "{byte:02x}");
        }
        out
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let mut out = String::from("\0wide:");
        use std::fmt::Write;
        for unit in name.encode_wide() {
            let _ = write!(out, "{unit:04x}");
        }
        out
    }
    #[cfg(not(any(unix, windows)))]
    name.to_string_lossy().into_owned()
}

pub(super) fn native_name(text: &str) -> std::ffi::OsString {
    #[cfg(unix)]
    if let Some(encoded) = text.strip_prefix("\0unix:") {
        use std::os::unix::ffi::OsStringExt;
        if encoded.len().is_multiple_of(2) && encoded.is_ascii() {
            let bytes: Option<Vec<u8>> = (0..encoded.len()).step_by(2).map(|i| u8::from_str_radix(&encoded[i..i + 2], 16).ok()).collect();
            if let Some(bytes) = bytes {
                return std::ffi::OsString::from_vec(bytes);
            }
        }
    }
    #[cfg(windows)]
    if let Some(encoded) = text.strip_prefix("\0wide:") {
        use std::os::windows::ffi::OsStringExt;
        if encoded.len().is_multiple_of(4) && encoded.is_ascii() {
            let wide: Option<Vec<u16>> = (0..encoded.len()).step_by(4).map(|i| u16::from_str_radix(&encoded[i..i + 4], 16).ok()).collect();
            if let Some(wide) = wide {
                return std::ffi::OsString::from_wide(&wide);
            }
        }
    }
    std::ffi::OsString::from(text)
}

/// A file that was not added.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub why: Why,
    /// What the reader said, for the report.
    pub detail: String,
}

impl Refusal {
    pub fn new(why: Why, detail: impl Into<String>) -> Refusal {
        Refusal { why, detail: detail.into() }
    }
}

impl From<io::Error> for Refusal {
    fn from(e: io::Error) -> Self {
        let why = match e.kind() {
            io::ErrorKind::NotFound => Why::Gone,
            io::ErrorKind::PermissionDenied => Why::Permission,
            _ => Why::Unreadable,
        };
        Refusal::new(why, e.to_string())
    }
}

/// What a drive says of a file without opening it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stat {
    pub size: u64,
    /// Unix milliseconds.
    pub modified: Option<i64>,
}

/// What a photo's file says of itself.
#[derive(Clone, Debug)]
pub struct Probed {
    pub info: ProbeInfo,
    pub quick_hash: String,
    /// Bytes read to find out.
    pub read: u64,
}

/// The drives an import reads from.
pub trait Disk: Send + Sync {
    /// The drive the folder `dir` is on.
    fn volume(&self, dir: &Path) -> Volume;
    /// A filesystem and root identity, or a volatile mark when a durable filesystem identifier
    /// is unavailable. None means the root can't be reached.
    fn mark(&self, root: &Path) -> Option<String>;
    /// A cheap, process-local marker used during a walk to detect a disappearing mount.
    fn live_mark(&self, root: &Path) -> Option<String> {
        self.mark(root)
    }
    /// As [`crate::walk::stream`].
    fn walk(&self, root: &Path, library: Option<&Path>, leave_out: &LeaveOut, each: &mut dyn FnMut(Streamed) -> bool);
    fn stat(&self, path: &Path) -> io::Result<Stat>;
    fn probe(&self, path: &Path, reading: &Reading) -> Result<Probed, Refusal>;
    /// Full byte comparison of plausible duplicates. An error is `b`'s: it can't be read to compare.
    fn alike(&self, a: &Path, b: &Path, reading: &Reading) -> io::Result<bool>;
}

/// The computer's file system.
#[derive(Default)]
pub struct Files {
    volumes: Mutex<Option<Volumes>>,
}

/// A read is handed to the drive in pieces no longer than this, so that a slow drive still shows signs of life.
const PIECE: usize = 1 << 20;
/// A file of which more than this has to be read is held in memory whole: only a few of them at once.
const LARGE: u64 = 8 << 20;
/// An open file that says when it is being read.
struct Watched<'a> {
    file: std::fs::File,
    size: u64,
    read: u64,
    reading: &'a Reading,
}

impl ReadAt for Watched<'_> {
    fn size(&self) -> u64 {
        self.size
    }
    fn read_at(&mut self, at: u64, into: &mut [u8]) -> io::Result<()> {
        let before = self.read;
        self.read = self.read.saturating_add(into.len() as u64);
        if before <= LARGE && self.read > LARGE {
            self.reading.large();
        }
        self.file.seek(SeekFrom::Start(at))?;
        for piece in into.chunks_mut(PIECE) {
            self.file.read_exact(piece)?;
            self.reading.alive();
        }
        Ok(())
    }
}

pub(super) fn milliseconds(meta: &std::fs::Metadata) -> Option<i64> {
    let since = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    i64::try_from(since.as_millis()).ok()
}

/// A durable mark can be used after reopening; a volatile mark may only be
/// compared during the current walk and cannot authorize a resume.
pub(super) fn persistent(mark: &str) -> bool {
    !mark.starts_with("volatile:")
}

#[cfg(unix)]
fn root_mark(root: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::metadata(root).ok()?;
    #[cfg(target_os = "macos")]
    let volume = mac_volume_uuid(root);
    #[cfg(target_os = "linux")]
    let volume = linux_volume_uuid(meta.dev());
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let volume: Option<String> = None;
    let born = meta.created().ok().and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok());
    let node = format!("{}:{born:?}", meta.ino());
    Some(match volume {
        Some(volume) => format!("volume:{volume}"),
        None => format!("volatile:{}:{node}", meta.dev()),
    })
}

#[cfg(target_os = "macos")]
fn mac_volume_uuid(root: &Path) -> Option<String> {
    // Resolve the actual mounted device (including the APFS Data volume) via
    // df; diskutil returns the actual volume UUID, not an unstable device number.
    // This is called on the reader thread once per chosen root or nested mount.
    let df = std::process::Command::new("/bin/df").arg("-P").arg(root).output().ok()?;
    if !df.status.success() {
        return None;
    }
    let table = std::str::from_utf8(&df.stdout).ok()?;
    let device = table.lines().nth(1)?.split_whitespace().next()?;
    if !device.starts_with("/dev/") {
        return None;
    }
    let info = std::process::Command::new("/usr/sbin/diskutil").args(["info", "-plist", device]).output().ok()?;
    if !info.status.success() {
        return None;
    }
    let xml = std::str::from_utf8(&info.stdout).ok()?;
    let uuid = xml.split_once("<key>VolumeUUID</key>")?.1.trim_start().strip_prefix("<string>")?.split_once("</string>")?.0;
    (uuid.len() == 36 && uuid.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') && uuid.bytes().any(|b| !matches!(b, b'0' | b'-')))
        .then(|| uuid.to_ascii_lowercase())
}

#[cfg(target_os = "linux")]
fn linux_volume_uuid(device: u64) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    std::fs::read_dir("/dev/disk/by-uuid").ok()?.flatten().find_map(|entry| {
        let meta = std::fs::metadata(entry.path()).ok()?;
        (meta.rdev() == device && device != 0).then(|| entry.file_name().to_string_lossy().into_owned())
    })
}

#[cfg(windows)]
fn root_mark(root: &Path) -> Option<String> {
    use std::os::windows::fs::OpenOptionsExt;
    // FILE_FLAG_BACKUP_SEMANTICS allows opening directory handles for metadata.
    let handle = std::fs::OpenOptions::new().access_mode(0).custom_flags(0x0200_0000).open(root).ok()?;
    let info = winapi_util::file::information(&handle).ok()?;
    let (volume, node) = (info.volume_serial_number(), info.file_index());
    if volume == 0 || node == 0 {
        return None;
    }
    Some(format!("volume:{volume}"))
}

#[cfg(not(any(unix, windows)))]
fn root_mark(root: &Path) -> Option<String> {
    std::fs::metadata(root).ok().map(|_| format!("volatile:{}", root.display()))
}

impl Disk for Files {
    fn volume(&self, dir: &Path) -> Volume {
        self.volumes.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert_with(Volumes::read).of(dir)
    }

    fn mark(&self, root: &Path) -> Option<String> {
        root_mark(root)
    }

    #[cfg(unix)]
    fn live_mark(&self, root: &Path) -> Option<String> {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::metadata(root).ok()?;
        let born = meta.created().ok().and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok());
        Some(format!("{}:{}:{born:?}", meta.dev(), meta.ino()))
    }

    fn walk(&self, root: &Path, library: Option<&Path>, leave_out: &LeaveOut, each: &mut dyn FnMut(Streamed) -> bool) {
        // (drives plugged in since the last import are looked up afresh)
        *self.volumes.lock().unwrap_or_else(PoisonError::into_inner) = None;
        crate::walk::stream(root, library, leave_out, each);
    }

    fn stat(&self, path: &Path) -> io::Result<Stat> {
        let meta = std::fs::metadata(path)?;
        if !meta.is_file() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a regular file"));
        }
        Ok(Stat { size: meta.len(), modified: milliseconds(&meta) })
    }

    fn probe(&self, path: &Path, reading: &Reading) -> Result<Probed, Refusal> {
        let file = crate::read_file::open_regular(path)?;
        let meta = file.metadata()?;
        if meta.len() == 0 {
            return Err(Refusal::new(Why::Empty, ""));
        }
        reading.alive();
        let mut file = Watched { file, size: meta.len(), read: 0, reading };
        let name = path.to_string_lossy();
        // (a decoder that fails on one file is that file's problem, not the end of the import)
        let probed = crate::guard::catch("reading a photo's header", || crate::files::probe_header(&name, &mut file))
            .map_err(|_| Refusal::new(Why::Damaged, "it could not be read as a photo"))?;
        match probed {
            Ok(p) => {
                let mut info = p.info;
                info.file_modified = crate::files::modified_iso(&meta);
                Ok(Probed { info, quick_hash: p.quick_hash, read: p.read })
            }
            Err(HeaderError::Read(e)) => Err(e.into()),
            Err(HeaderError::Unsupported(why)) => Err(Refusal::new(Why::Unsupported, why)),
            Err(HeaderError::Refused(why)) => Err(Refusal::new(Why::Damaged, why)),
        }
    }

    fn alike(&self, a: &Path, b: &Path, reading: &Reading) -> io::Result<bool> {
        let open = |path: &Path| -> io::Result<Watched<'_>> {
            let file = crate::read_file::open_regular(path)?;
            let size = file.metadata()?.len();
            Ok(Watched { file, size, read: 0, reading })
        };
        let mut b = open(b)?;
        let Ok(mut a) = open(a) else { return Ok(false) };
        if a.size != b.size {
            return Ok(false);
        }
        let a_before = a.file.metadata()?;
        let b_before = b.file.metadata()?;
        // Only candidates that matched the cheap lookup get a whole-file read.
        // A hash of the ends or a handful of sampled ranges cannot prove equality.
        let mut x = vec![0u8; PIECE];
        let mut y = vec![0u8; PIECE];
        let mut at = 0;
        while at < a.size {
            let len = (a.size - at).min(PIECE as u64) as usize;
            b.read_at(at, &mut y[..len])?;
            if a.read_at(at, &mut x[..len]).is_err() || x[..len] != y[..len] {
                return Ok(false);
            }
            at += len as u64;
        }
        let (a_after, b_after) = (a.file.metadata()?, b.file.metadata()?);
        Ok(a_after.len() == a_before.len()
            && b_after.len() == b_before.len()
            && a_after.modified().ok() == a_before.modified().ok()
            && b_after.modified().ok() == b_before.modified().ok())
    }
}

/// The file at `path` as the catalog spells it; `None` for a name that is not text.
pub(super) fn text_path(path: &Path) -> Option<String> {
    path.to_str().map(str::to_owned)
}

/// The folder a file is in.
pub(super) fn folder_of(path: &Path) -> PathBuf {
    path.parent().map(Path::to_path_buf).unwrap_or_default()
}
