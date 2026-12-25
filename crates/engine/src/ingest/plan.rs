//! Finding the photos: what the library has already, and the walk through the folders that were chosen, on threads of their
//! own (one for each drive), handing every folder's files to the readers of the drive it is on.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex, OnceLock};

use lightcraft_catalog::{MediaKind, Photo, PhotoId, Source};
use lightcraft_preview::hash_bytes;

use super::disk::{Disk, folder_of, native_name, persistent, record_name, text_path};
use super::lanes::{InHand, Lane, Patience, Reading, Shared, Stuck, lock};
use super::ledger::FolderLine;
use super::run::{Job, Message, Task};
use super::volume::Volume;
use crate::sidecar::{ImportStems, SidecarLookup, SidecarNaming, StemRivals};
use crate::walk::{LeaveOut, Listed, Streamed};

/// A photo the library has at some path.
#[derive(Clone, Copy, Debug)]
pub(super) struct Known {
    pub id: PhotoId,
    pub size: u64,
    pub modified: Option<i64>,
    /// This import added it, before it was interrupted.
    pub ours: bool,
    /// Only looked at in Local so far.
    pub local: bool,
    pub deleted: bool,
}

/// What every thread of an import works from.
pub(super) struct Context {
    pub disk: Arc<dyn Disk>,
    /// The import's number.
    pub id: u32,
    pub library: Option<PathBuf>,
    pub naming: SidecarNaming,
    pub frame: lightcraft_meta::RegionFrame,
    pub leave_out: LeaveOut,
    /// The folders already gone through before this import was interrupted, and the files that were in them.
    pub done: HashMap<String, String>,
    /// The library's photos in the chosen folders by path. Set before the first file is looked at.
    pub known: OnceLock<HashMap<u128, Known>>,
    /// What tells that a chosen folder's drive is still the one it was.
    marks: Mutex<Vec<(PathBuf, Option<String>)>>,
    pub expected_roots: BTreeMap<String, String>,
    unavailable: Mutex<Vec<PathBuf>>,
}

impl Context {
    pub fn new(disk: Arc<dyn Disk>, id: u32, library: Option<PathBuf>, naming: SidecarNaming, frame: lightcraft_meta::RegionFrame) -> Context {
        Context {
            disk,
            id,
            library,
            naming,
            frame,
            leave_out: LeaveOut::new(&[]),
            done: HashMap::new(),
            known: OnceLock::new(),
            marks: Mutex::default(),
            expected_roots: BTreeMap::new(),
            unavailable: Mutex::default(),
        }
    }

    /// Confirm the mount did not change between the durable lookup and the
    /// cheap marker used during the walk.
    fn verified_mark(&self, root: &Path) -> Option<(String, String)> {
        let before = self.disk.live_mark(root)?;
        let mark = self.disk.mark(root)?;
        let after = self.disk.live_mark(root)?;
        (before == after).then_some((mark, after))
    }

    fn remember_live(&self, root: &Path, live: String) {
        lock(&self.marks).push((root.to_path_buf(), Some(live)));
    }

    fn enter(&self, root: &Path) -> Option<String> {
        let (mark, live) = self.verified_mark(root)?;
        let expected = self
            .expected_roots
            .iter()
            .filter(|(path, _)| root.starts_with(PathBuf::from(native_name(path))))
            .max_by_key(|(path, _)| path.len())
            .map(|(_, mark)| mark);
        if expected.is_some_and(|expected| !persistent(expected) || *expected != mark) {
            return None;
        }
        self.remember_live(root, live);
        Some(mark)
    }

    /// Record an encountered mount point, without mistaking a newly encountered child mount
    /// for its parent drive. Register it only once per import.
    fn enter_volume(&self, root: &Path) -> Result<Option<String>, ()> {
        // A chosen subtree already identifies its own volume. Record only mount
        // roots newly encountered below it, not an ancestor mount (on APFS the
        // path-based "/" fallback might refer to the System rather than Data volume).
        if lock(&self.marks).iter().any(|(path, _)| path.starts_with(root)) {
            return Ok(None);
        }
        let (mark, live) = self.verified_mark(root).ok_or(())?;
        let expected = self.expected_roots.get(&record_name(root.as_os_str()));
        if expected.is_some_and(|expected| !persistent(expected) || *expected != mark) {
            return Err(());
        }
        self.remember_live(root, live);
        Ok(Some(mark))
    }

    /// Whether the drive that `path` is on is still attached: asked when something on it can't be read, to tell a bad file
    /// from a drive that was taken away.
    pub fn attached(&self, path: &Path) -> bool {
        if lock(&self.unavailable).iter().any(|root| path.starts_with(root)) {
            return false;
        }
        let root = lock(&self.marks).iter().filter(|(root, _)| path.starts_with(root)).max_by_key(|(root, _)| root.as_os_str().len()).cloned();
        match root {
            Some((root, Some(mark))) => self.disk.live_mark(&root) == Some(mark),
            _ => true,
        }
    }
}

/// A path as the library's photos are looked up by it.
pub(super) fn path_key(path: &str) -> u128 {
    if cfg!(windows) { hash_bytes(path.replace('\\', "/").to_lowercase().as_bytes()).0 } else { hash_bytes(path.as_bytes()).0 }
}

/// A file's name and size: where to look for the same file among photos that have no quick hash.
pub(super) fn name_key(name: &str, size: u64) -> u128 {
    hash_bytes(format!("{size}/{}", name.to_lowercase()).as_bytes()).0
}

pub(super) fn quick_key(hash: &str) -> u128 {
    hash_bytes(hash.as_bytes()).0
}

/// The library's photos by what is in their files, to recognise a copy.
#[derive(Default)]
pub(super) struct Twins {
    pub quick: HashMap<u128, PhotoId>,
    /// Photos that came in another way and have no quick hash, by [`name_key`].
    pub named: HashMap<u128, PhotoId>,
}

/// Look through the library once, before anything is read.
fn look_through(photos: &[Arc<Photo>], roots: &[Root], import: u32) -> (HashMap<u128, Known>, Twins) {
    let mut known = HashMap::new();
    let mut twins = Twins::default();
    for p in photos.iter().filter(|p| p.copy_of.is_none()) {
        let Source::File { path } = &p.source else { continue };
        if roots.iter().any(|r| r.may_hold(Path::new(path))) {
            let entry =
                Known { id: p.id, size: p.file_size, modified: p.modified, ours: p.ingest == Some(import), local: p.local, deleted: p.deleted };
            known.insert(path_key(path), entry);
        }
        if p.local || p.deleted {
            continue;
        }
        match &p.quick_hash {
            Some(hash) => twins.quick.entry(quick_key(hash)).or_insert(p.id),
            None => twins.named.entry(name_key(&p.file_name, p.file_size)).or_insert(p.id),
        };
    }
    (known, twins)
}

/// Something to go through.
#[derive(Clone, Debug)]
pub(super) enum Root {
    /// A folder and all below it, or a file, as the person chose it.
    Chosen(PathBuf),
    /// Files of one folder that were refused, to be tried again.
    Again { dir: PathBuf, names: Vec<String> },
}

impl Root {
    fn path(&self) -> &Path {
        match self {
            Root::Chosen(p) | Root::Again { dir: p, .. } => p,
        }
    }

    fn may_hold(&self, path: &Path) -> bool {
        path.starts_with(self.path())
    }

    /// The chosen paths, without those inside another.
    pub fn chosen(paths: &[String]) -> Vec<Root> {
        let paths: Vec<PathBuf> = paths.iter().map(|p| PathBuf::from(native_name(p))).collect();
        let mut out: Vec<PathBuf> = Vec::new();
        for (i, p) in paths.iter().enumerate() {
            let inside = paths.iter().enumerate().any(|(j, q)| p.starts_with(q) && (p != q || j < i));
            if !inside {
                out.push(p.clone());
            }
        }
        out.into_iter().map(Root::Chosen).collect()
    }
}

/// A walk through folders of one drive.
struct Walker {
    reading: Arc<Reading>,
    volume: Volume,
    ended: Arc<AtomicBool>,
}

/// All the threads of an import.
pub(super) struct Crew {
    tx: SyncSender<Message>,
    pub stop: Arc<AtomicBool>,
    pub pause: Arc<AtomicBool>,
    patience: Patience,
    pub context: Arc<Context>,
    lanes: Mutex<Vec<Lane>>,
    walkers: Mutex<Vec<Walker>>,
    /// Every walk has been started.
    planned: AtomicBool,
    /// Folders handed out so far: each gets a number.
    folders: AtomicU32,
}

/// How the walks stand.
#[derive(Default)]
pub(super) struct Walks {
    /// Every folder has been listed.
    pub ended: bool,
    /// The walks still going on got nowhere for so long that they are given up.
    pub given_up: bool,
    /// Folders a drive does not list: the folder and for how long, in seconds.
    pub stuck: Vec<Stuck>,
    pub silent: Vec<String>,
}

impl Crew {
    pub fn new(context: Context, tx: SyncSender<Message>, patience: Patience) -> Crew {
        Crew {
            tx,
            stop: Arc::default(),
            pause: Arc::default(),
            patience,
            context: Arc::new(context),
            lanes: Mutex::default(),
            walkers: Mutex::default(),
            planned: AtomicBool::new(false),
            folders: AtomicU32::new(0),
        }
    }

    /// The readers of `volume`, starting them when it is new.
    fn lane(&self, volume: Volume) -> Arc<Shared> {
        let mut lanes = lock(&self.lanes);
        if let Some(lane) = lanes.iter().find(|l| l.shared.volume.key == volume.key) {
            return Arc::clone(&lane.shared);
        }
        let stops = (Arc::clone(&self.stop), Arc::clone(&self.pause));
        let lane = Lane::start(lanes.len(), volume, self.tx.clone(), Arc::clone(&self.context), stops, self.patience);
        let shared = Arc::clone(&lane.shared);
        lanes.push(lane);
        shared
    }

    /// Run `f` for every drive's readers.
    pub fn each_lane<T>(&self, f: impl FnMut(&mut Lane) -> T) -> Vec<T> {
        lock(&self.lanes).iter_mut().map(f).collect()
    }

    pub fn shared(&self, lane: usize) -> Option<Arc<Shared>> {
        lock(&self.lanes).get(lane).map(|l| Arc::clone(&l.shared))
    }

    pub fn wake(&self) {
        lock(&self.lanes).iter().for_each(|l| l.shared.wake());
    }

    pub fn walks(&self) -> Walks {
        let walkers = lock(&self.walkers);
        let open: Vec<&Walker> = walkers.iter().filter(|w| !w.ended.load(Ordering::Relaxed)).collect();
        let late = |limit: std::time::Duration| open.iter().filter(move |w| w.reading.silent_for() >= Some(limit));
        let planned = self.planned.load(Ordering::Acquire);
        Walks {
            ended: planned && open.is_empty(),
            given_up: planned && late(self.patience.give_up).count() == open.len(),
            stuck: late(self.patience.stall).filter_map(|w| w.reading.stuck()).collect(),
            silent: late(self.patience.give_up).map(|w| w.volume.name.clone()).collect(),
        }
    }

    /// Go through `roots`, starting with the library's own `photos` (as they are now).
    pub fn begin(self: &Arc<Crew>, roots: Vec<Root>, photos: Vec<Arc<Photo>>) -> std::io::Result<()> {
        let crew = Arc::clone(self);
        std::thread::Builder::new().name("add-photos-plan".into()).spawn(move || crew.plan(roots, photos)).map(|_| ())
    }

    fn plan(self: &Arc<Crew>, roots: Vec<Root>, photos: Vec<Arc<Photo>>) {
        let (known, twins) = look_through(&photos, &roots, self.context.id);
        drop(photos);
        let _ = self.context.known.set(known);
        if self.tx.send(Message::Library(twins)).is_err() {
            return;
        }
        // one walk for each drive, so that a drive that doesn't answer holds up no other's folders
        let mut drives: Vec<(Volume, Vec<Root>)> = Vec::new();
        for root in roots {
            let volume = self.context.disk.volume(root.path());
            match drives.iter_mut().find(|(v, _)| v.key == volume.key) {
                Some((_, roots)) => roots.push(root),
                None => drives.push((volume, vec![root])),
            }
        }
        for (volume, roots) in drives {
            let walker = Walker { reading: Arc::default(), volume, ended: Arc::default() };
            let (reading, ended) = (Arc::clone(&walker.reading), Arc::clone(&walker.ended));
            lock(&self.walkers).push(walker);
            let crew = Arc::clone(self);
            let paths: Vec<PathBuf> = roots.iter().map(|r| r.path().to_path_buf()).collect();
            let done = Arc::clone(&ended);
            let spawned = std::thread::Builder::new().name("add-photos-walk".into()).spawn(move || {
                Walk { crew: &crew, reading: &reading }.go(roots);
                reading.end();
                done.store(true, Ordering::Release);
            });
            if let Err(e) = spawned {
                for path in paths {
                    let _ = self.tx.send(Message::Unreadable { folder: record_name(path.as_os_str()), why: e.to_string() });
                }
                ended.store(true, Ordering::Release);
            }
        }
        self.planned.store(true, Ordering::Release);
    }
}

struct Walk<'a> {
    crew: &'a Crew,
    reading: &'a Reading,
}

impl Walk<'_> {
    fn go(&self, roots: Vec<Root>) {
        let cx = &*self.crew.context;
        // files chosen one by one, by the folder they are in
        let mut files: BTreeMap<PathBuf, Vec<OsString>> = BTreeMap::new();
        for root in roots {
            self.at(root.path());
            // Keep the original root identity in the ledger. A missing drive or an empty mount
            // point on another drive must not turn an interrupted import into a finished one.
            let root_path = root.path().to_path_buf();
            let Some(mark) = cx.enter(&root_path) else {
                self.tell(Message::DriveMissing(record_name(root_path.as_os_str())));
                continue;
            };
            if !self.tell(Message::RootMark { path: record_name(root_path.as_os_str()), mark }) {
                return;
            }
            // A previously encountered nested mount may have vanished completely,
            // so it might not appear in the new directory walk at all.
            for (path, expected) in &cx.expected_roots {
                let nested = PathBuf::from(native_name(path));
                if nested != root_path && nested.starts_with(&root_path) {
                    self.at(&nested);
                    if persistent(expected)
                        && let Some((mark, live)) = cx.verified_mark(&nested)
                        && mark == *expected
                    {
                        cx.remember_live(&nested, live);
                        continue;
                    }
                    lock(&cx.unavailable).push(nested);
                    if !self.tell(Message::DriveMissing(path.clone())) {
                        return;
                    }
                }
            }
            self.at(&root_path);
            match root {
                Root::Again { dir, names } => {
                    // (the folder's other files say whose a sidecar is; when it can't be listed, each file says why)
                    let mut listed = Listed { dir: dir.clone(), ..Default::default() };
                    cx.disk.walk(&dir, cx.library.as_deref(), &cx.leave_out, &mut |step| match step {
                        Streamed::Folder(found) => {
                            listed = found;
                            false
                        }
                        step => matches!(step, Streamed::Listing(..)),
                    });
                    if !self.folder(listed, Some(names)) {
                        return;
                    }
                }
                Root::Chosen(path) if cx.disk.stat(&path).is_ok() => {
                    files.entry(folder_of(&path)).or_default().extend(path.file_name().map(OsString::from));
                }
                Root::Chosen(path) => {
                    let library = cx.library.as_deref().map(crate::walk::LibraryFolder::new);
                    if path.ancestors().any(|p| cx.leave_out.holds(p)) || library.as_ref().is_some_and(|library| library.keeps_file_out(&path)) {
                        let dir = folder_of(&path);
                        let found = Found::of(Listed { dir: dir.clone(), left_out: vec![path], complete: true, ..Default::default() });
                        if !self.found(&dir, found, None) {
                            return;
                        }
                        continue;
                    }
                    if !self.tree(&path) {
                        return;
                    }
                }
            }
        }
        for (dir, mut files) in files {
            files.sort_unstable();
            // List siblings for shared XMP ownership, and use that actual listing
            // as the allow-list for explicitly selected photos too.
            let mut listed = None;
            self.at(&dir);
            cx.disk.walk(&dir, cx.library.as_deref(), &cx.leave_out, &mut |step| match step {
                Streamed::Folder(found) => {
                    listed = Some(found);
                    false
                }
                step => matches!(step, Streamed::Listing(..)),
            });
            let library = cx.library.as_deref().map(crate::walk::LibraryFolder::new);
            let allow = |name: &OsString| {
                let path = dir.join(name);
                !library.as_ref().is_some_and(|l| l.keeps_file_out(&path)) && !path.ancestors().any(|p| cx.leave_out.holds(p))
            };
            let (available, excluded): (Vec<_>, Vec<_>) = files.into_iter().partition(allow);
            let (mut found, permitted): (Found, HashSet<OsString>) = match listed {
                Some(listed) => {
                    let permitted = listed.files.iter().cloned().collect();
                    (Found::of(listed), permitted)
                }
                None if available.is_empty() => (Found::default(), HashSet::new()),
                None => {
                    if !self.tell(Message::DriveMissing(record_name(dir.as_os_str()))) {
                        return;
                    }
                    continue;
                }
            };
            // Count only explicitly requested names; the surrounding listing
            // is exclusively for checking exclusions and sidecar ownership.
            let (chosen, not_listed): (Vec<_>, Vec<_>) = available.into_iter().partition(|name| permitted.contains(name));
            let omitted = excluded.into_iter().chain(not_listed).map(|name| dir.join(name)).collect();
            let selected = Found::of(Listed { dir: dir.clone(), files: chosen, left_out: omitted, complete: true, ..Default::default() });
            found.line = selected.line;
            found.wanted = Some(selected.photos);
            if !self.found(&dir, found, None) {
                return;
            }
        }
    }

    /// Go through a folder and all below it. `false`: the import is over.
    fn tree(&self, root: &Path) -> bool {
        let cx = &*self.crew.context;
        let mut on = true;
        cx.disk.walk(root, cx.library.as_deref(), &cx.leave_out, &mut |step| {
            let go_on = match step {
                Streamed::Listing(dir, _) => {
                    self.at(&dir);
                    !self.crew.stop.load(Ordering::Relaxed)
                }
                Streamed::Folder(listed) => {
                    on = self.folder(listed, None);
                    on
                }
                // (a drive that was taken away has no more folders: they are for when it is back)
                Streamed::Unreadable(dir, _) if !cx.attached(&dir) => {
                    self.crew.lane(cx.disk.volume(&dir)).gone.store(true, Ordering::Relaxed);
                    false
                }
                Streamed::Unreadable(dir, why) => {
                    on = self.unreadable(&dir, &why.to_string());
                    on
                }
            };
            go_on && on
        });
        on
    }

    /// The folder being listed, for whoever asks what a silent drive hangs in.
    fn at(&self, dir: &Path) {
        self.reading.begin(InHand { lane: 0, seq: 0, folder: 0, path: dir.to_path_buf() });
    }

    /// Tell the session something; it may take its time to listen, and the drive is not to blame.
    fn tell(&self, message: Message) -> bool {
        self.reading.end();
        self.crew.tx.send(message).is_ok()
    }

    fn unreadable(&self, dir: &Path, why: &str) -> bool {
        self.tell(Message::Unreadable { folder: record_name(dir.as_os_str()), why: why.to_owned() })
    }

    /// Hand the files of one folder to the readers. `again`: only these files of it, which were refused before.
    fn folder(&self, listed: Listed, again: Option<Vec<String>>) -> bool {
        let dir = listed.dir.clone();
        let cx = &*self.crew.context;
        // Check the cheap live mount identity on every listed folder, including
        // host directories that become visible when a nested drive is removed.
        if !cx.attached(&dir) {
            return self.tell(Message::DriveMissing(record_name(dir.as_os_str())));
        }
        let volume = cx.disk.volume(&dir);
        let mount = Path::new(&volume.name);
        if mount.is_absolute() && dir.starts_with(mount) {
            match cx.enter_volume(mount) {
                Ok(Some(mark)) => {
                    if !self.tell(Message::RootMark { path: record_name(mount.as_os_str()), mark }) {
                        return false;
                    }
                }
                Ok(None) => {}
                Err(()) => return self.tell(Message::DriveMissing(record_name(mount.as_os_str()))),
            }
        }
        let mut found = Found::of(listed);
        if let Some(names) = &again {
            found.line = FolderLine { folder: found.line.folder, files: names.len() as u64, names: String::new(), ..Default::default() };
            let library = cx.library.as_deref().map(crate::walk::LibraryFolder::new);
            let (wanted, excluded): (Vec<_>, Vec<_>) = names.iter().map(|name| native_name(name)).partition(|name| {
                let path = dir.join(name);
                !library.as_ref().is_some_and(|l| l.keeps_file_out(&path)) && !path.ancestors().any(|p| cx.leave_out.holds(p))
            });
            // Do not silently replace a refusal by a skipped entry. Leave the session
            // interrupted for the user to review the newly excluded path.
            if !excluded.is_empty() {
                return self.tell(Message::DriveMissing(record_name(dir.as_os_str())));
            }
            found.wanted = Some(wanted);
        }
        self.found(&dir, found, again)
    }

    fn found(&self, dir: &Path, found: Found, again: Option<Vec<String>>) -> bool {
        let cx = &*self.crew.context;
        let as_before = again.is_none() && cx.done.get(&found.line.folder) == Some(&found.line.names);
        if as_before || found.line.is_empty() {
            return true;
        }
        let jobs = found.with_sidecars(dir, cx.naming);
        let lane = self.crew.lane(cx.disk.volume(dir));
        let number = self.crew.folders.fetch_add(1, Ordering::Relaxed);
        if !self.tell(Message::Folder { number, line: Box::new(found.line), again }) {
            return false;
        }
        // (a lane whose drive is gone takes nothing more; the walk finds that out itself)
        jobs.into_iter().all(|(path, sidecar)| lane.push(Job::new(number, path, Task::Look { sidecar })) || !self.crew.stop.load(Ordering::Relaxed))
    }
}

/// A folder's listing, sorted by what is what.
#[derive(Default)]
struct Found {
    line: FolderLine,
    photos: Vec<OsString>,
    /// The names of its sidecars, as [`spelled`].
    sidecars: HashSet<String>,
    /// Only these photos of it are asked for.
    wanted: Option<Vec<OsString>>,
}

/// A file name as the drives of this system tell names apart.
fn spelled(name: &std::ffi::OsStr) -> String {
    let name = name.to_string_lossy();
    if cfg!(any(windows, target_os = "macos")) { name.to_lowercase() } else { name.into_owned() }
}

impl Found {
    fn of(listed: Listed) -> Found {
        let mut out = Found::default();
        let line = &mut out.line;
        line.folder = record_name(listed.dir.as_os_str());
        line.hidden = listed.hidden as u64;
        line.partial = !listed.complete;
        line.left_out = listed.left_out.iter().filter_map(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).collect();
        line.left_out.sort_unstable();
        let mut names = lightcraft_preview::Hasher128::new();
        for name in listed.files {
            let path = Path::new(&name);
            let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
            if crate::import::is_supported(path) {
                names.str(&record_name(&name));
                out.photos.push(name);
            } else if SIDECARS.contains(&ext.as_str()) {
                // (one that arrives or goes changes what its photo says, so the folder is another one)
                names.str(&record_name(&name));
                line.sidecars += 1;
                out.sidecars.insert(spelled(&name));
            } else if VIDEOS.contains(&ext.as_str()) {
                line.videos += 1;
            } else {
                line.other += 1;
            }
        }
        line.files = out.photos.len() as u64;
        line.names = names.finish().to_string();
        out
    }

    /// The photos asked for, with the sidecar each reads: whose the shared `IMG_1.xmp` is, is decided among the files of
    /// the folder, as [`ImportStems`] does for any import. The listing says which sidecars there are, so nothing is asked
    /// of the drive.
    fn with_sidecars(&self, dir: &Path, naming: SidecarNaming) -> Vec<(PathBuf, Option<PathBuf>)> {
        let wanted = self.wanted.as_ref().unwrap_or(&self.photos).iter().map(|n| dir.join(n));
        if self.sidecars.is_empty() {
            return wanted.map(|p| (p, None)).collect();
        }
        let texts: Vec<String> = self.photos.iter().filter_map(|n| text_path(&dir.join(n))).collect();
        let kind = |path: &str| {
            let ext = Path::new(path).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
            if PICTURES.contains(&ext.as_str()) { MediaKind::Image } else { MediaKind::Raw }
        };
        let stems = ImportStems::against(&StemRivals::default(), texts.iter().map(|t| (t.as_str(), kind(t))));
        let find = |text: String| {
            let lookup = SidecarLookup { naming, owns_stem: stems.owns(&text), region_frame: Default::default() };
            lookup.candidates(&text).find(|c| c.file_name().is_some_and(|n| self.sidecars.contains(&spelled(n))))
        };
        wanted
            .map(|p| {
                let text = text_path(&p);
                (p, text.and_then(find))
            })
            .collect()
    }
}

/// What cameras and phones film, by file extension.
const VIDEOS: &[&str] =
    &["mov", "mp4", "m4v", "avi", "mts", "m2ts", "mkv", "mpg", "mpeg", "wmv", "3gp", "webm", "mxf", "insv", "360", "lrv", "braw", "r3d"];
/// What cameras and other photo applications write beside a photo.
const SIDECARS: &[&str] = &["xmp", "aae", "thm", "dop", "pp3", "cos", "cot", "cop", "on1", "nksc", "arp"];

/// Kinds of files that hold a finished picture; every other kind that is read is a camera raw.
const PICTURES: &[&str] = &["jpg", "jpeg", "png", "tif", "tiff", "webp", "psd", "psb", "jxl", "gif", "bmp", "heic", "heif", "avif"];
