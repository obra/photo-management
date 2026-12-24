//! What adding an archive in place asks of a drive: where a folder is, what is in it, how old a file is and what it is.
//! [`Files`] is the computer's own file system; a test puts another in its place.

use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use serde::{Deserialize, Serialize};

use super::lanes::Reading;
use super::volume::{Volume, Volumes};
use crate::files::{HeaderError, QUICK_EDGE, ReadAt};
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
            Why::Unsupported => "This kind of file can't be opened",
            Why::Damaged => "The file is damaged or not a photo",
        }
    }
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
    /// Something that is another value once the drive that held `root` is gone; `None` when `root` can't be reached.
    fn mark(&self, root: &Path) -> Option<u64>;
    /// As [`crate::walk::stream`].
    fn walk(&self, root: &Path, library: Option<&Path>, leave_out: &LeaveOut, each: &mut dyn FnMut(Streamed) -> bool);
    fn stat(&self, path: &Path) -> io::Result<Stat>;
    fn probe(&self, path: &Path, reading: &Reading) -> Result<Probed, Refusal>;
    /// Whether two files of one size hold the same bytes as far as their ends and samples between them tell. An error
    /// is `b`'s: it can't be read to compare.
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
/// Places between a file's ends that [`Files::alike`] compares.
const SAMPLES: u64 = 8;
const SAMPLE: usize = 32 * 1024;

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

impl Disk for Files {
    fn volume(&self, dir: &Path) -> Volume {
        self.volumes.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert_with(Volumes::read).of(dir)
    }

    #[cfg(unix)]
    fn mark(&self, root: &Path) -> Option<u64> {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(root).ok().map(|m| m.dev())
    }
    #[cfg(not(unix))]
    fn mark(&self, root: &Path) -> Option<u64> {
        std::fs::metadata(root).ok().map(|_| 0)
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
        for (at, len) in samples(a.size) {
            let (mut x, mut y) = (vec![0; len], vec![0; len]);
            b.read_at(at, &mut y)?;
            if a.read_at(at, &mut x).is_err() || x != y {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// The parts of a file of `size` bytes that are compared: its two ends, and places spread evenly between them.
fn samples(size: u64) -> Vec<(u64, usize)> {
    let short = |n: u64| usize::try_from(n).unwrap_or(usize::MAX);
    if size <= QUICK_EDGE * (SAMPLES + 2) {
        return vec![(0, short(size))];
    }
    let mut out = vec![(0, short(QUICK_EDGE)), (size - QUICK_EDGE, short(QUICK_EDGE))];
    let step = (size - QUICK_EDGE * 2) / (SAMPLES + 1);
    out.extend((1..=SAMPLES).map(|n| (QUICK_EDGE + step * n, SAMPLE)));
    out
}

/// The file at `path` as the catalog spells it; `None` for a name that is not text.
pub(super) fn text_path(path: &Path) -> Option<String> {
    path.to_str().map(str::to_owned)
}

/// The folder a file is in.
pub(super) fn folder_of(path: &Path) -> PathBuf {
    path.parent().map(Path::to_path_buf).unwrap_or_default()
}
