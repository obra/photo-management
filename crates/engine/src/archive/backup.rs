use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc;

use lightcraft_catalog::{FsStore, Journal, LibraryLock, Point, Store};
use serde_json::{Value, json};

use crate::{EngineError, Result, Session};

const SOURCE: &str = "catalog.backup-id";
const OWNER: &str = "catalog.backup-owner";

fn io(e: std::io::Error) -> EngineError {
    EngineError::Other(e.to_string())
}

fn invalid(message: impl Into<String>) -> EngineError {
    EngineError::Other(message.into())
}

fn identity(store: &FsStore, name: &str) -> Result<Option<String>> {
    store.folder().check().map_err(io)?;
    match lightcraft_catalog::safe_file::open_regular(&store.dir().join(name), std::fs::OpenOptions::new().read(true)) {
        Ok(Some(file)) => {
            let bytes = lightcraft_catalog::safe_file::read_capped(file, 256).map_err(io)?;
            let id = String::from_utf8(bytes).map_err(|_| invalid("invalid backup identity"))?;
            if id.is_empty() || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(invalid("invalid backup identity"));
            }
            Ok(Some(id))
        }
        Ok(None) => Ok(None),
        Err(e) => Err(io(e)),
    }
}

fn put_identity(store: &mut FsStore, name: &str, id: &str) -> Result<()> {
    store.write_new_with(name, &mut |w| w.write_all(id.as_bytes())).map_err(io)?;
    store.sync().map_err(io)
}

pub(super) fn source_identity(s: &Session) -> Result<(PathBuf, String)> {
    source_identity_as(s, true)
}

pub(super) fn source_identity_existing(s: &Session) -> Result<(PathBuf, String)> {
    source_identity_as(s, false)
}

fn source_identity_as(s: &Session, create: bool) -> Result<(PathBuf, String)> {
    let lib = s.library.as_ref().filter(|l| l.on_disk).ok_or_else(|| invalid("a native library must be open"))?;
    let lock = lib.lock.as_ref().filter(|l| l.held()).ok_or_else(|| invalid("the library needs an exclusive lock"))?;
    let folder = lock.folder().ok_or_else(|| invalid("can't identify the current library folder"))?;
    let mut store = FsStore::in_folder(folder.clone());
    let id = match identity(&store, SOURCE)? {
        Some(id) => id,
        None if create => {
            let id = lightcraft_catalog::lock::LockOwner::this_process(crate::product::PROGRAM).token;
            put_identity(&mut store, SOURCE, &id)?;
            id
        }
        None => return Err(invalid("this source needs a successful manual backup before scheduling")),
    };
    Ok((std::fs::canonicalize(store.dir()).map_err(io)?, id))
}

/// Open a dedicated backup directory, without ever creating directories within or above an
/// active library. A new backup root starts empty, and existing roots require our marker.
fn target_dir(path: &Path, source: Option<&Path>, create: bool) -> Result<PathBuf> {
    let path = if path.is_absolute() { path.to_path_buf() } else { std::env::current_dir().map_err(io)?.join(path) };
    let actual = match std::fs::symlink_metadata(&path) {
        Ok(m) if m.is_dir() && !m.file_type().is_symlink() => std::fs::canonicalize(&path).map_err(io)?,
        Ok(_) => return Err(invalid("backup destination must be a real folder")),
        Err(e) if create && e.kind() == std::io::ErrorKind::NotFound => {
            let parent = path.parent().ok_or_else(|| invalid("backup destination needs a parent"))?;
            let name = path.file_name().ok_or_else(|| invalid("backup destination needs a name"))?;
            std::fs::canonicalize(parent).map_err(io)?.join(name)
        }
        Err(e) => return Err(io(e)),
    };
    if source.is_some_and(|source| actual.starts_with(source) || source.starts_with(&actual)) {
        return Err(invalid("backup and library folders must not overlap"));
    }
    if create && !actual.exists() {
        std::fs::create_dir(&actual).map_err(io)?;
    }
    let meta = std::fs::symlink_metadata(&actual).map_err(io)?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err(invalid("backup folder was replaced"));
    }
    let actual = std::fs::canonicalize(actual).map_err(io)?;
    if source.is_some_and(|source| actual.starts_with(source) || source.starts_with(&actual)) {
        return Err(invalid("backup and library folders must not overlap"));
    }
    Ok(actual)
}

pub(super) fn open_target(path: &Path, source: Option<&Path>, id: Option<&str>, create: bool) -> Result<(FsStore, LibraryLock)> {
    let dir = target_dir(path, source, create)?;
    let mut store = FsStore::open(&dir).map_err(io)?;
    // Reject unrelated folders without leaving our lock/owner files in them.
    match identity(&store, OWNER)? {
        Some(owner) if id.is_none_or(|id| id == owner) => {}
        Some(_) => return Err(invalid("this backup belongs to another library")),
        None if create => empty_destination(&dir)?,
        None => return Err(invalid("this is not a Teststrip catalog backup folder")),
    }
    let lock = crate::library::lock_in(&dir, store.folder())?;
    // Use the folder as vouched for by the lock, not a fresh path after acquisition.
    if let Some(folder) = lock.folder() {
        store = FsStore::in_folder(folder.clone());
    }
    match identity(&store, OWNER)? {
        Some(owner) if id.is_none_or(|id| id == owner) => {}
        Some(_) => return Err(invalid("this backup belongs to another library")),
        None if create => {
            empty_destination(&dir)?;
            put_identity(&mut store, OWNER, id.ok_or_else(|| invalid("missing library identity"))?)?;
        }
        None => return Err(invalid("this is not a Teststrip catalog backup folder")),
    }
    Ok((store, lock))
}

fn empty_destination(dir: &Path) -> Result<()> {
    for item in std::fs::read_dir(dir).map_err(io)? {
        let name = item.map_err(io)?.file_name();
        if name != lightcraft_catalog::lock::LOCK && name != lightcraft_catalog::lock::OWNER {
            return Err(invalid("choose a new or empty backup folder; existing files will not be overwritten"));
        }
    }
    Ok(())
}

pub(crate) fn backup_now(s: &mut Session, directory: &Path) -> Result<Value> {
    if s.archive_backup.is_some() {
        return Err(invalid("finish polling the current background catalog backup first"));
    }
    if s.interaction.is_some() {
        return Err(invalid("Finish the current edit before backing up a catalog"));
    }
    let (source, id) = source_identity(s)?;
    let (mut target, _lock) = open_target(directory, Some(&source), Some(&id), true)?;
    let _task = s.activity.start("catalogBackup", "Backing up catalog", crate::activity::Cancel::No);
    let report = s.backup_catalog_to(&mut target)?;
    Ok(json!({"directory":target.dir().display().to_string(), "backup":report, "catalogOnly":true}))
}

/// The worker owns the source lock and the durable source pin until copying has ended.
/// The session's receiver is not a write capability and may safely be dropped.
pub(crate) struct Worker {
    received: mpsc::Receiver<Result<Value>>,
    schedule: Option<super::schedule::Attempt>,
}

impl Worker {
    pub(super) fn scheduled(&self) -> bool {
        self.schedule.is_some()
    }
}

pub(crate) fn backup_background(s: &mut Session, directory: &Path) -> Result<Value> {
    backup_background_as(s, directory, None)
}

pub(super) fn backup_scheduled(s: &mut Session, directory: &Path, attempt: super::schedule::Attempt) -> Result<Value> {
    backup_background_as(s, directory, Some(attempt))
}

fn backup_background_as(s: &mut Session, directory: &Path, schedule: Option<super::schedule::Attempt>) -> Result<Value> {
    if s.archive_backup.is_some() {
        return Err(invalid("finish polling the current background catalog backup first"));
    }
    if s.interaction.is_some() {
        return Err(invalid("Finish the current edit before backing up a catalog"));
    }
    let (source, id) = if schedule.is_some() { source_identity_existing(s)? } else { source_identity(s)? };
    if schedule.as_ref().is_some_and(|a| a.source_id != id) {
        return Err(invalid("scheduled backup source identity changed"));
    }
    // A snapshot and durable source pin are the brief foreground preflight. The
    // potentially slow destination access and immutable-segment copying run later.
    let (prepared, source_lock) = s.prepare_catalog_backup()?;
    let directory = if directory.is_absolute() { directory.to_path_buf() } else { std::env::current_dir().map_err(io)?.join(directory) };
    let check = schedule.clone();
    let disk = crate::ingest::archive_disk(s);
    let task = s.activity.start("catalogBackup", "Backing up catalog", crate::activity::Cancel::No);
    let (send, received) = mpsc::channel();
    std::thread::Builder::new()
        .name("catalog-backup".into())
        .spawn(move || {
            let _source_lock = source_lock;
            task.detail(&directory.display().to_string());
            if let Some(attempt) = &check
                && let Err(error) = attempt.target.check_path(&directory, disk.as_ref())
            {
                prepared.discard();
                let _ = send.send(Err(error));
                return;
            }
            let result = match open_target(&directory, Some(&source), Some(&id), check.is_none()) {
                Ok((mut target, _target_lock)) => {
                    if let Some(attempt) = &check
                        && let Err(error) = attempt.target.check(&target, disk.as_ref())
                    {
                        prepared.discard();
                        Err(error)
                    } else {
                        prepared
                            .copy_to(&mut target)
                            .map(|report| json!({"directory":target.dir().display().to_string(),"backup":report,"catalogOnly":true}))
                            .map_err(Into::into)
                    }
                }
                Err(e) => {
                    prepared.discard();
                    Err(e)
                }
            };
            let _ = send.send(result);
        })
        .map_err(io)?;
    s.archive_backup = Some(Worker { received, schedule });
    Ok(json!({"running":true,"catalogOnly":true}))
}

pub(crate) fn backup_state(s: &mut Session, wait_ms: u64) -> Result<Value> {
    let Some(worker) = s.archive_backup.as_ref() else {
        return Ok(json!({"running":false}));
    };
    let result = match worker.received.recv_timeout(std::time::Duration::from_millis(wait_ms)) {
        Err(mpsc::RecvTimeoutError::Timeout) => return Ok(json!({"running":true,"catalogOnly":true})),
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            Err(invalid("catalog backup worker stopped; inspect retained earlier backup points before trying again"))
        }
        Ok(result) => result.map(|mut report| {
            report["running"] = json!(false);
            report
        }),
    };
    if let Some(attempt) = s.archive_backup.take().and_then(|worker| worker.schedule) {
        super::schedule::finished(s, &attempt, &result);
    }
    result
}

pub(crate) fn backups(directory: &Path) -> Result<Vec<Point>> {
    let (mut target, _lock) = open_target(directory, None, None, false)?;
    Ok(Journal::points(&mut target)?)
}

fn select_point(target: &mut FsStore, point: Option<&str>) -> Result<String> {
    if let Some(point) = point {
        return Ok(point.to_owned());
    }
    Journal::points(target)?.into_iter().next().map(|p| p.name).ok_or_else(|| invalid("no backup points"))
}

pub(crate) fn verify(directory: &Path, point: Option<&str>) -> Result<Value> {
    let (mut target, _lock) = open_target(directory, None, None, false)?;
    let point = select_point(&mut target, point)?;
    let catalog = Journal::open_point(&mut target, &point, &Arc::default())?;
    let pending_xmp = catalog.pending_xmp().count();
    Ok(json!({"point":point, "photos":catalog.len(), "verified":true, "catalogOnly":true, "pendingXmpInPoint":pending_xmp}))
}

pub(crate) fn restore(s: &mut Session, directory: &Path, point: Option<&str>) -> Result<Value> {
    let lib = s.library.as_ref().filter(|l| l.on_disk).ok_or_else(|| invalid("a native library must be open"))?;
    let source = std::fs::canonicalize(&lib.dir).map_err(io)?;
    let (mut target, _lock) = open_target(directory, Some(&source), None, false)?;
    let point = select_point(&mut target, point)?;
    let catalog = Journal::open_point(&mut target, &point, &Arc::default())?;
    // Count only pending requests in the exact selected point. Restore retires
    // these generations; neither older tombstones nor the destination's own
    // pre-switch XMP retry queue are part of this receipt.
    let pending_xmp = catalog.pending_xmp().count();
    let (photos, _) = s.restore_backup_point(None, Some(catalog))?;
    Ok(json!({"point":point, "photos":photos, "catalogOnly":true, "retiredPendingXmpFromPoint":pending_xmp}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lightcraft_catalog::{Flag, Op, Photo, PhotoId, Source};

    struct Scratch(PathBuf);
    impl Scratch {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!("teststrip-backup-{tag}-{}", std::process::id()));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn backup_commands_restore_decisions_and_keep_the_current_catalog() {
        let tmp = Scratch::new("restore");
        let dir = tmp.path().join("library");
        let backup = tmp.path().join("backup");
        let mut s = Session::new().with_fs();
        s.open_library(&dir, false).unwrap();
        let photo = Photo::new(PhotoId(1), Source::File { path: "/fixture/fake.jpg".into() }, "fake.jpg", "JPEG", 100, 100, "2026-01-01");
        s.apply_system(Op::AddPhoto { photo: Box::new(photo) }).unwrap();
        let result = s.execute("library.backupNow", &json!({"directory":backup})).unwrap();
        let point = result["backup"]["point"].as_str().unwrap().to_string();
        s.execute("photo.flag", &json!({"ids":[1],"flag":"pick"})).unwrap();
        assert_eq!(s.catalog.photo(PhotoId(1)).unwrap().flag, Flag::Pick);
        assert!(s.execute("library.restoreBackup", &json!({"directory":backup,"point":point})).is_err());
        assert_eq!(s.catalog.photo(PhotoId(1)).unwrap().flag, Flag::Pick);
        let verified = s.execute("library.verifyBackup", &json!({"directory":backup,"point":point})).unwrap();
        assert_eq!(verified["verified"], true);
        assert_eq!(verified["pendingXmpInPoint"], 0);
        let restored = s.execute("library.restoreBackup", &json!({"directory":backup,"point":point,"confirm":true})).unwrap();
        assert_eq!(restored["retiredPendingXmpFromPoint"], 0);
        assert_eq!(s.catalog.photo(PhotoId(1)).unwrap().flag, Flag::None);
        let points = s.execute("library.backupPoints", &json!({})).unwrap();
        let kept = points.as_array().unwrap().iter().find(|p| p["kept"] == true).unwrap()["name"].as_str().unwrap();
        s.execute("library.restorePoint", &json!({"point":kept,"confirm":true})).unwrap();
        assert_eq!(s.catalog.photo(PhotoId(1)).unwrap().flag, Flag::Pick);
        assert!(s.open_library(&backup, false).is_err(), "backup is not a writable working library");
    }

    #[test]
    fn external_restore_reports_only_pending_generations_from_the_selected_point() {
        let tmp = Scratch::new("restore-pending-receipt");
        let source = tmp.path().join("source");
        let backup = tmp.path().join("backup");
        let fresh = tmp.path().join("fresh");
        let first = tmp.path().join("first.png");
        let second = tmp.path().join("second.png");
        for (path, color) in [(&first, 40_u8), (&second, 150_u8)] {
            let image = lightcraft_raster::Rgba8::from_fn(24, 16, |x, y| [(x * 9) as u8, (y * 12) as u8, color, 255]);
            let png =
                lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(&image), &lightcraft_codecs::EncodeMeta::default()).unwrap();
            std::fs::write(path, png).unwrap();
        }
        let mut s = Session::new().with_fs();
        s.open_library(&source, false).unwrap();
        let imported = s.execute("library.import", &json!({"paths":[first,second],"mode":"add"})).unwrap();
        let first_id = PhotoId(imported["imported"][0].as_u64().unwrap());
        let second_id = PhotoId(imported["imported"][1].as_u64().unwrap());
        s.execute("library.xmpPreferences", &json!({"autoWrite":true,"naming":"full"})).unwrap();
        let blocked = tmp.path().join("first.png.xmp");
        std::fs::create_dir(&blocked).unwrap();
        s.execute("photo.rate", &json!({"ids":[first_id.0],"rating":2})).unwrap();
        let initial = s.catalog.xmp_pending(first_id).unwrap();
        s.execute("photo.rate", &json!({"ids":[first_id.0],"rating":5})).unwrap();
        let latest = s.catalog.xmp_pending(first_id).unwrap();
        assert!(latest > initial, "a superseded generation is not a second pending request");
        s.execute("photo.rate", &json!({"ids":[second_id.0],"rating":4})).unwrap();
        assert!(tmp.path().join("second.png.xmp").is_file(), "second photo was mirrored successfully");
        assert!(s.catalog.xmp_pending(second_id).is_none());
        assert_eq!(s.catalog.pending_xmp().count(), 1);
        let result = s.execute("library.backupNow", &json!({"directory":backup})).unwrap();
        let point = result["backup"]["point"].as_str().unwrap();
        let verified = s.execute("library.verifyBackup", &json!({"directory":backup,"point":point})).unwrap();
        assert_eq!(verified["pendingXmpInPoint"], 1);
        assert_eq!(s.catalog.xmp_pending(first_id), Some(latest), "verification does not retire the source intent");
        s.close_library().unwrap();
        // close_library saves the live session; switching that same session
        // retries its old library's pending writes before adopting the fresh
        // catalog. End the source session while the blocker still exists.
        drop(s);

        // The new destination opts into automatic mirroring, and the original is now
        // reachable with a free sidecar slot. Restoring old metadata must NOT queue
        // the historical mirror, even in this otherwise writable fixture.
        std::fs::rename(&blocked, tmp.path().join("blocker-removed")).unwrap();
        let mut s = Session::new().with_fs();
        s.open_library(&fresh, false).unwrap();
        s.execute("library.xmpPreferences", &json!({"autoWrite":true,"naming":"full","regionFrame":"stored"})).unwrap();
        assert_eq!(s.catalog.pending_xmp().count(), 0, "the fresh destination has no existing requests");
        assert!(first.is_file() && !blocked.exists(), "the historical target is reachable and unwritten immediately before restore");
        let restored = s.execute("library.restoreBackup", &json!({"directory":backup,"point":point,"confirm":true})).unwrap();
        assert_eq!(restored["retiredPendingXmpFromPoint"], 1);
        assert_eq!(restored["catalogOnly"], true);
        assert_eq!(restored["photos"], 2);
        assert_eq!(restored["point"], point);
        assert_eq!(s.catalog.photo(first_id).unwrap().rating, 5);
        assert_eq!(s.catalog.photo(second_id).unwrap().rating, 4);
        assert_eq!(s.catalog.pending_xmp().count(), 0);
        assert_eq!(s.execute("library.xmpPreferences", &json!({})).unwrap(), json!({"autoWrite":true,"naming":"full","regionFrame":"stored"}));
        assert_eq!(s.execute("library.retrySidecars", &json!({})).unwrap(), json!({"written":0,"waiting":0}));
        assert!(!blocked.exists(), "restoring a historical intent did not publish a sidecar");
        s.close_library().unwrap();
        drop(s);
        let mut s = Session::new().with_fs();
        s.open_library(&fresh, false).unwrap();
        assert_eq!(s.catalog.pending_xmp().count(), 0);
        assert_eq!(s.execute("library.retrySidecars", &json!({})).unwrap(), json!({"written":0,"waiting":0}));
        assert!(!blocked.exists());

        // The immutable input point retains the original request, not the receipt.
        assert_eq!(s.execute("library.verifyBackup", &json!({"directory":backup,"point":point})).unwrap()["pendingXmpInPoint"], 1);
    }

    #[test]
    fn backup_refuses_overlap_and_unrelated_nonempty_folder() {
        let tmp = Scratch::new("overlap");
        let dir = tmp.path().join("library");
        let other = tmp.path().join("unrelated");
        std::fs::create_dir(&other).unwrap();
        std::fs::write(other.join("notes.txt"), "keep").unwrap();
        let mut s = Session::new().with_fs();
        s.open_library(&dir, false).unwrap();
        let nested = dir.join("backup");
        assert!(s.execute("library.backupNow", &json!({"directory":nested})).is_err());
        assert!(!nested.exists());
        assert!(s.execute("library.backupNow", &json!({"directory":other})).is_err());
        assert!(!other.join(lightcraft_catalog::lock::LOCK).exists());
        assert_eq!(std::fs::read_to_string(other.join("notes.txt")).unwrap(), "keep");
    }

    #[test]
    fn background_catalog_backup_keeps_its_source_after_switching_libraries() {
        let tmp = Scratch::new("background-switch");
        let dir = tmp.path().join("library");
        let backup = tmp.path().join("backup");
        let mut s = Session::new().with_fs();
        s.open_library(&dir, false).unwrap();
        let photo = Photo::new(PhotoId(1), Source::File { path: "/fixture/background.jpg".into() }, "background.jpg", "JPEG", 100, 100, "fixture");
        s.apply_system(Op::AddPhoto { photo: Box::new(photo) }).unwrap();
        assert_eq!(s.execute("library.backupNow", &json!({"directory":backup,"background":true})).unwrap()["running"], true);
        s.execute("photo.flag", &json!({"ids":[1],"flag":"pick"})).unwrap();
        s.open_library(tmp.path().join("other"), false).unwrap();
        let mut report = None;
        for _ in 0..20 {
            let state = s.execute("library.backupState", &json!({"waitMs":2000})).unwrap();
            if state["running"] == false {
                report = Some(state);
                break;
            }
        }
        let report = report.expect("background backup finished");
        assert_eq!(report["backup"]["photos"], 1);
        let point = report["backup"]["point"].as_str().unwrap();
        let mut saved = FsStore::open(&backup).unwrap();
        let catalog = Journal::open_point(&mut saved, point, &Arc::default()).unwrap();
        assert_eq!(catalog.photo(PhotoId(1)).unwrap().flag, Flag::None);
        assert!(s.catalog.is_empty());
    }
    #[cfg(unix)]
    #[test]
    fn a_read_only_backup_segment_folder_cannot_destroy_an_earlier_point() {
        use std::os::unix::fs::PermissionsExt;
        struct Permission(std::path::PathBuf);
        impl Drop for Permission {
            fn drop(&mut self) {
                let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o700));
            }
        }

        let tmp = Scratch::new("read-only");
        let dir = tmp.path().join("library");
        let backup = tmp.path().join("backup");
        let mut s = Session::new().with_fs();
        s.open_library(&dir, true).unwrap();
        let first = s.execute("library.backupNow", &json!({"directory":backup})).unwrap();
        let point = first["backup"]["point"].as_str().unwrap();
        let segments = backup.join(lightcraft_catalog::SEGMENTS_FOLDER);
        let _permission = Permission(segments.clone());
        std::fs::set_permissions(&segments, std::fs::Permissions::from_mode(0o500)).unwrap();
        if std::fs::File::create(segments.join("probe")).is_ok() {
            lightcraft_testkit::skip!(System, "this process can write to a read-only folder");
            return;
        }
        assert!(s.execute("library.backupNow", &json!({"directory":backup})).is_err());
        assert_eq!(s.execute("library.verifyBackup", &json!({"directory":backup,"point":point})).unwrap()["verified"], true);
    }
    #[test]
    fn explicit_mending_reports_the_lost_photos_and_shows_the_survivors() {
        let tmp = Scratch::new("mend");
        let dir = tmp.path().join("damaged");
        let store = FsStore::open(&dir).unwrap();
        let lock = crate::library::lock_in(&dir, store.folder()).unwrap();
        let policy = lightcraft_catalog::SnapshotPolicy { inline_settings: 0, ..Default::default() };
        let (mut journal, mut catalog, _) = Journal::open_with(Box::new(store), policy, &Arc::default(), || {
            Err(lightcraft_catalog::CatalogError::Invalid("no old denoise settings".into()))
        })
        .unwrap();
        for id in [1, 4097] {
            let name = format!("{id}.jpg");
            let photo = Photo::new(PhotoId(id), Source::File { path: format!("/fixture/{name}") }, &name, "JPEG", 100, 100, "2026-01-01");
            let op = Op::AddPhoto { photo: Box::new(photo) };
            catalog.apply(op.clone()).unwrap();
            journal.append(&[op]).unwrap();
        }
        journal.snapshot(&catalog).unwrap();
        journal.flush().unwrap();
        drop(journal);
        drop(lock);
        let lost = std::fs::read_dir(dir.join(lightcraft_catalog::SEGMENTS_FOLDER))
            .unwrap()
            .map(|entry| entry.unwrap())
            .find(|entry| entry.file_name().to_string_lossy().starts_with("000001-"))
            .unwrap();
        std::fs::remove_file(lost.path()).unwrap();
        let mut s = Session::new().with_fs();
        let points = s.execute("library.backupPoints", &json!({"path":dir})).unwrap();
        assert!(points.as_array().unwrap().iter().any(|p| p["missing"] == 1));
        assert!(s.execute("library.openMended", &json!({"path":dir})).is_err());
        assert!(s.library.is_none());
        let result = s.execute("library.openMended", &json!({"path":dir,"confirm":true})).unwrap();
        assert_eq!(result["lost"][0]["gone"], 1);
        assert_eq!(s.catalog.len(), 1);
        assert!(s.catalog.photo(PhotoId(1)).is_some());
        let info = s.execute("library.info", &json!({})).unwrap();
        assert_eq!(info["load"]["lost"][0]["gone"], 1);
    }
}
