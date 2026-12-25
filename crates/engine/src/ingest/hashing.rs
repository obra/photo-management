//! Reading whole files, later: a photo added in place is known by its size and its two ends ([`Photo::quick_hash`]). Its
//! whole file is read when there is time, which proves a copy to be one and tells a damaged file from an edited one.
//!
//! For whoever has time to spare: [`pending`] names some photos that wait, [`hash_pending`] reads them (on a thread of its
//! own, as fast as it is told, until it is told to stop) and [`keep`] stores what it found. Ask for the next ones after
//! the last that was read; nothing else has to be remembered, since a photo that was read waits no more.

use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use lightcraft_catalog::{Op, Photo, PhotoId, Source};
use lightcraft_preview::Hasher128;

use super::disk::milliseconds;
use crate::{Result, Session};

/// A photo whose file was never read whole.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pending {
    pub id: PhotoId,
    pub path: String,
    pub size: u64,
    /// When the file last changed, as far as the library knows (Unix milliseconds).
    pub modified: Option<i64>,
}

fn waits(p: &Photo) -> Option<Pending> {
    if p.content_hash.is_some() || p.quick_hash.is_none() || p.copy_of.is_some() || !p.in_library() {
        return None;
    }
    let Source::File { path } = &p.source else { return None };
    Some(Pending { id: p.id, path: path.clone(), size: p.file_size, modified: p.modified })
}

/// The next `most` photos after `after` whose files wait to be read whole, in the order they were added.
pub fn pending(s: &Session, after: Option<PhotoId>, most: usize) -> Vec<Pending> {
    s.catalog.photos_after(after).filter_map(|p| waits(p)).take(most).collect()
}

/// How fast [`hash_pending`] may read.
#[derive(Clone, Copy, Debug, Default)]
pub struct Throttle {
    /// Bytes a second; `None` for as fast as the drive goes.
    pub bytes_per_second: Option<u64>,
}

/// What reading a photo's file whole said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Hashed {
    /// The hash of all its bytes, as [`Photo::content_hash`] holds it.
    Whole { file: Pending, hash: String },
    /// The file is not the one that was added: it was changed or replaced. Reload the photo.
    Changed(Pending),
    /// It could not be read now.
    Unavailable { file: Pending, why: String },
}

/// Read `files` whole, one after the other, handing each result to `each`. Returns at `stop` (in the middle of a file too),
/// and when `each` says `false`.
pub fn hash_pending(files: Vec<Pending>, throttle: Throttle, stop: &AtomicBool, each: &mut dyn FnMut(Hashed) -> bool) {
    let begun = Instant::now();
    let mut read = 0u64;
    let mut rest = |n: u64| {
        read = read.saturating_add(n);
        let Some(rate) = throttle.bytes_per_second.filter(|r| *r > 0) else { return };
        let due = Duration::from_secs_f64(read as f64 / rate as f64);
        // (in short steps, so that `stop` is heard)
        while !stop.load(Ordering::Relaxed)
            && let Some(early) = due.checked_sub(begun.elapsed()).filter(|d| !d.is_zero())
        {
            std::thread::sleep(early.min(Duration::from_millis(50)));
        }
    };
    for file in files {
        let hashed = match whole(&file, stop, &mut rest) {
            Ok(Some(hash)) => Hashed::Whole { file, hash },
            Ok(None) if stop.load(Ordering::Relaxed) => return,
            Ok(None) => Hashed::Changed(file),
            Err(e) => Hashed::Unavailable { file, why: e.to_string() },
        };
        if stop.load(Ordering::Relaxed) || !each(hashed) {
            return;
        }
    }
}

/// The hash of all of `file`'s bytes; `None` when it is not the file that was added, or `stop` was set.
fn whole(file: &Pending, stop: &AtomicBool, rest: &mut dyn FnMut(u64)) -> std::io::Result<Option<String>> {
    let mut open = crate::read_file::open_regular(&file.path)?;
    let same = |meta: &std::fs::Metadata| meta.len() == file.size && (file.modified.is_none() || file.modified == milliseconds(meta));
    if !same(&open.metadata()?) {
        return Ok(None);
    }
    let mut hasher = Hasher128::new();
    let mut piece = vec![0; 1 << 20];
    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let n = open.read(&mut piece)?;
        if n == 0 {
            break;
        }
        hasher.update(piece.get(..n).unwrap_or_default());
        rest(n as u64);
    }
    // (written to while it was read: neither the one file nor the other)
    Ok(same(&open.metadata()?).then(|| hasher.finish().to_string()))
}

/// Store hashes for the photos that are still what they were when they were read. No undo step. Returns how many were
/// stored.
pub fn keep(s: &mut Session, done: &[Hashed]) -> Result<usize> {
    let ops: Vec<Op> = done
        .iter()
        .filter_map(|h| {
            let Hashed::Whole { file, hash } = h else { return None };
            let p = s.catalog.photo(file.id)?;
            (waits(p).as_ref() == Some(file)).then(|| Op::SetFileFacts {
                id: file.id,
                modified: p.modified,
                quick_hash: p.quick_hash.clone(),
                content_hash: Some(hash.clone()),
            })
        })
        .collect();
    let stored = ops.len();
    if stored > 0 {
        s.apply_system(Op::Batch { ops })?;
    }
    Ok(stored)
}
