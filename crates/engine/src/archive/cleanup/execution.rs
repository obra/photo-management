//! Managed-original quarantine: exclusive rename on one filesystem, never delete or copy fallback.
use super::{DIRECTORY, plan};
use crate::{EngineError, Result, Session, ingest};
use lightcraft_catalog::{ManagedCopyIdentity, ManagedCopyPublication};
use rustix::fs::{Dir, Mode, OFlags, RenameFlags, mkdirat, openat, renameat_with};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs::{File, Metadata};
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

const LIMIT: usize = 128;
// This deliberately narrow qualification refuses a catalog whose other reference paths cannot
// all be checked in a bounded explicit preflight. A final symlink can have a different basename.
// Hardlink count alone does not detect aliases through symlinks (including from Local records).
const ALIAS_LIMIT: usize = 4096;
const MAX: u64 = 16 << 20;
fn err(e: impl std::fmt::Display) -> EngineError {
    EngineError::Other(e.to_string())
}
fn id(s: &str) -> Result<&str> {
    if s.is_empty() || s.len() > 128 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(err("invalid cleanup ID"));
    }
    Ok(s)
}
fn flags() -> OFlags {
    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC
}
fn child(dir: &File, name: &OsStr) -> Result<File> {
    openat(dir, name, flags(), Mode::empty()).map(File::from).map_err(err)
}
fn directory(path: &Path) -> Result<File> {
    if !path.is_absolute() {
        return Err(err("absolute canonical path required"));
    }
    let mut fd = rustix::fs::open("/", flags(), Mode::empty()).map(File::from).map_err(err)?;
    for c in path.components() {
        match c {
            Component::RootDir => (),
            Component::Normal(n) => fd = child(&fd, n)?,
            _ => return Err(err("ambiguous path")),
        }
    }
    Ok(fd)
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Identity {
    dev: u64,
    ino: u64,
    born: SystemTime,
}
impl Identity {
    fn of(m: &Metadata) -> Result<Self> {
        let born = m.created().map_err(|_| err("filesystem creation identity unavailable"))?;
        if born == SystemTime::UNIX_EPOCH {
            return Err(err("filesystem creation identity unavailable"));
        }
        Ok(Self { dev: m.dev(), ino: m.ino(), born })
    }
    fn file(f: &File) -> Result<Self> {
        Self::of(&f.metadata().map_err(err)?)
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Fact {
    identity: Identity,
    length: u64,
    modified: SystemTime,
    ctime: (i64, i64),
}
impl Fact {
    fn of(f: &File) -> Result<Self> {
        let m = f.metadata().map_err(err)?;
        if !m.is_file() || m.nlink() != 1 {
            return Err(err("not an unshared regular file"));
        }
        Ok(Self { identity: Identity::of(&m)?, length: m.len(), modified: m.modified().map_err(err)?, ctime: (m.ctime(), m.ctime_nsec()) })
    }
    fn after(&self, b: &Self) -> bool {
        self.identity == b.identity && self.length == b.length && self.modified == b.modified
    }
    fn millis(&self) -> Option<i64> {
        i64::try_from(self.modified.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_millis()).ok()
    }
}
fn publication_identity(i: &Identity) -> ManagedCopyIdentity {
    ManagedCopyIdentity { dev: i.dev, ino: i.ino, born: i.born }
}

/// Obtain a candidate metadata observation from no-follow descriptors under the held
/// native library lock. This is NOT itself a publication proof: the CopyOutput must
/// compare it to the original worker's handle-derived stamp before attaching it.
pub(crate) fn observe_copy_publication(s: &Session, path: &str) -> Result<ManagedCopyPublication> {
    let store = super::locked_store(s)?;
    let root = store.dir();
    let source = Path::new(path);
    if std::fs::canonicalize(root).map_err(err)? != root
        || !source.starts_with(root.join("Originals"))
        || std::fs::canonicalize(source).map_err(err)? != source
    {
        return Err(err("managed Copy publication requires exact canonical Originals path"));
    }
    let lib = directory(root)?;
    let library_id = publication_identity(&Identity::file(&lib)?);
    let lock = s.library.as_ref().and_then(|l| l.lock.as_ref()).ok_or_else(|| err("native lock absent"))?;
    let named_lock = regular(&lib, lightcraft_catalog::lock::LOCK)?.ok_or_else(|| err("named lock absent"))?;
    if !lock.matches_locked_file(&named_lock) {
        return Err(err("named lock no longer refers to held lock inode"));
    }
    let parent_path = source.parent().ok_or_else(|| err("publication source has no parent"))?;
    let parent = directory(parent_path)?;
    let parent_id = publication_identity(&Identity::file(&parent)?);
    let name = source.file_name().and_then(OsStr::to_str).ok_or_else(|| err("invalid publication name"))?;
    let file = regular(&parent, name)?.ok_or_else(|| err("published file absent"))?;
    let fact = Fact::of(&file)?;
    if fact.identity.dev != library_id.dev
        || parent_id.dev != library_id.dev
        || fact.length == 0
        || fact.identity.ino == 0
        || parent_id.ino == 0
        || library_id.ino == 0
        || [fact.identity.born, parent_id.born, library_id.born, fact.modified].iter().any(|t| t.duration_since(SystemTime::UNIX_EPOCH).is_err())
    {
        return Err(err("cross-filesystem, empty or unqualified managed Copy metadata"));
    }
    if publication_identity(&Identity::file(&directory(root)?)?) != library_id
        || publication_identity(&Identity::file(&directory(parent_path)?)?) != parent_id
    {
        return Err(err("publication parent or library changed"));
    }
    Ok(ManagedCopyPublication {
        path: path.to_owned(),
        library: root.to_str().ok_or_else(|| err("non-UTF8 library folder"))?.to_owned(),
        library_id,
        parent_id,
        file_id: publication_identity(&fact.identity),
        length: fact.length,
        modified: fact.modified,
        ctime: fact.ctime,
    })
}

#[derive(Debug, Serialize, Deserialize)]
struct Entry {
    source: PathBuf,
    parent: Identity,
    name: String,
    dest: String,
    fact: Fact,
}
#[derive(Debug, Serialize, Deserialize)]
struct Prepared {
    version: u32,
    id: String,
    library: PathBuf,
    library_id: Identity,
    shelf_id: Identity,
    draft: Value,
    seq: u64,
    entries: Vec<Entry>,
}
#[derive(Debug, Serialize, Deserialize)]
struct Receipt {
    plan: Prepared,
    quarantine_id: Identity,
}

fn regular(dir: &File, name: &str) -> Result<Option<File>> {
    match openat(dir, name, OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC, Mode::empty()) {
        Ok(fd) => {
            let f = File::from(fd);
            if !f.metadata().map_err(err)?.is_file() {
                return Err(err("not a regular file"));
            }
            Ok(Some(f))
        }
        Err(rustix::io::Errno::NOENT) => Ok(None),
        Err(e) => Err(err(e)),
    }
}
fn read(dir: &File, name: &str) -> Result<Value> {
    let f = regular(dir, name)?.ok_or_else(|| err("cleanup record absent"))?;
    let m = f.metadata().map_err(err)?;
    if m.nlink() != 1 || m.len() > MAX {
        return Err(err("unsafe or oversized record"));
    }
    let mut bytes = Vec::new();
    f.take(MAX + 1).read_to_end(&mut bytes).map_err(err)?;
    if bytes.len() as u64 > MAX {
        return Err(err("oversized record"));
    }
    serde_json::from_slice(&bytes).map_err(err)
}
fn publish(dir: &File, name: &str, value: &impl Serialize) -> Result<()> {
    let bytes = serde_json::to_vec(value).map_err(err)?;
    if bytes.len() as u64 > MAX {
        return Err(err("oversized record"));
    }
    let mut f = openat(dir, name, OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::RUSR | Mode::WUSR)
        .map(File::from)
        .map_err(err)?;
    f.write_all(&bytes).map_err(err)?;
    f.sync_all().map_err(err)?;
    dir.sync_all().map_err(err)
}
struct Opened {
    path: PathBuf,
    lib: File,
    shelf: File,
}
impl Opened {
    fn new(s: &Session) -> Result<Self> {
        let store = super::locked_store(s)?;
        let path = store.dir().to_path_buf();
        if std::fs::canonicalize(&path).map_err(err)? != path {
            return Err(err("canonical library folder required"));
        }
        let lib = directory(&path)?;
        let shelf = child(&lib, OsStr::new(DIRECTORY))?;
        let at = Self { path, lib, shelf };
        at.check(s)?;
        Ok(at)
    }
    fn check(&self, s: &Session) -> Result<()> {
        let store = super::locked_store(s)?;
        if store.dir() != self.path
            || Identity::file(&directory(&self.path)?)? != Identity::file(&self.lib)?
            || Identity::file(&child(&self.lib, OsStr::new(DIRECTORY))?)? != Identity::file(&self.shelf)?
        {
            return Err(err("library or cleanup folder replaced"));
        }
        let lock = s.library.as_ref().and_then(|l| l.lock.as_ref()).ok_or_else(|| err("native lock absent"))?;
        let named = regular(&self.lib, lightcraft_catalog::lock::LOCK)?.ok_or_else(|| err("named lock absent"))?;
        if !lock.matches_locked_file(&named) {
            return Err(err("named lock no longer refers to held lock inode"));
        }
        Ok(())
    }
    fn validate(&self, p: &Prepared, key: &str) -> Result<()> {
        if !matches!(p.version, 1 | 2)
            || p.id != key
            || p.library != self.path
            || Identity::file(&self.lib)? != p.library_id
            || Identity::file(&self.shelf)? != p.shelf_id
            || p.entries.is_empty()
            || p.entries.len() > LIMIT
        {
            return Err(err("invalid or foreign cleanup record"));
        }
        let files = p.draft["files"].as_array().ok_or_else(|| err("missing immutable draft paths"))?;
        if files.len() != p.entries.len() {
            return Err(err("cleanup record does not match draft"));
        }
        let mut sources = BTreeSet::new();
        for (i, e) in p.entries.iter().enumerate() {
            if !e.source.starts_with(self.path.join("Originals"))
                || e.source.file_name() != Some(OsStr::new(&e.name))
                || e.dest != format!("{i:04}-original")
                || !sources.insert(&e.source)
                || e.source.components().any(|c| matches!(c, Component::ParentDir | Component::CurDir))
                || files[i]["path"].as_str().map(Path::new) != Some(e.source.as_path())
            {
                return Err(err("invalid cleanup path"));
            }
            check_references(&files[i], &e.fact)?;
            if p.version == 2 {
                check_publications(&files[i], &e.source, &p.library, &p.library_id, &e.parent, &e.fact)?;
            }
        }
        Ok(())
    }
    fn load(&self, key: &str) -> Result<Prepared> {
        let p = serde_json::from_value(read(&self.shelf, &format!("{}.prepared.json", id(key)?))?).map_err(err)?;
        self.validate(&p, key)?;
        Ok(p)
    }
    fn receipt(&self, key: &str) -> Result<(Receipt, File)> {
        let r: Receipt = serde_json::from_value(read(&self.shelf, &format!("{}.receipt.json", id(key)?))?).map_err(err)?;
        self.validate(&r.plan, key)?;
        if serde_json::to_value(&r.plan).map_err(err)? != serde_json::to_value(self.load(key)?).map_err(err)? {
            return Err(err("receipt disagrees with prepared plan"));
        }
        let q = self.quarantine(key)?;
        if Identity::file(&q)? != r.quarantine_id {
            return Err(err("quarantine replaced"));
        }
        Ok((r, q))
    }
    fn quarantine(&self, key: &str) -> Result<File> {
        child(&self.shelf, OsStr::new(&format!("{key}.quarantine")))
    }
}
fn ready(s: &mut Session) -> Result<()> {
    if s.interaction.is_some()
        || s.trash_busy.load(std::sync::atomic::Ordering::Relaxed)
        || s.archive_verify.is_some()
        || s.activity.any_of(&["import", "ingest", "move", "sync", "trash", "saveMetadata", "lightroom", "reload", "readMetadata", "findMissing"])
    {
        return Err(err("finish current file work before cleanup"));
    }
    s.persist()?;
    s.flush_log()?;
    if s.unsaved().is_some() {
        return Err(err("save catalog before cleanup"));
    }
    Ok(())
}
fn draft_now(s: &mut Session, old: &Value) -> Result<Value> {
    let ids = serde_json::from_value(old["ids"].clone()).map_err(err)?;
    let imports = ingest::archive_marks(s);
    let draft = serde_json::to_value(plan(&s.catalog, Some(ids), &imports)?).map_err(err)?;
    if &draft != old {
        return Err(err("cleanup preview stale; request a fresh plan"));
    }
    Ok(draft)
}
fn parent(e: &Entry) -> Result<File> {
    let p = directory(e.source.parent().ok_or_else(|| err("no parent"))?)?;
    if Identity::file(&p)? != e.parent {
        return Err(err("original parent replaced"));
    }
    Ok(p)
}
fn source(e: &Entry, exact: bool) -> Result<(File, File)> {
    let p = parent(e)?;
    let f = regular(&p, &e.name)?.ok_or_else(|| err("original absent"))?;
    let now = Fact::of(&f)?;
    if if exact { now != e.fact } else { !now.after(&e.fact) } {
        return Err(err("original identity or facts differ"));
    }
    Ok((p, f))
}
fn siblings(parent: &File, path: &Path, selected: &BTreeSet<PathBuf>) -> Result<()> {
    let stem = path.file_stem().ok_or_else(|| err("no stem"))?.to_string_lossy().to_lowercase();
    let full = path.file_name().ok_or_else(|| err("no name"))?.to_string_lossy().to_lowercase();
    let path_parent = path.parent().ok_or_else(|| err("no parent"))?;
    for (index, item) in Dir::read_from(parent).map_err(err)?.enumerate() {
        if index >= ALIAS_LIMIT + 2 {
            return Err(err("too many directory entries to qualify managed quarantine companions"));
        }
        let item = item.map_err(err)?;
        let name = OsStr::from_bytes(item.file_name().to_bytes());
        if name == "." || name == ".." {
            continue;
        }
        let item = path_parent.join(name);
        if selected.contains(&item) {
            continue;
        }
        let other = item.file_stem().unwrap_or_default().to_string_lossy().to_lowercase();
        if other == stem || other == full {
            return Err(err(format!("unselected companion or sidecar: {}", item.display())));
        }
    }
    Ok(())
}
fn check_references(f: &Value, fact: &Fact) -> Result<()> {
    if !f["omittedReferences"].as_array().is_some_and(Vec::is_empty) || !f["omittedCompanions"].as_array().is_some_and(Vec::is_empty) {
        return Err(err("all references and companions must be selected and rejected"));
    }
    let refs = f["references"].as_array().filter(|r| !r.is_empty()).ok_or_else(|| err("missing references"))?;
    let reject = serde_json::to_value(lightcraft_catalog::Flag::Reject).map_err(err)?;
    for r in refs {
        if !r["xmpPending"].is_null() {
            return Err(err("automatic XMP request is pending; resolve the mirror before preparing quarantine"));
        }
        if r["modified"].as_i64().is_none() {
            return Err(err("precise recorded modification time is unavailable; this import is not qualified for managed quarantine"));
        }
        if r["selected"] != true
            || r["flag"] != reject
            || r["size"].as_u64() != Some(fact.length)
            || r["modified"].as_i64() != fact.millis()
            || fact.millis().is_none()
        {
            return Err(err("recorded facts or reject state differ"));
        }
    }
    Ok(())
}

/// Positive, path-bound qualification is separate from ordinary size/mtime facts and
/// from the prepared receipt's own immutable identity. Legacy receipts have no publication;
/// they may be used for recovery only, never for a new move.
fn check_publications(f: &Value, source: &Path, root: &Path, library_id: &Identity, parent_id: &Identity, fact: &Fact) -> Result<()> {
    let references = f["references"].as_array().filter(|r| !r.is_empty()).ok_or_else(|| err("missing references"))?;
    for r in references {
        let proof: ManagedCopyPublication = serde_json::from_value(
            r.get("managedCopy")
                .cloned()
                .ok_or_else(|| err("no path-bound managed Copy publication; this legacy or unqualified import cannot be quarantined"))?,
        )
        .map_err(err)?;
        if Path::new(&proof.path) != source
            || proof.path != source.to_str().ok_or_else(|| err("non-UTF8 source"))?
            || proof.library != root.to_str().ok_or_else(|| err("non-UTF8 library"))?
            || proof.library_id != publication_identity(library_id)
            || proof.parent_id != publication_identity(parent_id)
            || proof.file_id != publication_identity(&fact.identity)
            || proof.length != fact.length
            || proof.modified != fact.modified
            || proof.ctime != fact.ctime
        {
            return Err(err("managed Copy publication no longer identifies this exact path and file"));
        }
    }
    Ok(())
}

fn check_catalog_aliases(catalog: &lightcraft_catalog::Catalog, selected: &BTreeSet<PathBuf>) -> Result<()> {
    let mut others = BTreeSet::new();
    for p in catalog.photos() {
        let lightcraft_catalog::Source::File { path } = &p.source else { continue };
        let path = Path::new(path);
        if !selected.contains(path) {
            others.insert(path);
            if others.len() > ALIAS_LIMIT {
                return Err(err(
                    "too many other catalog paths to qualify aliases; managed quarantine is limited to smaller fully inspectable catalogs",
                ));
            }
        }
    }
    let mut identities = BTreeSet::new();
    for path in selected {
        let m = std::fs::symlink_metadata(path).map_err(err)?;
        if !m.is_file() || m.nlink() != 1 {
            return Err(err("selected original is no longer an unshared regular file"));
        }
        identities.insert((m.dev(), m.ino()));
    }
    for path in others {
        // Refuse unknown/unavailable other references instead of assuming they are unrelated.
        let resolved = std::fs::canonicalize(path).map_err(|e| err(format!("cannot resolve other catalog source {}: {e}", path.display())))?;
        if selected.contains(&resolved) {
            return Err(err(format!("another catalog source aliases a selected original: {}", path.display())));
        }
        let other = std::fs::metadata(&resolved).map_err(err)?;
        if !other.is_file() {
            return Err(err("another catalog source is not a regular file"));
        }
        // The OS can report distinct spellings for the same identity on case-insensitive and
        // Unicode-normalizing volumes. Compare identities, not spelling alone.
        if identities.contains(&(other.dev(), other.ino())) {
            return Err(err(format!("another catalog source shares a selected file identity: {}", path.display())));
        }
    }
    Ok(())
}

pub(crate) fn prepare(s: &mut Session, key: &str) -> Result<Value> {
    let at = Opened::new(s)?;
    ready(s)?;
    at.check(s)?;
    let journal = s.library.as_ref().ok_or_else(|| err("native library closed during cleanup preparation"))?.journal();
    if !journal.managed_copy_format_ready() {
        return Err(err("save the current catalog format before preparing managed quarantine"));
    }
    let seq = journal.seq();
    let preview = read(&at.shelf, &format!("{}.json", id(key)?))?;
    if preview["plan"] != key || preview["catalogSequence"].as_u64() != Some(seq) {
        return Err(err("catalog preview stale"));
    }
    let draft = draft_now(s, &preview["draft"])?;
    let files = draft["files"].as_array().filter(|f| !f.is_empty() && f.len() <= LIMIT).ok_or_else(|| err("prepare 1–128 distinct managed paths"))?;
    if !draft["nonFile"].as_array().is_some_and(Vec::is_empty) {
        return Err(err("non-file selection"));
    }
    let selected: BTreeSet<PathBuf> =
        files.iter().map(|f| f["path"].as_str().map(PathBuf::from).ok_or_else(|| err("bad path"))).collect::<Result<_>>()?;
    let shelf_id = Identity::file(&at.shelf)?;
    let mut entries = Vec::new();
    let mut seen = BTreeSet::new();
    for (i, f) in files.iter().enumerate() {
        if !f["omittedReferences"].as_array().is_some_and(Vec::is_empty) || !f["omittedCompanions"].as_array().is_some_and(Vec::is_empty) {
            return Err(err("all references and companions must be selected and rejected"));
        }
        let path = PathBuf::from(f["path"].as_str().ok_or_else(|| err("invalid cleanup draft path"))?);
        if !path.starts_with(at.path.join("Originals")) || std::fs::canonicalize(&path).map_err(err)? != path {
            return Err(err("only canonical managed Originals can be quarantined"));
        }
        let name = path.file_name().and_then(OsStr::to_str).ok_or_else(|| err("bad file name"))?.to_owned();
        let parent = directory(path.parent().ok_or_else(|| err("cleanup source has no parent"))?)?;
        let parent_id = Identity::file(&parent)?;
        let fd = regular(&parent, &name)?.ok_or_else(|| err("original absent"))?;
        let fact = Fact::of(&fd)?;
        if fact.length == 0
            || fact.identity.dev != shelf_id.dev
            || parent_id.dev != shelf_id.dev
            || !seen.insert((fact.identity.dev, fact.identity.ino))
        {
            return Err(err("empty, cross-filesystem or aliased original"));
        }
        check_references(f, &fact)?;
        check_publications(f, &path, &at.path, &Identity::file(&at.lib)?, &parent_id, &fact)?;
        siblings(&parent, &path, &selected)?;
        entries.push(Entry { source: path, parent: parent_id, name, dest: format!("{i:04}-original"), fact });
    }
    at.check(s)?;
    check_catalog_aliases(&s.catalog, &selected)?;
    let key = super::token();
    let p = Prepared { version: 2, id: key.clone(), library: at.path.clone(), library_id: Identity::file(&at.lib)?, shelf_id, draft, seq, entries };
    at.validate(&p, &key)?;
    publish(&at.shelf, &format!("{key}.prepared.json"), &p)?;
    Ok(
        json!({"plan":key,"draft":p.draft,"executable":true,"reclaimableBytes":null,"destination":at.path.join(DIRECTORY).join(format!("{key}.quarantine")),"note":"Same-filesystem managed-file quarantine only. Catalog records retain original paths; use the receipt to put files back. No space reclaimed."}),
    )
}

fn status(at: &Opened, p: &Prepared, q: &File) -> Value {
    let files:Vec<_>=p.entries.iter().map(|e|{
        let a=parent(e).and_then(|p|regular(&p,&e.name)).and_then(|f|f.map(|f|Fact::of(&f)).transpose());
        let b=regular(q,&e.dest).and_then(|f|f.map(|f|Fact::of(&f)).transpose());
        let state=match(a,b){(Ok(Some(a)),Ok(None)) if a.after(&e.fact)=>"atOriginal",(Ok(None),Ok(Some(b))) if b.after(&e.fact)=> {
            // A crash between rename and the durable post-move observation preserves the file
            // but leaves no reliable ctime with which to refuse subsequent modification.
            let sealed=read(q,&format!("{}.moved.json",e.dest)).and_then(|v|serde_json::from_value::<Fact>(v).map_err(err));
            if sealed.is_ok_and(|a|a==b){"quarantined"}else{"needsReview"}
        },_=>"needsReview"};
        json!({"source":e.source,"quarantine":at.path.join(DIRECTORY).join(format!("{}.quarantine",p.id)).join(&e.dest),"status":state,"bytes":e.fact.length})
    }).collect();
    json!({"receipt":p.id,"files":files,"note":"Locations observed by inode and metadata, not cryptographic verification. Catalog paths unchanged. No bytes reclaimed."})
}
fn result_after(s: &Session, at: &Opened, r: &Receipt, q: &File, failure: Option<String>) -> Value {
    let validated = at.check(s).and_then(|()| {
        if Identity::file(&at.quarantine(&r.plan.id)?)? != r.quarantine_id {
            return Err(err("quarantine no longer at its recorded path"));
        }
        Ok(())
    });
    if let Err(e) = validated {
        return json!({"receipt":r.plan.id,"error":e.to_string(),"earlierError":failure,"note":"The library or quarantine location changed. Restore the original library folder; no guessed recovery was attempted."});
    }
    let mut report = status(at, &r.plan, q);
    report["error"] = json!(failure);
    report
}
pub(crate) fn execute(s: &mut Session, key: &str) -> Result<Value> {
    let at = Opened::new(s)?;
    ready(s)?;
    at.check(s)?;
    let p = at.load(key)?;
    let journal = s.library.as_ref().ok_or_else(|| err("native library closed before cleanup execution"))?.journal();
    if p.version != 2 || !journal.managed_copy_format_ready() {
        return Err(err("legacy prepared plans cannot execute; request a fresh managed Copy preview"));
    }
    if p.seq != journal.seq() {
        return Err(err("prepared plan stale"));
    }
    draft_now(s, &p.draft)?;
    let selected = p.entries.iter().map(|e| e.source.clone()).collect();
    check_catalog_aliases(&s.catalog, &selected)?;
    for e in &p.entries {
        let (parent, _) = source(e, true)?;
        siblings(&parent, &e.source, &selected)?;
    }
    at.check(s)?;
    let name = format!("{key}.quarantine");
    mkdirat(&at.shelf, name.as_str(), Mode::RUSR | Mode::WUSR | Mode::XUSR).map_err(err)?;
    at.shelf.sync_all().map_err(err)?;
    let q = at.quarantine(key)?;
    let r = Receipt { plan: p, quarantine_id: Identity::file(&q)? };
    // Immutable directions and destination identity durable before the first rename.
    publish(&at.shelf, &format!("{key}.receipt.json"), &r)?;
    let mut failure = None;
    for e in &r.plan.entries {
        let moved = (|| -> Result<()> {
            at.check(s)?;
            if Identity::file(&at.quarantine(key)?)? != r.quarantine_id {
                return Err(err("quarantine replaced"));
            }
            let (parent, fd) = source(e, true)?;
            siblings(&parent, &e.source, &selected)?;
            // A pathname replacement after the sibling scan must not claim an unrelated
            // folder was checked. The actual rename remains descriptor relative.
            at.check(s)?;
            let (named_parent, named_file) = source(e, true)?;
            if Identity::file(&named_parent)? != Identity::file(&parent)?
                || Fact::of(&named_file)? != Fact::of(&fd)?
                || Identity::file(&at.quarantine(key)?)? != r.quarantine_id
            {
                return Err(err("original path changed during preflight"));
            }
            renameat_with(&parent, e.name.as_str(), &q, e.dest.as_str(), RenameFlags::NOREPLACE).map_err(err)?;
            let moved = regular(&q, &e.dest)?.ok_or_else(|| err("moved name absent"))?;
            if !Fact::of(&moved)?.after(&e.fact) || !Fact::of(&fd)?.after(&e.fact) {
                return Err(err("identity changed during rename; preserve both paths and inspect receipt"));
            }
            q.sync_all().map_err(err)?;
            parent.sync_all().map_err(err)?;
            publish(&q, &format!("{}.moved.json", e.dest), &Fact::of(&moved)?)?;
            Ok(())
        })();
        if let Err(e) = moved {
            failure = Some(e.to_string());
            break;
        }
    }
    for e in &r.plan.entries {
        if let Some(path) = e.source.to_str() {
            s.media.availability.invalidate(path);
        }
    }
    Ok(result_after(s, &at, &r, &q, failure))
}
pub(crate) fn put_back(s: &mut Session, key: &str) -> Result<Value> {
    let at = Opened::new(s)?;
    ready(s)?;
    at.check(s)?;
    let (r, q) = at.receipt(key)?;
    let report = status(&at, &r.plan, &q);
    if report["files"].as_array().is_none_or(|rows| rows.iter().any(|r| r["status"] == "needsReview")) {
        return Err(err("ambiguous receipt locations; nothing restored"));
    }
    let mut failure = None;
    for e in &r.plan.entries {
        let restored = (|| -> Result<()> {
            at.check(s)?;
            if Identity::file(&at.quarantine(key)?)? != r.quarantine_id {
                return Err(err("quarantine replaced"));
            }
            let target_parent = parent(e)?;
            let Some(f) = regular(&q, &e.dest)? else {
                source(e, false)?;
                return Ok(());
            };
            let sealed: Fact = serde_json::from_value(read(&q, &format!("{}.moved.json", e.dest))?).map_err(err)?;
            let current = Fact::of(&f)?;
            if !current.after(&e.fact) || current != sealed {
                return Err(err("quarantine file changed"));
            }
            at.check(s)?;
            if Identity::file(&parent(e)?)? != Identity::file(&target_parent)? || Identity::file(&at.quarantine(key)?)? != r.quarantine_id {
                return Err(err("restoration location changed during preflight"));
            }
            renameat_with(&q, e.dest.as_str(), &target_parent, e.name.as_str(), RenameFlags::NOREPLACE).map_err(err)?;
            source(e, false)?;
            target_parent.sync_all().map_err(err)?;
            q.sync_all().map_err(err)?;
            Ok(())
        })();
        if let Err(e) = restored {
            failure = Some(e.to_string());
            break;
        }
    }
    for e in &r.plan.entries {
        if let Some(path) = e.source.to_str() {
            s.media.availability.invalidate(path);
        }
    }
    Ok(result_after(s, &at, &r, &q, failure))
}
/// A receipt whose file is still quarantined (or whose location is uncertain)
/// is an explicit veto on automatic XMP. A replacement at the old spelling
/// must not be mistaken for a restored original. This is a read-only bounded
/// check of exact receipt entries under the same pinned native library lock.
/// Historical receipts can conservatively refuse a subsequently replaced file;
/// the pilot does not guess whether it is safe to retire such evidence.
pub(crate) fn guard_xmp_path(s: &Session, lexical: &Path, source_path: &Path) -> Result<()> {
    let Some(lib) = s.library.as_ref().filter(|l| l.on_disk) else { return Ok(()) };
    let Some(canonical) = crate::sidecar::managed_xmp_root(&lib.dir, lexical, source_path)? else { return Ok(()) };
    let store = super::locked_store(s)?;
    let named_lib = directory(&canonical)?;
    let lock = lib.lock.as_ref().ok_or_else(|| err("native lock absent"))?;
    let check_named = || -> Result<()> {
        store.folder().check().map_err(err)?;
        let pinned = named_lib.metadata().map_err(err)?;
        let current = directory(&canonical)?.metadata().map_err(err)?;
        let named = regular(&named_lib, lightcraft_catalog::lock::LOCK)?.ok_or_else(|| err("named lock absent"))?;
        if pinned.dev() != current.dev() || pinned.ino() != current.ino() || !lock.matches_locked_file(&named) {
            return Err(err("library or named lock changed during XMP receipt check"));
        }
        Ok(())
    };
    check_named()?;
    // Anchor even the absence check to the held library directory; a replaced
    // pathname or an unexpected link at the shelf is not permission to write.
    let shelf = match openat(&named_lib, DIRECTORY, flags(), Mode::empty()) {
        Ok(fd) => File::from(fd),
        Err(rustix::io::Errno::NOENT) => {
            check_named()?;
            return Ok(());
        }
        Err(e) => return Err(err(e)),
    };
    let at = Opened { path: canonical, lib: named_lib, shelf };
    at.check(s)?;
    let mut entries = rustix::fs::Dir::read_from(&at.shelf).map_err(err)?;
    let target = std::fs::metadata(source_path).map_err(err)?;
    let (mut names, mut receipts, mut paths, mut bytes) = (0usize, 0usize, 0usize, 0u64);
    while let Some(entry) = entries.read() {
        let entry = entry.map_err(err)?;
        let name = entry.file_name().to_bytes();
        if name == b"." || name == b".." {
            continue;
        }
        names += 1;
        if names > ALIAS_LIMIT {
            return Err(err("automatic XMP cannot qualify an over-budget cleanup shelf"));
        }
        let Some(key) = name.strip_suffix(b".receipt.json") else { continue };
        let key = std::str::from_utf8(key).map_err(err)?;
        id(key)?;
        receipts += 1;
        if receipts > LIMIT {
            return Err(err("automatic XMP cannot qualify more than 128 cleanup receipts"));
        }
        for name in [format!("{key}.receipt.json"), format!("{key}.prepared.json")] {
            let f = regular(&at.shelf, &name)?.ok_or_else(|| err("cleanup receipt evidence absent"))?;
            bytes = bytes.checked_add(f.metadata().map_err(err)?.len()).ok_or_else(|| err("cleanup receipt size overflow"))?;
            if bytes > MAX {
                return Err(err("automatic XMP cannot qualify more than 16 MiB of cleanup receipt evidence"));
            }
        }
        let (r, q) = at.receipt(key)?;
        for e in &r.plan.entries {
            paths += 1;
            if paths > ALIAS_LIMIT {
                return Err(err("automatic XMP cannot qualify more than 4096 receipt paths"));
            }
            let same_spelling = e.source == source_path || e.source.to_string_lossy().eq_ignore_ascii_case(&source_path.to_string_lossy());
            let same_identity = match std::fs::metadata(&e.source) {
                Ok(m) => m.dev() == target.dev() && m.ino() == target.ino(),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
                Err(e) => return Err(err(e)),
            };
            let quarantined = regular(&q, &e.dest)?;
            let quarantine_alias = quarantined
                .as_ref()
                .map(|f| f.metadata().map(|m| m.dev() == target.dev() && m.ino() == target.ino()))
                .transpose()
                .map_err(err)?
                .unwrap_or(false);
            if quarantine_alias || ((same_spelling || same_identity) && (quarantined.is_some() || source(e, false).is_err())) {
                return Err(err(format!("automatic XMP blocked by cleanup receipt {key}; put back the exact original or review the receipt")));
            }
        }
    }
    at.check(s)
}

pub(crate) fn receipts(s: &Session) -> Result<Value> {
    let store = super::locked_store(s)?;
    match std::fs::symlink_metadata(store.dir().join(DIRECTORY)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(json!({"receipts":[]})),
        Err(e) => return Err(err(e)),
        Ok(_) => (),
    }
    let at = Opened::new(s)?;
    let mut rows = Vec::new();
    let mut names = Vec::new();
    for (index, item) in Dir::read_from(&at.shelf).map_err(err)?.enumerate() {
        if index >= ALIAS_LIMIT + 2 {
            return Err(err("cleanup receipt shelf exceeds the 4096-entry pilot budget"));
        }
        let item = item.map_err(err)?;
        let name = OsStr::from_bytes(item.file_name().to_bytes());
        let Some(key) = name.to_str().and_then(|n| n.strip_suffix(".receipt.json")) else {
            continue;
        };
        names.push(key.to_owned());
        if names.len() > LIMIT {
            return Err(err("cleanup receipt listing exceeds the 128-receipt pilot budget"));
        }
    }
    names.sort_unstable();
    let (mut bytes, mut paths) = (0u64, 0usize);
    for key in names {
        // Read only bounded immutable receipt/plan evidence. An invalid record
        // has its own error row instead of silently hiding a recovery path.
        for name in [format!("{key}.receipt.json"), format!("{key}.prepared.json")] {
            if let Ok(Some(f)) = regular(&at.shelf, &name)
                && let Ok(m) = f.metadata()
            {
                bytes = bytes.checked_add(m.len()).ok_or_else(|| err("cleanup receipt size overflow"))?;
                if bytes > MAX {
                    return Err(err("cleanup receipt listing exceeds the 16 MiB evidence budget"));
                }
            }
        }
        match at.receipt(&key) {
            Ok((r, q)) => {
                paths += r.plan.entries.len();
                if paths > ALIAS_LIMIT {
                    return Err(err("cleanup receipt listing exceeds the 4096-path pilot budget"));
                }
                rows.push(status(&at, &r.plan, &q));
            }
            Err(e) => rows.push(json!({"receipt":key,"error":e.to_string()})),
        }
    }
    at.check(s)?;
    Ok(json!({"receipts":rows}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lightcraft_catalog::{Flag, Op, Photo, PhotoId, Source};

    fn fixture() -> (crate::trash::Scratch, Session, PathBuf) {
        fixture_with_pair(false)
    }

    fn fixture_with_pair(paired: bool) -> (crate::trash::Scratch, Session, PathBuf) {
        let tmp = crate::trash::Scratch::claim("archive-cleanup");
        let root = std::fs::canonicalize(&tmp.0).unwrap().join("library");
        let mut s = Session::new().with_fs();
        s.open_library(root.clone(), false).unwrap();
        let path = root.join("Originals").join("a.jpg");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"disposable fixture, not a photo").unwrap();
        let m = std::fs::metadata(&path).unwrap();
        let mut p = Photo::new(PhotoId(1), Source::File { path: path.to_string_lossy().into_owned() }, "a.jpg", "JPEG", 20, 20, "fixture");
        p.flag = Flag::Reject;
        p.file_size = m.len();
        p.modified = i64::try_from(m.modified().unwrap().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_millis()).ok();
        // This test-only fixture directly seeds a publication observation for the
        // descriptor/receipt tests. Production imports must use the CopyOutput's stamp.
        p.managed_copy = Some(Box::new(observe_copy_publication(&s, path.to_str().unwrap()).expect("qualified test fixture")));
        let op = if paired {
            // Descriptor tests author publication observations rather than decode
            // these disposable bytes. Author the *pair* evidence too: both records
            // must have the same recorded camera/time/shape and reciprocal exact
            // destination authority, not merely matching managed filenames.
            let raw_path = path.with_extension("dng");
            std::fs::write(&raw_path, b"synthetic raw").unwrap();
            let mut raw = fixture_photo(&s, 2, &raw_path, "DNG", Flag::Reject);
            assert!(raw.managed_copy.is_some());
            for photo in [&mut p, &mut raw] {
                photo.captured = Some("2026-05-01T10:00:00".into());
                photo.capture_provenance = lightcraft_catalog::CaptureProvenance::RecordedMetadata;
                photo.meta.camera = "Fixture camera".into();
            }
            p.transfer_exposure =
                Some(Box::new(lightcraft_catalog::TransferExposure { path: path.to_string_lossy().into_owned(), peer: Some(raw.id) }));
            raw.transfer_exposure =
                Some(Box::new(lightcraft_catalog::TransferExposure { path: raw_path.to_string_lossy().into_owned(), peer: Some(p.id) }));
            Op::Batch { ops: vec![Op::AddPhoto { photo: Box::new(p) }, Op::AddPhoto { photo: Box::new(raw) }] }
        } else {
            Op::AddPhoto { photo: Box::new(p) }
        };
        s.commit("fixture", op).unwrap();
        s.persist_if_dirty();
        s.flush_log().unwrap();
        (tmp, s, path)
    }
    fn prepared(s: &mut Session) -> String {
        let preview = super::super::preview(s, None).unwrap();
        prepare(s, preview["plan"].as_str().unwrap()).unwrap()["plan"].as_str().unwrap().to_owned()
    }

    fn fixture_photo(s: &Session, id: u64, path: &Path, format: &str, flag: Flag) -> Photo {
        let m = std::fs::metadata(path).unwrap();
        let mut p = Photo::new(
            PhotoId(id),
            Source::File { path: path.to_string_lossy().into_owned() },
            path.file_name().unwrap().to_str().unwrap(),
            format,
            20,
            20,
            "fixture",
        );
        if format == "DNG" {
            p.kind = lightcraft_catalog::MediaKind::Raw;
        }
        p.flag = flag;
        p.file_size = m.len();
        p.modified = i64::try_from(m.modified().unwrap().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_millis()).ok();
        // For regular managed fixture paths only; an alias remains unqualified.
        p.managed_copy = observe_copy_publication(s, path.to_str().unwrap()).ok().map(Box::new);
        p
    }

    fn add(s: &mut Session, id: u64, path: &Path, format: &str, flag: Flag) {
        let p = fixture_photo(s, id, path, format, flag);
        s.commit("fixture", Op::AddPhoto { photo: Box::new(p) }).unwrap();
        s.persist_if_dirty();
        s.flush_log().unwrap();
    }

    fn actual_copy_fixture(tag: &str) -> (crate::trash::Scratch, Session, PathBuf) {
        let tmp = crate::trash::Scratch::claim(tag);
        let folder = std::fs::canonicalize(&tmp.0).unwrap();
        let root = folder.join("library");
        let mut s = Session::new().with_fs();
        s.open_library(root.clone(), false).unwrap();
        let source = folder.join("camera.png");
        let im = lightcraft_raster::Rgba8 { width: 16, height: 16, data: vec![[40, 60, 140, 255]; 256] };
        let mut bytes =
            lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(&im), &lightcraft_codecs::EncodeMeta::default()).unwrap();
        bytes.push(1);
        std::fs::write(&source, bytes).unwrap();
        let report = s.execute("library.import", &json!({"paths":[source],"mode":"copy","organize":"flat"})).unwrap();
        let id = PhotoId(report["imported"][0].as_u64().unwrap());
        assert_eq!(id, PhotoId(1));
        let path = PathBuf::from(s.catalog.photo(id).unwrap().library_file().unwrap());
        s.execute("photo.flag", &json!({"ids":[id.0],"flag":"reject"})).unwrap();
        s.persist_if_dirty();
        s.flush_log().unwrap();
        (tmp, s, path)
    }

    #[test]
    fn managed_copy_proof_is_minted_by_publication_and_survives_reopen_with_same_path_copies() {
        let (_tmp, mut s, path) = actual_copy_fixture("archive-proof-copy");
        let proof = s.catalog.photo(PhotoId(1)).unwrap().managed_copy.clone().expect("qualified actual managed Copy");
        let copy = PhotoId(s.execute("photo.virtualCopy", &json!({"ids":[1]})).unwrap()["ids"][0].as_u64().unwrap());
        assert_eq!(s.catalog.photo(copy).unwrap().managed_copy, Some(proof.clone()));
        s.execute("photo.flag", &json!({"ids":[copy.0],"flag":"reject"})).unwrap();
        s.persist_if_dirty();
        s.flush_log().unwrap();
        let root = path.parent().unwrap().parent().unwrap().to_path_buf();
        drop(s);
        let mut s = Session::new().with_fs();
        s.open_library(root, false).unwrap();
        assert_eq!(s.catalog.photo(PhotoId(1)).unwrap().managed_copy, Some(proof));
        let key = prepared(&mut s);
        execute(&mut s, &key).unwrap();
        assert!(!path.exists());
        put_back(&mut s, &key).unwrap();
        assert!(path.exists());
        // The receipt proves recovery, but no automatic fresh Copy publication was minted.
        let preview = super::super::preview(&mut s, None).unwrap();
        assert!(prepare(&mut s, preview["plan"].as_str().unwrap()).is_err());
    }

    #[test]
    fn managed_copy_proof_survives_segmented_snapshot_and_prepares_only_in_fresh_session() {
        let (tmp, mut s, path) = actual_copy_fixture("archive-segmented-publication");
        let camera = tmp.0.join("camera.png");
        let proof = s.catalog.photo(PhotoId(1)).unwrap().managed_copy.clone().expect("actual Copy publication");
        let ops = (2..=2002)
            .map(|id| {
                let photo = Photo::new(PhotoId(id), Source::Demo { scene: 1 }, &format!("fixture-{id}.png"), "PNG", 16, 16, "fixture");
                Op::AddPhoto { photo: Box::new(photo) }
            })
            .collect();
        s.commit("synthetic catalog records", Op::Batch { ops }).unwrap();
        s.compact_library().unwrap();
        let root = path.parent().unwrap().parent().unwrap().to_path_buf();
        let snap: Value = serde_json::from_slice(&std::fs::read(root.join("catalog.snap")).unwrap()).unwrap();
        assert_eq!(snap["version"], serde_json::json!(lightcraft_catalog::journal::VERSION));
        assert_eq!(snap["photos"], 2002);
        assert!(snap["files"].as_array().is_some_and(|files| !files.is_empty()), "a segmented manifest");
        let old = super::super::preview(&mut s, Some(BTreeSet::from([PhotoId(1)]))).unwrap()["plan"].as_str().unwrap().to_owned();
        drop(s);
        let mut s = Session::new().with_fs();
        s.open_library(root, false).unwrap();
        assert_eq!(s.catalog.len(), 2002);
        assert_eq!(s.catalog.photo(PhotoId(1)).unwrap().managed_copy, Some(proof));
        assert!(prepare(&mut s, &old).is_err(), "a preview from the closed session is not a live authorization");
        assert!(path.exists() && camera.exists());
        let fresh = super::super::preview(&mut s, Some(BTreeSet::from([PhotoId(1)]))).unwrap();
        assert!(prepare(&mut s, fresh["plan"].as_str().unwrap()).is_ok(), "fresh, durable path-bound proof can prepare");
        assert!(path.exists() && camera.exists(), "preparation never moves either file");
    }

    #[test]
    fn managed_copy_proof_refuses_different_path_and_same_path_replacement_with_matching_mtime_size() {
        use std::io::{Seek, SeekFrom};
        let (_tmp, mut s, old) = actual_copy_fixture("archive-proof-replace");
        let metadata = std::fs::metadata(&old).unwrap();
        let new = old.with_file_name("new.png");
        std::fs::copy(&old, &new).unwrap();
        let mut replacement = std::fs::OpenOptions::new().write(true).open(&new).unwrap();
        replacement.seek(SeekFrom::End(-1)).unwrap();
        replacement.write_all(&[2]).unwrap();
        replacement.set_modified(metadata.modified().unwrap()).unwrap();
        drop(replacement);
        assert_eq!(std::fs::metadata(&new).unwrap().len(), metadata.len());
        assert_eq!(std::fs::metadata(&new).unwrap().modified().unwrap(), metadata.modified().unwrap());
        s.commit(
            "test path mutation",
            Op::Relink {
                id: PhotoId(1),
                source: Source::File { path: new.to_string_lossy().into_owned() },
                file_name: "new.png".into(),
                format: None,
                kind: None,
            },
        )
        .unwrap();
        s.persist_if_dirty();
        s.flush_log().unwrap();
        let preview = super::super::preview(&mut s, None).unwrap();
        assert!(prepare(&mut s, preview["plan"].as_str().unwrap()).is_err());
        s.execute("edit.undo", &json!({})).unwrap();
        s.persist_if_dirty();
        s.flush_log().unwrap();
        let backup = old.with_file_name("retained-original.png");
        std::fs::rename(&old, &backup).unwrap();
        std::fs::rename(&new, &old).unwrap();
        let preview = super::super::preview(&mut s, None).unwrap();
        assert!(prepare(&mut s, preview["plan"].as_str().unwrap()).is_err());
        assert!(old.exists() && backup.exists());
    }

    #[test]
    fn legacy_general_file_facts_never_qualify_managed_quarantine() {
        let tmp = crate::trash::Scratch::claim("archive-proof-legacy");
        let root = std::fs::canonicalize(&tmp.0).unwrap().join("library");
        let mut s = Session::new().with_fs();
        s.open_library(root.clone(), false).unwrap();
        let path = root.join("Originals").join("legacy.jpg");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"disposable legacy fixture").unwrap();
        let m = std::fs::metadata(&path).unwrap();
        let mut p = Photo::new(PhotoId(1), Source::File { path: path.to_string_lossy().into_owned() }, "legacy.jpg", "JPEG", 20, 20, "fixture");
        p.flag = Flag::Reject;
        p.file_size = m.len();
        p.modified = i64::try_from(m.modified().unwrap().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_millis()).ok();
        s.commit("fixture legacy facts", Op::AddPhoto { photo: Box::new(p) }).unwrap();
        let modified = s.catalog.photo(PhotoId(1)).unwrap().modified;
        s.commit("general file facts", Op::SetFileFacts { id: PhotoId(1), modified, quick_hash: Some("synthetic-key".into()), content_hash: None })
            .unwrap();
        assert!(s.catalog.photo(PhotoId(1)).unwrap().managed_copy.is_none());
        s.persist_if_dirty();
        s.flush_log().unwrap();
        let preview = super::super::preview(&mut s, None).unwrap();
        assert!(prepare(&mut s, preview["plan"].as_str().unwrap()).is_err());
        assert!(path.exists());
    }

    #[test]
    fn legacy_prepared_plan_cannot_move_but_legacy_sealed_receipt_can_restore_after_reopen() {
        let (_tmp, mut s, path) = fixture();
        let key = prepared(&mut s);
        let at = Opened::new(&s).unwrap();
        let mut p = at.load(&key).unwrap();
        p.version = 1;
        for file in p.draft["files"].as_array_mut().unwrap() {
            for r in file["references"].as_array_mut().unwrap() {
                r.as_object_mut().unwrap().remove("managedCopy");
            }
        }
        // Only this disposable fixture emulates the exact pre-upgrade plan layout.
        std::fs::remove_file(at.path.join(DIRECTORY).join(format!("{key}.prepared.json"))).unwrap();
        publish(&at.shelf, &format!("{key}.prepared.json"), &p).unwrap();
        assert!(execute(&mut s, &key).is_err());
        assert!(path.exists());

        // Simulate a v1 move that had already taken place before upgrade.
        mkdirat(&at.shelf, format!("{key}.quarantine").as_str(), Mode::RUSR | Mode::WUSR | Mode::XUSR).unwrap();
        at.shelf.sync_all().unwrap();
        let q = at.quarantine(&key).unwrap();
        let r = Receipt { plan: p, quarantine_id: Identity::file(&q).unwrap() };
        publish(&at.shelf, &format!("{key}.receipt.json"), &r).unwrap();
        let e = &r.plan.entries[0];
        let (parent, _) = source(e, true).unwrap();
        renameat_with(&parent, e.name.as_str(), &q, e.dest.as_str(), RenameFlags::NOREPLACE).unwrap();
        parent.sync_all().unwrap();
        q.sync_all().unwrap();
        let file = regular(&q, &e.dest).unwrap().unwrap();
        publish(&q, &format!("{}.moved.json", e.dest), &Fact::of(&file).unwrap()).unwrap();
        assert!(!path.exists());
        let library = at.path.clone();
        drop(s);
        drop(q);
        drop(at);
        let mut s = Session::new().with_fs();
        s.open_library(library, false).unwrap();
        assert_eq!(receipts(&s).unwrap()["receipts"][0]["files"][0]["status"], "quarantined");
        assert_eq!(put_back(&mut s, &key).unwrap()["files"][0]["status"], "atOriginal");
        assert!(path.exists());
    }

    #[test]
    fn pending_xmp_blocks_quarantine_and_receipt_fences_automatic_mirror_until_put_back() {
        let (_tmp, mut s, path) = fixture();
        let id = PhotoId(1);
        let intent = s.catalog.queue_xmp(id).unwrap();
        s.apply_system(intent).unwrap();
        s.persist().unwrap();
        s.flush_log().unwrap();
        let preview = super::super::preview(&mut s, None).unwrap();
        assert_eq!(preview["draft"]["files"][0]["references"][0]["xmpPending"], 1);
        assert!(prepare(&mut s, preview["plan"].as_str().unwrap()).is_err());
        assert!(path.is_file());
        let version = s.catalog.xmp_pending(id).unwrap();
        s.apply_system(lightcraft_catalog::Catalog::ack_xmp(id, version)).unwrap();
        s.persist().unwrap();
        s.flush_log().unwrap();
        let key = prepared(&mut s);
        guard_xmp_path(&s, &path, &path).unwrap();
        execute(&mut s, &key).unwrap();
        assert!(!path.exists());
        assert!(guard_xmp_path(&s, &path, &path).is_err());
        // An unrelated replacement at the original spelling must not receive XMP
        // merely because the filename is reachable again.
        std::fs::write(&path, b"different synthetic original").unwrap();
        assert!(guard_xmp_path(&s, &path, &path).is_err());
        std::fs::remove_file(&path).unwrap();
        put_back(&mut s, &key).unwrap();
        assert!(path.is_file());
        guard_xmp_path(&s, &path, &path).unwrap();
    }

    #[test]
    fn automatic_xmp_refuses_hardlink_to_quarantined_original() {
        let (_tmp, mut s, path) = fixture();
        let key = prepared(&mut s);
        let moved = execute(&mut s, &key).unwrap();
        let quarantined = PathBuf::from(moved["files"][0]["quarantine"].as_str().unwrap());
        let hard_alias = path.with_file_name("hard-alias.jpg");
        std::fs::hard_link(&quarantined, &hard_alias).unwrap();
        assert!(guard_xmp_path(&s, &hard_alias, &hard_alias).is_err());
        // Linking changes ctime of the sealed entry, so this deliberately hostile
        // fixture must not then pretend it can be put back as a proven receipt.
    }

    #[test]
    fn plan_refuses_changed_reject_and_unselected_companion() {
        let (_tmp, mut s, path) = fixture_with_pair(true);
        let raw = path.with_extension("dng");
        s.commit("pairs", Op::SetLibrarySettings { settings: lightcraft_catalog::LibrarySettings { pairs: true, ..Default::default() } }).unwrap();
        s.persist_if_dirty();
        s.flush_log().unwrap();
        assert_eq!(s.catalog.companion_of(PhotoId(1)), Some(PhotoId(2)));
        let one = super::super::preview(&mut s, Some(BTreeSet::from([PhotoId(2)]))).unwrap();
        assert!(prepare(&mut s, one["plan"].as_str().unwrap()).is_err());
        let key = prepared(&mut s);
        s.commit("changed decision", Op::SetFlag { id: PhotoId(1), flag: Flag::Pick }).unwrap();
        s.persist_if_dirty();
        s.flush_log().unwrap();
        assert!(execute(&mut s, &key).is_err());
        assert!(path.exists());
        assert!(raw.exists());
    }

    #[test]
    fn unproven_legacy_managed_files_stay_unpaired() {
        let (_tmp, mut s, path) = fixture();
        let raw = path.with_extension("dng");
        std::fs::write(&raw, b"synthetic raw").unwrap();
        add(&mut s, 2, &raw, "DNG", Flag::Reject);
        s.commit("pairs", Op::SetLibrarySettings { settings: lightcraft_catalog::LibrarySettings { pairs: true, ..Default::default() } }).unwrap();
        for id in [PhotoId(1), PhotoId(2)] {
            let photo = s.catalog.photo(id).unwrap();
            assert!(photo.managed_copy.is_some());
            assert!(photo.transfer_exposure.is_none());
        }
        assert_eq!(s.catalog.companion_of(PhotoId(1)), None);
        assert!(s.catalog.companions(PhotoId(2)).is_empty());
    }

    #[test]
    fn managed_xmp_alias_and_escape_do_not_bypass_receipt_guard() {
        let (tmp, s, path) = fixture();
        let alias = tmp.0.join("library-alias");
        let library = path.parent().unwrap().parent().unwrap();
        std::os::unix::fs::symlink(library, &alias).unwrap();
        let lexical = alias.join("Originals/a.jpg");
        assert!(crate::sidecar::managed_xmp_root(&alias, &lexical, &path).is_err());
        assert!(guard_xmp_path(&s, &lexical, &path).is_err());
        let outside = tmp.0.join("outside.jpg");
        std::fs::write(&outside, b"disposable external fixture").unwrap();
        let outside = std::fs::canonicalize(outside).unwrap();
        let escape = path.with_file_name("escape.jpg");
        std::os::unix::fs::symlink(&outside, &escape).unwrap();
        assert!(guard_xmp_path(&s, &escape, &outside).is_err());
        // An ordinary external source is not scanned against this managed shelf.
        assert!(guard_xmp_path(&s, &outside, &outside).is_ok());
    }

    #[test]
    fn differently_named_symlink_alias_is_not_ignored() {
        let (tmp, mut s, path) = fixture();
        let alias = tmp.0.join("completely-different.jpg");
        std::os::unix::fs::symlink(&path, &alias).unwrap();
        add(&mut s, 2, &alias, "JPEG", Flag::Pick);
        let preview = super::super::preview(&mut s, None).unwrap();
        assert!(prepare(&mut s, preview["plan"].as_str().unwrap()).is_err());
        assert!(path.is_file());
        assert!(alias.is_file());
    }

    #[test]
    fn sibling_scan_uses_pinned_parent_not_replacement_path() {
        let tmp = crate::trash::Scratch::claim("pinned-siblings");
        let root = std::fs::canonicalize(&tmp.0).unwrap().join("originals");
        std::fs::create_dir(&root).unwrap();
        let path = root.join("a.jpg");
        std::fs::write(&path, b"fixture").unwrap();
        std::fs::write(root.join("a.xmp"), b"fixture sidecar").unwrap();
        let pinned = directory(&root).unwrap();
        std::fs::rename(&root, tmp.0.join("displaced")).unwrap();
        std::fs::create_dir(&root).unwrap();
        std::fs::write(&path, b"different fixture").unwrap();
        assert!(siblings(&pinned, &path, &BTreeSet::from([path.clone()])).is_err());
        assert!(siblings(&directory(&root).unwrap(), &path, &BTreeSet::from([path.clone()])).is_ok());
    }

    #[test]
    fn existing_quarantine_folder_and_replaced_shelf_never_overwritten() {
        let (_tmp, mut s, path) = fixture();
        let key = prepared(&mut s);
        let at = Opened::new(&s).unwrap();
        let q = at.path.join(DIRECTORY).join(format!("{key}.quarantine"));
        std::fs::create_dir(&q).unwrap();
        let marker = q.join("0000-original");
        std::fs::write(&marker, b"not ours").unwrap();
        assert!(execute(&mut s, &key).is_err());
        assert_eq!(std::fs::read(&marker).unwrap(), b"not ours");
        assert!(path.exists());
        let plan = at.load(&key).unwrap();
        let displaced = at.path.join("displaced-cleanup");
        std::fs::rename(at.path.join(DIRECTORY), &displaced).unwrap();
        std::fs::create_dir(at.path.join(DIRECTORY)).unwrap();
        let replacement = directory(&at.path.join(DIRECTORY)).unwrap();
        publish(&replacement, &format!("{key}.prepared.json"), &plan).unwrap();
        assert!(execute(&mut s, &key).is_err());
        assert!(path.exists());
        assert_eq!(std::fs::read(displaced.join(format!("{key}.quarantine")).join("0000-original")).unwrap(), b"not ours");
    }

    #[test]
    fn replaced_named_lock_refuses_original_move() {
        let (_tmp, mut s, path) = fixture();
        let key = prepared(&mut s);
        let root = s.library.as_ref().unwrap().dir.clone();
        let lock = root.join(lightcraft_catalog::lock::LOCK);
        std::fs::rename(&lock, root.join("displaced-lock")).unwrap();
        std::fs::write(&lock, b"different inode").unwrap();
        assert!(execute(&mut s, &key).is_err());
        assert!(path.exists());
        assert_eq!(std::fs::read(lock).unwrap(), b"different inode");
    }

    #[test]
    fn partial_sealed_receipt_can_put_back_after_reopen() {
        let (_tmp, mut s, path) = fixture();
        let b = path.with_file_name("b.jpg");
        std::fs::write(&b, b"other fixture").unwrap();
        add(&mut s, 2, &b, "JPEG", Flag::Reject);
        let key = prepared(&mut s);
        let at = Opened::new(&s).unwrap();
        let p = at.load(&key).unwrap();
        mkdirat(&at.shelf, format!("{key}.quarantine").as_str(), Mode::RUSR | Mode::WUSR | Mode::XUSR).unwrap();
        at.shelf.sync_all().unwrap();
        let q = at.quarantine(&key).unwrap();
        let r = Receipt { plan: p, quarantine_id: Identity::file(&q).unwrap() };
        publish(&at.shelf, &format!("{key}.receipt.json"), &r).unwrap();
        let e = &r.plan.entries[0];
        let (parent, _) = source(e, true).unwrap();
        renameat_with(&parent, e.name.as_str(), &q, e.dest.as_str(), RenameFlags::NOREPLACE).unwrap();
        parent.sync_all().unwrap();
        q.sync_all().unwrap();
        let fd = regular(&q, &e.dest).unwrap().unwrap();
        publish(&q, &format!("{}.moved.json", e.dest), &Fact::of(&fd).unwrap()).unwrap();
        assert!(!path.exists());
        assert!(b.exists());
        let library = at.path.clone();
        drop(s);
        drop(q);
        drop(at);
        let mut s = Session::new().with_fs();
        s.open_library(library, false).unwrap();
        let r = receipts(&s).unwrap();
        assert_eq!(r["receipts"][0]["files"][0]["status"], "quarantined");
        assert_eq!(r["receipts"][0]["files"][1]["status"], "atOriginal");
        let restored = put_back(&mut s, &key).unwrap();
        assert_eq!(restored["files"][0]["status"], "atOriginal");
        assert_eq!(restored["files"][1]["status"], "atOriginal");
        assert_eq!(std::fs::read(path).unwrap(), b"disposable fixture, not a photo");
        assert_eq!(std::fs::read(b).unwrap(), b"other fixture");
    }
    #[test]
    fn durable_receipt_and_collision_refusal_after_reopen() {
        let (_tmp, mut s, path) = fixture();
        let key = prepared(&mut s);
        assert!(s.execute("archive.cleanup", &json!({"plan":key,"to":"quarantine"})).is_err());
        assert!(path.exists());
        let report = execute(&mut s, &key).unwrap();
        assert_eq!(report["files"][0]["status"], "quarantined", "{report}");
        assert!(!path.exists());
        assert_eq!(s.catalog.photo(PhotoId(1)).unwrap().flag, Flag::Reject);
        let q = PathBuf::from(report["files"][0]["quarantine"].as_str().unwrap());
        assert_eq!(std::fs::read(&q).unwrap(), b"disposable fixture, not a photo");
        let lib = s.library.as_ref().unwrap().dir.clone();
        drop(s);
        let mut s = Session::new().with_fs();
        s.open_library(lib, false).unwrap();
        assert_eq!(receipts(&s).unwrap()["receipts"][0]["files"][0]["status"], "quarantined");
        std::fs::write(&path, b"collision").unwrap();
        assert!(put_back(&mut s, &key).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"collision");
        assert!(q.exists());
        std::fs::remove_file(&path).unwrap();
        let report = put_back(&mut s, &key).unwrap();
        assert_eq!(report["files"][0]["status"], "atOriginal");
        assert_eq!(std::fs::read(&path).unwrap(), b"disposable fixture, not a photo");
        assert!(!q.exists());
        assert!(execute(&mut s, &key).is_err());
    }
    #[test]
    fn sidecar_and_metadata_replacement_refused() {
        let (_tmp, mut s, path) = fixture();
        let sidecar = path.with_extension("xmp");
        std::fs::write(&sidecar, b"fixture sidecar").unwrap();
        let preview = super::super::preview(&mut s, None).unwrap();
        assert!(prepare(&mut s, preview["plan"].as_str().unwrap()).is_err());
        std::fs::remove_file(sidecar).unwrap();
        let key = prepared(&mut s);
        let replacement = path.with_extension("tmp");
        std::fs::write(&replacement, b"replacement fixture").unwrap();
        std::fs::rename(&replacement, &path).unwrap();
        assert!(execute(&mut s, &key).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"replacement fixture");
    }
    #[test]
    fn crash_before_post_move_observation_preserves_recovery_locations() {
        let (_tmp, mut s, path) = fixture();
        let key = prepared(&mut s);
        let at = Opened::new(&s).unwrap();
        let p = at.load(&key).unwrap();
        mkdirat(&at.shelf, format!("{key}.quarantine").as_str(), Mode::RUSR | Mode::WUSR | Mode::XUSR).unwrap();
        at.shelf.sync_all().unwrap();
        let q = at.quarantine(&key).unwrap();
        let r = Receipt { plan: p, quarantine_id: Identity::file(&q).unwrap() };
        publish(&at.shelf, &format!("{key}.receipt.json"), &r).unwrap();
        let e = &r.plan.entries[0];
        let (parent, _) = source(e, true).unwrap();
        renameat_with(&parent, e.name.as_str(), &q, e.dest.as_str(), RenameFlags::NOREPLACE).unwrap();
        assert!(!path.exists());
        let report = receipts(&s).unwrap();
        assert_eq!(report["receipts"][0]["files"][0]["status"], "needsReview");
        assert!(put_back(&mut s, &key).is_err());
        let saved = PathBuf::from(report["receipts"][0]["files"][0]["quarantine"].as_str().unwrap());
        assert_eq!(std::fs::read(saved).unwrap(), b"disposable fixture, not a photo");
    }
}
