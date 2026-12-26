//! A catalog inventory is not a disk-space estimate. In particular, virtual copies,
//! hard links, sparse files and copy-on-write clones must not be reported as spare space.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use lightcraft_catalog::{Catalog, Photo, Source};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{Session, ingest};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(super) struct Root {
    pub path: String,
    pub mark: Option<String>,
}

pub(super) fn root(p: &Photo, imports: &BTreeMap<u32, ingest::ArchiveMarks>) -> Root {
    let Source::File { path } = &p.source else { return Root { path: "Non-file source".into(), mark: None } };
    let known = p.ingest.and_then(|id| imports.get(&id)).filter(|a| a.stamp == p.imported);
    if let Some((at, mark)) = known.and_then(|a| {
        a.roots.iter().filter(|(at, _)| Path::new(path).starts_with(at.as_str())).max_by_key(|(at, _)| Path::new(at).components().count())
    }) {
        return Root { path: at.clone(), mark: mark.starts_with("volume:").then(|| mark.clone()) };
    }
    Root { path: lightcraft_catalog::folders::volume_of(p).unwrap_or_else(|| "Unknown path".into()), mark: None }
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Counts {
    photos: u64,
    virtual_copies: u64,
    recently_deleted: u64,
    non_file: u64,
    /// One size per catalog entry, including virtual copies.
    logical_bytes: u64,
    distinct_paths: u64,
    /// One recorded size per path; aliases and hard links have not been deduplicated.
    recorded_path_bytes: u64,
    unknown_size_paths: u64,
}

#[derive(Default)]
struct Group<'catalog> {
    count: Counts,
    // These keys borrow exact paths from the immutable catalog for this report.
    // Only the owned counts leave the accumulator.
    paths: BTreeMap<&'catalog str, u64>,
}

impl<'catalog> Group<'catalog> {
    fn add(&mut self, p: &'catalog Photo) {
        let c = &mut self.count;
        c.photos += 1;
        c.virtual_copies += u64::from(p.copy_of.is_some());
        c.recently_deleted += u64::from(p.deleted);
        let Source::File { path } = &p.source else {
            c.non_file += 1;
            return;
        };
        c.logical_bytes = c.logical_bytes.saturating_add(p.file_size);
        // Exact spelling, never collapse case on a potentially case-sensitive disk.
        self.paths.entry(path.as_str()).and_modify(|size| *size = (*size).max(p.file_size)).or_insert(p.file_size);
    }

    fn finish(mut self) -> Counts {
        self.count.distinct_paths = self.paths.len() as u64;
        self.count.unknown_size_paths = self.paths.values().filter(|&&size| size == 0).count() as u64;
        self.count.recorded_path_bytes = self.paths.values().fold(0u64, |sum, size| sum.saturating_add(*size));
        self.count
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum State {
    /// No durable identity was recorded; a mount spelling is not evidence.
    Unknown,
    /// No inspection was requested.
    NotChecked,
    /// The expected filesystem is present at the recorded root.
    Online,
    /// The same filesystem is mounted at an explicitly supplied candidate root.
    Remounted,
    /// A different filesystem occupies that root; never inspect photos there.
    Offline,
    /// No durable identification of the current root is possible. Could be
    /// an unplugged volume, a missing folder or a permission failure.
    Unavailable,
}

fn status(
    root: &Root,
    inspect: bool,
    mark: &impl Fn(&Path) -> Option<String>,
    candidates: &BTreeMap<String, BTreeSet<PathBuf>>,
) -> (State, Vec<PathBuf>) {
    let Some(expected) = &root.mark else { return (State::Unknown, Vec::new()) };
    if !inspect {
        return (State::NotChecked, Vec::new());
    }
    let current = mark(Path::new(&root.path));
    if current.as_ref() == Some(expected) {
        return (State::Online, Vec::new());
    }
    if let Some(found) = candidates.get(expected) {
        return (State::Remounted, found.iter().cloned().collect());
    }
    let state = if current.is_some_and(|m| m.starts_with("volume:")) { State::Offline } else { State::Unavailable };
    (state, Vec::new())
}

pub fn volumes(s: &mut Session, inspect: bool, candidates: &[PathBuf]) -> Value {
    let imports = ingest::archive_marks(s);
    let disk = ingest::archive_disk(s);
    volumes_from(&s.catalog, &imports, inspect, candidates, &|p| disk.mark(p))
}

fn volumes_from(
    catalog: &Catalog,
    imports: &BTreeMap<u32, ingest::ArchiveMarks>,
    inspect: bool,
    candidates: &[PathBuf],
    mark: &impl Fn(&Path) -> Option<String>,
) -> Value {
    let mut connected = BTreeMap::<String, BTreeSet<PathBuf>>::new();
    if inspect {
        for path in candidates {
            if let Some(id) = mark(path).filter(|id| id.starts_with("volume:")) {
                connected.entry(id).or_default().insert(path.clone());
            }
        }
    }
    let mut groups = BTreeMap::<Root, Group<'_>>::new();
    for p in catalog.photos().filter(|p| !p.local) {
        groups.entry(root(p, imports)).or_default().add(p);
    }
    let rows: Vec<_> = groups
        .into_iter()
        .map(|(root, group)| {
            let (state, remounts) = status(&root, inspect, mark, &connected);
            json!({"root":root.path, "volumeId":root.mark, "status":state, "remountCandidates":remounts, "counts":group.finish()})
        })
        .collect();
    json!({"volumes":rows,"inspected":inspect,"catalogOnly":!inspect,"note":"Mount identity is not file identity; remount candidates do not change catalog paths."})
}

#[cfg(unix)]
#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Observed {
    paths: u64,
    found_paths: u64,
    missing_at_recorded_path: u64,
    unverified_root: u64,
    unreadable: u64,
    unique_inodes: u64,
    observed_file_bytes: u64,
    /// Allocated blocks reported by the filesystem, not exclusive physical
    /// storage (copy-on-write clones can still share those blocks).
    reported_allocated_bytes: u64,
}

#[cfg(unix)]
fn observe(paths: BTreeMap<String, Root>, limit: usize, mark: &impl Fn(&Path) -> Option<String>) -> Value {
    use std::os::unix::fs::MetadataExt;
    let mut report = Observed::default();
    let mut roots = BTreeMap::new();
    let mut inodes = BTreeSet::new();
    let total = paths.len();
    for (path, root) in paths.into_iter().take(limit) {
        report.paths += 1;
        let path = Path::new(&path);
        let verified = roots.entry(root.clone()).or_insert_with(|| {
            let expected = root.mark.as_ref()?;
            let at = Path::new(&root.path);
            if mark(at).as_ref() != Some(expected) {
                return None;
            }
            let metadata = std::fs::metadata(at).ok()?;
            metadata.is_dir().then_some((metadata.dev(), metadata.ino()))
        });
        let Some((device, inode)) = *verified else {
            report.unverified_root += 1;
            continue;
        };
        // Do not mistake a replaced root or a different nested filesystem for
        // a file of the recorded archive. Metadata only, never open file bytes.
        let same_root = || std::fs::metadata(&root.path).is_ok_and(|m| m.dev() == device && m.ino() == inode);
        if !same_root() || !path.is_absolute() || path.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
            report.unverified_root += 1;
            continue;
        }
        let metadata = std::fs::symlink_metadata(path);
        if !same_root() {
            report.unverified_root += 1;
            continue;
        }
        match metadata {
            Ok(m) if m.is_file() && m.dev() == device => {
                report.found_paths += 1;
                if inodes.insert((m.dev(), m.ino())) {
                    report.unique_inodes += 1;
                    report.observed_file_bytes = report.observed_file_bytes.saturating_add(m.len());
                    report.reported_allocated_bytes = report.reported_allocated_bytes.saturating_add(m.blocks().saturating_mul(512));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => report.missing_at_recorded_path += 1,
            _ => report.unreadable += 1,
        }
    }
    json!({"supported":true,"totalPaths":total,"truncated":total > limit,"observed":report})
}

#[cfg(not(unix))]
fn observe(paths: BTreeMap<String, Root>, _limit: usize, _mark: &impl Fn(&Path) -> Option<String>) -> Value {
    json!({"supported":false,"totalPaths":paths.len(),"note":"Physical metadata accounting is not implemented on this platform."})
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum GroupBy {
    Volume,
    Folder,
    Kind,
    Flag,
}

impl GroupBy {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "volume" => Some(Self::Volume),
            "folder" => Some(Self::Folder),
            "kind" => Some(Self::Kind),
            "flag" => Some(Self::Flag),
            _ => None,
        }
    }
}

pub fn storage(s: &mut Session, by: GroupBy, inspect: Option<usize>) -> Value {
    let imports = if by == GroupBy::Volume || inspect.is_some() { ingest::archive_marks(s) } else { BTreeMap::new() };
    let disk = ingest::archive_disk(s);
    storage_from(&s.catalog, &imports, by, inspect, &|p| disk.mark(p))
}

fn storage_from(
    catalog: &Catalog,
    imports: &BTreeMap<u32, ingest::ArchiveMarks>,
    by: GroupBy,
    inspect: Option<usize>,
    mark: &impl Fn(&Path) -> Option<String>,
) -> Value {
    let mut total = Group::default();
    let mut groups = BTreeMap::<String, Group<'_>>::new();
    let mut paths = BTreeMap::new();
    for p in catalog.photos().filter(|p| !p.local) {
        if inspect.is_some()
            && let Source::File { path } = &p.source
        {
            let root = root(p, imports);
            paths
                .entry(path.clone())
                .and_modify(|was: &mut Root| {
                    if *was != root {
                        was.mark = None;
                    }
                })
                .or_insert(root);
        }
        let key = match by {
            GroupBy::Volume => {
                let r = root(p, imports);
                r.mark.unwrap_or_else(|| format!("unidentified:{}", r.path))
            }
            GroupBy::Folder => match &p.source {
                Source::File { path } => Path::new(path).parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| "Unknown path".into()),
                _ => "Non-file source".into(),
            },
            GroupBy::Kind => format!("{:?}", p.kind).to_lowercase(),
            GroupBy::Flag => format!("{:?}", p.flag).to_lowercase(),
        };
        groups.entry(key).or_default().add(p);
        total.add(p);
    }
    let rows: Vec<_> = groups.into_iter().map(|(key, group)| json!({"key":key,"counts":group.finish()})).collect();
    let observations = inspect.map(|limit| observe(paths, limit, mark));
    json!({"by":by,"groups":rows,"total":total.finish(),"physicalBytes":null,"reclaimableBytes":null,"metadataInspection":observations,
        "note":"Recorded file lengths; group path totals can overlap. Optional metadata inspection deduplicates Unix hard links, not shared clone blocks. Exclusive physical and reclaimable space are unknown."})
}

/// The UI can request the same reports without blocking a frame on catalog enumeration,
/// ledger reads or explicit root metadata inspection. A captured native lock keeps the
/// authorized library alive; the UI drops results from changed library/revision.
pub enum InventoryRequest {
    Volumes {
        inspect: bool,
        candidates: Vec<PathBuf>,
    },
    Storage {
        by: GroupBy,
        inspect_paths: Option<usize>,
    },
    DuplicateCandidates,
    /// The UI must get explicit permission for these two source reads before constructing this request.
    ComparePair {
        ids: [lightcraft_catalog::PhotoId; 2],
        max_bytes: u64,
    },
    CleanupPreview {
        ids: Option<BTreeSet<lightcraft_catalog::PhotoId>>,
    },
}

impl Session {
    pub fn archive_inventory_job(&self, request: InventoryRequest) -> crate::Result<Box<dyn FnOnce() -> Result<Value, String> + Send>> {
        let lib = self.library.as_ref().filter(|l| l.on_disk).ok_or_else(|| crate::EngineError::Other("a native library must be open".into()))?;
        let lock = lib
            .lock
            .as_ref()
            .filter(|l| l.held())
            .cloned()
            .ok_or_else(|| crate::EngineError::Other("an exclusive native library lock is required".into()))?;
        let catalog = self.catalog.clone();
        let seq = lib.journal().seq();
        let disk = ingest::archive_disk(self);
        if let InventoryRequest::Volumes { candidates, .. } = &request
            && (candidates.len() > 32 || candidates.iter().any(|p| !p.is_absolute()))
        {
            return Err(crate::EngineError::Other("candidate roots must be absolute directories (at most 32)".into()));
        }
        if let InventoryRequest::Storage { inspect_paths: Some(n), .. } = &request
            && !(1..=1000).contains(n)
        {
            return Err(crate::EngineError::Other("metadata inspection limit must be 1..1000".into()));
        }
        if let InventoryRequest::ComparePair { max_bytes, .. } = &request
            && !(1..=8u64 << 30).contains(max_bytes)
        {
            return Err(crate::EngineError::Other("comparison byte budget must be 1..8 GiB".into()));
        }
        Ok(Box::new(move || {
            let folder = lock.folder().ok_or_else(|| "native library folder identity unavailable".to_owned())?;
            folder.check().map_err(|e| e.to_string())?;
            let needs_marks = match &request {
                InventoryRequest::Storage { by, inspect_paths } => *by == GroupBy::Volume || inspect_paths.is_some(),
                _ => true,
            };
            let imports = if needs_marks {
                ingest::archive_marks_on_disk(lock.dir(), catalog.photos().filter_map(|p| p.ingest).collect())
            } else {
                BTreeMap::new()
            };
            folder.check().map_err(|e| e.to_string())?;
            let mark = |p: &Path| disk.mark(p);
            let value = match request {
                InventoryRequest::Volumes { inspect, candidates } => volumes_from(&catalog, &imports, inspect, &candidates, &mark),
                InventoryRequest::Storage { by, inspect_paths } => storage_from(&catalog, &imports, by, inspect_paths, &mark),
                InventoryRequest::DuplicateCandidates => {
                    super::verify::duplicates_from(&mut lightcraft_catalog::FsStore::in_folder(folder.clone()), &catalog, &imports)
                        .map_err(|e| e.to_string())?
                }
                InventoryRequest::ComparePair { ids, max_bytes } => {
                    super::verify::pair_from(&mut lightcraft_catalog::FsStore::in_folder(folder.clone()), &catalog, &imports, ids, max_bytes, &mark)
                        .map_err(|e| e.to_string())?
                }
                InventoryRequest::CleanupPreview { ids } => {
                    super::cleanup::preview_from(&mut lightcraft_catalog::FsStore::in_folder(folder.clone()), &catalog, ids, &imports, Some(seq))
                        .map_err(|e| e.to_string())?
                }
            };
            folder.check().map_err(|e| e.to_string())?;
            Ok(value)
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_identity_is_not_a_mount_name() {
        let r = Root { path: "/Volumes/Photos".into(), mark: Some("volume:one".into()) };
        let empty = BTreeMap::new();
        let yes = |_: &Path| Some("volume:one".into());
        let other = |_: &Path| Some("volume:two".into());
        let not = |_: &Path| None;
        assert_eq!(status(&r, false, &yes, &empty).0, State::NotChecked);
        assert_eq!(status(&r, true, &yes, &empty).0, State::Online);
        assert_eq!(status(&r, true, &other, &empty).0, State::Offline);
        assert_eq!(status(&r, true, &not, &empty).0, State::Unavailable);
        let remounts = BTreeMap::from([("volume:one".into(), BTreeSet::from([PathBuf::from("/Volumes/Photos 1")]))]);
        assert_eq!(status(&r, true, &other, &remounts), (State::Remounted, vec![PathBuf::from("/Volumes/Photos 1")]));
        assert_eq!(status(&Root { mark: None, ..r }, true, &yes, &empty).0, State::Unknown);
    }

    #[test]
    fn only_the_same_import_stamp_and_deepest_root_provide_identity() {
        let mut p = Photo::new(
            lightcraft_catalog::PhotoId(1),
            Source::File { path: "/archive/nested/one.jpg".into() },
            "one.jpg",
            "JPEG",
            20,
            20,
            "2026-01-01",
        );
        p.ingest = Some(7);
        let imports = BTreeMap::from([(
            7,
            ingest::ArchiveMarks {
                stamp: p.imported.clone(),
                roots: BTreeMap::from([("/archive".into(), "volume:outer".into()), ("/archive/nested".into(), "volume:inner".into())]),
            },
        )]);
        assert_eq!(root(&p, &imports), Root { path: "/archive/nested".into(), mark: Some("volume:inner".into()) });
        p.source = Source::File { path: "/archive/other.jpg".into() };
        assert_eq!(root(&p, &imports).mark.as_deref(), Some("volume:outer"));
        p.imported = "different import".into();
        assert_eq!(root(&p, &imports).mark, None);
    }

    #[cfg(unix)]
    #[test]
    fn metadata_counts_hard_links_once_and_distinguishes_unverified_from_missing() {
        let dir = crate::trash::Scratch::claim("archive-inventory");
        let a = dir.0.as_path().join("a.jpg");
        let b = dir.0.as_path().join("b.jpg");
        let c = dir.0.as_path().join("absent.jpg");
        std::fs::write(&a, [1u8; 64]).unwrap();
        std::fs::hard_link(&a, &b).unwrap();
        let root = Root { path: dir.0.as_path().to_string_lossy().into_owned(), mark: Some("volume:test".into()) };
        let paths = [a, b, c].into_iter().map(|p| (p.to_string_lossy().into_owned(), root.clone())).collect::<BTreeMap<_, _>>();
        let seen = observe(paths.clone(), 10, &|_| Some("volume:test".into()));
        assert_eq!(seen["observed"]["foundPaths"], 2);
        assert_eq!(seen["observed"]["missingAtRecordedPath"], 1);
        assert_eq!(seen["observed"]["uniqueInodes"], 1);
        assert_eq!(seen["observed"]["observedFileBytes"], 64);
        let offline = observe(paths, 10, &|_| Some("volume:other".into()));
        assert_eq!(offline["observed"]["unverifiedRoot"], 3);
        assert_eq!(offline["observed"]["missingAtRecordedPath"], 0);
    }

    // The memory contract for the metadata accumulator: it must not allocate
    // another copy of a path already owned by its immutable source photo.
    #[test]
    fn group_keys_borrow_the_catalog_owned_path_allocation() {
        let p = Photo::new(
            lightcraft_catalog::PhotoId(1),
            Source::File { path: "/archive/very-long-original-file-name.jpg".into() },
            "very-long-original-file-name.jpg",
            "JPEG",
            20,
            20,
            "2026-01-01",
        );
        let Source::File { path } = &p.source else { panic!("fixture must be a file") };
        let mut group = Group::default();
        group.add(&p);
        assert_eq!(group.paths.len(), 1);
        assert_eq!(group.paths.keys().next().unwrap().as_ptr(), path.as_ptr(), "the accumulator must borrow the stored path");
    }

    // The same stored path can occur in several flag groups with different
    // recorded sizes. Global and per-group maxima must remain independent.
    #[test]
    fn metadata_only_storage_and_volumes_preserve_exact_paths_and_group_overlap() {
        use lightcraft_catalog::{Flag, Op, PhotoId};
        let mut catalog = Catalog::new();
        let file = |id, path: &str, size, flag| {
            let name = path.rsplit('/').next().unwrap_or("synthetic.jpg");
            let mut p = Photo::new(PhotoId(id), Source::File { path: path.into() }, name, "JPEG", 20, 20, "2026-01-01");
            p.ingest = Some(7);
            p.file_size = size;
            p.flag = flag;
            p
        };
        let original = file(1, "/archive/Café.jpg", 10, Flag::Pick);
        let mut copy = file(2, "/archive/Café.jpg", 40, Flag::Pick);
        copy.copy_of = Some(original.id);
        let mut deleted = file(3, "/archive/Café.jpg", 70, Flag::Reject);
        deleted.deleted = true;
        let mut local = file(9, "/archive/Café.jpg", 1000, Flag::None);
        local.local = true;
        let mut demo = Photo::new(PhotoId(10), Source::Demo { scene: 1 }, "demo", "JPEG", 20, 20, "2026-01-01");
        demo.file_size = 999; // Non-file lengths are not recorded-path bytes.
        for p in [
            original,
            copy,
            deleted,
            file(4, "/archive/Café.jpg", 0, Flag::None),
            file(5, "/archive/café.jpg", 5, Flag::Pick),          // Case must stay distinct.
            file(6, "/archive/Cafe\u{301}.jpg", 0, Flag::Reject), // Decomposed Unicode stays distinct.
            file(7, "/archive/Unknown.jpg", 0, Flag::Reject),
            file(8, "/archive/Unknown.jpg", 0, Flag::None),
            local,
            demo,
        ] {
            catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
        }
        let imports = BTreeMap::from([(
            7,
            ingest::ArchiveMarks { stamp: "2026-01-01".into(), roots: BTreeMap::from([("/archive".into(), "volume:archive".into())]) },
        )]);
        let no_inspection = |_: &Path| -> Option<String> { panic!("metadata-only report must not inspect files") };
        let storage = storage_from(&catalog, &imports, GroupBy::Flag, None, &no_inspection);
        let total = &storage["total"];
        assert_eq!(
            total,
            &json!({"photos":9,"virtualCopies":1,"recentlyDeleted":1,"nonFile":1,"logicalBytes":125,
                "distinctPaths":4,"recordedPathBytes":75,"unknownSizePaths":2})
        );
        let by_flag = |flag| storage["groups"].as_array().unwrap().iter().find(|group| group["key"] == flag).unwrap()["counts"].clone();
        assert_eq!(
            by_flag("pick"),
            json!({"photos":3,"virtualCopies":1,"recentlyDeleted":0,"nonFile":0,"logicalBytes":55,
                "distinctPaths":2,"recordedPathBytes":45,"unknownSizePaths":0})
        );
        assert_eq!(
            by_flag("reject"),
            json!({"photos":3,"virtualCopies":0,"recentlyDeleted":1,"nonFile":0,"logicalBytes":70,
                "distinctPaths":3,"recordedPathBytes":70,"unknownSizePaths":2})
        );
        assert_eq!(
            by_flag("none"),
            json!({"photos":3,"virtualCopies":0,"recentlyDeleted":0,"nonFile":1,"logicalBytes":0,
                "distinctPaths":2,"recordedPathBytes":0,"unknownSizePaths":2})
        );
        assert!(storage["physicalBytes"].is_null() && storage["reclaimableBytes"].is_null() && storage["metadataInspection"].is_null());
        let volumes = volumes_from(&catalog, &imports, false, &[], &no_inspection);
        assert_eq!(volumes["catalogOnly"], true);
        assert_eq!(volumes["inspected"], false);
        let volumes = volumes["volumes"].as_array().unwrap();
        assert_eq!(volumes.len(), 2);
        let files = volumes.iter().find(|v| v["volumeId"] == "volume:archive").unwrap();
        assert_eq!(files["status"], "notChecked");
        assert_eq!(
            files["counts"],
            json!({"photos":8,"virtualCopies":1,"recentlyDeleted":1,"nonFile":0,"logicalBytes":125,
                "distinctPaths":4,"recordedPathBytes":75,"unknownSizePaths":2})
        );
        let non_file = volumes.iter().find(|v| v["volumeId"].is_null()).unwrap();
        assert_eq!(non_file["status"], "unknown");
        assert_eq!(non_file["counts"]["photos"], 1);
        assert_eq!(non_file["counts"]["nonFile"], 1);
    }

    #[test]
    fn repeated_catalog_paths_do_not_count_as_repeated_files() {
        let mut original =
            Photo::new(lightcraft_catalog::PhotoId(1), Source::File { path: "/archive/a.jpg".into() }, "a.jpg", "JPEG", 20, 20, "2026-01-01");
        original.file_size = 10;
        let mut copy = original.clone();
        copy.id = lightcraft_catalog::PhotoId(2);
        copy.copy_of = Some(original.id);
        let unknown =
            Photo::new(lightcraft_catalog::PhotoId(3), Source::File { path: "/archive/b.jpg".into() }, "b.jpg", "JPEG", 20, 20, "2026-01-01");
        let mut group = Group::default();
        for p in [&original, &copy, &unknown] {
            group.add(p);
        }
        let c = group.finish();
        assert_eq!(
            (c.photos, c.virtual_copies, c.logical_bytes, c.distinct_paths, c.recorded_path_bytes, c.unknown_size_paths),
            (3, 1, 20, 2, 10, 1)
        );
    }
}
