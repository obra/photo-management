//! Managed-original quarantine: exclusive rename on one filesystem, never delete or copy fallback.
use super::{DIRECTORY, plan};
use crate::{EngineError, Result, Session, ingest};
use rustix::fs::{Mode, OFlags, RenameFlags, mkdirat, openat, renameat_with};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs::{File, Metadata};
use std::io::{Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

const LIMIT: usize = 128;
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
        Ok(())
    }
    fn validate(&self, p: &Prepared, key: &str) -> Result<()> {
        if p.version != 1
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
    if s.trash_busy.load(std::sync::atomic::Ordering::Relaxed)
        || s.archive_verify.is_some()
        || s.activity.any_of(&["import", "ingest", "move", "sync", "trash", "saveMetadata", "lightroom", "reload", "readMetadata", "findMissing"])
    {
        return Err(err("finish current file work before cleanup"));
    }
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
fn siblings(path: &Path, selected: &BTreeSet<PathBuf>) -> Result<()> {
    let stem = path.file_stem().ok_or_else(|| err("no stem"))?.to_string_lossy().to_lowercase();
    let full = path.file_name().ok_or_else(|| err("no name"))?.to_string_lossy().to_lowercase();
    for item in std::fs::read_dir(path.parent().ok_or_else(|| err("no parent"))?).map_err(err)? {
        let item = item.map_err(err)?.path();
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

pub(crate) fn prepare(s: &mut Session, key: &str) -> Result<Value> {
    ready(s)?;
    let at = Opened::new(s)?;
    let preview = read(&at.shelf, &format!("{}.json", id(key)?))?;
    let seq = s.library.as_ref().unwrap().journal().seq();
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
    let names: BTreeSet<_> = selected.iter().filter_map(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase())).collect();
    for p in s.catalog.photos() {
        if let lightcraft_catalog::Source::File { path } = &p.source {
            let path = Path::new(path);
            if !selected.contains(path) && path.file_name().is_some_and(|n| names.contains(&n.to_string_lossy().to_lowercase())) {
                return Err(err("another catalog path may alias the selected original"));
            }
        }
    }
    let shelf_id = Identity::file(&at.shelf)?;
    let mut entries = Vec::new();
    let mut seen = BTreeSet::new();
    for (i, f) in files.iter().enumerate() {
        if !f["omittedReferences"].as_array().is_some_and(Vec::is_empty) || !f["omittedCompanions"].as_array().is_some_and(Vec::is_empty) {
            return Err(err("all references and companions must be selected and rejected"));
        }
        let path = PathBuf::from(f["path"].as_str().unwrap());
        if !path.starts_with(at.path.join("Originals")) || std::fs::canonicalize(&path).map_err(err)? != path {
            return Err(err("only canonical managed Originals can be quarantined"));
        }
        let name = path.file_name().and_then(OsStr::to_str).ok_or_else(|| err("bad file name"))?.to_owned();
        let parent = directory(path.parent().unwrap())?;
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
        siblings(&path, &selected)?;
        entries.push(Entry { source: path, parent: parent_id, name, dest: format!("{i:04}-original"), fact });
    }
    at.check(s)?;
    let key = super::token();
    let p = Prepared { version: 1, id: key.clone(), library: at.path.clone(), library_id: Identity::file(&at.lib)?, shelf_id, draft, seq, entries };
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
    ready(s)?;
    let at = Opened::new(s)?;
    let p = at.load(key)?;
    if p.seq != s.library.as_ref().unwrap().journal().seq() {
        return Err(err("prepared plan stale"));
    }
    draft_now(s, &p.draft)?;
    let selected = p.entries.iter().map(|e| e.source.clone()).collect();
    for e in &p.entries {
        source(e, true)?;
        siblings(&e.source, &selected)?;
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
            siblings(&e.source, &selected)?;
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
    ready(s)?;
    let at = Opened::new(s)?;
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
            let parent = parent(e)?;
            let Some(f) = regular(&q, &e.dest)? else {
                source(e, false)?;
                return Ok(());
            };
            let sealed: Fact = serde_json::from_value(read(&q, &format!("{}.moved.json", e.dest))?).map_err(err)?;
            let current = Fact::of(&f)?;
            if !current.after(&e.fact) || current != sealed {
                return Err(err("quarantine file changed"));
            }
            renameat_with(&q, e.dest.as_str(), &parent, e.name.as_str(), RenameFlags::NOREPLACE).map_err(err)?;
            source(e, false)?;
            parent.sync_all().map_err(err)?;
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
pub(crate) fn receipts(s: &Session) -> Result<Value> {
    let at = Opened::new(s)?;
    let mut rows = Vec::new();
    for item in std::fs::read_dir(at.path.join(DIRECTORY)).map_err(err)? {
        let name = item.map_err(err)?.file_name();
        let Some(key) = name.to_str().and_then(|n| n.strip_suffix(".receipt.json")) else {
            continue;
        };
        rows.push(at.receipt(key).map(|(r, q)| status(&at, &r.plan, &q)).unwrap_or_else(|e| json!({"receipt":key,"error":e.to_string()})));
    }
    at.check(s)?;
    Ok(json!({"receipts":rows}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lightcraft_catalog::{Flag, Op, Photo, PhotoId, Source};

    fn fixture() -> (crate::trash::Scratch, Session, PathBuf) {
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
        s.commit("fixture", Op::AddPhoto { photo: Box::new(p) }).unwrap();
        s.persist_if_dirty();
        s.flush_log().unwrap();
        (tmp, s, path)
    }
    fn prepared(s: &mut Session) -> String {
        let preview = super::super::preview(s, None).unwrap();
        prepare(s, preview["plan"].as_str().unwrap()).unwrap()["plan"].as_str().unwrap().to_owned()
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
