//! Adding an archive in place, from drives made up for the test and from real files.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use lightcraft_catalog::{MediaKind, Op, PhotoId, Source};
use serde_json::{Value, json};

use super::disk::{Disk, Files, Probed, Refusal, Stat, Why};
use super::hashing::{self, Hashed, Throttle};
use super::volume::{Kind, Volume};
use super::{Arrivals, Reading};
use crate::Session;
use crate::media::ProbeInfo;
use crate::tests::TestDir;
use crate::walk::{LeaveOut, Listed, Streamed};

/// Drives in memory: folders, the names in them, and what goes wrong with them.
#[derive(Default)]
struct Drives {
    folders: BTreeMap<PathBuf, Vec<String>>,
    /// Files that hold the same bytes as another.
    copies: HashMap<PathBuf, PathBuf>,
    /// Files changed since: another age.
    touched: Mutex<HashSet<PathBuf>>,
    refused: Mutex<HashMap<PathBuf, Why>>,
    /// Reads below these never return, until `released`.
    hangs: Mutex<Vec<PathBuf>>,
    released: Condvar,
    /// The drive below this was taken away.
    gone: Mutex<Option<PathBuf>>,
    remounted: AtomicBool,
    volatile: AtomicBool,
    change_during_probe: AtomicBool,
    /// Each header takes this long to read.
    takes: Duration,
    asked: AtomicU64,
    probed: AtomicU64,
}

impl Drives {
    /// `folders` folders under `root` of `files` photos each.
    fn tree(root: &str, folders: usize, files: usize) -> Drives {
        let names: Vec<String> = (0..files).map(|n| format!("IMG_{n:05}.JPG")).collect();
        let folders = (0..folders).map(|n| (Path::new(root).join(format!("{:03}/{:03}", n / 100, n % 100)), names.clone()));
        Drives { folders: folders.collect(), ..Default::default() }
    }

    fn and(mut self, other: Drives) -> Drives {
        self.folders.extend(other.folders);
        self
    }

    fn away(&self, path: &Path) -> bool {
        self.gone.lock().unwrap().as_ref().is_some_and(|g| path.starts_with(g))
    }

    fn wait_if_it_hangs(&self, path: &Path) {
        let mut hangs = self.hangs.lock().unwrap();
        while hangs.iter().any(|h| path.starts_with(h)) {
            hangs = self.released.wait(hangs).unwrap();
        }
    }

    fn release(&self) {
        self.hangs.lock().unwrap().clear();
        self.released.notify_all();
    }

    fn content<'a>(&'a self, path: &'a Path) -> &'a Path {
        self.copies.get(path).map_or(path, PathBuf::as_path)
    }
}

impl Disk for Drives {
    fn volume(&self, dir: &Path) -> Volume {
        let top = dir.components().nth(1).map(|c| c.as_os_str().to_string_lossy().into_owned()).unwrap_or_default();
        Volume { key: top.clone(), name: top, kind: Kind::Solid }
    }

    fn mark(&self, root: &Path) -> Option<String> {
        (!self.away(root)).then(|| {
            if self.volatile.load(Ordering::Relaxed) {
                "volatile:test".into()
            } else if self.remounted.load(Ordering::Relaxed) {
                "test:2".into()
            } else {
                "test:1".into()
            }
        })
    }

    fn walk(&self, root: &Path, _: Option<&Path>, leave_out: &LeaveOut, each: &mut dyn FnMut(Streamed) -> bool) {
        let _ = leave_out;
        if self.remounted.load(Ordering::Relaxed) {
            return;
        }
        for (dir, names) in self.folders.iter().filter(|(d, _)| d.starts_with(root)) {
            let step = if self.away(dir) {
                Streamed::Unreadable(dir.clone(), io::Error::other("no such device"))
            } else {
                Streamed::Folder(Listed { dir: dir.clone(), files: names.iter().map(Into::into).collect(), complete: true, ..Default::default() })
            };
            if !each(Streamed::Listing(dir.clone(), 0)) || !each(step) {
                return;
            }
        }
    }

    fn stat(&self, path: &Path) -> io::Result<Stat> {
        self.asked.fetch_add(1, Ordering::Relaxed);
        let (dir, name) = (path.parent().unwrap(), path.file_name().unwrap().to_str().unwrap());
        if self.away(path) || !self.folders.get(dir).is_some_and(|names| names.iter().any(|n| n == name)) {
            return Err(io::ErrorKind::NotFound.into());
        }
        Ok(Stat { size: 1000, modified: Some(if self.touched.lock().unwrap().contains(path) { 7 } else { 5 }) })
    }

    fn probe(&self, path: &Path, _: &Reading) -> Result<Probed, Refusal> {
        self.probed.fetch_add(1, Ordering::Relaxed);
        self.wait_if_it_hangs(path);
        if !self.takes.is_zero() {
            std::thread::sleep(self.takes);
        }
        if let Some(why) = self.refused.lock().unwrap().get(path) {
            return Err(Refusal::new(*why, "made up"));
        }
        if self.change_during_probe.load(Ordering::Relaxed) {
            self.touched.lock().unwrap().insert(path.to_path_buf());
        }
        let info = ProbeInfo { width: 60, height: 40, format: "JPEG".into(), kind: MediaKind::Image, file_size: 1000, ..Default::default() };
        Ok(Probed { info, quick_hash: self.content(path).to_string_lossy().into_owned(), read: 1000 })
    }

    fn alike(&self, a: &Path, b: &Path, _: &Reading) -> io::Result<bool> {
        Ok(self.content(a) == self.content(b))
    }
}

fn session(drives: &Arc<Drives>) -> Session {
    let mut s = Session::new();
    s.clock = Box::new(|| "2026-12-01T10:00:00".to_string());
    s.ingest_from(Arc::clone(drives) as Arc<dyn Disk>, Duration::from_millis(60), Duration::from_millis(250));
    s
}

fn run(s: &mut Session, command: &str, params: Value) -> Value {
    s.execute(command, &params).unwrap_or_else(|e| panic!("{command}: {e}"))
}

fn n(v: &Value, key: &str) -> u64 {
    v[key].as_u64().unwrap_or_else(|| panic!("no `{key}` in {v}"))
}

fn assert_adds_up(v: &Value) {
    let waiting = v["waiting"].as_u64().unwrap_or(0);
    assert_eq!(n(v, "found"), n(v, "added") + n(v, "here") + n(v, "refused") + waiting, "{v}");
}

/// Pump until the import is over, checking the count all the way. Returns the last state.
fn drive(s: &mut Session) -> Value {
    let begun = Instant::now();
    while run(s, "ingest.pump", json!({}))["active"] == true {
        assert_adds_up(&run(s, "ingest.state", json!({})));
        assert!(begun.elapsed() < Duration::from_secs(120), "{}", run(s, "ingest.state", json!({})));
        std::thread::sleep(Duration::from_millis(1));
    }
    let last = run(s, "ingest.state", json!({}))["last"].clone();
    assert_adds_up(&last);
    last
}

/// What the library holds, whatever the order it came in.
fn holdings(s: &Session) -> BTreeSet<String> {
    let album = |id| s.catalog.albums().filter(|a| a.photos.contains(&id)).map(|a| a.name.clone()).collect::<Vec<_>>();
    let photo = |p: &lightcraft_catalog::Photo| {
        let Source::File { path } = &p.source else { panic!("not a file") };
        format!("{path} {:?} {:?} {} {:?} {:?}", p.quick_hash, p.modified, p.imported, p.meta.keywords, album(p.id))
    };
    s.catalog.photos().map(|p| photo(p)).collect()
}

/// Given a folder that was added, when it is added again, then every file costs one question to the drive and no read, and
/// is counted as here; one that changed since is named.
#[test]
fn a_second_time_costs_one_question_per_file() {
    let drives = Arc::new(Drives::tree("/a", 20, 30));
    let mut s = session(&drives);
    let first = run(&mut s, "ingest.start", json!({"paths": ["/a"], "wait": true}));
    assert_eq!((n(&first["last"], "found"), n(&first["last"], "added")), (600, 600));
    let changed = Path::new("/a/000/003/IMG_00004.JPG").to_path_buf();
    drives.touched.lock().unwrap().insert(changed.clone());
    let before = (drives.asked.load(Ordering::Relaxed), drives.probed.load(Ordering::Relaxed));
    let id = run(&mut s, "ingest.start", json!({"paths": ["/a"], "wait": true}))["id"].clone();
    let report = run(&mut s, "ingest.report", json!({"id": id}));
    assert_eq!((n(&report, "found"), n(&report, "here"), n(&report, "added")), (600, 600, 0));
    assert_eq!(report["changedFiles"], json!([changed]));
    assert_eq!(drives.probed.load(Ordering::Relaxed), before.1);
    // (and one for the folder that was chosen)
    assert!(drives.asked.load(Ordering::Relaxed) - before.0 <= 601);
    assert_eq!(s.catalog.len(), 600);
}

/// Given files with the same bytes in several places, when they are added, then the first in the order of the folders is
/// the photo, the others are named as its copies, and that is so whichever read ends first.
#[test]
fn copies_are_counted_and_named() {
    let mut drives = Drives::tree("/a", 4, 50);
    let first = Path::new("/a/000/000");
    drives.copies = (0..50).map(|n| (format!("IMG_{n:05}.JPG"), first)).map(|(n, f)| (Path::new("/a/000/002").join(&n), f.join(&n))).collect();
    let mut s = session(&Arc::new(drives));
    let id = run(&mut s, "ingest.start", json!({"paths": ["/a"], "keywords": ["archive"]}))["id"].clone();
    let last = drive(&mut s);
    assert_eq!((n(&last, "found"), n(&last, "added"), n(&last, "copies")), (200, 150, 50));
    let report = run(&mut s, "ingest.report", json!({"id": id}));
    let copies = report["copyFiles"].as_array().unwrap();
    assert!(copies.iter().all(|c| c["path"].as_str().unwrap().replace("/002/", "/000/") == c["of"].as_str().unwrap()), "{copies:?}");
    assert!(s.catalog.photos().all(|p| p.meta.keywords == ["archive"] && p.imported == "2026-12-01T10:00:00"));
}

/// Given an import and an edit after it, when both are undone and done again, then one step takes out exactly what the
/// import added, and one brings it back as it was.
#[test]
fn an_import_is_one_step() {
    let mut s = session(&Arc::new(Drives::tree("/a", 3, 40).and(Drives::tree("/b", 1, 10))));
    run(&mut s, "ingest.start", json!({"paths": ["/b"], "wait": true}));
    let before = holdings(&s);
    let album = run(&mut s, "album.create", json!({"name": "Archive", "ids": []}))["id"].clone();
    let id = run(&mut s, "ingest.start", json!({"paths": ["/a"], "album": album, "wait": true}))["id"].clone();
    let after = holdings(&s);
    assert_eq!(after.len(), before.len() + 120);
    assert_eq!(after.iter().filter(|h| h.contains("Archive")).count(), 120);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(holdings(&s), before);
    let status = |s: &mut Session| run(s, "ingest.report", json!({"id": id}))["status"].clone();
    assert_eq!(status(&mut s), "undone");
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(holdings(&s), after);
    assert_eq!(status(&mut s), "finished");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(holdings(&s), before);
}

/// Given an import under way, when it is undone, then it ends and nothing of it stays.
#[test]
fn undoing_an_import_under_way_ends_it() {
    let mut drives = Drives::tree("/a", 20, 50);
    drives.takes = Duration::from_millis(5);
    let mut s = session(&Arc::new(drives));
    run(&mut s, "ingest.start", json!({"paths": ["/a"]}));
    while s.catalog.is_empty() {
        run(&mut s, "ingest.pump", json!({}));
    }
    assert!(s.catalog.len() < 1000);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(run(&mut s, "ingest.pump", json!({}))["active"], false);
    assert!(s.catalog.is_empty());
}

/// Given a drive whose reads never return beside one that works, when both are added, then the photos of the one that works
/// are all added, the state names what hangs, the import ends as interrupted, and goes on when the drive answers again.
#[test]
fn a_drive_that_never_answers_holds_up_no_other() {
    let drives = Drives::tree("/good", 10, 40).and(Drives::tree("/bad", 10, 40));
    *drives.hangs.lock().unwrap() = vec!["/bad".into()];
    let drives = Arc::new(drives);
    let mut s = session(&drives);
    let id = run(&mut s, "ingest.start", json!({"paths": ["/bad", "/good"]}))["id"].clone();
    let mut named = false;
    let mut last = Value::Null;
    while last["active"] != false {
        run(&mut s, "ingest.pump", json!({}));
        last = run(&mut s, "ingest.state", json!({}));
        let drives = last["drives"].as_array().cloned().unwrap_or_default();
        named |= drives.iter().any(|d| d["name"] == "bad" && d["stuck"][0]["path"].as_str().is_some_and(|p| p.starts_with("/bad")));
    }
    assert!(named, "what hangs is said while it hangs");
    let report = run(&mut s, "ingest.report", json!({"id": id}));
    assert_eq!(report["status"], "interrupted");
    assert!(report["why"].as_str().unwrap().contains("bad"), "{report}");
    assert_eq!((s.catalog.len(), n(&report, "refused")), (400, 0));
    drives.release();
    let done = run(&mut s, "ingest.resume", json!({"wait": true}));
    assert_eq!((done["last"]["status"].as_str(), n(&done["last"], "added"), s.catalog.len()), (Some("finished"), 800, 800));
}

/// Given one file on a drive that hangs, when its folder is added, then the others are added, the one is refused with a
/// reason, and trying again adds it once it can be read.
#[test]
fn one_file_that_hangs_is_refused_and_can_be_tried_again() {
    let bad = PathBuf::from("/a/000/001/IMG_00007.JPG");
    let drives = Drives::tree("/a", 5, 40);
    *drives.hangs.lock().unwrap() = vec![bad.clone()];
    drives.refused.lock().unwrap().insert("/a/000/002/IMG_00001.JPG".into(), Why::Damaged);
    let drives = Arc::new(drives);
    let mut s = session(&drives);
    let id = run(&mut s, "ingest.start", json!({"paths": ["/a"]}))["id"].clone();
    let last = drive(&mut s);
    assert_eq!((last["status"].as_str(), n(&last, "added"), n(&last, "refused")), (Some("finished"), 198, 2));
    let report = run(&mut s, "ingest.report", json!({"id": id}));
    let why: HashMap<&str, &str> =
        report["refusedFiles"].as_array().unwrap().iter().map(|r| (r["path"].as_str().unwrap(), r["why"].as_str().unwrap())).collect();
    assert_eq!(why[bad.to_str().unwrap()], "noAnswer");
    drives.release();
    let again = run(&mut s, "ingest.retry", json!({"id": id, "wait": true}));
    assert_eq!(n(&again, "again"), 2);
    let last = &again["last"];
    assert_eq!((n(last, "found"), n(last, "added"), n(last, "refused")), (200, 199, 1));
    assert!(run(&mut s, "ingest.report", json!({"id": id, "format": "text"}))["text"].as_str().unwrap().contains("damaged"));
}

/// Given a drive that is taken away while it is read, when the import ends, then its files are not refused but left, and
/// are added once it is back.
#[test]
fn a_drive_taken_away_is_gone_on_with_when_it_is_back() {
    let mut drives = Drives::tree("/usb", 30, 40);
    drives.takes = Duration::from_millis(5);
    let drives = Arc::new(drives);
    let mut s = session(&drives);
    run(&mut s, "ingest.start", json!({"paths": ["/usb"]}));
    while s.catalog.len() < 100 {
        run(&mut s, "ingest.pump", json!({}));
    }
    *drives.gone.lock().unwrap() = Some("/usb".into());
    let last = drive(&mut s);
    assert_eq!((last["status"].as_str(), n(&last, "refused"), n(&last, "unreadableFolders")), (Some("interrupted"), 0, 0));
    *drives.gone.lock().unwrap() = None;
    let done = run(&mut s, "ingest.resume", json!({"wait": true}));
    assert_eq!((n(&done["last"], "added"), s.catalog.len()), (1200, 1200));
}

/// Given an import that is paused, then nothing more is read until it is resumed, and an import asked for meanwhile waits
/// for its turn.
#[test]
fn an_import_pauses_and_the_next_waits_for_it() {
    let mut drives = Drives::tree("/a", 10, 50).and(Drives::tree("/b", 2, 10));
    drives.takes = Duration::from_millis(1);
    let drives = Arc::new(drives);
    let mut s = session(&drives);
    let first = run(&mut s, "ingest.start", json!({"paths": ["/a"]}))["id"].clone();
    let second = run(&mut s, "ingest.start", json!({"paths": ["/b"]}))["id"].clone();
    assert_eq!(run(&mut s, "ingest.state", json!({}))["next"], json!([second]));
    assert_eq!(run(&mut s, "ingest.pause", json!({}))["paused"], true);
    // (the files in hand are read to their end)
    std::thread::sleep(Duration::from_millis(50));
    let read = drives.probed.load(Ordering::Relaxed);
    for _ in 0..50 {
        assert_eq!(run(&mut s, "ingest.pump", json!({}))["active"], true);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(drives.probed.load(Ordering::Relaxed), read);
    assert_eq!(run(&mut s, "ingest.resume", json!({}))["id"], first);
    drive(&mut s);
    assert_eq!(s.catalog.len(), 520);
    let all = run(&mut s, "ingest.sessions", json!({}));
    assert!(all["sessions"].as_array().unwrap().iter().all(|i| i["status"] == "finished"), "{all}");
}

/// Given photos that come in another way while an import is under way, then none of them is added twice; and photos so far
/// only looked at in Local become part of the library.
#[test]
fn photos_already_here_or_in_local_are_not_added_twice() {
    let mut s = session(&Arc::new(Drives::tree("/a", 2, 100)));
    let photo = |s: &mut Session, n: usize, local: bool| {
        let (id, name) = (s.catalog.alloc_photo_id(), format!("IMG_{n:05}.JPG"));
        let mut p = lightcraft_catalog::Photo::new(id, Source::File { path: format!("/a/000/000/{name}") }, &name, "JPEG", 60, 40, "then");
        (p.local, p.file_size) = (local, 1000);
        s.apply_system(Op::AddPhoto { photo: Box::new(p) }).unwrap();
        id
    };
    let local = photo(&mut s, 1, true);
    run(&mut s, "ingest.start", json!({"paths": ["/a"]}));
    photo(&mut s, 60, false);
    let last = drive(&mut s);
    assert_eq!((n(&last, "added"), n(&last, "here"), s.catalog.len()), (199, 1, 200));
    assert!(!s.catalog.photo(local).unwrap().local);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.catalog.len(), 2);
    assert!(s.catalog.photo(local).unwrap().local, "undoing puts it back in Local");
}

/// Given a grid on screen while photos arrive in many commits, then it is worked out anew about twice a second and not for
/// each commit, shows an edit at once, and everything when the import is over.
#[test]
fn a_view_is_not_worked_out_for_every_commit() {
    let mut drives = Drives::tree("/a", 40, 50);
    drives.takes = Duration::from_millis(8);
    let mut s = session(&Arc::new(drives));
    run(&mut s, "ingest.start", json!({"paths": ["/a"]}));
    let begun = Instant::now();
    let (from, mut commits) = (s.view_worked_out + s.view_followed, 0);
    let mut revision = s.catalog.revision;
    while run(&mut s, "ingest.pump", json!({}))["active"] == true {
        s.visible();
        commits += u32::from(s.catalog.revision != revision);
        revision = s.catalog.revision;
        std::thread::sleep(Duration::from_millis(1));
    }
    let views = s.view_worked_out + s.view_followed - from;
    let most = begun.elapsed().as_millis() / super::SHOW_EVERY.as_millis() + 3;
    assert!(u128::from(views) <= most && views < u64::from(commits), "{views} views in {:?}, {commits} commits", begun.elapsed());
    assert_eq!(s.visible().len(), 2000);
}

/// Exercise the production incremental Listing path, not just Arrivals in
/// isolation: the first published view must start the coalescing interval.
#[test]
fn incremental_listing_publication_stamps_arrivals_and_foreign_edits_bypass_coalescing() {
    let mut s = session(&Arc::new(Drives::tree("/a", 1, 2)));
    assert!(s.visible().is_empty());
    let arrive = |s: &mut Session, name: &str| {
        let id = s.catalog.alloc_photo_id();
        let photo = lightcraft_catalog::Photo::new(id, Source::File { path: format!("/a/{name}") }, name, "JPEG", 60, 40, "then");
        let before = s.catalog.revision;
        s.apply_system(Op::AddPhoto { photo: Box::new(photo) }).unwrap();
        s.ingest.arrivals.note(before, s.catalog.revision);
        id
    };
    let first = arrive(&mut s, "first.jpg");
    assert_eq!(s.visible(), &[first]);
    assert!(s.visible_listing.is_some(), "ordinary source uses incremental Listing");
    assert!(s.ingest.arrivals.shown.is_some(), "actual publication starts the arrival timer");
    let published = s.visible_key.as_ref().unwrap().0;
    let views = s.view_followed + s.view_worked_out;
    let second = arrive(&mut s, "second.jpg");
    assert_eq!(s.visible(), &[first], "an immediately arriving photo waits for the next publication");
    assert_eq!(s.visible_key.as_ref().unwrap().0, published);
    assert_eq!(s.view_followed + s.view_worked_out, views);

    // A non-import metadata edit cannot be deferred by an arrivals window.
    s.apply_system(Op::SetFlag { id: first, flag: lightcraft_catalog::Flag::Pick }).unwrap();
    assert_eq!(s.visible().len(), 2);
    assert!(s.visible().contains(&second));
    assert_eq!(s.visible_key.as_ref().unwrap().0, s.catalog.revision);
}

#[test]
fn an_edit_among_arriving_photos_is_shown_at_once() {
    let mut a = Arrivals::default();
    a.note(10, 11);
    assert!(!a.can_wait(10, 11), "the first photos show at once");
    a.show();
    a.note(11, 12);
    assert!(a.can_wait(10, 12) && a.can_wait(11, 12));
    assert!(!a.can_wait(11, 13), "13 was somebody else's change");
    a.note(13, 14);
    assert!(!a.can_wait(12, 14), "and is still not shown at 14");
    assert!(a.can_wait(13, 14));
}

/// Given a library that grows from nothing to 200,000 photos, when they are added, then the last tens of thousands go
/// about as fast as the first: nothing in a commit looks through the library.
#[test]
fn two_hundred_thousand_photos_are_added_at_a_steady_rate() {
    const LOT: usize = 10_000;
    let mut s = session(&Arc::new(Drives::tree("/a", 1000, 200)));
    run(&mut s, "ingest.start", json!({"paths": ["/a"]}));
    let mut lots = vec![Instant::now()];
    while run(&mut s, "ingest.pump", json!({"budgetMs": 100}))["active"] == true {
        if s.catalog.len() >= lots.len() * LOT {
            lots.push(Instant::now());
        }
    }
    assert_eq!(s.catalog.len(), 200_000);
    let mut took: Vec<Duration> = lots.windows(2).map(|w| w[1] - w[0]).collect();
    println!("seconds for each {LOT}: {:.2?}", took.iter().map(Duration::as_secs_f32).collect::<Vec<_>>());
    let median = |part: &mut [Duration]| {
        part.sort_unstable();
        part[part.len() / 2]
    };
    let last = took.split_off(took.len() - 6);
    let (first, last) = (median(&mut took[..6]), median(&mut last.clone()));
    assert!(last < first * 3, "{first:?} for {LOT} at the start, {last:?} at the end");
}

/// The work bound is for admitted records, independent of machine speed.
fn guarded_repeated_basename_ingest(existing_parents: bool) -> (crate::originals::SourceAdmissionWork, u64, u64) {
    const NAMES: usize = 16;
    const RETAINED_DIRS: usize = 32;
    const NEW_DIRS: usize = 6;
    let dir = TestDir::new("ingest-custody-work");
    let incoming = dir.join("incoming");
    let drives = Arc::new(Drives::tree(incoming.to_str().unwrap(), NEW_DIRS, NAMES));
    if existing_parents {
        for folder in drives.folders.keys() {
            std::fs::create_dir_all(folder).unwrap();
        }
    }
    let mut s = session(&drives);
    let mut ops = Vec::new();
    for folder in 0..RETAINED_DIRS {
        let parent = dir.join(format!("retained/{folder:03}"));
        if existing_parents {
            std::fs::create_dir_all(&parent).unwrap();
        }
        for n in 0..NAMES {
            let name = format!("IMG_{n:05}.JPG");
            let path = parent.join(&name).to_str().unwrap().to_owned();
            let id = s.catalog.alloc_photo_id();
            let mut p = lightcraft_catalog::Photo::new(id, Source::File { path }, &name, "JPEG", 60, 40, "then");
            // Distinct from the fake drive's 1000-byte files: no name/size
            // twin compare is needed. No source file bytes are authored/read.
            p.file_size = 777;
            ops.push(Op::AddPhoto { photo: Box::new(p) });
        }
    }
    s.apply_system(Op::Batch { ops }).unwrap();

    let _ = crate::originals::take_source_admission_work();
    run(&mut s, "ingest.start", json!({"paths": [incoming]}));
    let last = drive(&mut s);
    let work = crate::originals::take_source_admission_work();
    let added = (NEW_DIRS * NAMES) as u64;
    assert_eq!((n(&last, "added"), n(&last, "refused")), (added, 0));
    assert_eq!(s.catalog.len(), RETAINED_DIRS * NAMES + NEW_DIRS * NAMES);
    (work, added, (RETAINED_DIRS + NEW_DIRS) as u64)
}

fn assert_repeated_name_admission_work(existing_parents: bool) {
    let (work, added, max_parent_dirs) = guarded_repeated_basename_ingest(existing_parents);
    // A new path gets checked at both settlement and commit. Count only
    // nonempty real owner scopes; a future implementation cannot increase
    // its allowance by inventing one internal scope per candidate.
    assert_eq!(work.queries, 2 * added, "{work:?}");
    assert!((1..=work.queries).contains(&work.nonempty_scopes), "{work:?}");
    // Existing parents: at most one recorded-directory observation per
    // owner scope, plus one target-parent observation per query. Missing
    // parents need only the target observation and exact lexical lookup.
    let identity_budget = work.queries + if existing_parents { max_parent_dirs * work.nonempty_scopes } else { 0 };
    assert!(
        work.candidate_visits <= 8 * added && work.parent_identity_reads <= identity_budget,
        "{work:?} while adding {added} paths; existing parents {existing_parents}; candidate cap {}, metadata cap {identity_budget}",
        8 * added
    );
    // Account raw directory enumeration independently of metadata. The
    // distinct real parents in this fixture have no unrelated aliases,
    // so a dense sweep is at most once per owner scope, plus one matching
    // raw parent lookup per query.
    let directory_budget = if existing_parents { max_parent_dirs * work.nonempty_scopes + work.queries } else { 0 };
    assert!(work.parent_directory_visits <= directory_budget, "{work:?}; directory enumeration cap {directory_budget}");
}

#[test]
fn repeated_basenames_in_existing_directories_have_bounded_custody_candidate_work() {
    assert_repeated_name_admission_work(true);
}

#[test]
fn repeated_basenames_in_missing_directories_have_bounded_custody_candidate_work() {
    assert_repeated_name_admission_work(false);
}

/// The owner checks the alias again when it actually publishes its batch.
/// A filesystem retarget between settle and commit is not a race with a
/// test timer: the fixture supplies the outcome to the actual settle path.
#[cfg(unix)]
fn staged_import_alias_case(retarget: bool) {
    let dir = TestDir::new("ingest-stage-alias");
    let retained = dir.join("retained");
    let unrelated = dir.join("unrelated");
    let alias = dir.join("chosen");
    std::fs::create_dir_all(&retained).unwrap();
    std::fs::create_dir_all(&unrelated).unwrap();
    std::os::unix::fs::symlink(&unrelated, &alias).unwrap();
    let name = "IMG_00000.JPG";
    let retained_path = retained.join(name).to_str().unwrap().to_owned();
    let target = alias.join(name);
    let folder = alias.to_str().unwrap().to_owned();
    let drives = Arc::new(Drives::default());
    let mut s = session(&drives);
    let id = s.catalog.alloc_photo_id();
    let p = lightcraft_catalog::Photo::new(id, Source::File { path: retained_path.clone() }, name, "JPEG", 60, 40, "then");
    s.apply_system(Op::AddPhoto { photo: Box::new(p) }).unwrap();
    assert!(s.check_in_place_new_path(&target, None).is_ok());

    run(&mut s, "ingest.start", json!({"paths": [alias]}));
    let mut active = s.ingest.run.take().unwrap();
    assert_eq!(active.stage_custody_fixture(&mut s, &target).unwrap(), 1);
    assert_eq!(s.catalog.len(), 1, "settlement did not publish a photo");

    if retarget {
        std::fs::remove_file(&alias).unwrap();
        std::os::unix::fs::symlink(&retained, &alias).unwrap();
    }
    active.commit(&mut s, false).unwrap();
    let line = active.account().folders.get(&folder).unwrap();
    assert_eq!(line.files, 1);
    assert_eq!(s.catalog.photo(id).unwrap().library_file(), Some(retained_path.as_str()));
    if retarget {
        assert_eq!((line.added, line.refused.len(), s.catalog.len()), (0, 1, 1));
        assert!(line.refused[0].detail.contains("already claimed"), "{:?}", line.refused);
    } else {
        assert_eq!((line.added, line.refused.len(), s.catalog.len()), (1, 0, 2));
        assert!(s.catalog.photos().any(|p| p.library_file() == target.to_str()));
    }
}

#[cfg(unix)]
#[test]
fn staged_import_refuses_parent_alias_retargeted_after_settlement() {
    staged_import_alias_case(true);
}

#[cfg(unix)]
#[test]
fn staged_import_accepts_parent_alias_that_still_points_to_unrelated_directory() {
    staged_import_alias_case(false);
}

/// The identical boundary must detect a retained recorded parent that
/// becomes the alias, not merely an incoming alias that changes its target.
#[cfg(unix)]
fn staged_import_recorded_alias_case(retarget: bool) {
    let dir = TestDir::new("ingest-stage-recorded-alias");
    let incoming = dir.join("incoming");
    let unrelated = dir.join("unrelated");
    let recorded_alias = dir.join("recorded");
    std::fs::create_dir_all(&incoming).unwrap();
    std::fs::create_dir_all(&unrelated).unwrap();
    std::os::unix::fs::symlink(&unrelated, &recorded_alias).unwrap();
    let name = "IMG_00000.JPG";
    let retained_path = recorded_alias.join(name).to_str().unwrap().to_owned();
    let target = incoming.join(name);
    let folder = incoming.to_str().unwrap().to_owned();
    let drives = Arc::new(Drives::default());
    let mut s = session(&drives);
    let id = s.catalog.alloc_photo_id();
    let p = lightcraft_catalog::Photo::new(id, Source::File { path: retained_path.clone() }, name, "JPEG", 60, 40, "then");
    s.apply_system(Op::AddPhoto { photo: Box::new(p) }).unwrap();
    assert!(s.check_in_place_new_path(&target, None).is_ok());

    run(&mut s, "ingest.start", json!({"paths": [incoming]}));
    let mut active = s.ingest.run.take().unwrap();
    assert_eq!(active.stage_custody_fixture(&mut s, &target).unwrap(), 1);
    assert_eq!(s.catalog.len(), 1);

    if retarget {
        std::fs::remove_file(&recorded_alias).unwrap();
        std::os::unix::fs::symlink(&incoming, &recorded_alias).unwrap();
    }
    active.commit(&mut s, false).unwrap();
    let line = active.account().folders.get(&folder).unwrap();
    assert_eq!(line.files, 1);
    assert_eq!(s.catalog.photo(id).unwrap().library_file(), Some(retained_path.as_str()));
    if retarget {
        assert_eq!((line.added, line.refused.len(), s.catalog.len()), (0, 1, 1));
        assert!(line.refused[0].detail.contains("already claimed"), "{:?}", line.refused);
    } else {
        assert_eq!((line.added, line.refused.len(), s.catalog.len()), (1, 0, 2));
        assert!(s.catalog.photos().any(|p| p.library_file() == target.to_str()));
    }
}

#[cfg(unix)]
#[test]
fn staged_import_refuses_recorded_parent_retargeted_after_settlement() {
    staged_import_recorded_alias_case(true);
}

#[cfg(unix)]
#[test]
fn staged_import_accepts_recorded_parent_that_remains_unrelated() {
    staged_import_recorded_alias_case(false);
}

/// A run of numbers that is the same every time.
struct Dice(u64);

impl Dice {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n.max(1)
    }
}

fn copy_folder(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().map(Result::unwrap) {
        let to = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy_folder(&entry.path(), &to);
        } else if entry.file_name() != lightcraft_catalog::lock::LOCK {
            std::fs::copy(entry.path(), to).unwrap();
        }
    }
}

/// Cut the file at `path` anywhere after its first `keep` bytes.
fn cut(path: &Path, keep: u64, dice: &mut Dice) {
    let len = std::fs::metadata(path).unwrap().len();
    std::fs::OpenOptions::new().write(true).open(path).unwrap().set_len(keep + dice.below(len.saturating_sub(keep) + 1)).unwrap();
}

/// Given an import that is cut short at any moment, each of its files cut anywhere (the power went), when the library is
/// opened again and the import is resumed, then the library and the count are what they are without the interruption.
#[test]
fn an_import_cut_short_anywhere_ends_as_one_that_was_not() {
    let mut drives = Drives::tree("/a", 24, 25);
    let (from, to) = (Path::new("/a/000/001"), Path::new("/a/000/013"));
    drives.copies = (0..25).map(|n| format!("IMG_{n:05}.JPG")).map(|n| (to.join(&n), from.join(&n))).collect();
    drives.refused.lock().unwrap().insert("/a/000/006/IMG_00003.JPG".into(), Why::Damaged);
    drives.takes = Duration::from_millis(5);
    let drives = Arc::new(drives);
    // a library on the disk with an album, and how much of its log is the album's
    let library = |tag: &str| {
        let dir = TestDir::new(tag);
        let mut s = session(&drives);
        s.open_library(&*dir, false).unwrap();
        let album = run(&mut s, "album.create", json!({"name": "Archive", "ids": []}))["id"].clone();
        s.flush_log().unwrap();
        let log = std::fs::metadata(dir.join(lightcraft_catalog::journal::LOG)).unwrap().len();
        run(&mut s, "ingest.start", json!({"paths": ["/a"], "keywords": ["archive"], "album": album}));
        (dir, s, log)
    };
    let (_dir, mut s, _) = library("ingest-whole");
    let whole = drive(&mut s);
    let expected = holdings(&s);
    assert_eq!((n(&whole, "found"), n(&whole, "added"), n(&whole, "copies"), n(&whole, "refused")), (600, 574, 25, 1));

    let mut dice = Dice(0x9e37_79b9_7f4a_7c15);
    let mut cut_short = 0;
    for _ in 0..12 {
        let (dir, mut s, log) = library("ingest-cut");
        let until = Instant::now() + Duration::from_millis(dice.below(500));
        while Instant::now() < until {
            run(&mut s, "ingest.pump", json!({}));
            std::thread::sleep(Duration::from_millis(1));
        }
        let after = TestDir::new("ingest-after");
        copy_folder(&dir, &after);
        drop(s);
        let record = after.join(crate::library::INGESTS).join("1.jsonl");
        // (what was asked for is written before the first file is read)
        let asked = std::fs::read(&record).unwrap().iter().position(|b| *b == b'\n').unwrap() as u64 + 1;
        cut(&record, asked, &mut dice);
        // (it says it is finished only when the photos are on the disk)
        if !std::fs::read_to_string(&record).unwrap().contains("\"finished\"") {
            cut(&after.join(lightcraft_catalog::journal::LOG), log, &mut dice);
        }

        let mut s = session(&drives);
        s.clock = Box::new(|| "2026-12-02T09:00:00".to_string());
        s.open_library(&*after, false).unwrap();
        cut_short += u32::from(s.catalog.len() < 574);
        if run(&mut s, "ingest.sessions", json!({}))["sessions"][0]["canResume"] == true {
            run(&mut s, "ingest.resume", json!({"wait": true}));
        }
        assert_eq!(holdings(&s), expected);
        let end = run(&mut s, "ingest.sessions", json!({}))["sessions"][0].clone();
        for key in ["found", "added", "here", "copies", "refused"] {
            assert_eq!(end[key], whole[key], "{key} in {end}");
        }
    }
    assert!(cut_short > 3, "the test cuts imports short");
}

fn jpeg(seed: u8) -> Vec<u8> {
    let rgb: Vec<u8> = (0..48 * 32 * 3).map(|i: usize| (i / 7 * usize::from(seed)) as u8).collect();
    let img = lightcraft_codecs::EncodeImage { width: 48, height: 32, channels: 3, samples: lightcraft_codecs::Samples::U8(&rgb) };
    lightcraft_codecs::encode_jpeg(&img, 90, lightcraft_codecs::ChromaSubsampling::default(), &lightcraft_codecs::EncodeMeta::default()).unwrap()
}

/// Given a folder as archives are (photos and a sidecar, a NAS's thumbnails, a video, an empty file, a damaged one, a copy),
/// when it is added, then every file is in the report as what it is and the sidecar is read, and once a photo's whole file
/// was read, what was made from it is still found.
#[test]
fn a_real_folder_is_accounted_for_file_by_file() {
    let dir = TestDir::new("ingest-real");
    let photos = dir.join("photos");
    let write = |name: &str, bytes: &[u8]| {
        let path = photos.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    };
    write("one/a.jpg", &jpeg(3));
    write("one/a.xmp", br#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Rating="4"/></rdf:RDF></x:xmpmeta>"#);
    write("one/b.JPG", &jpeg(5));
    write("one/clip.mov", b"film");
    write("one/notes.txt", b"text");
    write("one/empty.jpg", b"");
    write("one/damaged.jpg", &jpeg(9)[..200]);
    write("one/@eaDir/a.jpg/thumb.jpg", &jpeg(1));
    write("two/copy of a.jpg", &jpeg(3));
    write("two/exports/c.jpg", &jpeg(7));
    let mut s = Session::new().with_fs();
    s.open_library(dir.join("library"), false).unwrap();
    let start = json!({"paths": [photos], "exclude": ["Exports"], "wait": true});
    let id = run(&mut s, "ingest.start", start)["id"].clone();
    let r = run(&mut s, "ingest.report", json!({"id": id}));
    assert_adds_up(&r);
    let counts = ["found", "added", "copies", "refused", "videos", "sidecars", "other", "leftOut"].map(|k| n(&r, k));
    assert_eq!(counts, [5, 2, 1, 2, 1, 1, 1, 2], "{r}");
    let why: BTreeSet<&str> = r["refusedFiles"].as_array().unwrap().iter().map(|f| f["why"].as_str().unwrap()).collect();
    assert_eq!(why, BTreeSet::from(["damaged", "empty"]));
    let rated: Vec<u8> = s.catalog.photos().filter(|p| p.file_name == "a.jpg").map(|p| p.rating).collect();
    assert_eq!(rated, [4]);

    // (a file read whole at once has nothing left to read: pretend these are long ones)
    let ids: Vec<PhotoId> = s.catalog.photos().map(|p| p.id).collect();
    for id in &ids {
        let p = s.catalog.photo(*id).unwrap().clone();
        assert!(p.modified.is_some() && p.quick_hash.is_some() && p.ingest == Some(1));
        s.apply_system(Op::SetFileFacts { id: *id, modified: p.modified, quick_hash: p.quick_hash.clone(), content_hash: None }).unwrap();
    }
    let keys = |s: &Session| s.catalog.photos().map(|p| crate::media::content_key(p)).collect::<Vec<_>>();
    let before = keys(&s);
    std::fs::write(photos.join("one/b.JPG"), jpeg(6)).unwrap();
    let waiting = hashing::pending(&s, None, 10);
    assert_eq!(waiting.len(), 2);
    let mut read = Vec::new();
    let throttle = Throttle { bytes_per_second: Some(100_000_000) };
    hashing::hash_pending(waiting, throttle, &AtomicBool::new(false), &mut |h| {
        read.push(h);
        true
    });
    assert!(read.iter().any(|h| matches!(h, Hashed::Changed(f) if f.path.ends_with("b.JPG"))), "{read:?}");
    assert_eq!(hashing::keep(&mut s, &read).unwrap(), 1);
    assert_eq!(hashing::pending(&s, None, 10).len(), 1, "the file that changed still waits");
    assert_eq!(keys(&s), before);
    let a = s.catalog.photos().find(|p| p.file_name == "a.jpg").unwrap().clone();
    assert_eq!(a.content_hash, Some(lightcraft_preview::hash_bytes(&jpeg(3)).to_string()));

    // a photo whose file is another one now goes by another key
    let b = s.catalog.photos().find(|p| p.file_name == "b.JPG").unwrap().clone();
    run(&mut s, "photo.reload", json!({"ids": [b.id.0]}));
    let reloaded = s.catalog.photo(b.id).unwrap();
    assert_ne!(crate::media::content_key(reloaded), crate::media::content_key(&b));
    assert!(reloaded.quick_hash.is_some());
}

/// Files that are the same at both ends and differ between them are different files.
#[test]
fn files_that_differ_only_in_the_middle_are_told_apart() {
    let dir = TestDir::new("ingest-alike");
    let (a, b, c) = (dir.join("a"), dir.join("b"), dir.join("c"));
    let bytes: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
    let mut half = bytes.clone();
    half[124_000] ^= 1;
    std::fs::write(&a, &bytes).unwrap();
    std::fs::write(&b, &bytes).unwrap();
    std::fs::write(&c, &half).unwrap();
    let files = Files::default();
    let reading = Reading::default();
    assert!(files.alike(&a, &b, &reading).unwrap());
    assert!(!files.alike(&a, &c, &reading).unwrap());
    assert!(files.alike(&a, &dir.join("gone"), &reading).is_err());
}

#[test]
fn undo_after_retry_in_a_new_history_keeps_earlier_photos() {
    let drives = Arc::new(Drives::tree("/a", 1, 6));
    let missing = PathBuf::from("/a/000/000/IMG_00005.JPG");
    drives.refused.lock().unwrap().insert(missing.clone(), Why::Damaged);
    let library = TestDir::new("ingest-retry-reopen");
    let mut s = session(&drives);
    s.open_library(&*library, false).unwrap();
    let id = run(&mut s, "ingest.start", json!({"paths": ["/a"], "wait": true}))["id"].clone();
    assert_eq!(s.catalog.len(), 5);
    let old = holdings(&s);
    let ids: Vec<_> = s.catalog.photos().map(|p| p.id).collect();
    run(&mut s, "photo.rate", json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>(), "rating": 5}));
    s.persist().unwrap();
    s.flush_log().unwrap();
    assert!(s.catalog.photos().all(|p| p.rating == 5));
    // Reopening resets session history but retains the ledger and existing edits.
    drop(s);
    let mut s = session(&drives);
    s.open_library(&*library, false).unwrap();
    assert!(s.catalog.photos().all(|p| p.rating == 5), "ratings must be persisted before the retry");
    drives.refused.lock().unwrap().remove(&missing);
    run(&mut s, "ingest.retry", json!({"id": id, "wait": true}));
    assert_eq!(s.catalog.len(), 6);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(holdings(&s), old);
    assert!(s.catalog.photos().all(|p| p.rating == 5));
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(s.catalog.len(), 6);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(holdings(&s), old);
    assert!(s.catalog.photos().all(|p| p.rating == 5));
}

#[test]
fn cancelling_advances_queue_and_wait_cannot_block_behind_pause() {
    let drives = Arc::new(Drives::tree("/a", 1, 40).and(Drives::tree("/b", 1, 10)));
    let mut s = session(&drives);
    run(&mut s, "ingest.start", json!({"paths": ["/a"]}));
    run(&mut s, "ingest.pause", json!({}));
    assert!(s.execute("ingest.start", &json!({"paths": ["/b"], "wait": true})).is_err());
    run(&mut s, "ingest.start", json!({"paths": ["/b"]}));
    run(&mut s, "ingest.cancel", json!({}));
    drive(&mut s);
    assert!(s.catalog.photos().any(|p| matches!(&p.source, Source::File { path } if path.starts_with("/b/"))));
}

#[test]
fn resume_of_missing_drive_stays_interrupted() {
    let mut drives = Drives::tree("/a", 2, 10);
    drives.takes = Duration::from_millis(10);
    let drives = Arc::new(drives);
    let mut s = session(&drives);
    let id = run(&mut s, "ingest.start", json!({"paths": ["/a"]}))["id"].clone();
    // Let the root mark reach the ledger, then cancel.
    while run(&mut s, "ingest.state", json!({}))["found"] == 0 {
        run(&mut s, "ingest.pump", json!({"budgetMs": 1}));
    }
    run(&mut s, "ingest.cancel", json!({}));
    *drives.gone.lock().unwrap() = Some("/a".into());
    run(&mut s, "ingest.resume", json!({"id": id, "wait": true}));
    let report = run(&mut s, "ingest.report", json!({"id": id}));
    assert_eq!(report["status"], "interrupted", "{report}");
    *drives.gone.lock().unwrap() = None;
    // An empty mount point on the host is reachable but has a different device.
    drives.remounted.store(true, Ordering::Relaxed);
    run(&mut s, "ingest.resume", json!({"id": id, "wait": true}));
    let report = run(&mut s, "ingest.report", json!({"id": id}));
    assert_eq!(report["status"], "interrupted", "{report}");
    drives.remounted.store(false, Ordering::Relaxed);
    run(&mut s, "ingest.resume", json!({"id": id, "wait": true}));
    assert_eq!(s.catalog.len(), 20);
}

#[test]
fn a_single_chosen_photo_reads_its_sidecar_but_not_its_sibling() {
    let dir = TestDir::new("ingest-one-sidecar");
    let photos = dir.join("photos");
    std::fs::create_dir_all(&photos).unwrap();
    let selected = photos.join("a.jpg");
    std::fs::write(&selected, jpeg(3)).unwrap();
    std::fs::write(photos.join("b.jpg"), jpeg(5)).unwrap();
    std::fs::write(photos.join("a.xmp"), br#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Rating="4"/></rdf:RDF></x:xmpmeta>"#).unwrap();
    let mut s = Session::new().with_fs();
    s.open_library(dir.join("library"), false).unwrap();
    run(&mut s, "ingest.start", json!({"paths": [selected], "wait": true}));
    assert_eq!(s.catalog.len(), 1);
    assert_eq!(s.catalog.photos().next().unwrap().rating, 4);
}

#[cfg(unix)]
#[test]
fn ledger_names_preserve_two_distinct_non_utf8_paths() {
    use std::os::unix::ffi::OsStringExt;
    let a = std::ffi::OsString::from_vec(b"/photos/a\xfe".to_vec());
    let b = std::ffi::OsString::from_vec(b"/photos/a\xff".to_vec());
    let encoded_a = super::disk::record_name(&a);
    let encoded_b = super::disk::record_name(&b);
    assert_ne!(encoded_a, encoded_b);
    assert_eq!(super::disk::native_name(&encoded_a), a);
    assert_eq!(super::disk::native_name(&encoded_b), b);
}

#[test]
fn deleted_photo_is_named_as_such_not_silently_counted_here() {
    let drives = Arc::new(Drives::tree("/a", 1, 1));
    let mut s = session(&drives);
    run(&mut s, "ingest.start", json!({"paths": ["/a"], "wait": true}));
    let id = s.catalog.photos().next().unwrap().id;
    s.apply_system(Op::SetDeleted { id, deleted: true }).unwrap();
    let id = run(&mut s, "ingest.start", json!({"paths": ["/a"], "wait": true}))["id"].clone();
    let report = run(&mut s, "ingest.report", json!({"id": id}));
    assert_eq!(n(&report, "here"), 0);
    assert_eq!(report["refusedFiles"][0]["why"], "deleted");
}

#[test]
fn cancelling_partway_through_one_folder_records_committed_count() {
    let mut drives = Drives::tree("/a", 1, 1000);
    drives.takes = Duration::from_millis(5);
    let mut s = session(&Arc::new(drives));
    let id = run(&mut s, "ingest.start", json!({"paths": ["/a"]}))["id"].clone();
    while s.catalog.is_empty() {
        run(&mut s, "ingest.pump", json!({}));
        std::thread::sleep(Duration::from_millis(1));
    }
    run(&mut s, "ingest.cancel", json!({}));
    assert!(s.catalog.len() < 1000);
    let report = run(&mut s, "ingest.report", json!({"id": id}));
    assert_eq!(n(&report, "added") as usize, s.catalog.len(), "{report}");
    assert_adds_up(&report);
    run(&mut s, "ingest.resume", json!({"id": id, "wait": true}));
    assert_eq!(s.catalog.len(), 1000);
}

#[test]
fn file_replaced_during_probe_is_refused_and_can_be_retried() {
    let drives = Arc::new(Drives::tree("/a", 1, 1));
    drives.change_during_probe.store(true, Ordering::Relaxed);
    let mut s = session(&drives);
    let id = run(&mut s, "ingest.start", json!({"paths": ["/a"], "wait": true}))["id"].clone();
    let report = run(&mut s, "ingest.report", json!({"id": id}));
    assert_eq!(report["refusedFiles"][0]["why"], "changedDuringRead");
    assert!(s.catalog.is_empty());
    drives.change_during_probe.store(false, Ordering::Relaxed);
    run(&mut s, "ingest.retry", json!({"id": id, "wait": true}));
    assert_eq!(s.catalog.len(), 1);
}

#[test]
fn cancellation_of_partial_retry_accounts_for_the_files_added_this_time() {
    let mut drives = Drives::tree("/a", 1, 1000);
    drives.takes = Duration::from_millis(2);
    for n in 1..1000 {
        drives.refused.lock().unwrap().insert(format!("/a/000/000/IMG_{n:05}.JPG").into(), Why::Damaged);
    }
    let drives = Arc::new(drives);
    let mut s = session(&drives);
    let id = run(&mut s, "ingest.start", json!({"paths": ["/a"], "wait": true}))["id"].clone();
    assert_eq!(s.catalog.len(), 1);
    drives.refused.lock().unwrap().clear();
    run(&mut s, "ingest.retry", json!({"id": id}));
    while s.catalog.len() == 1 {
        run(&mut s, "ingest.pump", json!({}));
        std::thread::sleep(Duration::from_millis(1));
    }
    run(&mut s, "ingest.cancel", json!({}));
    let report = run(&mut s, "ingest.report", json!({"id": id}));
    assert_eq!(n(&report, "added") as usize, s.catalog.len(), "{report}");
    assert_adds_up(&report);
}

#[test]
fn explicitly_chosen_file_respects_exclusion_and_library_data_folders() {
    let dir = TestDir::new("ingest-selected-exclusion");
    let library = dir.join("library");
    let photos = dir.join("photos");
    std::fs::create_dir_all(&photos).unwrap();
    let denied = photos.join("skip.jpg");
    std::fs::write(&denied, jpeg(3)).unwrap();
    let mut s = Session::new().with_fs();
    s.open_library(&library, false).unwrap();
    let cache = library.join("thumbs").join("cache.jpg");
    std::fs::create_dir_all(cache.parent().unwrap()).unwrap();
    std::fs::write(&cache, jpeg(5)).unwrap();
    let id = run(&mut s, "ingest.start", json!({"paths": [denied, cache], "exclude": ["skip.jpg"], "wait": true}))["id"].clone();
    let report = run(&mut s, "ingest.report", json!({"id": id}));
    assert_eq!(s.catalog.len(), 0, "{report}");
    assert_eq!(n(&report, "leftOut"), 2, "{report}");
    #[cfg(unix)]
    {
        let link = photos.join("linked.jpg");
        std::os::unix::fs::symlink(cache, &link).unwrap();
        run(&mut s, "ingest.start", json!({"paths": [link], "wait": true}));
        assert!(s.catalog.is_empty(), "the symlink must not import the library's own files");
        run(&mut s, "ingest.start", json!({"paths": [photos], "exclude": ["skip.jpg"], "wait": true}));
        assert!(s.catalog.is_empty(), "the recursive walk must not follow a file symlink into the library");
    }
}

#[test]
fn volatile_volume_identity_does_not_authorize_resume() {
    let mut drives = Drives::tree("/a", 1, 50);
    drives.takes = Duration::from_millis(10);
    drives.volatile.store(true, Ordering::Relaxed);
    let drives = Arc::new(drives);
    let mut s = session(&drives);
    let id = run(&mut s, "ingest.start", json!({"paths": ["/a"]}))["id"].clone();
    while run(&mut s, "ingest.state", json!({}))["found"] == 0 {
        run(&mut s, "ingest.pump", json!({"budgetMs": 1}));
    }
    run(&mut s, "ingest.cancel", json!({}));
    let count = s.catalog.len();
    run(&mut s, "ingest.resume", json!({"id": id, "wait": true}));
    let report = run(&mut s, "ingest.report", json!({"id": id}));
    assert_eq!(report["status"], "interrupted", "{report}");
    assert_eq!(s.catalog.len(), count, "an unverified drive must not add new photos");
}
