//! Explicit, read-only verification of originals. The separate checkpoint never changes a
//! catalog's trusted baseline. A worker reads one bounded batch, without a session or
//! any write capability. The session publishes only results from the current scope.
//! A failed publication leaves the previous checkpoint valid.
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};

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
const MAX_CHECKPOINT: u64 = 64 << 20;
const MAX_CHUNK: u64 = 16 << 20;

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
    StaleCatalogFact,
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

struct Batch {
    checkpoint: Checkpoint,
    next: Checkpoint,
    rows: Vec<Row>,
}

/// The thread can outlive a cancelled filesystem call. Keep this handle until it
/// actually finishes, even after changing libraries. It cannot publish anything.
pub(crate) struct Worker {
    generation: u64,
    cancel: Arc<AtomicBool>,
    received: mpsc::Receiver<Option<Batch>>,
}

impl Worker {
    pub(crate) fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.cancel();
    }
}

pub(super) fn locked_store(s: &Session) -> Result<FsStore> {
    let lib = s.library.as_ref().filter(|l| l.on_disk).ok_or_else(|| err("a native library must be open"))?;
    let folder =
        lib.lock.as_ref().filter(|l| l.held()).and_then(|l| l.folder()).ok_or_else(|| err("an exclusive native library lock is required"))?;
    folder.check().map_err(err)?;
    Ok(FsStore::in_folder(folder.clone()))
}

fn read_capped(store: &mut dyn Store, name: &str, max: u64) -> Result<Option<Vec<u8>>> {
    if store.len(name).map_err(err)?.is_some_and(|len| len > max) {
        return Err(err(format!("oversized verification record {name}")));
    }
    let bytes = store.read(name).map_err(err)?;
    if bytes.as_ref().is_some_and(|b| b.len() as u64 > max) {
        return Err(err(format!("oversized verification record {name}")));
    }
    Ok(bytes)
}

fn decode_checkpoint(bytes: &[u8]) -> Result<Checkpoint> {
    let checkpoint: Checkpoint = serde_json::from_slice(bytes).map_err(err)?;
    if checkpoint.version != VERSION
        || checkpoint.id.is_empty()
        || !checkpoint.id.bytes().all(|b| b.is_ascii_hexdigit())
        || checkpoint.after > checkpoint.last
    {
        return Err(err("unrecognized archive verification checkpoint"));
    }
    let unique: BTreeSet<_> = checkpoint.chunks.iter().collect();
    if unique.len() != checkpoint.chunks.len() || checkpoint.chunks.iter().any(|name| !chunk_name(&checkpoint.id, name)) {
        return Err(err("invalid verification checkpoint chunk names"));
    }
    Ok(checkpoint)
}

fn load(store: &mut dyn Store) -> Result<Option<Checkpoint>> {
    read_capped(store, MANIFEST, MAX_CHECKPOINT)?.as_deref().map(decode_checkpoint).transpose()
}

fn save(store: &mut dyn Store, checkpoint: &Checkpoint) -> Result<()> {
    let bytes = serde_json::to_vec(checkpoint).map_err(err)?;
    if bytes.len() as u64 > MAX_CHECKPOINT {
        return Err(err("verification checkpoint grew too large; start a smaller explicit scope"));
    }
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
    if s.archive_verify.is_some() {
        return Err(err("finish or cancel and poll the current verification batch first"));
    }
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
        json!({"checkpoint":load(&mut store)?,"running":s.archive_verify.is_some(),"cancelRequested":s.archive_verify.as_ref().is_some_and(|w|w.cancel.load(Ordering::Relaxed)),"algorithm":"catalog SipHash-1-3/128 (fixed key, noncryptographic)","assurance":"accidental corruption detection, not a cryptographic manifest"}),
    )
}

pub fn cancel(s: &Session) -> Value {
    if let Some(worker) = &s.archive_verify {
        worker.cancel();
    }
    json!({"cancelRequested":s.archive_verify.is_some()})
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

fn examine(fact: Fact, mark: &impl Fn(&Path) -> Option<String>, max: u64, cancel: &AtomicBool) -> Option<Row> {
    let row = |outcome, observed| Row { fact: fact.clone(), outcome, observed };
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    if !root_online(&fact, mark) {
        return Some(row(Outcome::UnverifiedRoot, None));
    }
    let mut file = match open(&fact.path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound && root_online(&fact, mark) => return Some(row(Outcome::MissingAtRecordedPath, None)),
        Err(_) => return Some(row(Outcome::Unreadable, None)),
    };
    let Ok(meta) = file.metadata() else {
        return Some(row(Outcome::Unreadable, None));
    };
    if mark(Path::new(&fact.path)).as_ref() != fact.root.mark.as_ref() {
        return Some(row(Outcome::UnverifiedRoot, None));
    }
    if meta.len() != fact.size || fact.modified.is_some_and(|m| Some(m) != modified(&meta)) {
        return Some(row(Outcome::Changed, None));
    }
    if meta.len() > max {
        return Some(row(Outcome::BudgetRefusal, None));
    }
    let mut digest = Hasher128::new();
    let mut buf = vec![0; PIECE];
    let mut remaining = meta.len();
    while remaining > 0 {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let n = remaining.min(PIECE as u64) as usize;
        if file.read_exact(&mut buf[..n]).is_err() {
            return Some(row(Outcome::Unreadable, None));
        }
        digest.update(&buf[..n]);
        remaining -= n as u64;
    }
    if !same_observation(&fact, &meta, &file, mark) {
        return Some(row(Outcome::Changed, None));
    }
    let observed = digest.finish().to_string();
    let outcome = match fact.expected.as_deref().and_then(Hash128::parse) {
        None => Outcome::Unbaselined,
        Some(expected) if expected.to_string() == observed => Outcome::Matched,
        Some(_) if fact.modified.is_some() => Outcome::DigestMismatchSameRecordedTime,
        Some(_) => Outcome::DigestMismatchUnknownTime,
    };
    (!cancel.load(Ordering::Relaxed)).then(|| row(outcome, Some(observed)))
}

/// Each batch is a new immutable file, synced before the atomic manifest refers to it. A crash
/// before manifest publication leaves only an unreferenced chunk, never a skipped observation.
fn publish(store: &mut dyn Store, rows_store: &mut dyn Store, checkpoint: &Checkpoint, next: &mut Checkpoint, rows: &[Row]) -> Result<()> {
    if !rows.is_empty() {
        let name = format!("{}-{}.json", checkpoint.id, token());
        let encoded = serde_json::to_vec(rows).map_err(err)?;
        if encoded.len() as u64 > MAX_CHUNK {
            return Err(err("verification chunk grew too large; reduce batch size"));
        }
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

pub fn pump(s: &mut Session, max_files: usize, max_bytes: u64, wait_ms: u64) -> Result<Value> {
    if s.archive_verify.is_some() {
        return poll(s, wait_ms);
    }
    let mut store = locked_store(s)?;
    let checkpoint = load(&mut store)?.ok_or_else(|| err("start an explicit verification scope first"))?;
    if checkpoint.complete {
        return Ok(json!({"checkpoint":checkpoint,"observations":[]}));
    }
    let scope: Vec<_> =
        s.catalog.photos_after(Some(PhotoId(checkpoint.after))).take_while(|p| p.id.0 <= checkpoint.last).take(max_files).cloned().collect();
    let imports = ingest::archive_marks_for(s, scope.iter().filter_map(|p| p.ingest).collect());
    let mut next = checkpoint.clone();
    let mut facts = Vec::new();
    let mut budget = max_bytes;
    // Limit visited catalog IDs too, even if they aren't eligible original files.
    for p in &scope {
        if checkpoint.ids.as_ref().is_none_or(|ids| ids.contains(&p.id))
            && let Some(fact) = Fact::of(p, &imports)
        {
            if fact.size > budget && !facts.is_empty() {
                break;
            }
            let size = fact.size;
            facts.push((fact, budget));
            budget = budget.saturating_sub(size);
        }
        next.after = p.id.0;
    }
    next.complete = s.catalog.photos_after(Some(PhotoId(next.after))).next().is_none_or(|p| p.id.0 > checkpoint.last);
    if next.complete {
        next.after = checkpoint.last;
    }
    // The original-photo bytes are never read on the session/UI thread. Scope and
    // cursor remain on disk unchanged until the result is consumed on this thread.
    let disk = ingest::archive_disk(s);
    let cancel = Arc::new(AtomicBool::new(false));
    let stop = Arc::clone(&cancel);
    let task = s.activity.start("archiveVerify", "Verifying archive files", crate::activity::Cancel::Flag(Arc::clone(&cancel)));
    let (send, received) = mpsc::channel();
    let generation = s.library_generation();
    std::thread::Builder::new()
        .name("archive-verify".into())
        .spawn(move || {
            let mut rows = Vec::with_capacity(facts.len());
            let count = facts.len() as u64;
            for (fact, budget) in facts {
                task.detail(&fact.path);
                let Some(row) = examine(fact, &|p| disk.mark(p), budget, &stop) else {
                    let _ = send.send(None);
                    return;
                };
                rows.push(row);
                task.progress(rows.len() as u64, count);
            }
            let result = (!stop.load(Ordering::Relaxed)).then_some(Batch { checkpoint, next, rows });
            let _ = send.send(result);
        })
        .map_err(err)?;
    s.archive_verify = Some(Worker { generation, cancel, received });
    poll(s, wait_ms)
}

pub(crate) fn poll(s: &mut Session, wait_ms: u64) -> Result<Value> {
    let Some(worker) = s.archive_verify.as_ref() else {
        return Ok(json!({"running":false}));
    };
    if worker.generation != s.library_generation() {
        worker.cancel();
    }
    // A short caller-selected wait is useful in a headless loop, while the default
    // is a nonblocking poll. A hung drive retains this one worker, never starts more.
    let received = worker.received.recv_timeout(std::time::Duration::from_millis(wait_ms));
    let result = match received {
        Ok(result) => result,
        Err(mpsc::RecvTimeoutError::Timeout) => return Ok(json!({"running":true,"cancelRequested":worker.cancel.load(Ordering::Relaxed)})),
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            s.archive_verify = None;
            return Err(err("verification reader stopped; the checkpoint was not advanced"));
        }
    };
    let worker = s.archive_verify.take().ok_or_else(|| err("verification reader disappeared"))?;
    if worker.cancel.load(Ordering::Relaxed) || worker.generation != s.library_generation() || result.is_none() {
        return Ok(json!({"running":false,"cancelled":true,"checkpointAdvanced":false}));
    }
    let Batch { checkpoint, mut next, mut rows } = result.ok_or_else(|| err("verification reader did not finish"))?;
    let mut store = locked_store(s)?;
    let current = load(&mut store)?.ok_or_else(|| err("verification scope disappeared"))?;
    if current.id != checkpoint.id || current.after != checkpoint.after {
        return Err(err("verification scope changed while reading; checkpoint not advanced"));
    }
    let import_ids = rows.iter().filter_map(|row| s.catalog.photo(row.fact.id).and_then(|p| p.ingest)).collect();
    let imports = ingest::archive_marks_for(s, import_ids);
    for row in &mut rows {
        if s.catalog.photo(row.fact.id).and_then(|p| Fact::of(p, &imports)).as_ref() != Some(&row.fact) {
            row.outcome = Outcome::StaleCatalogFact;
            row.observed = None;
        }
    }
    let mut rows_store = chunks(&mut store, false)?;
    publish(&mut store, &mut rows_store, &checkpoint, &mut next, &rows)?;
    Ok(json!({"running":false,"checkpoint":next,"observations":rows,"algorithm":"catalog SipHash-1-3/128 (fixed key, noncryptographic)"}))
}

fn chunk_name(id: &str, name: &str) -> bool {
    name.strip_prefix(id)
        .and_then(|n| n.strip_prefix('-'))
        .and_then(|n| n.strip_suffix(".json"))
        .is_some_and(|token| token.len() == 16 && token.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn visit_rows(store: &mut dyn Store, checkpoint: &Checkpoint, mut visit: impl FnMut(Row)) -> Result<()> {
    let mut count = 0u64;
    for name in &checkpoint.chunks {
        if !chunk_name(&checkpoint.id, name) {
            return Err(err("invalid verification chunk name"));
        }
        let bytes = read_capped(store, name, MAX_CHUNK)?.ok_or_else(|| err("verification checkpoint chunk missing"))?;
        let rows = serde_json::from_slice::<Vec<Row>>(&bytes).map_err(err)?;
        if rows.len() > 256 {
            return Err(err("oversized verification chunk row count"));
        }
        count = count.saturating_add(rows.len() as u64);
        for row in rows {
            visit(row);
        }
    }
    if count != checkpoint.checked {
        return Err(err("verification checkpoint row count mismatch"));
    }
    Ok(())
}

#[cfg(test)]
fn rows(store: &mut dyn Store, checkpoint: &Checkpoint) -> Result<Vec<Row>> {
    let mut out = Vec::new();
    visit_rows(store, checkpoint, |row| out.push(row))?;
    Ok(out)
}

fn archives(root: &mut FsStore, store: &mut FsStore) -> Result<Vec<(String, Checkpoint)>> {
    let mut out = Vec::new();
    for (name, _) in root.list(DIRECTORY).map_err(err)? {
        if !name.starts_with("checkpoint-") {
            continue;
        }
        let bytes = read_capped(store, &name, MAX_CHECKPOINT)?.ok_or_else(|| err("archived checkpoint disappeared"))?;
        let checkpoint = decode_checkpoint(&bytes)?;
        let prefix = format!("checkpoint-{}-", checkpoint.id);
        if !name
            .strip_prefix(&prefix)
            .and_then(|n| n.strip_suffix(".json"))
            .is_some_and(|t| t.len() == 16 && t.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err(err("invalid archived checkpoint name; not pruning"));
        }
        out.push((name, checkpoint));
    }
    Ok(out)
}

pub fn history(s: &Session) -> Result<Value> {
    let mut root = locked_store(s)?;
    let Some(current) = load(&mut root)? else {
        return Ok(json!({"current":null,"archived":[]}));
    };
    let mut store = chunks(&mut root, false)?;
    let archived = archives(&mut root, &mut store)?;
    let retained: BTreeSet<_> = std::iter::once(&current).chain(archived.iter().map(|(_, c)| c)).flat_map(|c| c.chunks.iter().cloned()).collect();
    let orphan_count = root
        .list(DIRECTORY)
        .map_err(err)?
        .iter()
        .filter(|(name, _)| name.split_once('-').is_some_and(|(id, _)| chunk_name(id, name)) && !retained.contains(name))
        .count();
    let older: Vec<_> = archived.iter().map(|(_, c)| json!({"id":c.id,"complete":c.complete,"checked":c.checked,"outcomes":c.outcomes})).collect();
    Ok(
        json!({"current":current.id,"archived":older,"unreferencedChunkFiles":orphan_count,"note":"Unreferenced files are not automatically removed."}),
    )
}

/// Pruning is restricted to explicitly selected archived runs. Validate every selected
/// chunk first, retire all of their manifests durably, and only then remove chunks no
/// remaining manifest refers to. An interruption leaves surplus chunks, never dangling
/// references. Unknown or unreferenced filenames are never removed by guessing ownership.
fn prune_archives(store: &mut dyn Store, current: &Checkpoint, archived: &[(String, Checkpoint)], ids: &BTreeSet<String>) -> Result<Value> {
    if ids.is_empty() || ids.contains(&current.id) || ids.iter().any(|id| !archived.iter().any(|(_, c)| &c.id == id)) {
        return Err(err("choose existing archived run ids, not the current verification"));
    }
    let kept: BTreeSet<_> = std::iter::once(current)
        .chain(archived.iter().map(|(_, c)| c).filter(|c| !ids.contains(&c.id)))
        .flat_map(|c| c.chunks.iter().cloned())
        .collect();
    let selected: Vec<_> = archived.iter().filter(|(_, c)| ids.contains(&c.id)).collect();
    let mut remove = BTreeSet::new();
    for (_, checkpoint) in &selected {
        visit_rows(store, checkpoint, |_| {})?;
        remove.extend(checkpoint.chunks.iter().filter(|name| !kept.contains(*name)).cloned());
    }
    for (name, _) in &selected {
        store.remove(name).map_err(err)?;
    }
    store.sync().map_err(err)?;
    for name in &remove {
        store.remove(name).map_err(err)?;
    }
    store.sync().map_err(err)?;
    Ok(json!({"retiredManifests":selected.len(),"retiredChunks":remove.len(),"originalFilesTouched":false}))
}

pub fn prune(s: &Session, ids: BTreeSet<String>) -> Result<Value> {
    if s.archive_verify.is_some() {
        return Err(err("finish or cancel and poll the verification worker before pruning"));
    }
    let mut root = locked_store(s)?;
    let current = load(&mut root)?.ok_or_else(|| err("current verification checkpoint is missing; not pruning"))?;
    let mut store = chunks(&mut root, false)?;
    let archived = archives(&mut root, &mut store)?;
    prune_archives(&mut store, &current, &archived, &ids)
}

/// These are historical checksum candidates, not byte equality judgments. Do not report rows
/// whose immutable catalog facts no longer match, or that didn't match their trusted baseline.
pub fn duplicates(s: &mut Session) -> Result<Value> {
    let mut store = locked_store(s)?;
    let imports = ingest::archive_marks(s);
    duplicates_from(&mut store, &s.catalog, &imports)
}

pub(super) fn duplicates_from(
    store: &mut FsStore,
    catalog: &lightcraft_catalog::Catalog,
    imports: &BTreeMap<u32, ingest::ArchiveMarks>,
) -> Result<Value> {
    let checkpoint = load(store)?.ok_or_else(|| err("run archive verification first"))?;
    let mut rows_store = chunks(store, false)?;
    let mut groups = BTreeMap::<String, BTreeMap<String, PhotoId>>::new();
    visit_rows(&mut rows_store, &checkpoint, |row| {
        if row.outcome != Outcome::Matched || catalog.photo(row.fact.id).and_then(|p| Fact::of(p, imports)).as_ref() != Some(&row.fact) {
            return;
        }
        let Some(digest) = row.observed else { return };
        groups.entry(digest).or_default().entry(row.fact.path).or_insert(row.fact.id);
    })?;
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
    let imports = ingest::archive_marks(s);
    let disk = ingest::archive_disk(s);
    pair_from(&mut store, &s.catalog, &imports, ids, max, &|p| disk.mark(p))
}

pub(super) fn pair_from(
    store: &mut FsStore,
    catalog: &lightcraft_catalog::Catalog,
    imports: &BTreeMap<u32, ingest::ArchiveMarks>,
    ids: [PhotoId; 2],
    max: u64,
    mark: &impl Fn(&Path) -> Option<String>,
) -> Result<Value> {
    let checkpoint = load(store)?.ok_or_else(|| err("run archive verification first"))?;
    let mut rows_store = chunks(store, false)?;
    let mut found = BTreeMap::new();
    visit_rows(&mut rows_store, &checkpoint, |r| {
        if ids.contains(&r.fact.id)
            && r.outcome == Outcome::Matched
            && catalog.photo(r.fact.id).and_then(|p| Fact::of(p, imports)).as_ref() == Some(&r.fact)
        {
            found.insert(r.fact.id, r);
        }
    })?;
    let (Some(a), Some(b)) = (found.get(&ids[0]), found.get(&ids[1])) else {
        return Err(err("both photos need current matching verification observations"));
    };
    if a.observed != b.observed {
        return Err(err("the photos are not a checksum candidate pair"));
    }
    let equal = compare(&a.fact, &b.fact, max, mark)?;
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
        let stop = AtomicBool::new(false);
        assert_eq!(examine(fa.clone(), &mark, 100, &stop).unwrap().outcome, Outcome::Matched);
        assert_eq!(examine(fa.clone(), &mark, 1, &stop).unwrap().outcome, Outcome::BudgetRefusal);
        assert_eq!(examine(fa.clone(), &|_| Some("volume:other".into()), 100, &stop).unwrap().outcome, Outcome::UnverifiedRoot);
        assert!(examine(fa.clone(), &|_| panic!("cancelled scan touched a root"), 100, &AtomicBool::new(true)).is_none());
        assert!(compare(&fa, &fb, 100, &mark).unwrap());
        assert!(compare(&fa, &fl, 100, &mark).is_err(), "aliases aren't distinct duplicate files");
        let previous = std::fs::metadata(&b).unwrap().modified().unwrap();
        let replacement = vec![b'x'; original.len()];
        std::fs::write(&b, &replacement).unwrap();
        std::fs::OpenOptions::new().write(true).open(&b).unwrap().set_times(std::fs::FileTimes::new().set_modified(previous)).unwrap();
        assert_eq!(examine(fb.clone(), &mark, 100, &stop).unwrap().outcome, Outcome::DigestMismatchSameRecordedTime);
        assert!(compare(&fa, &fb, 100, &mark).is_err());
        std::fs::remove_file(&a).unwrap();
        assert_eq!(examine(fa, &mark, 100, &stop).unwrap().outcome, Outcome::MissingAtRecordedPath);
    }

    #[test]
    fn switching_library_discards_unpublished_batch_even_when_it_finished() {
        let scratch = crate::trash::Scratch::claim("archive-worker-switch");
        let mut s = Session::new().with_fs();
        let old = scratch.0.join("old");
        s.open_library(&old, false).unwrap();
        start(&s, None).unwrap();
        let checkpoint = load(&mut locked_store(&s).unwrap()).unwrap().unwrap();
        let (send, received) = mpsc::channel();
        let flag = Arc::new(AtomicBool::new(false));
        let generation = s.library_generation();
        s.archive_verify = Some(Worker { generation, cancel: Arc::clone(&flag), received });
        assert_eq!(poll(&mut s, 0).unwrap()["running"], true);
        let batch = Batch { checkpoint: checkpoint.clone(), next: checkpoint, rows: Vec::new() };
        send.send(Some(batch)).unwrap_or_else(|_| panic!("reader disappeared before switch"));
        s.open_library(scratch.0.join("new"), false).unwrap();
        assert!(flag.load(Ordering::Relaxed));
        let end = poll(&mut s, 0).unwrap();
        assert_eq!(end["checkpointAdvanced"], false);
        assert!(load(&mut locked_store(&s).unwrap()).unwrap().is_none());
        assert!(load(&mut FsStore::open(old).unwrap()).unwrap().is_some());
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

    #[test]
    fn prune_only_retires_explicit_archived_manifest_and_its_known_chunks() {
        let mut store = lightcraft_catalog::MemStore::new();
        let checkpoint = |id: &str| Checkpoint {
            version: VERSION,
            id: id.into(),
            last: 1,
            ids: None,
            after: 1,
            complete: true,
            chunks: Vec::new(),
            checked: 0,
            outcomes: BTreeMap::new(),
        };
        let current = checkpoint("bb");
        let mut old = checkpoint("aa");
        let name = "aa-0123456789abcdef.json".to_owned();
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
        old.chunks.push(name.clone());
        old.checked = 1;
        store.set(&name, serde_json::to_vec(&vec![row]).unwrap());
        let manifest = "checkpoint-aa-0123456789abcdef.json".to_string();
        store.set(&manifest, serde_json::to_vec(&old).unwrap());
        store.set("unrelated.txt", b"keep".to_vec());
        let archived = vec![(manifest.clone(), old)];
        assert!(prune_archives(&mut store, &current, &archived, &BTreeSet::from(["bb".into()])).is_err());
        assert!(store.get(&manifest).is_some());
        let original = store.get(&name).unwrap();
        store.remove(&name).unwrap();
        assert!(prune_archives(&mut store, &current, &archived, &BTreeSet::from(["aa".into()])).is_err());
        assert!(store.get(&manifest).is_some(), "a missing chunk can't trigger manifest loss");
        store.set(&name, original);
        let result = prune_archives(&mut store, &current, &archived, &BTreeSet::from(["aa".into()])).unwrap();
        assert_eq!(result["retiredChunks"], 1);
        assert!(store.get(&manifest).is_none());
        assert!(store.get(&name).is_none());
        assert_eq!(store.get("unrelated.txt").unwrap(), b"keep");
    }
}
