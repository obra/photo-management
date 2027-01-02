//! Never write over an original: exports, renders and other files LightCraft writes for the user
//! must not land on a catalogued photo's own file (or its XMP sidecar), whatever the conflict
//! setting or exact path asked for. [`OriginalGuard`] is a snapshot of the library's originals
//! that answers "would writing here replace one?" by file identity (the same file under another
//! spelling, through `..`, a link or a case-insensitive volume counts), not by comparing strings.

#[cfg(unix)]
use std::collections::{BTreeMap, BTreeSet};
use std::collections::{HashMap, HashSet};
#[cfg(unix)]
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
#[cfg(not(any(unix, windows)))]
use std::time::SystemTime;

use crate::product::NAME;
#[cfg(unix)]
use lightcraft_catalog::SourceAdmissionPaths;
use lightcraft_catalog::safe_file::{same_file, same_file_strict};
pub(crate) use lightcraft_catalog::source_path_key;
use lightcraft_catalog::{Catalog, Op, Photo, PhotoId, Source, source_parent as folder_of};

/// The directory entry a screenshot is about to write, pinned at request admission.
///
/// A later write must not replace a path that was absent when the request was admitted (for
/// example a photo imported while the capture was waiting), nor a destination that was replaced by
/// another file in the meantime. [`Session::revalidate_write_target`] checks this immediately
/// before the write, and an absent destination is then published with create-new semantics.
#[derive(Clone, Debug)]
pub struct WriteTarget {
    path: String,
    state: WriteTargetState,
    /// The canonical parent folder at admission, when it existed: a retargeted parent symlink is a
    /// different destination even when the file name is unchanged.
    parent: Option<PathBuf>,
    /// Held through the actual screenshot write (or cancellation/drop).
    _publication: std::sync::Arc<crate::OutputPathLease>,
}

#[derive(Clone, Debug)]
enum WriteTargetState {
    /// The directory entry did not exist at admission.
    Absent,
    /// The directory entry existed; this is its identity (not its contents).
    Existing(FileIdentity),
}

/// Stable identity of a directory entry, from `symlink_metadata` (so replacing a symlink or a
/// hard link is a different entry). Unix uses device + inode; Windows uses the canonical path,
/// length and creation time; other platforms use a canonical/len/mtime fallback.
#[derive(Clone, Debug, PartialEq, Eq)]
struct FileIdentity {
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
    #[cfg(windows)]
    canonical: PathBuf,
    #[cfg(windows)]
    len: u64,
    #[cfg(windows)]
    created: u64,
    #[cfg(not(any(unix, windows)))]
    canonical: PathBuf,
    #[cfg(not(any(unix, windows)))]
    len: u64,
    #[cfg(not(any(unix, windows)))]
    modified: Option<SystemTime>,
}

impl FileIdentity {
    fn of(path: &Path, meta: &std::fs::Metadata) -> Self {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let _ = path;
            Self { dev: meta.dev(), ino: meta.ino() }
        }
        #[cfg(windows)]
        {
            // The volume serial/file index metadata is still unstable; use stable metadata that
            // changes when a different file replaces the entry, and keep the same in-place
            // content edits (which do not change the creation time or length) overwritable.
            use std::os::windows::fs::MetadataExt;
            Self { canonical: std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()), len: meta.len(), created: meta.creation_time() }
        }
        #[cfg(not(any(unix, windows)))]
        {
            Self { canonical: std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()), len: meta.len(), modified: meta.modified().ok() }
        }
    }
}

impl WriteTarget {
    /// The destination path as the request named it.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Was the directory entry absent at admission? Such a destination is published with
    /// create-new semantics, never with the overwriting writer.
    pub fn was_absent(&self) -> bool {
        matches!(&self.state, WriteTargetState::Absent)
    }
}

/// A zero master ID is not evidence of common physical ownership.
pub(crate) fn physical_family(photo: &Photo) -> PhotoId {
    photo.copy_of.filter(|id| id.0 != 0).unwrap_or(photo.id)
}

/// A new destination is conservatively reserved across case variants. This is
/// pathname custody, not a claim that two differently cased files are identical.
pub(crate) fn reserved_path_key(path: &Path) -> String {
    source_path_key(path).to_string_lossy().to_lowercase()
}

fn ambiguous_export_source(path: &Path) -> String {
    format!("{}: separate catalog records share this original path. Locate the originals before exporting.", path.display())
}

/// The exact owner scope of an already prepared source. A virtual copy belongs
/// to its physical family only at the same recorded pathname.
#[derive(Debug)]
pub(crate) struct ExportSourceClaim {
    path: PathBuf,
    family: PhotoId,
    active: bool,
    owner: std::sync::Arc<()>,
}

/// The library's originals and their sidecars, looked up by file name.
#[derive(Debug, Default)]
pub struct OriginalGuard {
    /// lower-case file name → (path on disk, what it is: "the original of IMG_1.CR3", …)
    by_name: HashMap<String, Vec<(PathBuf, String)>>,
    /// Source custody within the current catalog, not a cross-library numeric ID union.
    source_owner: Option<std::sync::Arc<()>>,
    source_revision: Option<u64>,
    /// Explicit active publication tokens, not acquired by a normal catalog
    /// guard or queued export preparation. A brief lock attaches them at dispatch.
    publications: std::sync::Mutex<Vec<std::sync::Arc<crate::OutputPathLease>>>,
    source_families: HashMap<PathBuf, PhotoId>,
    source_conflicts: HashSet<PathBuf>,
    /// Every indexed entry, built on the first identity check: a hard link may name an original
    /// differently from the catalogued path.
    others: std::sync::OnceLock<Vec<(PathBuf, String)>>,
    /// The indexed entries that are symlinks, by the lower-case name of the file they resolve to.
    /// Built once per guard from folder listings (no per-file open), so checking an existing
    /// target is a lookup by its own resolved name, not a `read_link` per original (#3533).
    symlinks: std::sync::OnceLock<HashMap<String, Vec<(PathBuf, String)>>>,
}

impl OriginalGuard {
    /// The originals of every photo in `catalog`.
    pub fn new(catalog: &Catalog) -> Self {
        let mut g = Self::default();
        for p in catalog.photos() {
            if let Source::File { path } = &p.source {
                let path = Path::new(path);
                g.add(path, &p.file_name);
                // Recently Deleted and Local still retain a physical pathname
                // claim. An independent family is ambiguous even when not visible
                // in My Photos; a same-family virtual copy is not another owner.
                let key = source_path_key(path);
                let family = physical_family(p);
                if *g.source_families.entry(key.clone()).or_insert(family) != family {
                    g.source_conflicts.insert(key);
                }
            }
        }
        g
    }

    /// Protect `path` (an original named `label`) and its sidecars (`IMG_1.xmp`, `IMG_1.CR3.xmp`).
    pub fn add(&mut self, path: &Path, label: &str) {
        let Some(name) = path.file_name().map(|n| n.to_string_lossy().to_string()) else { return };
        self.others = std::sync::OnceLock::new();
        self.symlinks = std::sync::OnceLock::new();
        let mut put = |file: String, p: PathBuf, what: String| self.by_name.entry(file.to_lowercase()).or_default().push((p, what));
        put(name.clone(), path.to_path_buf(), format!("the original of {label}"));
        // every sidecar name the reader accepts (`.xmp`, `.XMP`, `.Xmp`, a recased photo extension), not only lowercase ones
        let stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        put(format!("{stem}.xmp"), path.with_extension("xmp"), format!("the XMP sidecar of {label}"));
        put(format!("{name}.xmp"), PathBuf::from(format!("{}.xmp", path.to_string_lossy())), format!("the XMP sidecar of {label}"));
        for c in crate::sidecar::sidecar_candidates(&path.to_string_lossy(), crate::sidecar::SidecarNaming::Stem) {
            if let Some(file) = c.file_name().map(|n| n.to_string_lossy().to_string()) {
                put(file, c, format!("the XMP sidecar of {label}"));
            }
        }
    }

    /// Also protect everything `other` protects: an export that waited its turn keeps the originals of
    /// the library it was asked for in, which may not be the one open when it starts (issue #2965).
    pub fn include(&mut self, other: &OriginalGuard) {
        for (name, files) in &other.by_name {
            let mine = self.by_name.entry(name.clone()).or_default();
            for f in files {
                if !mine.contains(f) {
                    mine.push(f.clone());
                }
            }
        }
        // Conflict keys are already proven separately within each snapshot. Do not
        // combine independent libraries' PhotoIds. The current source family map stays current.
        self.source_conflicts.extend(other.source_conflicts.iter().cloned());
        // Copy token references without holding two locks. A queued refresh
        // must not retire an already admitted publication's authority.
        let tokens = other.publications.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
        for token in tokens {
            self.retain_publication(token);
        }
        // as `add`: the indexes built by earlier checks don't know the entries taken from `other`
        self.others = std::sync::OnceLock::new();
        self.symlinks = std::sync::OnceLock::new();
    }

    pub(crate) fn retain_publication(&self, token: std::sync::Arc<crate::OutputPathLease>) {
        let mut tokens = self.publications.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if !tokens.iter().any(|old| std::sync::Arc::ptr_eq(old, &token)) {
            tokens.push(token);
        }
    }

    pub(crate) fn matches_publication_snapshot(&self, session: &crate::Session) -> bool {
        self.source_revision == Some(session.catalog.revision)
            && self.source_owner.as_ref().is_some_and(|owner| std::sync::Arc::ptr_eq(owner, &session.library_identity))
    }

    pub(crate) fn export_source_claim(&self, p: &Photo, owner: std::sync::Arc<()>) -> Result<Option<ExportSourceClaim>, String> {
        let Source::File { path } = &p.source else { return Ok(None) };
        let claim = ExportSourceClaim { path: source_path_key(Path::new(path)), family: physical_family(p), active: p.in_library(), owner };
        self.check_export_source(&claim)?;
        Ok(Some(claim))
    }

    pub(crate) fn check_export_source(&self, claim: &ExportSourceClaim) -> Result<(), String> {
        if self.source_conflicts.contains(&claim.path) {
            return Err(ambiguous_export_source(&claim.path));
        }
        // When a queued export starts under the same library owner, its recorded
        // physical family must still claim the path. A different library's numeric
        // PhotoIds cannot validate or disqualify the old snapshot's owner.
        if claim.active
            && self.source_owner.as_ref().is_some_and(|owner| std::sync::Arc::ptr_eq(owner, &claim.owner))
            && self.source_families.get(&claim.path) != Some(&claim.family)
        {
            return Err(format!("{}: the catalog's original path changed. Prepare the export again.", claim.path.display()));
        }
        Ok(())
    }

    /// `Err` (a message for the user) when writing `target` would replace a protected file, or
    /// create a protected sidecar that isn't there yet.
    pub fn check(&self, target: &Path) -> Result<(), String> {
        self.check_target(target, false)
    }

    /// [`Self::check`] plus hard links: a screenshot target must not replace an original reached
    /// through a link with a different name. The per-entry identity scan is limited to this
    /// long-lived, user-visible destination check, not every ordinary export overwrite.
    pub fn check_identity(&self, target: &Path) -> Result<(), String> {
        self.check_target(target, true)
    }

    fn check_target(&self, target: &Path, hard_links: bool) -> Result<(), String> {
        if std::fs::symlink_metadata(target).is_err() {
            return self.check_new(target); // nothing there to replace
        }
        let mut names: Vec<String> = target.file_name().map(|n| n.to_string_lossy().to_lowercase()).into_iter().collect();
        if let Some(n) = std::fs::canonicalize(target).ok().and_then(|c| c.file_name().map(|n| n.to_string_lossy().to_lowercase())) {
            names.push(n);
        }
        // The identity check refuses a target whose file identity cannot be read, so an unreadable
        // hard link to an original is not taken for an ordinary file.
        let refuse_if_same = |p: &Path, what: &str| -> Result<(), String> {
            let same = if hard_links {
                same_file_strict(p, target).map_err(|e| {
                    format!(
                        "{}: {NAME} cannot tell whether this is {what} in the library ({e}) and never writes over an original (choose another folder or file name)",
                        target.display()
                    )
                })?
            } else {
                same_file(p, target)
            };
            if same {
                return Err(format!(
                    "{} is {what} in the library: {NAME} never writes over an original (choose another folder or file name)",
                    target.display()
                ));
            }
            Ok(())
        };
        for n in &names {
            for (p, what) in self.by_name.get(n).into_iter().flatten() {
                refuse_if_same(p, what)?;
            }
        }
        if hard_links {
            // A hard link shares no name with its original, so the identity check compares the
            // target with every indexed entry (screenshots only, not every export overwrite). The
            // list is built once per guard, not once per target.
            let others = self.others.get_or_init(|| self.by_name.values().flatten().cloned().collect());
            for (p, what) in others {
                refuse_if_same(p, what)?;
            }
            return Ok(());
        }
        // An imported symlink can have a different name from the file it points to, and a write to
        // that file would change what the library reads. Its resolved name equals the target's
        // resolved name, so ordinary exports only look up the target's own names.
        let symlinks = self.symlinks.get_or_init(|| self.resolve_symlinks());
        for n in &names {
            for (p, what) in symlinks.get(n).into_iter().flatten() {
                refuse_if_same(p, what)?;
            }
        }
        Ok(())
    }

    /// The indexed entries that are symlinks, keyed by the lower-case name of the file each one
    /// resolves to. Each folder is listed once; only the entries the listing reports as symlinks
    /// are resolved, so a library of plain files costs one listing per folder. A folder that is
    /// there but can't be listed has each of its entries asked instead.
    fn resolve_symlinks(&self) -> HashMap<String, Vec<(PathBuf, String)>> {
        let mut by_folder: HashMap<&Path, Vec<(String, &PathBuf, &String)>> = HashMap::new();
        for (p, what) in self.by_name.values().flatten() {
            if let Some(name) = p.file_name() {
                by_folder.entry(folder_of(p)).or_default().push((name.to_string_lossy().to_lowercase(), p, what));
            }
        }
        let mut out: HashMap<String, Vec<(PathBuf, String)>> = HashMap::new();
        for (folder, entries) in by_folder {
            let listed = std::fs::read_dir(folder).and_then(|listing| {
                let mut links = std::collections::HashSet::new();
                for e in listing {
                    let e = e?;
                    // an entry whose type can't be read is resolved below, like a link
                    if e.file_type().map_or(true, |t| t.is_symlink()) {
                        links.insert(e.file_name().to_string_lossy().to_lowercase());
                    }
                }
                Ok(links)
            });
            let links = match listed {
                Ok(links) if links.is_empty() => continue,
                Ok(links) => Some(links),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue, // gone: nothing to replace there
                Err(_) => None,
            };
            for (name, p, what) in entries {
                let is_link = match &links {
                    Some(links) => links.contains(&name),
                    None => std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink()),
                };
                if !is_link {
                    continue;
                }
                let Some(resolved) = std::fs::canonicalize(p).ok().and_then(|c| c.file_name().map(|n| n.to_string_lossy().to_lowercase())) else {
                    continue; // a dangling link: no file for a write to replace through it
                };
                out.entry(resolved).or_default().push((p.clone(), what.clone()));
            }
        }
        out
    }

    /// A new file with a sidecar's name in that sidecar's folder would be read back as the
    /// photo's edits. The folders are compared by identity, so `sub/../` or a link counts.
    fn check_new(&self, target: &Path) -> Result<(), String> {
        let Some(name) = target.file_name().map(|n| n.to_string_lossy().to_lowercase()) else { return Ok(()) };
        let key = reserved_path_key(target);
        let mut parents = HashMap::new();
        for (path, what) in self.by_name.get(&name).into_iter().flatten() {
            if reserved_destination(path, target, &key, &mut parents) {
                return Err(format!(
                    "{} is {what} reserved in the library, even when missing (choose another folder or file name)",
                    target.display()
                ));
            }
        }
        Ok(())
    }
}

fn is_xmp(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("xmp"))
}

/// Call only in a matching case-folded filename bucket. First reserve the
/// lexical path even when both directories are missing. Existing parent
/// aliases can also be recognized by the same directory-identity check
/// historically used for absent XMP; no original file is opened. Cache
/// within this one query so virtual copies don't repeat directory checks.
fn reserved_destination(recorded: &Path, target: &Path, key: &str, parents: &mut HashMap<PathBuf, bool>) -> bool {
    reserved_path_key(recorded) == key
        || *parents.entry(folder_of(recorded).to_path_buf()).or_insert_with(|| same_file(folder_of(recorded), folder_of(target)))
}

#[cfg(test)]
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct SourceAdmissionWork {
    pub candidate_visits: u64,
    pub parent_identity_reads: u64,
    pub parent_directory_visits: u64,
    pub queries: u64,
    pub nonempty_scopes: u64,
}

#[cfg(test)]
thread_local! {
    static SOURCE_ADMISSION_WORK: std::cell::Cell<SourceAdmissionWork> = const {
        std::cell::Cell::new(SourceAdmissionWork {
            candidate_visits: 0, parent_identity_reads: 0, parent_directory_visits: 0, queries: 0, nonempty_scopes: 0
        })
    };
}

/// Owner-thread work accounting, not timing or content identity. Every
/// candidate record examined by source admission must be charged here, even
/// if a future index means it needs no full path comparison.
#[cfg(test)]
pub(crate) fn note_source_admission_candidate() {
    SOURCE_ADMISSION_WORK.with(|work| {
        let mut counts = work.get();
        counts.candidate_visits += 1;
        work.set(counts);
    });
}

/// Account physical parent metadata observations separately from candidate
/// records; the existing lenient same_file reads both parents.
#[cfg(test)]
pub(crate) fn note_source_parent_identity_reads(reads: u64) {
    SOURCE_ADMISSION_WORK.with(|work| {
        let mut counts = work.get();
        counts.parent_identity_reads += reads;
        work.set(counts);
    });
}

/// Count directory enumeration as well as metadata, including a cached
/// observation reached by a distinct sparse basename bucket.
#[cfg(test)]
fn note_source_parent_directory_visit() {
    SOURCE_ADMISSION_WORK.with(|work| {
        let mut counts = work.get();
        counts.parent_directory_visits += 1;
        work.set(counts);
    });
}

#[cfg(test)]
fn note_source_admission_query() {
    SOURCE_ADMISSION_WORK.with(|work| {
        let mut counts = work.get();
        counts.queries += 1;
        work.set(counts);
    });
}

/// An actual owner turn, not any new internal cache's chosen scope. Count
/// it only if it made at least one real source admission query.
#[cfg(test)]
pub(crate) struct SourceAdmissionScopeMark(u64);

#[cfg(test)]
impl Drop for SourceAdmissionScopeMark {
    fn drop(&mut self) {
        SOURCE_ADMISSION_WORK.with(|work| {
            let mut counts = work.get();
            if counts.queries > self.0 {
                counts.nonempty_scopes += 1;
                work.set(counts);
            }
        });
    }
}

#[cfg(test)]
pub(crate) fn mark_source_admission_scope() -> SourceAdmissionScopeMark {
    SourceAdmissionScopeMark(SOURCE_ADMISSION_WORK.with(|work| work.get().queries))
}

#[cfg(test)]
pub(crate) fn take_source_admission_work() -> SourceAdmissionWork {
    SOURCE_ADMISSION_WORK.with(|work| work.replace(SourceAdmissionWork::default()))
}

fn source_matches(recorded: &Path, target: &Path, key: &Path, directory_aliases: bool, parents: &mut HashMap<PathBuf, bool>) -> bool {
    #[cfg(test)]
    note_source_admission_candidate();

    source_path_key(recorded) == key
        || (directory_aliases
            && (cfg!(any(windows, target_os = "macos")) || recorded.file_name() == target.file_name())
            && *parents.entry(folder_of(recorded).to_path_buf()).or_insert_with(|| {
                #[cfg(test)]
                {
                    note_source_parent_directory_visit();
                    note_source_parent_identity_reads(2);
                }
                same_file(folder_of(recorded), folder_of(target))
            }))
}

/// A pathname's parent identity uses exactly the lenient Unix same_file
/// semantics. Metadata is about the directory entry, not any photo bytes.
#[cfg(unix)]
type ParentIdentity = (u64, u64);

#[cfg(unix)]
fn source_parent_identity(path: &Path) -> Option<ParentIdentity> {
    use std::os::unix::fs::MetadataExt;
    #[cfg(test)]
    note_source_parent_identity_reads(1);
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.dev(), meta.ino()))
}

/// A transient directory observation table. Never retain it over a real
/// owner yield, catalog mutation or commit. Sparse names touch only their
/// own raw directories; a sufficiently large dense name pays once for the
/// complete table. Sparse identity buckets never enumerate unrelated aliases.
#[cfg(unix)]
type AliasParents = BTreeMap<ParentIdentity, Vec<OsString>>;

#[cfg(unix)]
#[derive(Default)]
struct SourceParentFacts {
    by_path: BTreeMap<OsString, Option<ParentIdentity>>,
    targets: BTreeMap<OsString, Option<ParentIdentity>>,
    dense_aliases: Option<AliasParents>,
    sparse_aliases: BTreeMap<String, AliasParents>,
}

#[cfg(unix)]
impl SourceParentFacts {
    fn observe(&mut self, parent: &OsStr) -> Option<ParentIdentity> {
        #[cfg(test)]
        note_source_parent_directory_visit();
        if let Some(identity) = self.by_path.get(parent) {
            return *identity;
        }
        let identity = source_parent_identity(Path::new(parent));
        self.by_path.insert(parent.to_os_string(), identity);
        identity
    }

    fn collect<'a>(&mut self, parents: impl Iterator<Item = &'a OsString>) -> AliasParents {
        let mut aliases = AliasParents::new();
        for parent in parents {
            if let Some(identity) = self.observe(parent) {
                aliases.entry(identity).or_default().push(parent.clone());
            }
        }
        aliases
    }

    fn prepare(&mut self, paths: &SourceAdmissionPaths, name: &str) {
        let Some(parents) = paths.parents_for_name(name) else { return };
        if parents.len() >= 32 && parents.len().saturating_mul(2) >= paths.parent_count() {
            if self.dense_aliases.is_none() {
                let aliases = self.collect(paths.parents());
                self.dense_aliases = Some(aliases);
            }
        } else if !self.sparse_aliases.contains_key(name) {
            let aliases = self.collect(parents.iter());
            self.sparse_aliases.insert(name.to_owned(), aliases);
        }
    }

    /// Even inside this short scope, detect a changed target that was one
    /// of the recorded raw parent spellings. The next owner scope obtains
    /// every necessary observation anew.
    fn target_identity(
        &mut self,
        paths: &SourceAdmissionPaths,
        name: &str,
        target: &Path,
        directory_aliases: bool,
    ) -> Result<Option<ParentIdentity>, String> {
        if !directory_aliases || paths.parents_for_name(name).is_none() {
            return Ok(None);
        }
        let parent = folder_of(target);
        let identity = source_parent_identity(parent);
        if self.targets.get(parent.as_os_str()).is_some_and(|old| *old != identity)
            || self.by_path.get(parent.as_os_str()).is_some_and(|old| *old != identity)
        {
            return Err(format!("{} changed while checking source custody. Retry after locating the original.", parent.display()));
        }
        if identity.is_some() {
            self.prepare(paths, name);
        }
        if self.by_path.get(parent.as_os_str()).is_some_and(|old| *old != identity) {
            return Err(format!("{} changed while checking source custody. Retry after locating the original.", parent.display()));
        }
        self.targets.entry(parent.as_os_str().to_os_string()).or_insert(identity);
        Ok(identity)
    }

    fn same_parent(&self, parent: &Path, identity: ParentIdentity) -> bool {
        self.by_path.get(parent.as_os_str()).copied().flatten() == Some(identity)
    }

    fn aliases(&self, name: &str, identity: ParentIdentity) -> impl Iterator<Item = &OsString> {
        self.sparse_aliases.get(name).or(self.dense_aliases.as_ref()).and_then(|aliases| aliases.get(&identity)).into_iter().flatten()
    }
}

/// Source path admission performs multiple guard queries in one actual
/// synchronous owner turn. Physical filesystem observations are scoped
/// to that turn only; the final commit uses an independent instance.
#[derive(Default)]
pub(crate) struct SourceAdmissionScope {
    #[cfg(unix)]
    parents: SourceParentFacts,
}

impl SourceAdmissionScope {
    fn check_sources(
        &mut self,
        catalog: &Catalog,
        target: &Path,
        directory_aliases: bool,
        mut check: impl FnMut(&Photo) -> Result<(), String>,
    ) -> Result<(), String> {
        let Some(name) = lightcraft_catalog::file_name_index_key(&target.to_string_lossy()) else { return Ok(()) };
        let key = source_path_key(target);
        #[cfg(unix)]
        if target.is_absolute() {
            return self.check_absolute_sources(catalog, target, &name, &key, directory_aliases, check);
        }
        // Relative targets depend on the current cwd, and platforms other
        // than Unix retain their existing exact per-query identity check.
        let mut parents = HashMap::new();
        for id in catalog.photos_named_any_case(&name) {
            let Some(photo) = catalog.photo(id) else { continue };
            let Source::File { path } = &photo.source else { continue };
            if source_matches(Path::new(path), target, &key, directory_aliases, &mut parents) {
                check(photo)?;
            }
        }
        Ok(())
    }

    #[cfg(unix)]
    fn check_absolute_sources(
        &mut self,
        catalog: &Catalog,
        target: &Path,
        name: &str,
        key: &Path,
        directory_aliases: bool,
        mut check: impl FnMut(&Photo) -> Result<(), String>,
    ) -> Result<(), String> {
        let paths = catalog.source_admission_paths();
        // A known lexical conflict requires no metadata or alias sweep.
        // The same live family/retiring rules are applied to every match.
        let lexical: BTreeSet<PhotoId> = paths.lexical_ids(name, key).iter().copied().collect();
        check_absolute_candidates(catalog, lexical.iter().copied(), |recorded| source_path_key(recorded) == key, &mut check)?;
        let mut relative_parents = HashMap::new();
        for id in paths.relative_ids(name) {
            let Some(photo) = catalog.photo(*id) else { continue };
            let Source::File { path } = &photo.source else { continue };
            // Relative records cannot cache a cwd-derived lexical or
            // physical parent key across queries.
            if source_matches(Path::new(path), target, key, directory_aliases, &mut relative_parents) {
                check(photo)?;
            }
        }
        let Some(identity) = self.parents.target_identity(paths, name, target, directory_aliases)? else { return Ok(()) };
        let mut candidates = BTreeSet::new();
        for parent in self.parents.aliases(name, identity) {
            #[cfg(test)]
            note_source_parent_directory_visit();
            candidates.extend(paths.parent_ids(parent.as_os_str(), name).iter().copied());
        }
        check_absolute_candidates(
            catalog,
            candidates.difference(&lexical).copied(),
            |recorded| {
                (cfg!(target_os = "macos") || recorded.file_name() == target.file_name()) && self.parents.same_parent(folder_of(recorded), identity)
            },
            &mut check,
        )
    }
}

#[cfg(unix)]
fn check_absolute_candidates(
    catalog: &Catalog,
    candidates: impl Iterator<Item = PhotoId>,
    matches: impl Fn(&Path) -> bool,
    check: &mut impl FnMut(&Photo) -> Result<(), String>,
) -> Result<(), String> {
    for id in candidates {
        let Some(photo) = catalog.photo(id) else { continue };
        let Source::File { path } = &photo.source else { continue };
        #[cfg(test)]
        note_source_admission_candidate();
        if matches(Path::new(path)) {
            check(photo)?;
        }
    }
    Ok(())
}

/// Exact and normalized destination claims already accepted in one owner
/// turn. Mirrors the existing same-name parent alias check, without
/// looking at any original's bytes or opening an original.
#[derive(Default)]
pub(crate) struct PlannedDestinations {
    by_name: HashMap<String, Vec<(Option<PhotoId>, PathBuf)>>,
}
impl PlannedDestinations {
    pub(crate) fn claim(&mut self, target: &Path) -> bool {
        self.claim_for(None, target)
    }

    pub(crate) fn claim_family(&mut self, owner: PhotoId, target: &Path) -> bool {
        self.claim_for(Some(owner), target)
    }

    fn claim_for(&mut self, owner: Option<PhotoId>, target: &Path) -> bool {
        let Some(name) = lightcraft_catalog::file_name_index_key(&target.to_string_lossy()) else { return false };
        let paths = self.by_name.entry(name).or_default();
        let key = reserved_path_key(target);
        let mut parents = HashMap::new();
        for (prior, recorded) in paths.iter() {
            if reserved_destination(recorded, target, &key, &mut parents) {
                return owner.is_some() && *prior == owner;
            }
        }
        paths.push((owner, target.to_path_buf()));
        true
    }
}

impl crate::Session {
    /// A guard over this library's originals (see [`OriginalGuard`]).
    pub fn original_guard(&self) -> OriginalGuard {
        let mut guard = OriginalGuard::new(&self.catalog);
        guard.source_owner = Some(self.library_identity.clone());
        guard.source_revision = Some(self.catalog.revision);
        guard
    }

    /// An explicit output boundary. Unlike original_guard(), retains the
    /// mutually exclusive transfer/publication token through the worker's writes.
    pub fn publication_guard(&self) -> Result<OriginalGuard, String> {
        let token = self.begin_output_publication()?;
        let guard = self.original_guard();
        guard.retain_publication(token);
        Ok(guard)
    }

    /// Direct publication renders (print, contact sheet, slideshow and render_export)
    /// don't build the batch OriginalGuard. Use the maintained catalog name index
    /// to check exactly the same physical-family/path ambiguity before creating a job.
    pub(crate) fn check_export_source_id(&self, id: PhotoId) -> Result<(), String> {
        let photo = self.catalog.photo(id).ok_or("no such photo")?;
        let Source::File { path } = &photo.source else { return Ok(()) };
        let Some(name) = lightcraft_catalog::file_name_index_key(path) else { return Ok(()) };
        let key = source_path_key(Path::new(path));
        let mut family = None;
        for id in self.catalog.photos_named_any_case(&name) {
            let Some(p) = self.catalog.photo(id) else { continue };
            if !matches!(&p.source, Source::File { path } if source_path_key(Path::new(path)) == key) {
                continue;
            }
            let owner = physical_family(p);
            if family.replace(owner).is_some_and(|old| old != owner) {
                return Err(ambiguous_export_source(&key));
            }
        }
        Ok(())
    }

    /// A physical file may be moved only when all recorded claims for its
    /// known pathname are part of the same master/virtual-copy family.
    pub(crate) fn check_physical_source_id(&self, id: PhotoId) -> Result<(), String> {
        let photo = self.catalog.photo(id).ok_or("no such photo")?;
        let Source::File { path } = &photo.source else { return Ok(()) };
        self.check_family_path(physical_family(photo), Path::new(path), false, true)
    }

    /// Read-free planning guard used before scheduling a source probe.
    pub(crate) fn check_physical_source_lexical(&self, id: PhotoId) -> Result<(), String> {
        let photo = self.catalog.photo(id).ok_or("no such photo")?;
        let Source::File { path } = &photo.source else { return Ok(()) };
        self.check_family_path(physical_family(photo), Path::new(path), false, false)
    }

    fn physical_owner(&self, id: PhotoId) -> Result<PhotoId, String> {
        self.catalog.photo(id).map(|p| physical_family(p)).ok_or_else(|| "no such photo".to_string())
    }

    /// Relinking or moving a file cannot claim an independent family's
    /// pathname, even if that original is temporarily absent or in Trash.
    pub(crate) fn check_physical_destination(&self, id: PhotoId, target: &Path) -> Result<(), String> {
        self.check_family_path(self.physical_owner(id)?, target, true, true)
    }

    fn check_family_path(&self, owner: PhotoId, target: &Path, destination: bool, directory_aliases: bool) -> Result<(), String> {
        self.check_family_path_releasing(owner, target, destination, directory_aliases, None, None)
    }

    /// Only existing coalescence routes may supply the exact pristine Local
    /// records they will remove in the same transaction, before relinking.
    pub(crate) fn check_physical_destination_releasing(
        &self,
        id: PhotoId,
        target: &Path,
        releasing: &HashSet<PhotoId>,
        lexical_only: bool,
    ) -> Result<(), String> {
        self.check_family_path_releasing(self.physical_owner(id)?, target, true, !lexical_only, Some(releasing), None)
    }

    /// Folder Location already has a worker proof for overlapping old
    /// paths; exact old rows must vacate within the same ordered transaction.
    pub(crate) fn check_relocation_destination(
        &self,
        id: PhotoId,
        target: &Path,
        releasing: &HashSet<PhotoId>,
        vacating: &HashSet<PhotoId>,
        lexical_only: bool,
    ) -> Result<(), String> {
        self.check_family_path_releasing(self.physical_owner(id)?, target, true, !lexical_only, Some(releasing), Some(vacating))
    }

    fn check_family_path_releasing(
        &self,
        owner: PhotoId,
        target: &Path,
        destination: bool,
        directory_aliases: bool,
        releasing: Option<&HashSet<PhotoId>>,
        vacating: Option<&HashSet<PhotoId>>,
    ) -> Result<(), String> {
        let Some(name) = lightcraft_catalog::file_name_index_key(&target.to_string_lossy()) else { return Ok(()) };
        let key = reserved_path_key(target);
        let source_key = source_path_key(target);
        let mut parents = HashMap::new();
        let mut released_owner = None;
        for id in self.catalog.photos_named_any_case(&name) {
            let Some(photo) = self.catalog.photo(id) else { continue };
            if physical_family(photo) == owner {
                continue;
            }
            let Source::File { path } = &photo.source else { continue };
            let recorded = Path::new(path);
            // For current sources on case-sensitive filesystems, distinct
            // letter case alone is not evidence of the same physical file.
            // Destination allocation is deliberately conservative.
            let conflict = if destination {
                if directory_aliases { reserved_destination(recorded, target, &key, &mut parents) } else { reserved_path_key(recorded) == key }
            } else {
                source_matches(recorded, target, &source_key, directory_aliases, &mut parents)
            };
            if conflict {
                let family = physical_family(photo);
                if destination
                    && vacating.is_some_and(|ids| ids.contains(&id))
                    && recorded == target
                    && released_owner.replace(family).is_none_or(|prior| prior == family)
                {
                    continue;
                }
                if destination
                    && releasing.is_some_and(|ids| ids.contains(&id))
                    && photo.local
                    && !photo.deleted
                    && released_owner.replace(family).is_none_or(|prior| prior == family)
                {
                    continue;
                }
                return Err(format!(
                    "{} is claimed by independent photo records. Locate the correct file for each photo before moving or relinking it.",
                    target.display()
                ));
            }
        }
        Ok(())
    }

    /// History may restore catalog pointers and then perform Trash work.
    /// Guard the explicit intended family before either part runs.
    pub(crate) fn check_history_path_custody(&self, op: &Op, trash: bool) -> Result<(), String> {
        let pristine = if trash { HashSet::new() } else { self.history_pristine_local_ids(op) };
        let mut releasing = HashSet::new();
        let mut vacating = HashSet::new();
        let mut pending = vec![op];
        let mut planned = PlannedDestinations::default();
        let mut prospective_owners = HashMap::new();
        while let Some(step) = pending.pop() {
            let (owner, target) = match step {
                Op::Batch { ops } => {
                    pending.extend(ops.iter().rev());
                    continue;
                }
                Op::Relink { id, source: Source::File { path }, .. } => {
                    let owner = self.physical_owner(*id).ok().or_else(|| prospective_owners.get(id).copied()).ok_or("no such photo")?;
                    (owner, Path::new(path))
                }
                Op::AddPhoto { photo } => {
                    let owner = physical_family(photo);
                    prospective_owners.insert(photo.id, owner);
                    let Source::File { path } = &photo.source else { continue };
                    (owner, Path::new(path))
                }
                Op::RemovePhoto { id } => {
                    if trash && self.catalog.photo(*id).is_some() {
                        self.check_physical_source_id(*id)?;
                    } else if pristine.contains(id) {
                        releasing.insert(*id);
                    } else if !trash && self.catalog.photo(*id).is_some_and(|p| !p.local || p.deleted) {
                        // An explicit ordinary history removal vacates its exact
                        // pathname before a later AddPhoto restitution. Edited
                        // Local is not a release exception.
                        vacating.insert(*id);
                    }
                    continue;
                }
                _ => continue,
            };
            self.check_family_path_releasing(owner, target, true, true, Some(&releasing), Some(&vacating))?;
            if let Op::Relink { id, .. } = step
                && self.catalog.photo(*id).is_some_and(|p| matches!(&p.source, Source::File { path } if Path::new(path) != target))
            {
                vacating.insert(*id);
            }
            if !planned.claim_family(owner, target) {
                return Err(
                    "Independent records would claim the same pathname. Locate their correct files before restoring this history step.".into()
                );
            }
        }
        Ok(())
    }

    /// Release authority in history is limited to a presently pristine Local
    /// row explicitly removed earlier in that exact transaction.
    fn history_pristine_local_ids(&self, op: &Op) -> HashSet<PhotoId> {
        let mut local_paths = HashSet::new();
        let mut scan = vec![op];
        while let Some(step) = scan.pop() {
            match step {
                Op::Batch { ops } => scan.extend(ops.iter()),
                Op::RemovePhoto { id } => {
                    if let Some(p) = self.catalog.photo(*id).filter(|p| p.local && !p.deleted)
                        && let Source::File { path } = &p.source
                    {
                        local_paths.insert(path.clone());
                    }
                }
                _ => {}
            }
        }
        if local_paths.is_empty() { HashSet::new() } else { self.catalog.local_records_of(&local_paths).untouched.into_iter().collect() }
    }

    /// Importing a path already claimed by independent records must not
    /// choose one via a last-writer-wins lookup. Use only path/family facts.
    pub(crate) fn check_ambiguous_source_path(&self, target: &Path, lexical_only: bool) -> Result<(), String> {
        self.check_ambiguous_source_path_in_scope(target, lexical_only, &mut SourceAdmissionScope::default())
    }

    pub(crate) fn check_ambiguous_source_path_in_scope(
        &self,
        target: &Path,
        lexical_only: bool,
        scope: &mut SourceAdmissionScope,
    ) -> Result<(), String> {
        #[cfg(test)]
        note_source_admission_query();

        let mut family = None;
        scope.check_sources(&self.catalog, target, !lexical_only, |photo| {
            if family.replace(physical_family(photo)).is_some_and(|old| old != physical_family(photo)) {
                return Err(format!(
                    "{} is claimed by independent photo records. Locate the correct files before importing or re-reading this path.",
                    target.display()
                ));
            }
            Ok(())
        })
    }

    /// An Add-in-place new master cannot claim a retained original under
    /// another spelling. Fresh has only its exact preselected deleted row
    /// to retire; other retained family records remain protected.
    pub(crate) fn check_in_place_new_path(&self, target: &Path, retiring: Option<PhotoId>) -> Result<(), String> {
        self.check_in_place_new_path_in_scope(target, retiring, &mut SourceAdmissionScope::default())
    }

    pub(crate) fn check_in_place_new_path_in_scope(
        &self,
        target: &Path,
        retiring: Option<PhotoId>,
        scope: &mut SourceAdmissionScope,
    ) -> Result<(), String> {
        #[cfg(test)]
        note_source_admission_query();

        scope.check_sources(&self.catalog, target, true, |photo| {
            let Source::File { path } = &photo.source else { return Ok(()) };
            if !(retiring == Some(photo.id) && photo.deleted && Path::new(path) == target) {
                return Err(format!(
                    "{} is already claimed by a retained photo record. Locate its original before adding another.",
                    target.display()
                ));
            }
            Ok(())
        })
    }

    /// A deferred operation that records a physical path but no current
    /// PhotoId must at least refuse an already-known cross-family alias.
    pub(crate) fn check_ambiguous_physical_path(&self, target: &Path) -> Result<(), String> {
        let Some(name) = lightcraft_catalog::file_name_index_key(&target.to_string_lossy()) else { return Ok(()) };
        let key = reserved_path_key(target);
        let mut parents = HashMap::new();
        let mut family = None;
        for id in self.catalog.photos_named_any_case(&name) {
            let Some(photo) = self.catalog.photo(id) else { continue };
            let Source::File { path } = &photo.source else { continue };
            if reserved_destination(Path::new(path), target, &key, &mut parents)
                && family.replace(physical_family(photo)).is_some_and(|old| old != physical_family(photo))
            {
                return Err(format!(
                    "{} is claimed by independent photo records. Locate the correct files before retrying this file operation.",
                    target.display()
                ));
            }
        }
        Ok(())
    }

    /// An absent ordinary destination can still belong to a catalog record.
    /// Reuse the maintained name index, not the full original/sidecar guard.
    pub(crate) fn check_recorded_destination(&self, target: &Path) -> Result<(), String> {
        let Some(name) = lightcraft_catalog::file_name_index_key(&target.to_string_lossy()) else { return Ok(()) };
        let key = reserved_path_key(target);
        let mut parents = HashMap::new();
        for id in self.catalog.photos_named_any_case(&name) {
            let Some(photo) = self.catalog.photo(id) else { continue };
            if matches!(&photo.source, Source::File { path } if reserved_destination(Path::new(path), target, &key, &mut parents)) {
                return Err(format!(
                    "{} is the original of {} reserved in the library, even when missing (choose another folder or file name)",
                    target.display(),
                    photo.file_name
                ));
            }
        }
        Ok(())
    }

    fn check_absent_write_target(&self, target: &Path) -> Result<(), String> {
        if is_xmp(target) { self.original_guard().check(target) } else { self.check_recorded_destination(target) }
    }

    /// `Err` when writing `path` would replace a catalogued photo's original or sidecar, or
    /// create one of its sidecars. An absent path that isn't an `.xmp` (the usual case)
    /// checks the catalog's maintained name index without building the full guard.
    pub fn check_write_target(&self, path: &str) -> Result<(), String> {
        if self.import_path_busy() {
            return Err("photos are being copied or moved: try again when that import has finished".into());
        }
        let path = Path::new(path);
        if std::fs::symlink_metadata(path).is_err() {
            // `missing/../IMG_1.jpg` names an existing file once the writer creates `missing`, so a
            // `..` that cannot be resolved now cannot be checked: refuse it.
            if path.components().any(|c| c == std::path::Component::ParentDir) && std::fs::canonicalize(folder_of(path)).is_err() {
                return Err(format!("{}: the folder part has `..` components that cannot be resolved; use a path without them", path.display()));
            }
            return self.check_absent_write_target(path);
        }
        self.original_guard().check(path)
    }

    /// Pin the destination of a long-running write (a screenshot) now.
    ///
    /// The returned [`WriteTarget`] records whether the directory entry existed and, if so, its
    /// identity, plus the canonical parent folder. Pass it to [`Self::revalidate_write_target`]
    /// immediately before writing.
    pub fn pin_write_target(&self, path: &str) -> Result<WriteTarget, String> {
        let publication = self.begin_output_publication()?;
        let p = Path::new(path);
        let parent = p.parent().filter(|d| !d.as_os_str().is_empty()).and_then(|d| std::fs::canonicalize(d).ok());
        match std::fs::symlink_metadata(p) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                // An absent destination can still be an original or sidecar's reserved name.
                self.check_absent_write_target(p)?;
                Ok(WriteTarget { path: path.to_string(), state: WriteTargetState::Absent, parent, _publication: publication })
            }
            Err(error) => Err(format!("{path}: {error}")),
            Ok(meta) => {
                // Refuse a catalogued original or sidecar (including a differently named hard
                // link) before the request is queued.
                self.original_guard().check_identity(p)?;
                Ok(WriteTarget {
                    path: path.to_string(),
                    state: WriteTargetState::Existing(FileIdentity::of(p, &meta)),
                    parent,
                    _publication: publication,
                })
            }
        }
    }

    /// Re-check a pinned target immediately before writing.
    ///
    /// An absent target must still be absent; an existing target must still name the same
    /// directory entry and must still pass the current catalog's original guard. A parent folder
    /// whose canonical path changed (a retargeted symlink) is refused too.
    pub fn revalidate_write_target(&self, target: &WriteTarget) -> Result<(), String> {
        if self.import_path_busy() {
            return Err("photos are being copied or moved: try again when that import has finished".into());
        }
        if let Some(parent) = &target.parent {
            // Resolve the request's parent again: canonicalizing the saved resolved folder
            // would miss a directory symlink in the original path being retargeted.
            let now = Path::new(&target.path).parent().and_then(|path| std::fs::canonicalize(path).ok());
            match now {
                Some(now) if now == *parent => {}
                _ => {
                    return Err(format!(
                        "{}: the destination folder changed while the screenshot was being captured; refusing to write",
                        target.path
                    ));
                }
            }
        }
        match std::fs::symlink_metadata(&target.path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => match &target.state {
                WriteTargetState::Absent => self.check_absent_write_target(Path::new(&target.path)),
                WriteTargetState::Existing(_) => {
                    Err(format!("{}: the file was removed while the screenshot was being captured; refusing to create it again", target.path))
                }
            },
            Err(error) => Err(format!("{}: {error}", target.path)),
            Ok(meta) => match &target.state {
                WriteTargetState::Absent => Err(format!("{} appeared while the screenshot was being captured; refusing to replace it", target.path)),
                WriteTargetState::Existing(identity) => {
                    if FileIdentity::of(Path::new(&target.path), &meta) != *identity {
                        return Err(format!("{} changed while the screenshot was being captured; refusing to replace the new file", target.path));
                    }
                    // The catalog may have gained this file as an original since admission.
                    self.original_guard().check_identity(Path::new(&target.path))
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lightcraft_catalog::{Op, Photo, PhotoId};

    #[test]
    fn originals_and_their_sidecars_are_protected_by_identity() {
        let d = std::env::temp_dir().join(format!("lc-originals-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("sub")).unwrap();
        let orig = d.join("IMG_1.jpg");
        std::fs::write(&orig, b"original").unwrap();
        std::fs::write(d.join("IMG_1.xmp"), b"<x/>").unwrap();
        std::fs::write(d.join("other.jpg"), b"other").unwrap();
        let mut c = Catalog::default();
        let p = Photo::new(PhotoId(1), Source::File { path: orig.to_string_lossy().to_string() }, "IMG_1.jpg", "JPEG", 10, 10, "2026-01-01");
        c.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
        let g = OriginalGuard::new(&c);
        assert!(g.check(&orig).unwrap_err().contains("original of IMG_1.jpg"));
        assert!(g.check(&d.join("sub/../IMG_1.jpg")).is_err(), "another spelling of the same file");
        assert!(g.check(&d.join("IMG_1.xmp")).unwrap_err().contains("sidecar"));
        assert!(g.check(&d.join("other.jpg")).is_ok(), "an ordinary existing file");
        assert!(g.check(&d.join("new.jpg")).is_ok(), "a free name");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// #3533: an export overwrite looked every original up with `read_link`, minutes per file in a
    /// large Windows library. The symlinks are now found from folder listings, once per guard, and
    /// a symlinked original under another name is still refused.
    #[test]
    fn an_original_symlinked_under_another_name_is_found_from_folder_listings() {
        let d = std::env::temp_dir().join(format!("lc-originals-symlink-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("lib")).unwrap();
        std::fs::create_dir_all(d.join("out")).unwrap();
        let real = d.join("out/export.jpg");
        std::fs::write(&real, b"pixels").unwrap();
        std::fs::write(d.join("out/other.jpg"), b"other").unwrap();
        let link = d.join("lib/IMG_1.jpg");
        #[cfg(unix)]
        let made = std::os::unix::fs::symlink(&real, &link);
        #[cfg(windows)]
        let made = std::os::windows::fs::symlink_file(&real, &link);
        if let Err(e) = made {
            let _ = std::fs::remove_dir_all(&d);
            lightcraft_testkit::skip!(System, "can't create a symlink here ({e}); Windows needs Developer Mode or an admin shell");
            return;
        }
        let mut c = Catalog::default();
        let p = Photo::new(PhotoId(1), Source::File { path: link.to_string_lossy().to_string() }, "IMG_1.jpg", "JPEG", 10, 10, "2026-01-01");
        c.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
        // Many originals in folders that aren't there: one failed listing each, not a lookup per file.
        for i in 0..5000 {
            let p = Photo::new(
                PhotoId(i + 2),
                Source::File { path: d.join(format!("gone/{}/IMG_{i}.jpg", i % 50)).to_string_lossy().to_string() },
                &format!("IMG_{i}.jpg"),
                "JPEG",
                10,
                10,
                "2026-01-01",
            );
            c.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
        }
        let g = OriginalGuard::new(&c);
        assert!(g.check(&real).unwrap_err().contains("original of IMG_1.jpg"), "the file the library reads through the link");
        assert!(g.check(&d.join("out/other.jpg")).is_ok(), "an ordinary existing file");
        let symlinks = g.symlinks.get().expect("built by the first existing target");
        assert_eq!(symlinks.values().flatten().count(), 1, "only the symlink is resolved: {symlinks:?}");
        assert!(g.others.get().is_none(), "an export overwrite doesn't scan every original");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The symlink index is built by the first check; an original added after it must still be
    /// found, so `add` drops the index and the next check builds it again.
    #[test]
    fn a_symlinked_original_added_after_a_check_is_found_by_the_next_one() {
        let d = std::env::temp_dir().join(format!("lc-originals-symlink-late-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("lib")).unwrap();
        std::fs::create_dir_all(d.join("out")).unwrap();
        let real = d.join("out/export.jpg");
        std::fs::write(&real, b"pixels").unwrap();
        let plain = d.join("lib/IMG_0.jpg");
        std::fs::write(&plain, b"plain").unwrap();
        let link = d.join("lib/IMG_1.jpg");
        #[cfg(unix)]
        let made = std::os::unix::fs::symlink(&real, &link);
        #[cfg(windows)]
        let made = std::os::windows::fs::symlink_file(&real, &link);
        if let Err(e) = made {
            let _ = std::fs::remove_dir_all(&d);
            lightcraft_testkit::skip!(System, "can't create a symlink here ({e}); Windows needs Developer Mode or an admin shell");
            return;
        }
        let mut g = OriginalGuard::default();
        g.add(&plain, "IMG_0.jpg");
        assert!(g.check(&real).is_ok(), "nothing in the library reads this file yet");
        assert!(g.symlinks.get().is_some(), "the first check built the index");
        g.add(&link, "IMG_1.jpg");
        assert!(g.symlinks.get().is_none(), "adding an original drops the index");
        assert!(g.check(&real).unwrap_err().contains("original of IMG_1.jpg"), "the index built again sees the new link");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// `include` after a check: the symlink index the check built doesn't know the other guard's links, so it is
    /// dropped and the next check builds it again (a waiting export's guard widened at start, issue #2965).
    #[test]
    fn a_symlinked_original_included_after_a_check_is_found_by_the_next_one() {
        let d = std::env::temp_dir().join(format!("lc-originals-symlink-include-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("lib")).unwrap();
        std::fs::create_dir_all(d.join("out")).unwrap();
        let real = d.join("out/export.jpg");
        std::fs::write(&real, b"pixels").unwrap();
        let plain = d.join("lib/IMG_0.jpg");
        std::fs::write(&plain, b"plain").unwrap();
        let link = d.join("lib/IMG_1.jpg");
        #[cfg(unix)]
        let made = std::os::unix::fs::symlink(&real, &link);
        #[cfg(windows)]
        let made = std::os::windows::fs::symlink_file(&real, &link);
        if let Err(e) = made {
            let _ = std::fs::remove_dir_all(&d);
            lightcraft_testkit::skip!(System, "can't create a symlink here ({e}); Windows needs Developer Mode or an admin shell");
            return;
        }
        let mut g = OriginalGuard::default();
        g.add(&plain, "IMG_0.jpg");
        assert!(g.check(&real).is_ok(), "nothing in this guard reads this file");
        let mut other = OriginalGuard::default();
        other.add(&link, "IMG_1.jpg");
        g.include(&other);
        assert!(g.check(&real).unwrap_err().contains("original of IMG_1.jpg"), "the included link is seen");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A symlinked original whose file is gone has nothing a write could replace through it: an
    /// export over an ordinary file next to where it pointed goes ahead, and nothing panics.
    #[test]
    fn a_dangling_symlinked_original_refuses_nothing() {
        let d = std::env::temp_dir().join(format!("lc-originals-dangling-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("lib")).unwrap();
        std::fs::create_dir_all(d.join("out")).unwrap();
        let other = d.join("out/other.jpg");
        std::fs::write(&other, b"other").unwrap();
        let link = d.join("lib/IMG_1.jpg");
        #[cfg(unix)]
        let made = std::os::unix::fs::symlink(d.join("out/missing.jpg"), &link);
        #[cfg(windows)]
        let made = std::os::windows::fs::symlink_file(d.join("out/missing.jpg"), &link);
        if let Err(e) = made {
            let _ = std::fs::remove_dir_all(&d);
            lightcraft_testkit::skip!(System, "can't create a symlink here ({e}); Windows needs Developer Mode or an admin shell");
            return;
        }
        let mut g = OriginalGuard::default();
        g.add(&link, "IMG_1.jpg");
        assert!(g.check(&other).is_ok(), "an ordinary existing file");
        assert!(g.check(&d.join("out/missing.jpg")).is_ok(), "the link's missing file is a free name");
        let symlinks = g.symlinks.get().expect("built by the first existing target");
        assert!(symlinks.is_empty(), "a dangling link resolves to no file: {symlinks:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The export check and the identity check split in #3533: a hard link with another name shares
    /// no name with its original, so only the identity check (screenshots) compares it with every
    /// original. An export overwrite looks up the target's own names and lets it through.
    #[test]
    fn a_hard_link_under_another_name_is_refused_by_the_identity_check_only() {
        let d = std::env::temp_dir().join(format!("lc-originals-hard-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("lib")).unwrap();
        std::fs::create_dir_all(d.join("out")).unwrap();
        let original = d.join("lib/IMG_1.jpg");
        std::fs::write(&original, b"original").unwrap();
        let linked = d.join("out/export.jpg");
        std::fs::hard_link(&original, &linked).unwrap();
        let other = d.join("out/other.jpg");
        std::fs::write(&other, b"other").unwrap();
        let guard = || {
            let mut g = OriginalGuard::default();
            g.add(&original, "IMG_1.jpg");
            g
        };
        let g = guard();
        assert!(g.check_identity(&linked).unwrap_err().contains("original of IMG_1.jpg"), "the identity check compares every original");
        assert!(g.check_identity(&other).is_ok(), "an ordinary existing file");
        let g = guard();
        assert!(g.check(&linked).is_ok(), "an export overwrite looks up only the target's own names");
        assert!(g.others.get().is_none(), "and doesn't scan every original");
        assert!(g.check(&original).is_err(), "the original itself is still refused");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A folder that can be entered but not listed (`-wx`) still has its symlinked originals
    /// found: each catalogued entry is asked instead of the listing.
    #[cfg(unix)]
    #[test]
    fn a_symlinked_original_in_a_folder_that_cant_be_listed_is_still_found() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("lc-originals-unlisted-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("lib")).unwrap();
        std::fs::create_dir_all(d.join("out")).unwrap();
        let real = d.join("out/export.jpg");
        std::fs::write(&real, b"pixels").unwrap();
        let other = d.join("out/other.jpg");
        std::fs::write(&other, b"other").unwrap();
        let link = d.join("lib/IMG_1.jpg");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let plain = d.join("lib/IMG_2.jpg");
        std::fs::write(&plain, b"plain").unwrap();
        let mut c = Catalog::default();
        let p = Photo::new(PhotoId(1), Source::File { path: link.to_string_lossy().to_string() }, "IMG_1.jpg", "JPEG", 10, 10, "2026-01-01");
        c.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
        let p = Photo::new(PhotoId(2), Source::File { path: plain.to_string_lossy().to_string() }, "IMG_2.jpg", "JPEG", 10, 10, "2026-01-01");
        c.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
        std::fs::set_permissions(d.join("lib"), std::fs::Permissions::from_mode(0o300)).unwrap();
        if std::fs::read_dir(d.join("lib")).is_ok() {
            std::fs::set_permissions(d.join("lib"), std::fs::Permissions::from_mode(0o755)).unwrap();
            let _ = std::fs::remove_dir_all(&d);
            lightcraft_testkit::skip!(System, "a -wx folder can still be listed here (running as root?), so the per-entry fallback can't be tested");
            return;
        }
        let g = OriginalGuard::new(&c);
        let refused = g.check(&real);
        // the plain original in the same unlisted folder is asked too, and isn't taken for a link
        let allowed = g.check(&other);
        let resolved = g.symlinks.get().map(|s| s.values().flatten().count());
        std::fs::set_permissions(d.join("lib"), std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(refused.unwrap_err().contains("original of IMG_1.jpg"));
        assert!(allowed.is_ok(), "an ordinary existing file: {allowed:?}");
        assert_eq!(resolved, Some(1), "only the symlink is resolved");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn sidecars_the_reader_accepts_in_other_cases_are_protected() {
        let d = std::env::temp_dir().join(format!("lc-originals-case-sidecar-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let orig = d.join("IMG_1.jpg");
        std::fs::write(&orig, b"original").unwrap();
        let mut c = Catalog::default();
        let p = Photo::new(PhotoId(1), Source::File { path: orig.to_string_lossy().to_string() }, "IMG_1.jpg", "JPEG", 10, 10, "2026-01-01");
        c.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
        let g = OriginalGuard::new(&c);
        for name in ["IMG_1.XMP", "IMG_1.Xmp", "IMG_1.JPG.xmp", "IMG_1.jpg.XMP"] {
            std::fs::write(d.join(name), b"<x/>").unwrap();
            assert!(g.check(&d.join(name)).unwrap_err().contains("sidecar"), "{name}");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_sidecar_that_isnt_there_yet_is_protected_too() {
        let d = std::env::temp_dir().join(format!("lc-originals-new-sidecar-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("sub")).unwrap();
        let orig = d.join("IMG_1.jpg");
        std::fs::write(&orig, b"original").unwrap();
        let mut c = Catalog::default();
        let p = Photo::new(PhotoId(1), Source::File { path: orig.to_string_lossy().to_string() }, "IMG_1.jpg", "JPEG", 10, 10, "2026-01-01");
        c.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
        let g = OriginalGuard::new(&c);
        assert!(g.check(&d.join("IMG_1.xmp")).unwrap_err().contains("XMP sidecar of IMG_1.jpg"));
        assert!(g.check(&d.join("IMG_1.jpg.xmp")).is_err(), "the appended spelling");
        assert!(g.check(&d.join("sub/../IMG_1.xmp")).is_err(), "another spelling of the folder");
        assert!(g.check(&d.join("sub/IMG_1.xmp")).is_ok(), "the same name in another folder");
        assert!(g.check(&d.join("other.xmp")).is_ok(), "no photo of that name");
        assert!(g.check(&d.join("missing/IMG_1.xmp")).is_ok(), "a folder that isn't there");
        // a write pinned ahead of time (a queued screenshot) is refused the same way
        let mut s = crate::Session::new();
        s.catalog = c;
        let pinned = s.pin_write_target(&d.join("IMG_1.xmp").to_string_lossy());
        assert!(pinned.unwrap_err().contains("XMP sidecar of IMG_1.jpg"));
        assert!(s.pin_write_target(&d.join("sub/IMG_1.xmp").to_string_lossy()).is_ok(), "the same name in another folder");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn pinned_destination_holds_publication_until_the_last_clone_drops() {
        let s = crate::Session::new();
        let d = std::env::temp_dir().join(format!("lc-pin-output-lease-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let path = d.join("free.png");
        let target = s.pin_write_target(&path.to_string_lossy()).unwrap();
        let token = s.begin_output_publication().unwrap();
        let observed = std::sync::Arc::downgrade(&token);
        drop(token);
        let retained = target.clone();
        drop(target);
        assert!(observed.upgrade().is_some(), "the queued save still holds its token");
        drop(retained);
        assert!(observed.upgrade().is_none(), "no token survives the last save/cancellation owner");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn absent_catalog_paths_are_reserved_before_and_after_admission() {
        let d = std::env::temp_dir().join(format!("lc-missing-original-destination-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("sub")).unwrap();
        let mut s = crate::Session::new();
        let missing = d.join("missing.jpg");
        let late = d.join("late.jpg");
        let free = d.join("free.jpg");
        let queued = s.pin_write_target(&late.to_string_lossy()).unwrap();
        let mut p = Photo::new(PhotoId(1), Source::File { path: missing.to_string_lossy().into_owned() }, "missing.jpg", "JPEG", 10, 10, "");
        p.deleted = true;
        s.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
        let mut p = Photo::new(PhotoId(2), Source::File { path: late.to_string_lossy().into_owned() }, "late.jpg", "JPEG", 10, 10, "");
        p.local = true;
        s.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();

        let guard = s.original_guard();
        let parent_spelling = d.join("sub/../missing.jpg");
        let reserved = vec![missing.clone(), late.clone(), parent_spelling];
        #[cfg(unix)]
        let reserved = {
            let mut reserved = reserved;
            std::os::unix::fs::symlink(&d, d.join("alias")).unwrap();
            reserved.push(d.join("alias/missing.jpg"));
            reserved
        };
        for path in &reserved {
            assert!(guard.check(path).unwrap_err().contains("reserved"));
            assert!(s.check_write_target(&path.to_string_lossy()).unwrap_err().contains("reserved"));
            assert!(s.pin_write_target(&path.to_string_lossy()).unwrap_err().contains("reserved"));
        }
        assert!(s.revalidate_write_target(&queued).unwrap_err().contains("reserved"));
        assert!(guard.check(&free).is_ok());
        assert!(s.pin_write_target(&free.to_string_lossy()).is_ok());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn queued_source_claim_rechecks_same_owner_without_merging_other_library_ids() {
        let mut s = crate::Session::new();
        let path = std::env::temp_dir().join("lc-authored-shared-path.jpg").to_string_lossy().into_owned();
        let file = Source::File { path };
        let master = Photo::new(PhotoId(1), file.clone(), "master.jpg", "JPEG", 10, 10, "");
        let mut copy = master.clone();
        copy.id = PhotoId(2);
        copy.copy_of = Some(master.id);
        for p in [master, copy] {
            s.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
        }
        let before = s.original_guard();
        let a = before.export_source_claim(s.catalog.photo(PhotoId(1)).unwrap(), s.library_identity.clone()).unwrap().unwrap();
        let virtual_copy = before.export_source_claim(s.catalog.photo(PhotoId(2)).unwrap(), s.library_identity.clone()).unwrap().unwrap();
        assert!(before.check_export_source(&a).is_ok());
        assert!(before.check_export_source(&virtual_copy).is_ok());
        for id in [PhotoId(1), PhotoId(2)] {
            assert!(s.check_export_source_id(id).is_ok());
        }

        // Equal paths in distinct catalog owners do not turn different numeric
        // master IDs into an alias declaration. The old queued source remains.
        let mut other = crate::Session::new();
        let foreign = Photo::new(PhotoId(9), file.clone(), "foreign.jpg", "JPEG", 10, 10, "");
        other.catalog.apply(Op::AddPhoto { photo: Box::new(foreign) }).unwrap();
        let mut switched = other.original_guard();
        switched.include(&before);
        assert!(switched.check_export_source(&a).is_ok());

        // A newly discovered independent master in the SAME catalog makes
        // both original owners and the waiting virtual unsafe to export.
        let alias = Photo::new(PhotoId(3), file, "alias.jpg", "JPEG", 10, 10, "");
        s.catalog.apply(Op::AddPhoto { photo: Box::new(alias) }).unwrap();
        let mut after = s.original_guard();
        after.include(&before);
        assert!(after.check_export_source(&a).is_err());
        assert!(after.check_export_source(&virtual_copy).is_err());
        assert!(after.export_source_claim(s.catalog.photo(PhotoId(3)).unwrap(), s.library_identity.clone()).is_err());
        for id in [PhotoId(1), PhotoId(2), PhotoId(3)] {
            assert!(s.check_export_source_id(id).is_err());
            let (space, depth) = (lightcraft_pipeline::OutputSpace::Srgb, lightcraft_pipeline::OutputDepth::U8);
            assert!(s.export_job(id, 16, 16, space, depth).err().is_some_and(|e| e.contains("separate catalog records")));
            assert!(s.render_export(id, 16, 16, space, depth).err().is_some_and(|e| e.contains("separate catalog records")));
        }
    }

    #[cfg(unix)]
    #[test]
    fn source_admission_index_follows_warm_file_ops_and_inverses() {
        let dir = crate::tests::TestDir::new("source-admission-rekey");
        let mut s = crate::Session::new();
        let id = PhotoId(1);
        let a = dir.join("a/../original/IMG.JPG");
        let normalized = dir.join("original/IMG.JPG");
        let b = dir.join("moved/IMG.JPG");
        let c = dir.join("edited/OTHER.JPG");
        let source = |path: &Path| Source::File { path: path.to_str().unwrap().to_owned() };
        // Warm the empty lookup first, then insert.
        assert!(s.check_in_place_new_path(&normalized, None).is_ok());
        let p = Photo::new(id, source(&a), "IMG.JPG", "JPEG", 10, 10, "");
        s.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
        assert!(s.check_in_place_new_path(&normalized, None).is_err());

        let old = s.catalog.apply(Op::Relink { id, file_name: "IMG.JPG".into(), source: source(&b), format: None, kind: None }).unwrap();
        assert!(s.check_in_place_new_path(&normalized, None).is_ok());
        assert!(s.check_in_place_new_path(&b, None).is_err());
        let moved = s.catalog.apply(Op::SetFile { id, file_name: "OTHER.JPG".into(), source: source(&c) }).unwrap();
        assert!(s.check_in_place_new_path(&b, None).is_ok());
        assert!(s.check_in_place_new_path(&c, None).is_err());
        s.catalog.apply(moved).unwrap();
        assert!(s.check_in_place_new_path(&b, None).is_err());
        assert!(s.check_in_place_new_path(&c, None).is_ok());
        s.catalog.apply(old).unwrap();
        assert!(s.check_in_place_new_path(&normalized, None).is_err());
        assert!(s.check_in_place_new_path(&b, None).is_ok());

        let restored = s.catalog.apply(Op::RemovePhoto { id }).unwrap();
        assert!(s.check_in_place_new_path(&normalized, None).is_ok());
        s.catalog.apply(restored).unwrap();
        assert!(s.check_in_place_new_path(&normalized, None).is_err());
        s.catalog = s.catalog.clone();
        assert!(s.check_in_place_new_path(&normalized, None).is_err());
        s.catalog.repair();
        assert!(s.check_in_place_new_path(&normalized, None).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn source_admission_keeps_relative_and_live_family_authority() {
        let mut s = crate::Session::new();
        let relative = PathBuf::from(format!("lc-source-admission-relative-{}/a/../IMG.JPG", std::process::id()));
        let absolute = source_path_key(&relative);
        let file = Source::File { path: relative.to_str().unwrap().to_owned() };
        let mut master = Photo::new(PhotoId(1), file.clone(), "IMG.JPG", "JPEG", 10, 10, "");
        master.deleted = true;
        let mut copy = master.clone();
        copy.id = PhotoId(2);
        copy.copy_of = Some(master.id);
        let mut local = Photo::new(PhotoId(3), file, "IMG.JPG", "JPEG", 10, 10, "");
        local.local = true;
        assert!(s.check_in_place_new_path(&absolute, None).is_ok());
        s.catalog.apply(Op::AddPhoto { photo: Box::new(master) }).unwrap();
        assert!(s.check_in_place_new_path(&relative, Some(PhotoId(1))).is_ok());
        assert!(s.check_in_place_new_path(&absolute, Some(PhotoId(1))).is_err());
        s.catalog.apply(Op::AddPhoto { photo: Box::new(copy) }).unwrap();
        assert!(s.check_ambiguous_source_path(&absolute, false).is_ok());
        assert!(s.check_in_place_new_path(&relative, Some(PhotoId(1))).is_err());
        s.catalog.apply(Op::AddPhoto { photo: Box::new(local) }).unwrap();
        assert!(s.check_ambiguous_source_path(&absolute, false).is_err());
        s.catalog.apply(Op::RemovePhoto { id: PhotoId(3) }).unwrap();
        assert!(s.check_ambiguous_source_path(&absolute, false).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn source_admission_alias_keeps_native_filename_gate() {
        let dir = crate::tests::TestDir::new("source-admission-alias-native-name");
        let real = dir.join("real");
        let alias = dir.join("alias");
        std::fs::create_dir_all(&real).unwrap();
        std::os::unix::fs::symlink(&real, &alias).unwrap();
        let mut s = crate::Session::new();
        let recorded = real.join("prefix\\BAR.JPG");
        let p = Photo::new(PhotoId(1), Source::File { path: recorded.to_str().unwrap().to_owned() }, "BAR.JPG", "JPEG", 10, 10, "");
        s.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
        // The catalog basename is BAR.JPG on all platforms, but Linux
        // requires the actual native filename before recognizing aliases.
        assert!(s.check_in_place_new_path(&alias.join("prefix\\BAR.JPG"), None).is_err());
        assert_eq!(s.check_in_place_new_path(&alias.join("BAR.JPG"), None).is_err(), cfg!(target_os = "macos"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn source_key_reserves_mac_case_variants_conservatively() {
        assert_eq!(source_path_key(Path::new("/fixture/A.JPG")), source_path_key(Path::new("/fixture/a.jpg")));
    }

    #[test]
    fn malformed_zero_master_id_is_not_shared_physical_authority() {
        let mut a = Photo::new(PhotoId(1), Source::File { path: "/fixture/a.jpg".into() }, "a.jpg", "JPEG", 20, 20, "");
        let mut b = a.clone();
        b.id = PhotoId(2);
        a.copy_of = Some(PhotoId(0));
        b.copy_of = Some(PhotoId(0));
        assert_eq!(physical_family(&a), PhotoId(1));
        assert_eq!(physical_family(&b), PhotoId(2));
        b.copy_of = Some(a.id);
        assert_eq!(physical_family(&b), a.id);
    }

    #[test]
    fn retained_inactive_independent_families_also_veto_source_authority() {
        for deleted in [true, false] {
            let mut s = crate::Session::new();
            let file = Source::File { path: std::env::temp_dir().join("lc-retained-source-claim.jpg").to_string_lossy().into_owned() };
            let master = Photo::new(PhotoId(1), file.clone(), "master.jpg", "JPEG", 10, 10, "");
            let mut retained = Photo::new(PhotoId(2), file, "retained.jpg", "JPEG", 10, 10, "");
            retained.deleted = deleted;
            retained.local = !deleted;
            for p in [master, retained] {
                s.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
            }
            let guard = s.original_guard();
            for id in [PhotoId(1), PhotoId(2)] {
                assert!(guard.export_source_claim(s.catalog.photo(id).unwrap(), s.library_identity.clone()).is_err());
                assert!(s.check_export_source_id(id).is_err());
            }
        }
    }

    #[test]
    fn write_targets_pin_absent_paths_and_recheck_the_current_library() {
        let d = std::env::temp_dir().join(format!("lc-write-targets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let mut s = crate::Session::new();
        let original = d.join("IMG_1.jpg");
        std::fs::write(&original, b"original").unwrap();
        let photo = Photo::new(PhotoId(1), Source::File { path: original.to_string_lossy().to_string() }, "IMG_1.jpg", "JPEG", 10, 10, "2026-01-01");
        s.catalog.apply(Op::AddPhoto { photo: Box::new(photo) }).unwrap();

        // A path that was absent at admission is refused when anything appears there.
        let free = d.join("new-shot.png");
        let absent = s.pin_write_target(&free.to_string_lossy()).expect("free path");
        assert!(absent.was_absent());
        std::fs::write(&free, b"appeared").unwrap();
        assert!(s.revalidate_write_target(&absent).unwrap_err().contains("appeared"));
        std::fs::remove_file(&free).unwrap();

        // An ordinary existing path can still be overwritten in place (same entry).
        let allowed = d.join("old-shot.png");
        std::fs::write(&allowed, b"old").unwrap();
        let existing = s.pin_write_target(&allowed.to_string_lossy()).expect("ordinary file");
        assert!(!existing.was_absent());
        std::fs::write(&allowed, b"new").unwrap();
        assert!(s.revalidate_write_target(&existing).is_ok(), "an allowed screenshot refresh keeps working");

        // A hard link to an original is refused at admission, and an absent path that becomes
        // such a link is refused at write time.
        let linked = d.join("linked.png");
        std::fs::hard_link(&original, &linked).unwrap();
        assert!(s.pin_write_target(&linked.to_string_lossy()).unwrap_err().contains("original"));
        std::fs::remove_file(&linked).unwrap();
        let appears_as_link = d.join("late-link.png");
        let late = s.pin_write_target(&appears_as_link.to_string_lossy()).expect("free path");
        std::fs::hard_link(&original, &appears_as_link).unwrap();
        assert!(s.revalidate_write_target(&late).unwrap_err().contains("appeared"));

        // A path pinned as an ordinary file becomes an original through a catalog import while
        // the capture is queued: the current guard refuses the write.
        let imported = d.join("imported.png");
        std::fs::write(&imported, b"not yet imported").unwrap();
        let queued = s.pin_write_target(&imported.to_string_lossy()).expect("ordinary file");
        let p = Photo::new(PhotoId(2), Source::File { path: imported.to_string_lossy().to_string() }, "imported.png", "PNG", 10, 10, "2026-01-01");
        s.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
        assert!(s.revalidate_write_target(&queued).unwrap_err().contains("original"));

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let link = d.join("link-shot.png");
            symlink(&original, &link).unwrap();
            assert!(s.pin_write_target(&link.to_string_lossy()).unwrap_err().contains("original"));
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(windows)]
    #[test]
    fn a_hard_link_whose_identity_cannot_be_read_is_refused() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = std::env::temp_dir().join(format!("lc-unreadable-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let mut s = crate::Session::new();
        let original = d.join("IMG_1.jpg");
        std::fs::write(&original, b"original").unwrap();
        let photo = Photo::new(PhotoId(1), Source::File { path: original.to_string_lossy().to_string() }, "IMG_1.jpg", "JPEG", 10, 10, "2026-01-01");
        s.catalog.apply(Op::AddPhoto { photo: Box::new(photo) }).unwrap();
        let linked = d.join("shot.png");
        std::fs::hard_link(&original, &linked).unwrap();

        // A handle that shares nothing makes every other open of the file fail, so the file
        // identity of either name cannot be read while it is held.
        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&original).unwrap();
        let refused = s.pin_write_target(&linked.to_string_lossy()).unwrap_err();
        // Except with SeBackupPrivilege enabled (an admin's Git Bash, so every Windows CI gate leg):
        // a backup-semantics open of both names, as the guard's identity read uses, gets past the
        // held handle. The guard then sees the link and refuses it as the original instead (#3228).
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        let backup_open = |p: &std::path::Path| std::fs::OpenOptions::new().read(true).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(p).is_ok();
        if backup_open(&original) && backup_open(&linked) {
            assert!(refused.contains("is the original"), "{refused}");
            assert!(!refused.contains("cannot tell whether"), "{refused}");
            lightcraft_testkit::skip!(
                System,
                "a backup-semantics open gets past share_mode(0) here (SeBackupPrivilege is enabled), so the \"cannot tell whether\" refusal can't be tested"
            );
        } else {
            assert!(refused.contains("cannot tell whether"), "{refused}");
        }
        drop(held);

        let refused = s.pin_write_target(&linked.to_string_lossy()).unwrap_err();
        assert!(refused.contains("original"), "{refused}");
        assert!(!refused.contains("cannot tell whether"), "{refused}");
        let _ = std::fs::remove_dir_all(&d);
    }
}
