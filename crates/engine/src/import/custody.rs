//! Lexical pathname claims for the native Copy/Move publication owner.
//! A name reservation is not evidence that two records have equal bytes or identity.
use lightcraft_catalog::{Catalog, LibraryLock, Op, Source};
use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};

use crate::{Result, Session, cmd::bad};

/// Held by the job and every unfinished Prepared batch. It also keeps the
/// native library lock held until the last worker/receipt goes away.
#[derive(Debug)]
pub(crate) struct ImportPathLease {
    identity: Arc<()>,
    generation: u64,
    _lock: Option<Arc<LibraryLock>>,
}
impl ImportPathLease {
    pub(crate) fn take(s: &mut Session) -> Result<Arc<Self>> {
        s.refuse_while_trashing("library.import")?;
        if s.output_path_busy() {
            return Err(bad("library.import", "Finish the current file output before copying or moving photos."));
        }
        #[cfg(not(target_arch = "wasm32"))]
        if crate::ingest::has_pending(s) {
            return Err(bad("library.import", "Finish the other import before copying or moving photos."));
        }
        let lease = Arc::new(Self {
            identity: s.library_identity.clone(),
            generation: s.library_generation(),
            _lock: s.library.as_ref().and_then(|l| l.lock.clone()),
        });
        s.import_path_lease = Arc::downgrade(&lease);
        Ok(lease)
    }

    pub(crate) fn matches(s: &Session, lease: &Arc<Self>) -> bool {
        lease.generation == s.library_generation()
            && Arc::ptr_eq(&lease.identity, &s.library_identity)
            && s.import_path_lease.upgrade().is_some_and(|live| Arc::ptr_eq(&live, lease))
    }
}

pub(crate) fn busy(lease: &Weak<ImportPathLease>) -> bool {
    lease.strong_count() != 0
}

/// The catalog path namespace is protected even if a member is offline, in
/// Local, in Recently Deleted, or a virtual copy of another member.
pub(crate) fn changes_claims(op: &Op) -> bool {
    match op {
        Op::AddPhoto { .. } | Op::RemovePhoto { .. } | Op::SetFile { .. } | Op::Relink { .. } => true,
        Op::Batch { ops } => ops.iter().any(changes_claims),
        _ => false,
    }
}

/// Lexical absolute path keys, conservative case-folding on all platforms.
/// Do not resolve/check content of individual recorded photo paths. Native
/// symlink/physical alias resolution is a separate qualification boundary.
fn lexical_key(cwd: &Path, p: &Path) -> Option<PathBuf> {
    let p = if p.is_absolute() { p.to_path_buf() } else { cwd.join(p) };
    if !p.is_absolute() {
        return None;
    }
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            _ => out.push(c.as_os_str()),
        }
    }
    Some(PathBuf::from(out.to_string_lossy().to_lowercase()))
}

#[derive(Debug)]
pub(crate) struct DestinationClaims {
    cwd: PathBuf,
    catalog_paths: HashSet<PathBuf>,
    catalog_dirs: HashSet<PathBuf>,
    stems: HashMap<PathBuf, HashSet<String>>,
    /// An attempted path stays reserved for this job, including failed and
    /// already published outputs. Exact-path reservations do not forbid a
    /// proven RAW/JPEG source family's distinct extensions.
    attempted: Mutex<AttemptedPaths>,
}

#[derive(Debug, Default)]
struct AttemptedPaths {
    files: HashSet<PathBuf>,
    dirs: HashSet<PathBuf>,
}

/// A previous-copy candidate's speculative lexical claim. No bytes have been
/// reused or published at this point. Dropping an unretained token releases
/// only the exact file claim this token acquired; directory claims stay.
pub(crate) struct SpeculativeClaim<'a> {
    claims: &'a DestinationClaims,
    key: Option<PathBuf>,
}

impl SpeculativeClaim<'_> {
    /// The candidate passed its existing path checks and is about to be
    /// verified as a possible previous copy. Its claim must now stay.
    pub(crate) fn retain(mut self) {
        self.key = None;
    }
}

impl Drop for SpeculativeClaim<'_> {
    fn drop(&mut self) {
        if let Some(key) = self.key.take() {
            let mut attempted = self.claims.attempted.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            attempted.files.remove(&key);
        }
    }
}

impl DestinationClaims {
    pub(crate) fn new(cwd: PathBuf) -> Self {
        Self { cwd, catalog_paths: Default::default(), catalog_dirs: Default::default(), stems: Default::default(), attempted: Default::default() }
    }

    pub(crate) fn snapshot(&mut self, catalog: &Catalog) {
        for p in catalog.photos() {
            if let Source::File { path } = &p.source
                && let Some(key) = self.key(Path::new(path))
            {
                if let (Some(dir), Some(stem)) = (key.parent(), key.file_stem()) {
                    self.stems.entry(dir.to_path_buf()).or_default().insert(stem.to_string_lossy().into_owned());
                }
                for dir in key.ancestors().skip(1) {
                    self.catalog_dirs.insert(dir.to_path_buf());
                    if let (Some(parent), Some(stem)) = (dir.parent(), dir.file_stem()) {
                        self.stems.entry(parent.to_path_buf()).or_default().insert(stem.to_string_lossy().into_owned());
                    }
                }
                self.catalog_paths.insert(key);
            }
        }
    }

    pub(crate) fn key(&self, path: &Path) -> Option<PathBuf> {
        lexical_key(&self.cwd, path)
    }

    pub(crate) fn catalog_stems(&self, dir: &Path) -> Option<HashSet<String>> {
        Some(self.stems.get(&self.key(dir)?).cloned().unwrap_or_default())
    }

    pub(crate) fn catalog_claims_exact(&self, path: &Path) -> bool {
        self.key(path).is_none_or(|key| self.catalog_paths.contains(&key))
    }

    /// A directory must not be created at a catalogued original's missing
    /// pathname (or underneath it) before candidate names are checked.
    #[cfg(test)]
    pub(crate) fn directory_allowed(&self, dir: &Path) -> bool {
        self.key(dir).is_some_and(|key| {
            let attempted = self.attempted.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            key.ancestors().all(|p| !self.catalog_paths.contains(p) && !attempted.files.contains(p))
        })
    }

    /// Reserve the directory namespace before creating any directories. Two
    /// workers may share a directory, never use another's attempted file as
    /// an ancestor nor put a file where a directory is already reserved.
    pub(crate) fn reserve_directory(&self, dir: &Path) -> bool {
        let Some(key) = self.key(dir) else { return false };
        let mut attempted = self.attempted.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if key.ancestors().any(|p| self.catalog_paths.contains(p) || attempted.files.contains(p)) {
            return false;
        }
        attempted.dirs.extend(key.ancestors().map(Path::to_path_buf));
        true
    }

    /// Also reserve both sidecar names of a catalog photo, conservatively
    /// reserving its whole stem across extensions.
    pub(crate) fn catalog_reserves(&self, path: &Path) -> bool {
        let Some(key) = self.key(path) else { return true };
        if self.catalog_dirs.contains(&key) || key.ancestors().any(|p| self.catalog_paths.contains(p)) {
            return true;
        }
        let (Some(parent), Some(stem)) = (key.parent(), key.file_stem()) else { return true };
        let Some(stems) = self.stems.get(parent) else { return false };
        let stem = stem.to_string_lossy();
        stems.contains(stem.as_ref())
            || key.extension().is_some_and(|e| e == "xmp")
                && Path::new(stem.as_ref()).file_stem().is_some_and(|s| stems.contains(s.to_string_lossy().as_ref()))
    }

    /// Called before each exclusive create or previous-copy reuse.
    pub(crate) fn claim(&self, path: &Path) -> bool {
        self.claim_group(std::iter::once(path))
    }

    /// Reserve an exact previous-copy candidate before its existing path
    /// checks, but do not keep a claim for a candidate that was never used.
    pub(crate) fn speculative_claim(&self, path: &Path) -> Option<SpeculativeClaim<'_>> {
        let key = self.key(path)?;
        if !self.claim(path) {
            return None;
        }
        Some(SpeculativeClaim { claims: self, key: Some(key) })
    }

    /// One all-or-nothing reservation of a primary plus every sidecar. A
    /// racing worker never gets part of another candidate's output family.
    /// Reusing an existing job's exact sidecar would require explicit
    /// same-source proof, so fail closed here instead.
    pub(crate) fn claim_group<'a>(&self, paths: impl IntoIterator<Item = &'a Path>) -> bool {
        let mut keys = HashSet::new();
        for path in paths {
            if self.catalog_reserves(path) {
                return false;
            }
            let Some(key) = self.key(path) else { return false };
            if !keys.insert(key) {
                return false;
            }
        }
        let dirs: HashSet<_> = keys.iter().flat_map(|key| key.ancestors().skip(1).map(Path::to_path_buf)).collect();
        let mut attempted = self.attempted.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if keys.iter().any(|key| dirs.contains(key) || attempted.files.contains(key) || attempted.dirs.contains(key))
            || dirs.iter().any(|dir| attempted.files.contains(dir))
        {
            return false;
        }
        attempted.files.extend(keys);
        attempted.dirs.extend(dirs);
        true
    }

    /// Bound live collision checking to the exact transfer path set at the
    /// owner before any new catalog row or Move completion is constructed.
    pub(crate) fn live_collisions(&self, catalog: &Catalog, targets: &HashSet<PathBuf>) -> HashSet<PathBuf> {
        catalog
            .photos()
            .filter_map(|p| match &p.source {
                Source::File { path } => self.key(Path::new(path)),
                _ => None,
            })
            .filter(|key| targets.contains(key))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lightcraft_catalog::{Photo, PhotoId};

    #[test]
    fn path_claim_groups_are_atomic_and_include_normalized_catalog_names() {
        let cwd = std::env::current_dir().unwrap();
        let base = cwd.join("authored-claim-only");
        let old = base.join("missing.JPG");
        let mut catalog = Catalog::new();
        let photo = Photo::new(PhotoId(1), Source::File { path: old.to_string_lossy().into_owned() }, "missing.JPG", "JPEG", 100, 80, "t");
        catalog.apply(Op::AddPhoto { photo: Box::new(photo) }).unwrap();
        for (id, path, local, deleted, copy_of) in [
            (2, "local.JPG", true, false, None),
            (3, "trash.JPG", false, true, None),
            (4, "virtual.JPG", false, false, Some(PhotoId(1))),
            (5, "album.jpg/child.png", false, false, None),
        ] {
            let name = Path::new(path).file_name().unwrap().to_string_lossy();
            let mut p = Photo::new(PhotoId(id), Source::File { path: base.join(path).to_string_lossy().into_owned() }, &name, "JPEG", 100, 80, "t");
            p.local = local;
            p.deleted = deleted;
            p.copy_of = copy_of;
            catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
        }
        let mut claims = DestinationClaims::new(cwd);
        claims.snapshot(&catalog);
        assert!(claims.catalog_reserves(&base.join("child/../MISSING.jpg")));
        assert!(claims.catalog_reserves(Path::new("authored-claim-only/child/../MISSING.jpg")));
        assert!(claims.catalog_reserves(&base.join("missing.JPG.xmp")));
        assert!(!claims.directory_allowed(&old.join("child")));
        for path in ["local.DNG", "TRASH.JPG", "virtual.JPG.xmp", "album.jpg", "folder/../ALBUM.JPG"] {
            assert!(claims.catalog_reserves(&base.join(path)), "{path}");
            assert!(!claims.claim(&base.join(path)), "{path}");
        }
        assert!(claims.directory_allowed(&base.join("album.jpg")), "a reserved directory can still hold new distinct children");
        assert!(claims.catalog_stems(&base).unwrap().contains("album"), "common family suffix must also avoid a directory's stem");
        let a = base.join("a.JPG");
        let b = base.join("b.DNG");
        let side = base.join("shared.xmp");
        assert!(claims.claim_group([a.as_path(), side.as_path()]));
        assert!(!claims.claim_group([b.as_path(), side.as_path()]));
        assert!(claims.claim(&b), "a refused family must not reserve its otherwise free primary");
        let c = base.join("c.JPG");
        assert!(!claims.claim_group([c.as_path(), base.join("other/../C.jpg").as_path()]));
        assert!(claims.claim(&c), "duplicate normalized candidates must not consume any reservation");
        let d = base.join("d.jpg");
        assert!(claims.claim(&d.join("child.png")));
        assert!(!claims.claim(&d), "an attempted child reserves its parent directory");
        let directory = base.join("reserved-directory");
        assert!(claims.reserve_directory(&directory));
        assert!(!claims.claim(&directory));
        assert!(claims.claim(&directory.join("child.JPG")));
        // Speculative previous-copy probes release only their own unused file
        // claim, never another claimant or a retained/published claim.
        let retry_dir = base.join("watch-retry");
        let retry = retry_dir.join("arrival.png");
        let speculative = claims.speculative_claim(&retry).unwrap();
        assert!(claims.speculative_claim(&retry).is_none());
        assert!(!claims.claim(&retry), "a refused speculative claim cannot release the live owner");
        drop(speculative);
        assert!(!claims.claim(&retry_dir), "directory reservations remain");
        assert!(claims.claim(&retry), "an unused previous-copy claim can retry the same name");
        let used = retry_dir.join("used.png");
        claims.speculative_claim(&used).unwrap().retain();
        assert!(!claims.claim(&used), "a retained claim remains permanent");
        assert!(claims.speculative_claim(&old).is_none(), "retained originals are never speculative claims");
        let leaf = base.join("leaf.jpg");
        assert!(claims.claim(&leaf));
        assert!(!claims.directory_allowed(&leaf.join("child")));
        assert!(!claims.claim(&leaf.join("second.png")));
    }
}
