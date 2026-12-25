//! Explicit, read-only verification of originals. The separate checkpoint never changes a
//! catalog's trusted baseline. Each call processes a bounded batch; a failed publication
//! leaves the previous checkpoint valid. A network filesystem syscall can still block.
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read};
use std::path::Path;

use lightcraft_catalog::{FsStore, Photo, PhotoId, Source, Store};
use lightcraft_preview::{Hash128, Hasher128};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::inventory::{Root, root};
use crate::{EngineError, Result, Session, ingest};

pub const DIRECTORY: &str = "archive-verify";
const MANIFEST: &str = "archive.verify.json";
const VERSION: u32 = 1;
const PIECE: usize = 1 << 20;

fn err(e: impl std::fmt::Display) -> EngineError {
    EngineError::Other(e.to_string())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Fact {
    id: PhotoId,
    path: String,
    size: u64,
    modified: Option<i64>,
    expected: Option<String>,
    imported: String,
    root: Root,
}

impl Fact {
    fn of(p: &Photo, imports: &BTreeMap<u32, ingest::ArchiveMarks>) -> Option<Self> {
        if p.local || p.deleted {
            return None;
        }
        let Source::File { path } = &p.source else {
            return None;
        };
        Some(Self {
            id: p.id,
            path: path.clone(),
            size: p.file_size,
            modified: p.modified,
            expected: p.content_hash.clone(),
            imported: p.imported.clone(),
            root: root(p, imports),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Outcome {
    Matched,
    Unbaselined,
    DigestMismatchSameRecordedTime,
    DigestMismatchUnknownTime,
    Changed,
    MissingAtRecordedPath,
    UnverifiedRoot,
    Unreadable,
    BudgetRefusal,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Row {
    fact: Fact,
    outcome: Outcome,
    observed: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Checkpoint {
    version: u32,
    id: String,
    /// All IDs up to the high-water number when asked, or an explicit selection.
    last: u64,
    ids: Option<BTreeSet<PhotoId>>,
    after: u64,
    complete: bool,
    chunks: Vec<String>,
    checked: u64,
    #[serde(default)]
    outcomes: BTreeMap<Outcome, u64>,
}

pub(super) fn locked_store(s: &Session) -> Result<FsStore> {
    let lib = s.library.as_ref().filter(|l| l.on_disk).ok_or_else(|| err("a native library must be open"))?;
    let folder =
        lib.lock.as_ref().filter(|l| l.held()).and_then(|l| l.folder()).ok_or_else(|| err("an exclusive native library lock is required"))?;
    folder.check().map_err(err)?;
    Ok(FsStore::in_folder(folder.clone()))
}

fn load(store: &mut dyn Store) -> Result<Option<Checkpoint>> {
    let Some(bytes) = store.read(MANIFEST).map_err(err)? else { return Ok(None) };
    let checkpoint: Checkpoint = serde_json::from_slice(&bytes).map_err(err)?;
    if checkpoint.version != VERSION
        || checkpoint.id.is_empty()
        || !checkpoint.id.bytes().all(|b| b.is_ascii_hexdigit())
        || checkpoint.after > checkpoint.last
    {
        return Err(err("unrecognized archive verification checkpoint"));
    }
    Ok(Some(checkpoint))
}

fn save(store: &mut dyn Store, checkpoint: &Checkpoint) -> Result<()> {
    let bytes = serde_json::to_vec(checkpoint).map_err(err)?;
    store.write_atomic(MANIFEST, &bytes).map_err(err)
}

fn chunks(root: &mut FsStore, create: bool) -> Result<FsStore> {
    if create {
        root.create_folder(DIRECTORY).map_err(err)?;
    }
    let at = root.dir().join(DIRECTORY);
    let meta = std::fs::symlink_metadata(&at).map_err(err)?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err(err("verification folder must be a real directory"));
    }
    FsStore::open(at).map_err(err)
}

pub(super) fn token() -> String {
    lightcraft_catalog::lock::LockOwner::this_process(crate::product::PROGRAM).token
}

/// A new scope is explicit. Old immutable observations remain in the directory; replacing the
/// current checkpoint is only done with the scanner's explicit `start` action.
pub fn start(s: &Session, ids: Option<BTreeSet<PhotoId>>) -> Result<Value> {
    let mut store = locked_store(s)?;
    let last = s.catalog.next_photo_id().0.saturating_sub(1);
    if ids.as_ref().is_some_and(|ids| ids.is_empty() || ids.iter().any(|id| s.catalog.photo(*id).is_none())) {
        return Err(err("scope must name existing photos"));
    }
    let checkpoint = Checkpoint {
        version: VERSION,
        id: token(),
        last,
        ids,
        after: 0,
        complete: last == 0,
        chunks: Vec::new(),
        checked: 0,
        outcomes: BTreeMap::new(),
    };
    let mut folder = chunks(&mut store, true)?;
    if let Some(previous) = load(&mut store)? {
        let name = format!("checkpoint-{}-{}.json", previous.id, token());
        let bytes = serde_json::to_vec(&previous).map_err(err)?;
        folder.write_new_with(&name, &mut |w| w.write_all(&bytes)).map_err(err)?;
        folder.sync().map_err(err)?;
    }
    save(&mut store, &checkpoint)?;
    Ok(json!(checkpoint))
}

pub fn state(s: &Session) -> Result<Value> {
    let mut store = locked_store(s)?;
    Ok(
        json!({"checkpoint":load(&mut store)?,"algorithm":"catalog SipHash-1-3/128 (fixed key, noncryptographic)","assurance":"accidental corruption detection, not a cryptographic manifest"}),
    )
}

fn modified(m: &std::fs::Metadata) -> Option<i64> {
    let elapsed = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    i64::try_from(elapsed.as_millis()).ok()
}

#[cfg(unix)]
fn identity(f: &std::fs::File) -> io::Result<(u64, [u8; 16])> {
    use std::os::unix::fs::MetadataExt;
    let m = f.metadata()?;
    Ok((m.dev(), u128::from(m.ino()).to_le_bytes()))
}
#[cfg(windows)]
fn identity(f: &std::fs::File) -> io::Result<(u64, [u8; 16])> {
    lightcraft_catalog::safe_file::open_file_id(f).ok_or_else(|| io::Error::other("file identity unavailable"))
}
#[cfg(not(any(unix, windows)))]
fn identity(_: &std::fs::File) -> io::Result<(u64, [u8; 16])> {
    Err(io::Error::other("file identity unavailable"))
}

fn open(path: &str) -> io::Result<std::fs::File> {
    lightcraft_catalog::safe_file::open_regular(Path::new(path), std::fs::OpenOptions::new().read(true))?
        .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
}

/// Do not follow a known disconnected/replaced filesystem into the file's old location.
fn root_online(f: &Fact, mark: &impl Fn(&Path) -> Option<String>) -> bool {
    f.root.mark.as_ref().is_some_and(|m| mark(Path::new(&f.root.path)).as_ref() == Some(m))
        && Path::new(&f.path).is_absolute()
        && Path::new(&f.path).starts_with(&f.root.path)
        && !Path::new(&f.path).components().any(|c| matches!(c, std::path::Component::ParentDir))
}

fn same_meta(a: &std::fs::Metadata, b: &std::fs::Metadata) -> bool {
    let time_and_size = a.len() == b.len() && a.modified().ok() == b.modified().ok();
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        time_and_size && a.ctime() == b.ctime() && a.ctime_nsec() == b.ctime_nsec()
    }
    #[cfg(not(unix))]
    time_and_size
}

fn same_observation(f: &Fact, before: &std::fs::Metadata, file: &std::fs::File, mark: &impl Fn(&Path) -> Option<String>) -> bool {
    if !root_online(f, mark) || mark(Path::new(&f.path)).as_ref() != f.root.mark.as_ref() {
        return false;
    }
    let Ok(later) = file.metadata() else {
        return false;
    };
    let Ok(reopened) = open(&f.path) else {
        return false;
    };
    let (Ok(a), Ok(b)) = (identity(file), identity(&reopened)) else {
        return false;
    };
    a == b && same_meta(before, &later) && reopened.metadata().is_ok_and(|m| same_meta(&m, &later))
}

fn examine(fact: Fact, mark: &impl Fn(&Path) -> Option<String>, max: u64) -> Row {
    let row = |outcome, observed| Row { fact: fact.clone(), outcome, observed };
    if !root_online(&fact, mark) {
        return row(Outcome::UnverifiedRoot, None);
    }
    let mut file = match open(&fact.path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound && root_online(&fact, mark) => return row(Outcome::MissingAtRecordedPath, None),
        Err(_) => return row(Outcome::Unreadable, None),
    };
    let Ok(meta) = file.metadata() else {
        return row(Outcome::Unreadable, None);
    };
    if mark(Path::new(&fact.path)).as_ref() != fact.root.mark.as_ref() {
        return row(Outcome::UnverifiedRoot, None);
    }
    if meta.len() != fact.size || fact.modified.is_some_and(|m| Some(m) != modified(&meta)) {
        return row(Outcome::Changed, None);
    }
    if meta.len() > max {
        return row(Outcome::BudgetRefusal, None);
    }
    let mut digest = Hasher128::new();
    let mut buf = vec![0; PIECE];
    let mut remaining = meta.len();
    while remaining > 0 {
        let n = remaining.min(PIECE as u64) as usize;
        if file.read_exact(&mut buf[..n]).is_err() {
            return row(Outcome::Unreadable, None);
        }
        digest.update(&buf[..n]);
        remaining -= n as u64;
    }
    if !same_observation(&fact, &meta, &file, mark) {
        return row(Outcome::Changed, None);
    }
    let observed = digest.finish().to_string();
    let outcome = match fact.expected.as_deref().and_then(Hash128::parse) {
        None => Outcome::Unbaselined,
        Some(expected) if expected.to_string() == observed => Outcome::Matched,
        Some(_) if fact.modified.is_some() => Outcome::DigestMismatchSameRecordedTime,
        Some(_) => Outcome::DigestMismatchUnknownTime,
    };
    row(outcome, Some(observed))
}

/// Each batch is a new immutable file, synced before the atomic manifest refers to it. A crash
/// before manifest publication leaves only an unreferenced chunk, never a skipped observation.
fn publish(store: &mut dyn Store, rows_store: &mut dyn Store, checkpoint: &Checkpoint, next: &mut Checkpoint, rows: &[Row]) -> Result<()> {
    if !rows.is_empty() {
        let name = format!("{}-{}.json", checkpoint.id, token());
        let encoded = serde_json::to_vec(rows).map_err(err)?;
        rows_store.write_new_with(&name, &mut |w| w.write_all(&encoded)).map_err(err)?;
        rows_store.sync().map_err(err)?;
        next.chunks.push(name);
        next.checked = next.checked.saturating_add(rows.len() as u64);
        for row in rows {
            *next.outcomes.entry(row.outcome).or_default() += 1;
        }
    }
    save(store, next)
}

pub fn pump(s: &mut Session, max_files: usize, max_bytes: u64) -> Result<Value> {
    let mut store = locked_store(s)?;
    let checkpoint = load(&mut store)?.ok_or_else(|| err("start an explicit verification scope first"))?;
    if checkpoint.complete {
        return Ok(json!({"checkpoint":checkpoint,"observations":[]}));
    }
    let imports = ingest::archive_marks(s);
    let disk = ingest::archive_disk(s);
    let mut next = checkpoint.clone();
    let mut rows = Vec::new();
    let mut budget = max_bytes;
    // Limit visited catalog IDs too, even if they aren't eligible original files.
    let mut examined = 0;
    for p in s.catalog.photos_after(Some(PhotoId(checkpoint.after))).take_while(|p| p.id.0 <= checkpoint.last) {
        if examined >= max_files {
            break;
        }
        if checkpoint.ids.as_ref().is_none_or(|ids| ids.contains(&p.id))
            && let Some(fact) = Fact::of(p, &imports)
        {
            if fact.size > budget && !rows.is_empty() {
                break;
            }
            let size = fact.size;
            rows.push(examine(fact, &|p| disk.mark(p), budget));
            budget = budget.saturating_sub(size);
        }
        examined += 1;
        next.after = p.id.0;
    }
    next.complete = s.catalog.photos_after(Some(PhotoId(next.after))).next().is_none_or(|p| p.id.0 > checkpoint.last);
    if next.complete {
        next.after = checkpoint.last;
    }
    let mut rows_store = chunks(&mut store, false)?;
    publish(&mut store, &mut rows_store, &checkpoint, &mut next, &rows)?;
    Ok(json!({"checkpoint":next,"observations":rows,"algorithm":"catalog SipHash-1-3/128 (fixed key, noncryptographic)"}))
}

fn rows(store: &mut dyn Store, checkpoint: &Checkpoint) -> Result<Vec<Row>> {
    let mut out = Vec::new();
    for name in &checkpoint.chunks {
        if !name.starts_with(&format!("{}-", checkpoint.id)) || !name.ends_with(".json") || name.contains(['/', '\\']) {
            return Err(err("invalid verification chunk name"));
        }
        let bytes = store.read(name).map_err(err)?.ok_or_else(|| err("verification checkpoint chunk missing"))?;
        out.extend(serde_json::from_slice::<Vec<Row>>(&bytes).map_err(err)?);
    }
    Ok(out)
}

/// These are historical checksum candidates, not byte equality judgments. Do not report rows
/// whose immutable catalog facts no longer match, or that didn't match their trusted baseline.
pub fn duplicates(s: &mut Session) -> Result<Value> {
    let mut store = locked_store(s)?;
    let checkpoint = load(&mut store)?.ok_or_else(|| err("run archive verification first"))?;
    let mut rows_store = chunks(&mut store, false)?;
    let imports = ingest::archive_marks(s);
    let mut groups = BTreeMap::<String, BTreeMap<String, PhotoId>>::new();
    for row in rows(&mut rows_store, &checkpoint)? {
        if row.outcome != Outcome::Matched || s.catalog.photo(row.fact.id).and_then(|p| Fact::of(p, &imports)).as_ref() != Some(&row.fact) {
            continue;
        }
        let Some(digest) = row.observed else { continue };
        groups.entry(digest).or_default().entry(row.fact.path).or_insert(row.fact.id);
    }
    let candidates: Vec<_> =
        groups.into_iter().filter(|(_, g)| g.len() > 1).map(|(digest, g)| json!({"digest":digest,"paths":g,"confirmed":false})).collect();
    Ok(
        json!({"candidates":candidates,"verificationComplete":checkpoint.complete,"note":"Historical checksum candidates only. Reconnect and explicitly compare full bytes before any duplicate recommendation or cleanup."}),
    )
}

/// The explicit two-file confirmation never trusts a digest collision or a prior observation.
/// Results describe this read only and are not a deletion authorization.
fn compare(a: &Fact, b: &Fact, max: u64, mark: &impl Fn(&Path) -> Option<String>) -> Result<bool> {
    if a.path == b.path || a.size != b.size {
        return Err(err("choose two distinct equally sized source paths"));
    }
    if a.size.saturating_add(b.size) > max {
        return Err(err("comparison exceeds explicit byte budget"));
    }
    if !root_online(a, mark) || !root_online(b, mark) {
        return Err(err("a recorded root is not verified"));
    }
    let (mut af, mut bf) = (open(&a.path).map_err(err)?, open(&b.path).map_err(err)?);
    if identity(&af).map_err(err)? == identity(&bf).map_err(err)? {
        return Err(err("both paths refer to one file; not separate duplicate files"));
    }
    let (am, bm) = (af.metadata().map_err(err)?, bf.metadata().map_err(err)?);
    let ready = |f: &Fact, m: &std::fs::Metadata| {
        m.len() == f.size && f.modified.is_none_or(|v| Some(v) == modified(m)) && mark(Path::new(&f.path)).as_ref() == f.root.mark.as_ref()
    };
    if !ready(a, &am) || !ready(b, &bm) {
        return Err(err("a file is stale, changed, or on the wrong filesystem"));
    }
    let mut ab = vec![0; PIECE];
    let mut bb = vec![0; PIECE];
    let mut left = a.size;
    let mut ha = Hasher128::new();
    let mut hb = Hasher128::new();
    let mut equal = true;
    while left > 0 {
        let n = left.min(PIECE as u64) as usize;
        af.read_exact(&mut ab[..n]).map_err(err)?;
        bf.read_exact(&mut bb[..n]).map_err(err)?;
        if ab[..n] != bb[..n] {
            equal = false;
        }
        ha.update(&ab[..n]);
        hb.update(&bb[..n]);
        left -= n as u64;
    }
    if !same_observation(a, &am, &af, mark) || !same_observation(b, &bm, &bf, mark) {
        return Err(err("a file changed during comparison"));
    }
    if a.expected.as_deref().and_then(Hash128::parse) != Some(ha.finish()) || b.expected.as_deref().and_then(Hash128::parse) != Some(hb.finish()) {
        return Err(err("a file no longer matches its trusted baseline"));
    }
    Ok(equal)
}

pub fn confirm_pair(s: &mut Session, ids: [PhotoId; 2], max: u64) -> Result<Value> {
    let mut store = locked_store(s)?;
    let checkpoint = load(&mut store)?.ok_or_else(|| err("run archive verification first"))?;
    let mut rows_store = chunks(&mut store, false)?;
    let imports = ingest::archive_marks(s);
    let all = rows(&mut rows_store, &checkpoint)?;
    let eligible = |id| {
        all.iter().find(|r| {
            r.fact.id == id && r.outcome == Outcome::Matched && s.catalog.photo(id).and_then(|p| Fact::of(p, &imports)).as_ref() == Some(&r.fact)
        })
    };
    let (Some(a), Some(b)) = (eligible(ids[0]), eligible(ids[1])) else {
        return Err(err("both photos need current matching verification observations"));
    };
    if a.observed != b.observed {
        return Err(err("the photos are not a checksum candidate pair"));
    }
    let disk = ingest::archive_disk(s);
    let equal = compare(&a.fact, &b.fact, max, &|p| disk.mark(p))?;
    Ok(
        json!({"ids":ids,"byteEqual":equal,"confirmed":equal,"reclaimableBytes":null,"note":"Read both distinct files in full; equality is an observation, not permission to remove."}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fact(path: &Path, id: u64, bytes: &[u8], root: &Path) -> Fact {
        Fact {
            id: PhotoId(id),
            path: path.to_string_lossy().into_owned(),
            size: bytes.len() as u64,
            modified: modified(&std::fs::metadata(path).unwrap()),
            expected: Some(lightcraft_preview::hash_bytes(bytes).to_string()),
            imported: "fixture".into(),
            root: Root { path: root.to_string_lossy().into_owned(), mark: Some("volume:test".into()) },
        }
    }
    #[cfg(unix)]
    #[test]
    fn verify_and_confirm_disposable_files_only() {
        let scratch = crate::trash::Scratch::claim("archive-verify");
        let a = scratch.0.join("a.jpg");
        let b = scratch.0.join("b.jpg");
        let link = scratch.0.join("hardlink.jpg");
        let original = b"ordinary fixture bytes";
        std::fs::write(&a, original).unwrap();
        std::fs::write(&b, original).unwrap();
        std::fs::hard_link(&a, &link).unwrap();
        let fa = fact(&a, 1, original, &scratch.0);
        let fb = fact(&b, 2, original, &scratch.0);
        let fl = fact(&link, 3, original, &scratch.0);
        let mark = |_: &Path| Some("volume:test".into());
        assert_eq!(examine(fa.clone(), &mark, 100).outcome, Outcome::Matched);
        assert_eq!(examine(fa.clone(), &mark, 1).outcome, Outcome::BudgetRefusal);
        assert_eq!(examine(fa.clone(), &|_| Some("volume:other".into()), 100).outcome, Outcome::UnverifiedRoot);
        assert!(compare(&fa, &fb, 100, &mark).unwrap());
        assert!(compare(&fa, &fl, 100, &mark).is_err(), "aliases aren't distinct duplicate files");
        let previous = std::fs::metadata(&b).unwrap().modified().unwrap();
        let replacement = vec![b'x'; original.len()];
        std::fs::write(&b, &replacement).unwrap();
        std::fs::OpenOptions::new().write(true).open(&b).unwrap().set_times(std::fs::FileTimes::new().set_modified(previous)).unwrap();
        assert_eq!(examine(fb.clone(), &mark, 100).outcome, Outcome::DigestMismatchSameRecordedTime);
        assert!(compare(&fa, &fb, 100, &mark).is_err());
        std::fs::remove_file(&a).unwrap();
        assert_eq!(examine(fa, &mark, 100).outcome, Outcome::MissingAtRecordedPath);
    }
    #[cfg(unix)]
    #[test]
    fn failed_manifest_publication_does_not_advance_cursor() {
        use std::os::unix::fs::PermissionsExt;
        struct Writable(std::path::PathBuf);
        impl Drop for Writable {
            fn drop(&mut self) {
                let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o700));
            }
        }
        let scratch = crate::trash::Scratch::claim("verification-failed-manifest");
        let mut store = FsStore::open(&scratch.0).unwrap();
        let mut rows_store = lightcraft_catalog::MemStore::new();
        let checkpoint = Checkpoint {
            version: VERSION,
            id: "aa".into(),
            last: 2,
            ids: None,
            after: 0,
            complete: false,
            chunks: Vec::new(),
            checked: 0,
            outcomes: BTreeMap::new(),
        };
        save(&mut store, &checkpoint).unwrap();
        let mut next = checkpoint.clone();
        next.after = 1;
        let row = Row {
            fact: Fact {
                id: PhotoId(1),
                path: "/fixture/a.jpg".into(),
                size: 5,
                modified: None,
                expected: None,
                imported: "fixture".into(),
                root: Root { path: "/fixture".into(), mark: None },
            },
            outcome: Outcome::UnverifiedRoot,
            observed: None,
        };
        let _restore = Writable(scratch.0.clone());
        std::fs::set_permissions(&scratch.0, std::fs::Permissions::from_mode(0o500)).unwrap();
        if std::fs::File::create(scratch.0.join("probe")).is_ok() {
            lightcraft_testkit::skip!(System, "this process can write to a read-only folder");
            return;
        }
        assert!(publish(&mut store, &mut rows_store, &checkpoint, &mut next, &[row]).is_err());
        assert_eq!(next.chunks.len(), 1, "chunk was written before failed manifest publication");
        let restored = load(&mut store).unwrap().unwrap();
        assert_eq!((restored.after, restored.checked, restored.chunks.len()), (0, 0, 0));
    }

    #[test]
    fn immutable_chunk_is_published_before_checkpoint() {
        let mut store = lightcraft_catalog::MemStore::new();
        let mut chunks = lightcraft_catalog::MemStore::new();
        let checkpoint = Checkpoint {
            version: VERSION,
            id: "aa".into(),
            last: 2,
            ids: None,
            after: 0,
            complete: false,
            chunks: Vec::new(),
            checked: 0,
            outcomes: BTreeMap::new(),
        };
        save(&mut store, &checkpoint).unwrap();
        let mut next = checkpoint.clone();
        next.after = 1;
        let row = Row {
            fact: Fact {
                id: PhotoId(1),
                path: "/fixture/a.jpg".into(),
                size: 5,
                modified: None,
                expected: None,
                imported: "fixture".into(),
                root: Root { path: "/fixture".into(), mark: None },
            },
            outcome: Outcome::UnverifiedRoot,
            observed: None,
        };
        publish(&mut store, &mut chunks, &checkpoint, &mut next, &[row]).unwrap();
        let saved = load(&mut store).unwrap().unwrap();
        assert_eq!((saved.after, saved.checked), (1, 1));
        assert_eq!(rows(&mut chunks, &saved).unwrap().len(), 1);
        chunks.remove(&saved.chunks[0]).unwrap();
        assert!(rows(&mut chunks, &saved).is_err(), "missing observation cannot be silently dropped");
    }
}
