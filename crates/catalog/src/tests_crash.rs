//! A crash at every step of a snapshot, an upgrade and a restore, of a library in segments and of one in one file:
//! reopened, the library is what it was before or what it was to become, and works on.
//!
//! Twice: on [`Drive`], a drive in memory that also knows what a power cut loses (what wasn't synced), and on the real
//! [`FsStore`], stopped by [`crate::fault`].

use std::collections::BTreeMap;
use std::io;
use std::sync::{Arc, Mutex};

use lightcraft_develop::DevelopSettings;

use crate::journal::{LIGHTCRAFT_VERSION, LOG, SNAPSHOT, encode_record};
use crate::*;

type Files = BTreeMap<String, Vec<u8>>;

/// Something that was done to the drive and may not outlive a power cut yet.
#[derive(Clone)]
enum Effect {
    /// `name` holds these bytes now (it was made, or another file was renamed to it).
    Named(String, Vec<u8>),
    /// The content of `name`, written and not synced.
    Content(String, Vec<u8>),
    Removed(String),
}

impl Effect {
    fn name(&self) -> &str {
        match self {
            Effect::Named(name, _) | Effect::Content(name, _) | Effect::Removed(name) => name,
        }
    }

    fn apply(&self, files: &mut Files) {
        match self {
            Effect::Named(name, data) => {
                files.insert(name.clone(), data.clone());
            }
            Effect::Content(name, data) => {
                if let Some(file) = files.get_mut(name) {
                    *file = data.clone();
                }
            }
            Effect::Removed(name) => {
                files.remove(name);
            }
        }
    }
}

#[derive(Default)]
struct Platter {
    /// What outlives a power cut, and what may.
    durable: Files,
    pending: Vec<Effect>,
    /// Steps left before the crash (`None`: there will be none).
    left: Option<usize>,
    crashed: bool,
}

fn folder_of(name: &str) -> &str {
    name.rsplit_once('/').map_or("", |(folder, _)| folder)
}

impl Platter {
    /// The files as programs see them.
    fn seen(&self) -> Files {
        let mut files = self.durable.clone();
        self.pending.iter().for_each(|e| e.apply(&mut files));
        files
    }

    fn step(&mut self) -> io::Result<()> {
        if self.left == Some(0) {
            self.crashed = true;
        }
        if self.crashed {
            return Err(io::Error::other("the power is gone"));
        }
        self.left = self.left.map(|n| n - 1);
        Ok(())
    }

    /// Make the pending effects that `synced` picks durable.
    fn sync(&mut self, synced: impl Fn(&Effect) -> bool) {
        let (done, pending) = std::mem::take(&mut self.pending).into_iter().partition(|e| synced(e));
        let done: Vec<Effect> = done;
        done.iter().for_each(|e| e.apply(&mut self.durable));
        self.pending = pending;
    }

    fn sync_names(&mut self, folder: &str) {
        self.sync(|e| !matches!(e, Effect::Content(..)) && folder_of(e.name()) == folder);
    }
}

/// A drive in memory that stops at a given step.
#[derive(Clone, Default)]
struct Drive(Arc<Mutex<Platter>>);

/// What a power cut leaves of what wasn't synced.
#[derive(Clone, Copy, Debug)]
enum Cut {
    /// All of it: the program crashed, not the machine.
    Nothing,
    Everything,
    /// Some of it, in no order a file system promises.
    Some(u64),
}

const CUTS: [Cut; 6] = [Cut::Nothing, Cut::Everything, Cut::Some(1), Cut::Some(2), Cut::Some(3), Cut::Some(4)];

impl Drive {
    fn holding(files: &Files) -> Drive {
        Drive(Arc::new(Mutex::new(Platter { durable: files.clone(), ..Default::default() })))
    }

    fn files(&self) -> Files {
        self.0.lock().unwrap().seen()
    }

    fn after(&self, cut: Cut) -> Files {
        let platter = self.0.lock().unwrap();
        let mut files = platter.durable.clone();
        for (i, e) in platter.pending.iter().enumerate() {
            let stays = match cut {
                Cut::Nothing => true,
                Cut::Everything => false,
                Cut::Some(seed) => mix64(seed * 1000 + i as u64).is_multiple_of(2),
            };
            if stays {
                e.apply(&mut files);
            }
        }
        files
    }
}

impl Store for Drive {
    fn read(&mut self, name: &str) -> io::Result<Option<Vec<u8>>> {
        Ok(self.files().remove(name))
    }
    fn write_atomic(&mut self, name: &str, data: &[u8]) -> io::Result<()> {
        let mut d = self.0.lock().unwrap();
        // (its content is synced under another name before it gets this one)
        d.step()?;
        d.pending.push(Effect::Named(name.into(), data.to_vec()));
        d.step()?;
        d.sync_names(folder_of(name));
        Ok(())
    }
    fn write_new_file(&mut self, name: &str, data: &[u8]) -> io::Result<()> {
        let mut d = self.0.lock().unwrap();
        if d.seen().contains_key(name) {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        d.step()?;
        d.pending.push(Effect::Named(name.into(), Vec::new()));
        d.pending.push(Effect::Content(name.into(), data[..data.len() / 2].to_vec()));
        d.step()?;
        d.pending.push(Effect::Content(name.into(), data.to_vec()));
        d.step()?;
        // the content is synced, its name isn't: where the name survives, so does all of it
        d.pending.retain(|e| e.name() != name);
        d.pending.push(Effect::Named(name.into(), data.to_vec()));
        Ok(())
    }
    fn write_new_with(&mut self, name: &str, fill: &mut dyn FnMut(&mut dyn io::Write) -> io::Result<()>) -> io::Result<u64> {
        let mut data = Vec::new();
        fill(&mut data)?;
        self.write_new_file(name, &data).map(|()| data.len() as u64)
    }
    fn sync(&mut self) -> io::Result<()> {
        self.sync_folder("")
    }
    fn append(&mut self, name: &str, data: &[u8]) -> io::Result<()> {
        let mut d = self.0.lock().unwrap();
        let mut all = d.seen().remove(name).unwrap_or_default();
        d.step()?;
        all.extend_from_slice(data);
        d.durable.insert(name.into(), all);
        Ok(())
    }
    fn truncate(&mut self, name: &str, len: u64) -> io::Result<()> {
        let mut d = self.0.lock().unwrap();
        d.step()?;
        if let Some(mut data) = d.seen().remove(name) {
            data.truncate(len as usize);
            d.durable.insert(name.into(), data);
        }
        Ok(())
    }
    fn remove(&mut self, name: &str) -> io::Result<()> {
        let mut d = self.0.lock().unwrap();
        d.step()?;
        d.pending.push(Effect::Removed(name.into()));
        Ok(())
    }
    fn describe(&self) -> String {
        "a drive that stops".into()
    }
    fn supports_folders(&self) -> bool {
        true
    }
    fn create_folder(&mut self, _: &str) -> io::Result<()> {
        self.0.lock().unwrap().step()
    }
    fn list(&mut self, folder: &str) -> io::Result<Vec<(String, u64)>> {
        let files = self.files().into_iter().filter(|(name, _)| folder_of(name) == folder);
        Ok(files.map(|(name, data)| (name[folder.len() + 1..].to_string(), data.len() as u64)).collect())
    }
    fn sync_folder(&mut self, folder: &str) -> io::Result<()> {
        let mut d = self.0.lock().unwrap();
        d.step()?;
        d.sync_names(folder);
        Ok(())
    }
    fn has_folder(&mut self, name: &str) -> io::Result<bool> {
        Ok(self.files().keys().any(|n| folder_of(n) == name))
    }
}

/// A folder on a real drive, whose store stops at a given step.
struct Folder {
    dir: std::path::PathBuf,
    left: Arc<Mutex<(Option<usize>, bool)>>,
}

impl Folder {
    fn holding(tag: &str, files: &Files) -> Folder {
        let dir = std::env::temp_dir().join(format!("lc-crash-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, data) in files {
            let path = dir.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, data).unwrap();
        }
        let left = Arc::new(Mutex::new((None, false)));
        let step = {
            let left = left.clone();
            move || {
                let mut left = left.lock().unwrap();
                left.1 |= left.0 == Some(0);
                left.0 = left.0.map(|n: usize| n.saturating_sub(1));
                if left.1 { Err(io::Error::other("the power is gone")) } else { Ok(()) }
            }
        };
        let log_step = step.clone();
        fault::install(&dir, Arc::new(move |_| log_step()));
        fault::install_files(&dir, Arc::new(move |_| step()));
        Folder { dir, left }
    }

    fn files(&self) -> Files {
        fn walk(dir: &std::path::Path, prefix: &str, out: &mut Files) {
            for e in std::fs::read_dir(dir).unwrap() {
                let e = e.unwrap();
                let name = format!("{prefix}{}", e.file_name().into_string().unwrap());
                if e.file_type().unwrap().is_dir() {
                    walk(&e.path(), &format!("{name}/"), out);
                } else {
                    out.insert(name, std::fs::read(e.path()).unwrap());
                }
            }
        }
        let mut out = Files::new();
        walk(&self.dir, "", &mut out);
        out
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        fault::remove(&self.dir);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A library in segments however small, or in one file.
fn policy(segments: bool) -> SnapshotPolicy {
    SnapshotPolicy { inline_settings: if segments { 0 } else { 1000 }, ..Default::default() }
}

fn open(store: Box<dyn Store>, segments: bool) -> Result<(Journal, Catalog, LoadReport)> {
    Journal::open_with(store, policy(segments), &Arc::default(), || Err(CatalogError::Invalid("no old denoise settings here".into())))
}

fn open_files(files: &Files, segments: bool) -> (Drive, Journal, Catalog) {
    let drive = Drive::holding(files);
    let (j, c, r) = open(Box::new(drive.clone()), segments).unwrap_or_else(|e| panic!("{e}: {:?}", files.keys()));
    assert_eq!((r.damaged, r.failed), (None, 0));
    (drive, j, c)
}

/// Both catalogs hold the same. (Says where they differ: the texts are long.)
#[track_caller]
fn same(a: &Catalog, b: &Catalog) {
    let (a, b) = (a.to_snapshot(), b.to_snapshot());
    let at = a.bytes().zip(b.bytes()).take_while(|(a, b)| a == b).count();
    let near = |text: &str| text[at.saturating_sub(200)..(at + 100).min(text.len())].to_string();
    assert!(a == b, "{}\n is not\n{}", near(&a), near(&b));
}

fn photo(id: u64) -> Op {
    let mut p = Photo::new(PhotoId(id), Source::File { path: format!("/p/{id}.NEF") }, &format!("{id}.NEF"), "NEF", 60, 40, "2026-01-01");
    p.meta.title = format!("Photo {id}");
    Op::AddPhoto { photo: Box::new(p) }
}

fn edit(id: u64, exposure: f64) -> Op {
    let mut d = DevelopSettings::default();
    d.light.exposure = exposure;
    let settings = Arc::new(d);
    let step = HistoryStep { label: "Exposure".into(), settings: settings.clone(), start: false };
    let id = PhotoId(id);
    Op::Batch { ops: vec![Op::SetDevelop { id, settings, label: "Exposure".into(), edited: None }, Op::PushHistory { id, step }] }
}

fn change(j: &mut Journal, c: &mut Catalog, ops: Vec<Op>) {
    for op in &ops {
        c.apply(op.clone()).unwrap();
    }
    j.append(&ops).unwrap();
}

/// Photos in four segments, an album and a stack, saved three times with changes between, and more in the log. The last
/// photo of one segment is gone and another segment is new.
fn library(segments: bool) -> (Files, Catalog) {
    let (drive, mut j, mut c) = open_files(&Files::new(), segments);
    let ids = [1, 2, 3, 4096, 4097, 9000, 20_000];
    let mut album = Album::new(AlbumId(1), "Best");
    album.photos = vec![PhotoId(1), PhotoId(9000)];
    let stack = Stack { id: StackId(1), photos: vec![PhotoId(2), PhotoId(3)], collapsed: true };
    change(&mut j, &mut c, ids.map(photo).into_iter().chain([Op::AddAlbum { album }, Op::AddStack { stack }]).collect());
    j.snapshot(&c).unwrap();
    for k in 0..2 {
        change(&mut j, &mut c, vec![edit(4097, k as f64), Op::SetRating { id: PhotoId(1), rating: k + 1 }]);
        j.snapshot(&c).unwrap();
    }
    change(&mut j, &mut c, vec![Op::RemovePhoto { id: PhotoId(20_000) }, photo(30_000), edit(2, 1.5)]);
    drop(j);
    (drive.files(), c)
}

/// The library works on: it takes a change, saves it, opens again, and no file is left that nothing refers to.
fn works_on(files: &Files, segments: bool) {
    let (drive, mut j, mut c) = open_files(files, segments);
    change(&mut j, &mut c, vec![Op::SetFlag { id: PhotoId(1), flag: Flag::Pick }]);
    j.snapshot(&c).unwrap();
    drop(j);
    let (mut again, _, back) = open_files(&drive.files(), segments);
    same(&back, &c);
    let points = Journal::points(&mut again).unwrap();
    assert!(points.iter().all(|p| p.missing == 0), "{points:?}");
    assert_eq!(points[0].photos, c.len() as u64);
    for p in &points {
        Journal::open_point(&mut again, &p.name, &Arc::default()).unwrap();
    }
    // every segment is one the library or a point was read from
    let named = |name: &str| drive.files().values().any(|text| crate::segments::names_in(text).contains(&name.to_string()));
    let folder = again.list(SEGMENTS_FOLDER).unwrap();
    assert!(folder.iter().all(|(name, _)| crate::segments::is_point(name) || named(name)), "{folder:?}");
}

/// Run `act` on `files`, stopping it at every step in turn, and hand what is left on the drive to `check`, with whether
/// it was done with nothing in its way.
fn stop_everywhere(files: &Files, act: impl Fn(Box<dyn Store>, &dyn Fn()) -> bool, check: impl Fn(&Files, bool)) {
    for real in [false, true] {
        let mut stops = 0;
        for k in 0.. {
            assert!(k < 500, "it never ends");
            let done;
            let (crashed, left): (bool, Vec<Files>) = if real {
                let folder = Folder::holding(&format!("{:?}", std::thread::current().id()), files);
                let store = FsStore::open(&folder.dir).unwrap();
                done = act(Box::new(store), &|| folder.left.lock().unwrap().0 = Some(k));
                let crashed = folder.left.lock().unwrap().1;
                (crashed, vec![folder.files()])
            } else {
                let drive = Drive::holding(files);
                done = act(Box::new(drive.clone()), &|| drive.0.lock().unwrap().left = Some(k));
                let crashed = drive.0.lock().unwrap().crashed;
                (crashed, CUTS.map(|cut| drive.after(cut)).to_vec())
            };
            for files in &left {
                check(files, done && !crashed);
            }
            stops += usize::from(crashed);
            if !crashed {
                assert!(done, "nothing stopped it");
                break;
            }
        }
        assert!(stops > 8, "{stops} steps");
    }
}

#[test]
fn a_snapshot_can_stop_anywhere() {
    for segments in [true, false] {
        let (files, expected) = library(segments);
        let act = |store: Box<dyn Store>, arm: &dyn Fn()| {
            let (mut j, c, _) = open(store, segments).unwrap();
            arm();
            j.snapshot(&c).is_ok()
        };
        stop_everywhere(&files, act, |files, _| {
            same(&open_files(files, segments).2, &expected);
            works_on(files, segments);
        });
    }
}

/// A library of LightCraft's that is upgraded: until the upgrade is done its files are what they were, so LightCraft
/// opens it still, and afterwards they are kept beside it.
#[test]
fn an_upgrade_can_stop_anywhere() {
    for segments in [true, false] {
        let mut c = Catalog::new();
        for op in [photo(1), photo(5000), edit(1, 0.5)] {
            c.apply(op).unwrap();
        }
        let old = format!("{{\"format\":\"lightcraft-catalog\",\"version\":{LIGHTCRAFT_VERSION},\"seq\":3,\"catalog\":{}}}\n", c.to_snapshot());
        let op = Op::SetRating { id: PhotoId(5000), rating: 4 };
        c.apply(op.clone()).unwrap();
        let log = format!("{}\n", encode_record(4, &op));
        let files = Files::from([(SNAPSHOT.to_string(), old.clone().into_bytes()), (LOG.to_string(), log.clone().into_bytes())]);
        let expected = c;
        // (an upgrade that fails leaves the library as it is, and opens it all the same)
        let act = |store: Box<dyn Store>, arm: &dyn Fn()| {
            arm();
            open(store, segments).is_ok_and(|(_, c, r)| {
                same(&c, &expected);
                r.upgraded_from == Some(LIGHTCRAFT_VERSION)
            })
        };
        stop_everywhere(&files, act, |files, done| {
            let version = |text: &[u8]| text.starts_with(b"{\"format\":\"lightcraft-catalog\",\"version\":30,");
            let kept = |name: &str| files.get(&format!("{name}.v{LIGHTCRAFT_VERSION}-4")).map(Vec::as_slice);
            if version(&files[SNAPSHOT]) {
                assert!(!done);
                assert_eq!((&files[SNAPSHOT][..], &files[LOG][..]), (old.as_bytes(), log.as_bytes()));
                assert!(!files.keys().any(|name| name.starts_with("segments/")), "LightCraft would refuse that");
            } else {
                assert_eq!((kept(SNAPSHOT), kept(LOG)), (Some(old.as_bytes()), Some(log.as_bytes())));
            }
            same(&open_files(files, segments).2, &expected);
            works_on(files, segments);
        });
    }
}

/// A library that is put back to an earlier point is what it was or what it was then. What it was stays a point.
#[test]
fn a_restore_can_stop_anywhere() {
    for segments in [true, false] {
        let (files, c) = library(segments);
        let points = Journal::points(&mut Drive::holding(&files)).unwrap();
        let first = points.last().unwrap();
        let then = Journal::open_point(&mut Drive::holding(&files), &first.name, &Arc::default()).unwrap();
        assert_eq!((then.photo(PhotoId(1)).unwrap().rating, c.photo(PhotoId(1)).unwrap().rating), (0, 2));
        let act = |store: Box<dyn Store>, arm: &dyn Fn()| {
            let (mut j, c, _) = open(store, segments).unwrap();
            arm();
            j.restore(&c, &first.name, &Arc::default()).is_ok_and(|c| {
                same(&c, &then);
                true
            })
        };
        stop_everywhere(&files, act, |files, done| {
            let now = open_files(files, segments).2;
            if done || now.to_snapshot() != c.to_snapshot() {
                same(&now, &then);
                let points = Journal::points(&mut Drive::holding(files)).unwrap();
                let kept = points.iter().find(|p| p.kept).expect("what the library was is kept");
                let was = Journal::open_point(&mut Drive::holding(files), &kept.name, &Arc::default()).unwrap();
                same(&was, &c);
            }
            works_on(files, segments);
        });
    }
}

/// A library that has lost a segment is opened at an earlier point: until that is done it is refused as before, and the
/// point can be asked for again.
#[test]
fn opening_a_damaged_library_at_a_point_can_stop_anywhere() {
    let (mut files, _) = library(true);
    let of_4097 = crate::segments::names_in(&files[SNAPSHOT]).into_iter().find(|name| name.starts_with("000001-"));
    let gone = format!("{SEGMENTS_FOLDER}/{}", of_4097.unwrap());
    files.remove(&gone).unwrap();
    let log = files[LOG].clone();
    let points = Journal::points(&mut Drive::holding(&files)).unwrap();
    let whole = points.iter().find(|p| p.missing == 0).unwrap();
    let then = Journal::open_point(&mut Drive::holding(&files), &whole.name, &Arc::default()).unwrap();
    let act = |store: Box<dyn Store>, arm: &dyn Fn()| {
        arm();
        Journal::open_at_point(store, &whole.name, &Arc::default()).is_ok_and(|(j, c, r)| {
            same(&c, &then);
            assert_eq!(j.log_records(), 0);
            r.kept.len() == 1
        })
    };
    stop_everywhere(&files, act, |files, done| {
        let files = match open(Box::new(Drive::holding(files)), true) {
            Ok((_, c, _)) => {
                same(&c, &then);
                assert!(files.iter().any(|(name, data)| name.starts_with("catalog.log.before-restore-") && *data == log), "its log is kept");
                files.clone()
            }
            Err(e) => {
                assert!(!done && matches!(&e, CatalogError::Damaged(d) if d.file == gone), "{e}");
                let drive = Drive::holding(files);
                Journal::open_at_point(Box::new(drive.clone()), &whole.name, &Arc::default()).unwrap();
                drive.files()
            }
        };
        same(&open_files(&files, true).2, &then);
        works_on(&files, true);
    });
}
