//! A library on a drive that isn't kind to it: a write fails, or is done and its answer is lost, or the drive is full,
//! and the program goes on. (Where the program stops as well: `tests_crash`.)

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::io;
use std::sync::{Arc, Mutex};

use lightcraft_develop::DevelopSettings;

use crate::journal::{LIGHTCRAFT_VERSION, LOG, SNAPSHOT, encode_record};
use crate::segments::SPAN;
use crate::*;

type Files = BTreeMap<String, Vec<u8>>;

/// What goes wrong with a call.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Fault {
    /// It isn't done.
    Refused,
    /// Half of what it was to write is there, under its name where a write makes one.
    Half,
    /// It is done and says that it failed: a share that lost the answer.
    Unanswered,
}

type Pick = Box<dyn FnMut(usize, &str) -> bool + Send>;

#[derive(Default)]
struct Shelf {
    files: Files,
    /// What another program does right before the first call this picks, by its number and what it does.
    meanwhile: Option<(Pick, Box<dyn FnOnce() + Send>)>,
    calls: usize,
    /// The first call that goes wrong, and how many do.
    bad: Option<(usize, usize, Fault)>,
    hit: bool,
    /// Bytes that fit (`None`: any number).
    room: Option<usize>,
}

/// Files in memory behind calls that fail on demand. Reads fail as well as writes.
#[derive(Clone, Default)]
struct Drive {
    shelf: Arc<Mutex<Shelf>>,
    threads: bool,
}

impl Drive {
    fn holding(files: &Files) -> Drive {
        let d = Drive::default();
        d.shelf.lock().unwrap().files = files.clone();
        d
    }

    fn files(&self) -> Files {
        self.shelf.lock().unwrap().files.clone()
    }

    fn used(&self) -> usize {
        self.shelf.lock().unwrap().files.values().map(Vec::len).sum()
    }

    /// From here on, call `at` and the `n - 1` after it go wrong.
    fn arm(&self, at: usize, n: usize, fault: Fault) {
        let mut s = self.shelf.lock().unwrap();
        (s.calls, s.bad, s.hit) = (0, Some((at, n, fault)), false);
    }

    fn calm(&self) -> bool {
        let mut s = self.shelf.lock().unwrap();
        s.bad = None;
        s.hit
    }

    /// One call: `whole` is what it does, `half` what it does when it is cut short.
    fn call<T>(&self, what: &str, whole: impl FnOnce(&mut Files) -> T, half: impl FnOnce(&mut Files)) -> io::Result<T> {
        let mut s = self.shelf.lock().unwrap();
        let k = s.calls;
        s.calls += 1;
        if s.meanwhile.as_mut().is_some_and(|(pick, _)| pick(k, what)) {
            let (_, act) = s.meanwhile.take().unwrap();
            drop(s);
            act();
            s = self.shelf.lock().unwrap();
        }
        let bad = s.bad.filter(|(at, n, _)| (*at..at + n).contains(&k)).map(|(.., fault)| fault);
        s.hit |= bad.is_some();
        match bad {
            None => {
                let before = s.room.map(|_| s.files.clone());
                let done = whole(&mut s.files);
                if s.room.is_some_and(|room| s.files.values().map(Vec::len).sum::<usize>() > room) {
                    s.files = before.unwrap();
                    half(&mut s.files);
                    return Err(io::Error::new(io::ErrorKind::StorageFull, "the drive is full"));
                }
                Ok(done)
            }
            Some(Fault::Refused) => Err(io::Error::other("the drive said no")),
            Some(Fault::Half) => {
                half(&mut s.files);
                Err(io::Error::other("the drive gave up"))
            }
            Some(Fault::Unanswered) => {
                whole(&mut s.files);
                Err(io::Error::other("the drive didn't answer"))
            }
        }
    }
}

impl Store for Drive {
    fn read(&mut self, name: &str) -> io::Result<Option<Vec<u8>>> {
        self.call(&format!("read {name}"), |f| f.get(name).cloned(), |_| ())
    }
    fn write_atomic(&mut self, name: &str, data: &[u8]) -> io::Result<()> {
        self.call(&format!("write {name}"), |f| drop(f.insert(name.into(), data.to_vec())), |_| ())
    }
    fn write_new_file(&mut self, name: &str, data: &[u8]) -> io::Result<()> {
        let add = |f: &mut Files, data: &[u8]| match f.entry(name.into()) {
            Entry::Occupied(_) => Err(io::ErrorKind::AlreadyExists.into()),
            Entry::Vacant(v) => {
                v.insert(data.to_vec());
                Ok(())
            }
        };
        self.call(&format!("write {name}"), |f| add(f, data), |f| drop(add(f, &data[..data.len() / 2])))?
    }
    fn write_new_with(&mut self, name: &str, fill: &mut dyn FnMut(&mut dyn io::Write) -> io::Result<()>) -> io::Result<u64> {
        let mut data = Vec::new();
        fill(&mut data)?;
        self.write_new_file(name, &data).map(|()| data.len() as u64)
    }
    fn sync(&mut self) -> io::Result<()> {
        self.call("sync", |_| (), |_| ())
    }
    fn append(&mut self, name: &str, data: &[u8]) -> io::Result<()> {
        let add = |f: &mut Files, data: &[u8]| f.entry(name.into()).or_default().extend_from_slice(data);
        self.call(&format!("append {name}"), |f| add(f, data), |f| add(f, &data[..data.len() / 2]))
    }
    fn truncate(&mut self, name: &str, len: u64) -> io::Result<()> {
        self.call(&format!("truncate {name}"), |f| f.get_mut(name).map_or((), |d| d.truncate(len as usize)), |_| ())
    }
    fn remove(&mut self, name: &str) -> io::Result<()> {
        self.call(&format!("remove {name}"), |f| drop(f.remove(name)), |_| ())
    }
    fn describe(&self) -> String {
        "a drive with moods".into()
    }
    fn background_writer(&self) -> Option<Box<dyn Store>> {
        self.threads.then(|| Box::new(self.clone()) as Box<dyn Store>)
    }
    fn supports_folders(&self) -> bool {
        true
    }
    fn create_folder(&mut self, _: &str) -> io::Result<()> {
        self.call("create_folder", |_| (), |_| ())
    }
    fn list(&mut self, folder: &str) -> io::Result<Vec<(String, u64)>> {
        let inside = |name: &String| name.strip_prefix(folder)?.strip_prefix('/').map(str::to_string);
        self.call(&format!("list {folder}"), |f| f.iter().filter_map(|(name, data)| Some((inside(name)?, data.len() as u64))).collect(), |_| ())
    }
    fn sync_folder(&mut self, _: &str) -> io::Result<()> {
        self.call("sync_folder", |_| (), |_| ())
    }
    fn has_folder(&mut self, name: &str) -> io::Result<bool> {
        self.call(&format!("has_folder {name}"), |f| f.keys().any(|n| n.starts_with(&format!("{name}/"))), |_| ())
    }
}

fn open(drive: &Drive, segments: bool) -> Result<(Journal, Catalog, LoadReport)> {
    let policy = SnapshotPolicy { inline_settings: if segments { 0 } else { 1000 }, ..Default::default() };
    Journal::open_with(Box::new(drive.clone()), policy, &Arc::default(), || Err(CatalogError::Invalid("no old denoise settings here".into())))
}

/// The library in `files`, opened with nothing in the way.
#[track_caller]
fn read(files: &Files, segments: bool) -> Catalog {
    let (_, c, r) = open(&Drive::holding(files), segments).unwrap_or_else(|e| panic!("{e}: {:?}", files.keys()));
    assert_eq!((r.damaged, r.failed), (None, 0));
    c
}

/// Both catalogs hold the same. (Says where they differ: the texts are long.)
#[track_caller]
fn same(a: &Catalog, b: &Catalog, what: &str) {
    let (a, b) = (a.to_snapshot(), b.to_snapshot());
    let at = a.bytes().zip(b.bytes()).take_while(|(a, b)| a == b).count();
    let near = |text: &str| text[at.saturating_sub(100)..(at + 100).min(text.len())].to_string();
    assert!(a == b, "{what}: {}\n is not\n{}", near(&a), near(&b));
}

fn new_photo(id: u64) -> Photo {
    Photo::new(PhotoId(id), Source::File { path: format!("/p/{id}.NEF") }, &format!("{id}.NEF"), "NEF", 60, 40, "2026-01-01")
}

fn photo(id: u64) -> Op {
    Op::AddPhoto { photo: Box::new(new_photo(id)) }
}

fn rate(id: u64, rating: u8) -> Op {
    Op::SetRating { id: PhotoId(id), rating }
}

fn edit(id: u64, exposure: f64, temp: f64) -> Op {
    let mut d = DevelopSettings::default();
    (d.light.exposure, d.wb.temp) = (exposure, temp);
    let (id, settings, label) = (PhotoId(id), Arc::new(d), "Edit".to_string());
    let step = HistoryStep { label: label.clone(), settings: settings.clone(), start: false };
    Op::Batch { ops: vec![Op::SetDevelop { id, settings, label, edited: None }, Op::PushHistory { id, step }] }
}

/// Make changes as the app does: at once in the catalog, in the log as soon as it takes them.
fn change(j: &mut Journal, c: &mut Catalog, ops: Vec<Op>) {
    for op in &ops {
        c.apply(op.clone()).unwrap();
    }
    let tries = (0..20).find(|_| j.append(&ops).is_ok());
    assert!(tries.is_some(), "never logged");
}

/// Four segments, saved twice, with a change in the log.
fn library(segments: bool) -> (Files, Catalog) {
    let drive = Drive::default();
    let (mut j, mut c, _) = open(&drive, segments).unwrap();
    change(&mut j, &mut c, [1, 2, SPAN, 2 * SPAN, 9 * SPAN].map(photo).to_vec());
    j.snapshot(&c).unwrap();
    change(&mut j, &mut c, vec![edit(1, 0.5, 5000.0), rate(SPAN, 3)]);
    j.snapshot(&c).unwrap();
    change(&mut j, &mut c, vec![rate(1, 4), Op::RemovePhoto { id: PhotoId(9 * SPAN) }, photo(11 * SPAN)]);
    drop(j);
    (drive.files(), c)
}

fn is_segment(name: &str) -> bool {
    name.starts_with(SEGMENTS_FOLDER)
}

/// Files in the segments' folder that neither the library nor an earlier state of it needs.
fn left_over(files: &Files) -> Vec<String> {
    let named: Vec<String> = files.values().flat_map(|text| crate::segments::names_in(text)).collect();
    let needed = |name: &str| crate::segments::is_point(name) || named.iter().any(|n| n == name);
    let names = files.keys().filter_map(|n| n.strip_prefix(SEGMENTS_FOLDER)?.strip_prefix('/'));
    names.filter(|n| !needed(n)).map(str::to_string).collect()
}

const HICCUPS: [(usize, Fault); 6] =
    [(1, Fault::Refused), (1, Fault::Half), (1, Fault::Unanswered), (3, Fault::Refused), (3, Fault::Unanswered), (usize::MAX / 2, Fault::Half)];

/// `act` with every call of its going wrong in turn, in every way.
fn with_every_hiccup(mut act: impl FnMut(&Drive, &dyn Fn(), &str)) {
    for (n, fault) in HICCUPS {
        for at in 0.. {
            assert!(at < 400, "it never ends");
            let drive = Drive::default();
            act(&drive, &|| drive.arm(at, n, fault), &format!("{fault:?} × {n} from call {at}"));
            if !drive.calm() {
                assert!(at > 5, "{at} calls");
                break;
            }
        }
    }
}

/// Whatever goes wrong while a library is saved, the session goes on: what is in memory gets to the drive in the end, a
/// program that ends right then loses nothing, and nothing is left lying about.
#[test]
fn a_session_outlives_a_drive_that_fails_while_the_library_is_saved() {
    for (segments, background) in [(true, false), (true, true), (false, false), (false, true)] {
        let (files, _) = library(segments);
        with_every_hiccup(|drive, arm, what| {
            drive.shelf.lock().unwrap().files = files.clone();
            let drive = &Drive { threads: background, ..drive.clone() };
            let (mut j, mut c, _) = open(drive, segments).unwrap();
            arm();
            let _ = if background { j.snapshot_in_background(&c) } else { j.snapshot(&c) };
            // (a change made meanwhile may have to wait, too)
            let mut late: Vec<Op> = background.then(|| rate(2, 5)).into_iter().collect();
            late.iter().for_each(|op| drop(c.apply(op.clone()).unwrap()));
            if j.append(&late).is_ok() {
                late.clear();
            }
            let _ = j.wait();
            let hit = drive.calm();
            j.append(&late).unwrap();
            same(&read(&drive.files(), segments), &c, what);
            change(&mut j, &mut c, vec![edit(2 * SPAN, 1.0, 5100.0), photo(3)]);
            same(&read(&drive.files(), segments), &c, what);
            for _ in 0..2 {
                // (the first may find that a file it counted on is gone)
                let _ = j.snapshot(&c);
            }
            assert_eq!((j.snapshot_seq(), j.log_records()), (j.seq(), 0), "{what}");
            drop(j);
            same(&read(&drive.files(), segments), &c, what);
            assert_eq!(left_over(&drive.files()), Vec::<String>::new(), "{what}");
            drive.shelf.lock().unwrap().hit = hit;
        });
    }
}

/// Native permission failures are not a signal to return an empty library. All existing photos
/// remain readable, but a snapshot cannot be committed until the folder is writable again.
#[cfg(unix)]
#[test]
fn an_existing_segmented_library_opens_in_a_read_only_folder() {
    use std::fs;
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};

    struct Folder(std::path::PathBuf);
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o700));
            let _ = fs::set_permissions(self.0.join(SEGMENTS_FOLDER), fs::Permissions::from_mode(0o700));
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let dir = std::env::temp_dir().join(format!("teststrip-readonly-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let folder = Folder(dir);
    let (files, expected) = library(true);
    for (name, bytes) in &files {
        let path = folder.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    fs::set_permissions(folder.0.join(SEGMENTS_FOLDER), fs::Permissions::from_mode(0o500)).unwrap();
    fs::set_permissions(&folder.0, fs::Permissions::from_mode(0o500)).unwrap();
    let probe = folder.0.join("write-probe");
    match fs::File::create(&probe) {
        Ok(_) => {
            lightcraft_testkit::skip!(System, "this process can write to a read-only folder");
            return;
        }
        Err(e) => assert_eq!(e.kind(), io::ErrorKind::PermissionDenied),
    }
    let policy = SnapshotPolicy { inline_settings: 0, ..Default::default() };
    let (mut j, mut c, report) = Journal::open_with(Box::new(FsStore::open(&folder.0).unwrap()), policy, &Arc::default(), || {
        Err(CatalogError::Invalid("no old denoise settings here".into()))
    })
    .unwrap();
    assert_eq!((report.damaged, report.failed), (None, 0));
    same(&c, &expected, "read-only open");
    c.apply(rate(1, 5)).unwrap();
    assert!(matches!(j.snapshot_with_unlogged(&c, 1), Err(CatalogError::Io(_))));
    drop(j);
    let (_, c, _) = Journal::open(Box::new(FsStore::open(&folder.0).unwrap())).unwrap();
    assert_eq!(c.photo(PhotoId(1)).unwrap().rating, 4, "failed snapshot did not publish an unsaved rating");
}

/// The same while the library is put back to an earlier state: it is the one or the other, in memory as on the drive.
#[test]
fn a_session_outlives_a_drive_that_fails_while_the_library_is_put_back() {
    for segments in [true, false] {
        let (files, c) = library(segments);
        let first = Journal::points(&mut Drive::holding(&files)).unwrap().pop().unwrap();
        let then = Journal::open_point(&mut Drive::holding(&files), &first.name, &Arc::default()).unwrap();
        assert_ne!(then.to_snapshot(), c.to_snapshot());
        with_every_hiccup(|drive, arm, what| {
            drive.shelf.lock().unwrap().files = files.clone();
            let (mut j, before, _) = open(drive, segments).unwrap();
            arm();
            let restored = j.restore(&before, &first.name, &Arc::default());
            let hit = drive.calm();
            let mut now = match restored {
                Ok(now) => {
                    same(&now, &then, what);
                    now
                }
                Err(_) => before,
            };
            let there = read(&drive.files(), segments);
            // (a drive that says nothing may have the earlier state, until there is something to lose)
            same(&there, if there.to_snapshot() == then.to_snapshot() { &then } else { &now }, what);
            change(&mut j, &mut now, vec![rate(1, 1)]);
            same(&read(&drive.files(), segments), &now, what);
            for _ in 0..2 {
                let _ = j.snapshot(&now);
            }
            drop(j);
            same(&read(&drive.files(), segments), &now, what);
            drive.shelf.lock().unwrap().hit = hit;
        });
    }
}

/// LightCraft's reader, as far as it decides whether it opens a library: the stamp, the keys, and no folder of a layout
/// it doesn't know. Its log is refused at the first change it doesn't know.
fn lightcraft_opens(files: &Files) -> bool {
    let snap: Option<serde_json::Map<String, serde_json::Value>> = files.get(SNAPSHOT).map(|s| serde_json::from_slice(s).unwrap());
    !files.keys().any(|n| n.starts_with("segments/"))
        && snap.is_none_or(|s| {
            let known = s.keys().all(|k| ["format", "version", "seq", "catalog"].contains(&k.as_str()));
            s["version"].as_u64().unwrap() <= u64::from(LIGHTCRAFT_VERSION) && known
        })
}

/// A library of every format there was is upgraded on a drive that fails: LightCraft opens it just as it was, or not at
/// all, and it is all there either way.
#[test]
fn an_upgrade_from_any_format_on_a_drive_that_fails_is_all_or_nothing() {
    let mut c = Catalog::new();
    for op in [photo(1), photo(5000), edit(1, 0.5, 5200.0)] {
        c.apply(op).unwrap();
    }
    let base = c.to_snapshot();
    let op = rate(5000, 4);
    c.apply(op.clone()).unwrap();
    let log = format!("{}\n", encode_record(4, &op)).into_bytes();
    for version in 1..=LIGHTCRAFT_VERSION {
        let snap = format!("{{\"format\":\"lightcraft-catalog\",\"version\":{version},\"seq\":3,\"catalog\":{base}}}\n").into_bytes();
        let old = Files::from([(SNAPSHOT.to_string(), snap), (LOG.to_string(), log.clone())]);
        let untouched = |files: &Files| old.iter().all(|(name, data)| files.get(name) == Some(data));
        with_every_hiccup(|drive, arm, what| {
            let what = &format!("format {version}, {what}");
            drive.shelf.lock().unwrap().files = old.clone();
            arm();
            let opened = open(drive, true);
            let hit = drive.calm();
            let files = drive.files();
            assert_eq!(lightcraft_opens(&files), untouched(&files), "{what}: {:?}", files.keys());
            if !untouched(&files) {
                let kept = |name: &str| files.get(&format!("{name}.v{version}-4")) == old.get(name);
                assert!(kept(SNAPSHOT) && kept(LOG), "{what}: {:?}", files.keys());
            }
            same(&read(&files, true), &c, what);
            if let Ok((mut j, mut now, _)) = opened {
                same(&now, &c, what);
                change(&mut j, &mut now, vec![rate(1, 2)]);
                same(&read(&drive.files(), true), &now, what);
                for _ in 0..2 {
                    let _ = j.snapshot(&now);
                }
                assert!(!lightcraft_opens(&drive.files()), "{what}");
                same(&read(&drive.files(), true), &now, what);
            }
            drive.shelf.lock().unwrap().hit = hit;
        });
    }
}

/// Mending a library on such a drive: it is mended or refused as before, and nothing more is lost.
#[test]
fn a_damaged_library_is_mended_on_a_drive_that_fails_or_not_at_all() {
    let (files, _) = library(true);
    let mended = |drive: &Drive| {
        let policy = SnapshotPolicy { inline_settings: 0, ..Default::default() };
        Journal::open_mended(Box::new(drive.clone()), policy, &Arc::default(), || Err(CatalogError::Invalid("no old denoise settings here".into())))
    };
    let of_4096 = crate::segments::names_in(&files[SNAPSHOT]).into_iter().find(|name| name.starts_with("000001-")).unwrap();
    for lost in [SNAPSHOT.to_string(), format!("{SEGMENTS_FOLDER}/{of_4096}")] {
        for harm in ["gone", "short"] {
            let mut files = files.clone();
            match files.get_mut(&lost) {
                Some(data) if harm == "short" => data.truncate(data.len() - 1),
                _ => drop(files.remove(&lost)),
            }
            let expected = mended(&Drive::holding(&files)).unwrap().1;
            with_every_hiccup(|drive, arm, what| {
                let what = &format!("{lost} {harm}, {what}");
                drive.shelf.lock().unwrap().files = files.clone();
                arm();
                let done = mended(drive);
                let hit = drive.calm();
                if let Ok((mut j, mut c, _)) = done {
                    same(&c, &expected, what);
                    change(&mut j, &mut c, vec![rate(1, 1)]);
                    same(&read(&drive.files(), true), &c, what);
                } else if let Err(e) = open(drive, true) {
                    assert!(matches!(&e, CatalogError::Damaged(d) if d.file == lost), "{what}: {e}");
                    same(&mended(drive).unwrap().1, &expected, what);
                } else {
                    same(&read(&drive.files(), true), &expected, what);
                }
                drive.shelf.lock().unwrap().hit = hit;
            });
        }
    }
}

/// A library of LightCraft's that can't be upgraded yet goes on as it is. LightCraft must not open it once it holds a
/// photo with facts it would drop.
#[test]
fn a_photo_with_facts_of_ours_is_refused_by_lightcraft_while_its_library_waits_for_the_upgrade() {
    let snap =
        format!("{{\"format\":\"lightcraft-catalog\",\"version\":{LIGHTCRAFT_VERSION},\"seq\":0,\"catalog\":{}}}\n", Catalog::new().to_snapshot());
    let drive = Drive::holding(&Files::from([(SNAPSHOT.to_string(), snap.clone().into_bytes())]));
    drive.shelf.lock().unwrap().room = Some(snap.len());
    let (mut j, mut c, _) = open(&drive, true).unwrap();
    assert!(lightcraft_opens(&drive.files()));
    drive.shelf.lock().unwrap().room = None;
    let with = |id, set: fn(&mut Photo)| {
        let mut p = Box::new(new_photo(id));
        set(&mut p);
        Op::AddPhoto { photo: p }
    };
    let own = [
        with(2, |p| p.ingest = Some(7)),
        with(3, |p| p.stop_hint = StopHint::Break),
        with(4, |p| p.quick_hash = Some("ab".into())),
        with(5, |p| p.modified = Some(12)),
    ];
    change(&mut j, &mut c, [photo(1)].into_iter().chain(own).collect());
    drop(j);
    let log = String::from_utf8(drive.files()[LOG].clone()).unwrap();
    let reads = |line: &str| serde_json::from_str::<Op>(line.split_once(",\"op\":").unwrap().1.strip_suffix('}').unwrap()).is_ok();
    assert_eq!(log.lines().map(reads).collect::<Vec<_>>(), [true, false, false, false, false]);
    same(&read(&drive.files(), true), &c, "we read it");
}

/// On a full drive a save that fails takes back what it wrote: the next one, and the log, need the room.
#[test]
fn a_save_that_fails_leaves_no_files_behind() {
    for segments in [true, false] {
        let (files, _) = library(segments);
        let drive = Drive::holding(&files);
        let (mut j, mut c, _) = open(&drive, segments).unwrap();
        change(&mut j, &mut c, (100..400).map(photo).chain([edit(2 * SPAN, 1.0, 4000.0)]).collect());
        let (before, used) = (drive.files().into_keys().collect::<Vec<_>>(), drive.used());
        for room in [10, 700, 1500, 3000, 6000] {
            drive.shelf.lock().unwrap().room = Some(used + room);
            if j.snapshot(&c).is_ok() {
                assert!(room > 700, "it needs no room");
                break;
            }
            assert_eq!(drive.files().into_keys().collect::<Vec<_>>(), before, "{room} bytes free");
        }
        drive.shelf.lock().unwrap().room = None;
        j.snapshot(&c).unwrap();
        drop(j);
        same(&read(&drive.files(), segments), &c, "once there is room");
    }
}

/// Two programs with the same library open (a share without locks), and the other saves it at any step of our saving it,
/// be ours the state before or one from long ago. The last to save has its state there, as ever, and neither has removed
/// what the other's is made of.
#[test]
fn another_program_can_save_the_library_at_any_step_of_ours() {
    let (files, _) = library(true);
    for before in [0, 1, 7] {
        let mut steps = 0..;
        let during = |at: usize| {
            let drive = Drive::holding(&files);
            let (mut ours, mut c, _) = open(&drive, true).unwrap();
            let (mut theirs, mut other, _) = open(&drive, true).unwrap();
            let edits = |k: u32| [1, SPAN, 11 * SPAN].map(|id| edit(id, f64::from(k) / 10.0, 4000.0));
            for k in 0..before {
                edits(k).into_iter().for_each(|op| drop(other.apply(op).unwrap()));
                theirs.snapshot(&other).unwrap();
            }
            c.apply(rate(2 * SPAN, 5)).unwrap();
            other.apply(edit(1, -1.0, 4100.0)).unwrap();
            let their_state = other.to_snapshot();
            let act = {
                let (drive, their_state) = (drive.clone(), their_state.clone());
                move || {
                    theirs.snapshot(&other).unwrap();
                    assert!(read(&drive.files(), true).to_snapshot() == their_state, "{before} saves before, call {at}");
                }
            };
            {
                let mut s = drive.shelf.lock().unwrap();
                let at = s.calls + at;
                s.meanwhile = Some((Box::new(move |k, _| k == at), Box::new(act)));
            }
            // (it may take another try: files of ours that nothing named yet are taken for left over ones)
            if ours.snapshot(&c).is_err() {
                assert!(ours.wants_snapshot());
                ours.snapshot(&c).unwrap();
            }
            let came = drive.shelf.lock().unwrap().meanwhile.take().is_none();
            let now = read(&drive.files(), true).to_snapshot();
            assert!(now == c.to_snapshot() || now == their_state, "{before} saves before, call {at}");
            // ours goes on, whatever became of its files
            c.apply(rate(1, 1)).unwrap();
            ours.snapshot(&c).unwrap();
            same(&read(&drive.files(), true), &c, &format!("{before} saves before, call {at}"));
            came
        };
        let last = steps.find(|at| !during(*at));
        assert!(last.is_some_and(|n| n > 15), "{last:?}");
    }
}

/// The other's save is under way before ours, and gets done while we tidy up after ours: its files, which nothing named
/// when we looked, aren't taken for left over ones.
#[test]
fn a_save_that_ends_while_we_tidy_up_keeps_its_files() {
    let (files, _) = library(true);
    let drive = Drive::holding(&files);
    let (mut ours, mut c, _) = open(&drive, true).unwrap();
    let (mut theirs, mut other, _) = open(&drive, true).unwrap();
    c.apply(rate(2 * SPAN, 5)).unwrap();
    other.apply(edit(1, -1.0, 4100.0)).unwrap();
    let their_state = other.to_snapshot();
    let meanwhile = |pick: Pick, act: Box<dyn FnOnce() + Send>| drive.shelf.lock().unwrap().meanwhile = Some((pick, act));
    let ((waits, waiting), (go_on, gone_on)) = (std::sync::mpsc::channel(), std::sync::mpsc::channel());
    meanwhile(
        Box::new(|_, what| what.starts_with("write catalog.segments/point-")),
        Box::new(move || {
            waits.send(()).unwrap();
            gone_on.recv().unwrap()
        }),
    );
    let their_save = std::thread::spawn(move || theirs.snapshot(&other).unwrap());
    waiting.recv().unwrap();
    // (we read `catalog.snap` to see whether it is ours still, then for what is needed. After that come the points)
    let mut reads = 0;
    let tidying = move |_, what: &str| {
        reads += usize::from(what == "read catalog.snap");
        reads == 2 && what.starts_with("read catalog.segments/")
    };
    let done = move || {
        go_on.send(()).unwrap();
        their_save.join().unwrap()
    };
    meanwhile(Box::new(tidying), Box::new(done));
    ours.snapshot(&c).unwrap();
    assert!(drive.shelf.lock().unwrap().meanwhile.is_none(), "it came while we tidied up");
    assert!(read(&drive.files(), true).to_snapshot() == their_state);
}

/// One bit or byte of a library that isn't as it was: it is refused, or the change is one nobody can see. A log's last
/// record may be a torn one.
#[test]
fn a_library_with_one_bit_changed_is_refused_or_the_same() {
    let (files, c) = library(true);
    let live: Vec<String> = crate::segments::names_in(&files[SNAPSHOT]).iter().map(|f| format!("{SEGMENTS_FOLDER}/{f}")).collect();
    for name in live.iter().map(String::as_str).chain([SNAPSHOT]) {
        for at in 0..files[name].len() * 8 {
            let mut files = files.clone();
            files.get_mut(name).unwrap()[at / 8] ^= 1 << (at % 8);
            let opened = open(&Drive::holding(&files), true);
            match opened {
                Err(CatalogError::Damaged(d)) => assert_eq!(d.file, name),
                Err(CatalogError::Newer(_) | CatalogError::NewerUpstream(_)) if name == SNAPSHOT => {}
                Err(e) => panic!("{name}, bit {at}: {e}"),
                Ok((_, back, r)) => {
                    assert_eq!((r.damaged, r.failed), (None, 0), "{name}, bit {at}");
                    same(&back, &c, &format!("{name}, bit {at}"));
                }
            }
        }
        let mut files = files.clone();
        files.get_mut(name).unwrap().pop();
        if let Ok((_, back, _)) = open(&Drive::holding(&files), true) {
            assert_eq!(name, SNAPSHOT, "a line break less");
            same(&back, &c, "a line break less");
        }
    }
}

/// A file of another library under the right name (folders that were mixed up in a copy) isn't taken for this one's.
#[test]
fn a_segment_of_another_library_is_refused() {
    let (files, _) = library(true);
    let drive = Drive::default();
    let (mut j, mut c, _) = open(&drive, true).unwrap();
    for k in 0..2 {
        // (the same photos and as many changes, so the same names)
        change(&mut j, &mut c, if k == 0 { [1, 2, SPAN, 2 * SPAN, 9 * SPAN].map(photo).to_vec() } else { vec![edit(1, 0.7, 5000.0), rate(SPAN, 4)] });
        j.snapshot(&c).unwrap();
    }
    drop(j);
    let other = drive.files();
    let mut mixed = 0;
    for name in files.keys().filter(|name| is_segment(name) && other.get(*name).is_some_and(|o| *o != files[*name])) {
        let mut files = files.clone();
        files.insert(name.clone(), other[name].clone());
        match open(&Drive::holding(&files), true) {
            Err(CatalogError::Damaged(d)) if d.file == *name => mixed += 1,
            Err(e) => panic!("{name}: {e}"),
            Ok(_) => assert!(!crate::segments::names_in(&files[SNAPSHOT]).iter().any(|live| name.ends_with(live)), "{name}"),
        }
    }
    assert!(mixed >= 2, "{mixed}");
}

/// Ids are whatever they are: the first, the last there can be, and far apart.
#[test]
fn photos_with_any_ids_are_saved_and_read() {
    let drive = Drive::default();
    let (mut j, mut c, _) = open(&drive, true).unwrap();
    let ids = [0, 1, SPAN - 1, SPAN, u64::from(u32::MAX), u64::from(u32::MAX) + 1, 1 << 53, u64::MAX - SPAN, u64::MAX - 1, u64::MAX];
    change(&mut j, &mut c, ids.map(photo).to_vec());
    j.snapshot(&c).unwrap();
    change(&mut j, &mut c, vec![rate(u64::MAX, 3), rate(0, 2)]);
    j.snapshot(&c).unwrap();
    drop(j);
    let back = read(&drive.files(), true);
    same(&back, &c, "far apart");
    assert_eq!(back.photos().map(|p| p.id.0).collect::<Vec<_>>(), ids);
}

/// A number that is none (something divided by nothing) can't be written: a change that holds one is refused, or the
/// library would never open again. One that may be missing is.
#[test]
fn a_change_with_a_number_that_is_none_is_refused() {
    let drive = Drive::default();
    let (mut j, mut c, _) = open(&drive, true).unwrap();
    change(&mut j, &mut c, vec![photo(1), photo(2)]);
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let before = c.to_snapshot();
        for op in [edit(1, bad, 5000.0), edit(1, 0.5, bad), Op::SetSourceWb { id: PhotoId(1), wb: Some((bad, 1.0)), relative: None }] {
            assert!(matches!(c.apply_new(op.clone()), Err(CatalogError::Invalid(_))), "{op:?}");
            assert!(c.apply_new(Op::Batch { ops: vec![rate(1, 3), op] }).is_err());
        }
        assert_eq!(c.to_snapshot(), before);
        let meta = Meta { aperture: Some(bad as f32), title: "f/0".into(), ..Default::default() };
        let op = Op::SetMeta { id: PhotoId(2), meta: Box::new(meta) };
        c.apply_new(op.clone()).unwrap();
        j.append(&[op]).unwrap();
        j.snapshot(&c).unwrap();
        let back = read(&drive.files(), true);
        let meta = &back.photo(PhotoId(2)).unwrap().meta;
        assert_eq!((meta.title.as_str(), meta.aperture), ("f/0", None));
    }
}

/// An earlier state that a newer program left (the library was put back to an older copy) isn't misread as ours.
#[test]
fn an_earlier_state_in_a_newer_format_is_refused() {
    let (files, _) = library(true);
    let drive = Drive::holding(&files);
    let point = Journal::points(&mut drive.clone()).unwrap().pop().unwrap();
    crate::segments::as_if_newer(&mut drive.clone(), &point.name);
    let (mut j, c, _) = open(&drive, true).unwrap();
    assert!(matches!(Journal::open_point(&mut drive.clone(), &point.name, &Arc::default()), Err(CatalogError::Newer(_))));
    assert!(matches!(j.restore(&c, &point.name, &Arc::default()), Err(CatalogError::Newer(_))));
    drop(j);
    same(&read(&drive.files(), true), &c, "it is as it was");
}

/// A library whose `catalog.snap` is gone isn't taken for a new one while anything of it is there.
#[test]
fn segments_without_a_library_are_never_a_new_library() {
    let (files, _) = library(true);
    let lost: Files =
        files.into_iter().filter(|(name, _)| is_segment(name) && !crate::segments::is_point(name.rsplit('/').next().unwrap())).collect();
    assert!(!lost.is_empty());
    let drive = Drive::holding(&lost);
    assert!(matches!(open(&drive, true), Err(CatalogError::Damaged(d)) if d.file == SNAPSHOT));
    assert_eq!(drive.files(), lost);
}

/// A full backup drive cannot publish a new point over the only complete earlier copy.
#[test]
fn a_full_backup_drive_retains_the_complete_earlier_point() {
    let source = Drive::default();
    let mut target = Drive::default();
    let (mut j, mut c, _) = open(&source, true).unwrap();
    change(&mut j, &mut c, vec![photo(1), photo(SPAN + 1)]);
    let first = j.backup_to(&c, &mut target, &Arc::default()).unwrap();
    change(&mut j, &mut c, vec![rate(1, 5)]);
    let used = target.used();
    target.shelf.lock().unwrap().room = Some(used + 1);
    assert!(j.backup_to(&c, &mut target, &Arc::default()).is_err());
    target.shelf.lock().unwrap().room = None;
    let old = Journal::open_point(&mut target, &first.point, &Arc::default()).unwrap();
    assert_eq!(old.photo(PhotoId(1)).unwrap().rating, 0);
    assert_eq!(Journal::points(&mut target).unwrap().len(), 1);
}

#[test]
fn a_prepared_backup_uses_its_pinned_catalog_even_after_source_edits() {
    let source = Drive { threads: true, ..Drive::default() };
    let mut target = Drive::default();
    let (mut j, mut c, _) = open(&source, true).unwrap();
    change(&mut j, &mut c, vec![photo(1), photo(SPAN + 1)]);
    let prepared = j.prepare_backup(&c, &Arc::default()).unwrap();
    assert!(source.files().keys().any(|name| name.contains("backup-pin-")));
    change(&mut j, &mut c, vec![rate(1, 5)]);
    j.snapshot(&c).unwrap();
    let report = prepared.copy_to(&mut target).unwrap();
    assert!(!source.files().keys().any(|name| name.contains("backup-pin-")));
    let old = Journal::open_point(&mut target, &report.point, &Arc::default()).unwrap();
    assert_eq!(old.photo(PhotoId(1)).unwrap().rating, 0);
    assert_eq!(c.photo(PhotoId(1)).unwrap().rating, 5);
}

#[test]
fn abandoned_backup_source_pin_is_retained() {
    let source = Drive { threads: true, ..Drive::default() };
    let (mut j, mut c, _) = open(&source, true).unwrap();
    change(&mut j, &mut c, vec![photo(1)]);
    drop(j.prepare_backup(&c, &Arc::default()).unwrap());
    assert!(source.files().keys().any(|name| name.contains("backup-pin-")));
    let pins = j.backup_pins().unwrap();
    assert_eq!(pins.len(), 1);
    assert!(pins[0].available);
    let point = pins[0].point.clone().unwrap();
    j.release_backup_pin(&pins[0].name).unwrap();
    assert!(j.backup_pins().unwrap().is_empty());
    assert!(j.preview_point(&point, &Arc::default()).unwrap().photo(PhotoId(1)).is_some());
}

#[test]
fn successful_background_copy_reports_a_source_pin_release_failure() {
    let source = Drive { threads: true, ..Drive::default() };
    let mut target = Drive::default();
    let (mut j, mut c, _) = open(&source, true).unwrap();
    change(&mut j, &mut c, vec![photo(1)]);
    let prepared = j.prepare_backup(&c, &Arc::default()).unwrap();
    let drive = source.clone();
    source.shelf.lock().unwrap().meanwhile = Some((
        Box::new(|_, what| what.starts_with("remove ") && what.contains("backup-pin-")),
        Box::new(move || {
            let mut shelf = drive.shelf.lock().unwrap();
            shelf.bad = Some((shelf.calls - 1, 1, Fault::Refused));
        }),
    ));
    let report = prepared.copy_to(&mut target).unwrap();
    assert!(report.source_pin_release_uncertain);
    assert!(source.calm());
    assert_eq!(j.backup_pins().unwrap().len(), 1);
    assert_eq!(Journal::open_point(&mut target, &report.point, &Arc::default()).unwrap().len(), 1);
}
