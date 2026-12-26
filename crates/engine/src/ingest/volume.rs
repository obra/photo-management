//! Which drive a folder is on and how many files it is read by at once: many for a drive without moving parts and for a
//! share on the network (where each read is mostly waiting), two for a spinning disk, whose head every other reader
//! would send back and forth.

use std::path::{Path, PathBuf};

use serde::Serialize;

/// What a drive is like to read from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Solid,
    Spinning,
    Network,
    #[default]
    Unknown,
}

impl Kind {
    /// The files read at once.
    pub fn width(self) -> usize {
        match self {
            Kind::Solid => 8,
            Kind::Spinning => 2,
            Kind::Network => 16,
            Kind::Unknown => 4,
        }
    }
}

/// A drive, a disk partition or a network share.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Volume {
    /// Tells it from the others.
    pub key: String,
    /// What it is called: where it is attached.
    pub name: String,
    pub kind: Kind,
}

/// The drives attached to this computer.
#[derive(Debug, Default)]
pub(super) struct Volumes {
    attached: Vec<(PathBuf, Volume)>,
}

/// File systems that are read over a network.
#[cfg(any(target_os = "linux", test))]
const NETWORK: &[&str] = &[
    "nfs",
    "nfs4",
    "cifs",
    "smb3",
    "smbfs",
    "smb2",
    "afpfs",
    "webdav",
    "davfs",
    "davfs2",
    "ceph",
    "glusterfs",
    "afs",
    "9p",
    "fuse.sshfs",
    "fuse.rclone",
    "fuse.gvfsd-fuse",
    "fuse.s3fs",
    "ncpfs",
    "lustre",
    "beegfs",
];

impl Volumes {
    #[cfg(target_os = "linux")]
    pub fn read() -> Volumes {
        let table = std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
        Volumes { attached: table.lines().filter_map(|line| attached(line, &spins)).collect() }
    }

    /// (Elsewhere the drives are told apart by the paths they are attached at, in [`Volumes::of`].)
    #[cfg(not(target_os = "linux"))]
    pub fn read() -> Volumes {
        Volumes::default()
    }

    /// The drive that holds `dir`.
    pub fn of(&self, dir: &Path) -> Volume {
        let longest = self.attached.iter().filter(|(at, _)| dir.starts_with(at)).max_by_key(|(at, _)| at.components().count());
        longest.map(|(_, v)| v.clone()).unwrap_or_else(|| by_path(dir))
    }
}

/// One line of `/proc/self/mountinfo`: where a drive is attached, and what it is.
#[cfg(any(target_os = "linux", test))]
fn attached(line: &str, spins: &dyn Fn(&str, &str) -> Option<bool>) -> Option<(PathBuf, Volume)> {
    let (before, after) = line.split_once(" - ")?;
    let mut fields = before.split(' ');
    let device = fields.nth(2)?;
    let at = unescape(fields.nth(1)?);
    let mut after = after.split(' ');
    let (system, source) = (after.next()?, after.next()?);
    let kind = if NETWORK.contains(&system) {
        Kind::Network
    } else if system == "tmpfs" {
        Kind::Solid
    } else {
        match spins(device, source) {
            Some(true) => Kind::Spinning,
            Some(false) => Kind::Solid,
            None => Kind::Unknown,
        }
    };
    Some((PathBuf::from(&at), Volume { key: device.to_owned(), name: at, kind }))
}

/// Mount tables write a space as `\040`.
#[cfg(any(target_os = "linux", test))]
fn unescape(field: &str) -> String {
    [("\\040", " "), ("\\011", "\t"), ("\\012", "\n"), ("\\134", "\\")].iter().fold(field.to_owned(), |s, (from, to)| s.replace(from, to))
}

/// Whether the disk behind `device` (`8:1`) or `source` (`/dev/sda1`) has moving parts.
#[cfg(target_os = "linux")]
fn spins(device: &str, source: &str) -> Option<bool> {
    let by_number = PathBuf::from("/sys/dev/block").join(device);
    // (a file system over several disks has a number of its own: its first disk stands for it)
    let by_name = source.strip_prefix("/dev/").map(|name| PathBuf::from("/sys/class/block").join(name));
    let dir = std::iter::once(by_number).chain(by_name).find_map(|p| std::fs::canonicalize(p).ok())?;
    // (a partition's queue is its disk's)
    let told = [dir.join("queue/rotational"), dir.join("../queue/rotational")].into_iter().find_map(|p| std::fs::read_to_string(p).ok())?;
    Some(told.trim() == "1")
}

/// A drive by the path alone: `/Volumes/<name>`, a Windows drive letter or share, else the computer's own disk.
fn by_path(dir: &Path) -> Volume {
    use std::path::{Component, Prefix};
    let mut parts = dir.components();
    if let Some(Component::Prefix(prefix)) = parts.next() {
        let name = prefix.as_os_str().to_string_lossy().into_owned();
        let kind = if matches!(prefix.kind(), Prefix::UNC(..) | Prefix::VerbatimUNC(..)) { Kind::Network } else { Kind::Unknown };
        return Volume { key: name.to_lowercase(), name, kind };
    }
    let mut below = dir.strip_prefix("/Volumes").into_iter().flat_map(Path::components);
    match below.next() {
        Some(name) => {
            let at = Path::new("/Volumes").join(name).to_string_lossy().into_owned();
            Volume { key: at.clone(), name: at, kind: Kind::Unknown }
        }
        // (macOS runs from a drive without moving parts on every machine this app still supports)
        None => Volume { key: "/".into(), name: "/".into(), kind: if cfg!(target_os = "macos") { Kind::Solid } else { Kind::Unknown } },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Given a mount table with a disk, a share and a drive attached inside another, when folders are looked up, then each
    /// belongs to the innermost drive that holds it, and a share is read more widely than a spinning disk.
    #[test]
    fn a_folder_belongs_to_the_innermost_drive() {
        let table = "22 1 8:1 / / rw,relatime shared:1 - ext4 /dev/sda1 rw\n\
                     40 22 8:17 / /mnt/old\\040photos rw - ext4 /dev/sdb1 rw\n\
                     41 22 0:45 / /mnt/old\\040photos/nas rw - nfs4 server:/export rw";
        let spins = |device: &str, _: &str| Some(device == "8:17");
        let volumes = Volumes { attached: table.lines().filter_map(|l| attached(l, &spins)).collect() };
        let of = |p: &str| volumes.of(Path::new(p));
        assert_eq!(of("/home/x").kind, Kind::Solid);
        assert_eq!(of("/mnt/old photos/2009").kind, Kind::Spinning);
        assert_eq!(of("/mnt/old photos/nas/2010").kind, Kind::Network);
        assert_ne!(of("/mnt/old photos/2009").key, of("/mnt/old photos/nas").key);
        assert!(Kind::Network.width() > Kind::Solid.width() && Kind::Solid.width() > Kind::Spinning.width());
    }

    #[test]
    fn a_drive_without_a_mount_table_is_told_by_its_path() {
        assert_ne!(by_path(Path::new("/Volumes/Archive/2009")).key, by_path(Path::new("/Volumes/Backup")).key);
        assert_eq!(by_path(Path::new("/Volumes/Archive/2009")), by_path(Path::new("/Volumes/Archive")));
    }
}
