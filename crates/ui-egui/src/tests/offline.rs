//! Slow or offline drives never stall a frame (issue #104): with an injected file-system probe
//! that does not answer at all until the test lets it (a sleeping NAS), the grid, the Info panel,
//! the Rename dialog, the Missing Photos view and an import keep drawing frames, the probe never
//! runs on the UI thread, and the background answers arrive once the drive wakes up.
//!
//! The NAS is a gate, not a sleep: a frame that waited for the drive would wait for good (until a
//! watchdog gives up and records it), so the tests need no frame-time budget and hold on a slow
//! or loaded machine (the FreeBSD CI VM) as they do on a fast one.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

use lightcraft_catalog::{Op, Photo, PhotoId, Source};
use lightcraft_engine::{LibrarySource, Session};
use serde_json::json;

use crate::headless::Headless;
use crate::state::{RightPanel, ViewMode};
use crate::{LightcraftApp, Services};

const N: u64 = 12;
/// How long the drive stays asleep at most: only a frame stuck waiting for it gets this far.
const WATCHDOG: Duration = Duration::from_secs(120);

/// Threads the probe ran on, and how often.
#[derive(Clone, Default)]
struct Calls {
    threads: Arc<Mutex<Vec<ThreadId>>>,
    n: Arc<AtomicUsize>,
}

impl Calls {
    fn record(&self) {
        self.threads.lock().unwrap().push(std::thread::current().id());
        self.n.fetch_add(1, Ordering::SeqCst);
    }
    fn on(&self, t: ThreadId) -> usize {
        self.threads.lock().unwrap().iter().filter(|x| **x == t).count()
    }
}

/// The sleeping drive: every file-system call waits until [`Nas::wake`] (or takes one of the
/// calls [`Nas::let_through`] allows). A watchdog wakes it after [`WATCHDOG`] and records that it
/// had to (some frame was waiting for the drive).
#[derive(Default)]
struct Nas {
    /// (awake, calls let through while asleep)
    state: Mutex<(bool, usize)>,
    changed: Condvar,
    forced: AtomicBool,
}

impl Nas {
    fn asleep() -> Arc<Self> {
        let nas = Arc::new(Nas::default());
        let dog = nas.clone();
        std::thread::spawn(move || {
            let state = dog.state.lock().unwrap();
            let (mut state, _) = dog.changed.wait_timeout_while(state, crate::headless::test_wait(WATCHDOG), |s| !s.0).unwrap();
            if !state.0 {
                dog.forced.store(true, Ordering::SeqCst);
                state.0 = true;
                dog.changed.notify_all();
            }
        });
        nas
    }
    fn wait(&self) {
        let state = self.state.lock().unwrap();
        let mut state = self.changed.wait_while(state, |s| !s.0 && s.1 == 0).unwrap();
        if !state.0 {
            state.1 -= 1;
        }
    }
    /// Answer `n` more calls, then sleep again.
    fn let_through(&self, n: usize) {
        self.state.lock().unwrap().1 += n;
        self.changed.notify_all();
    }
    fn wake(&self) {
        self.state.lock().unwrap().0 = true;
        self.changed.notify_all();
    }
    /// The watchdog had to wake the drive: a frame waited for it.
    fn forced(&self) -> bool {
        self.forced.load(Ordering::SeqCst)
    }
}

/// `N` photos whose originals are on an unreachable share, a smart previews folder, and a probe
/// that waits for the NAS to wake up before saying "not there". Called on the UI thread: a call
/// from that thread is recorded and answered at once, so a regression fails the thread check
/// instead of hanging the test.
fn offline_library(calls: &Calls, nas: &Arc<Nas>) -> Session {
    let mut s = Session::new();
    for i in 0..N {
        let path = format!("/lightcraft-offline-nas/IMG_{i:03}.jpg");
        let p = Photo::new(PhotoId(i + 1), Source::File { path }, &format!("IMG_{i:03}.jpg"), "JPEG", 600, 400, "2026-01-01T00:00:00");
        s.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
    }
    s.media.smart_dir = Some(std::env::temp_dir().join("lightcraft-offline-smart-previews-none"));
    let (c, nas, ui_thread) = (calls.clone(), nas.clone(), std::thread::current().id());
    s.media.availability.set_probe(Arc::new(move |_| {
        c.record();
        if std::thread::current().id() != ui_thread {
            nas.wait();
        }
        false
    }));
    s
}

/// Run `frames` frames while the drive sleeps; each one has to finish without it.
fn frames_while_asleep(h: &mut Headless, nas: &Nas, frames: usize, what: &str) {
    for _ in 0..frames {
        h.step();
        assert!(!nas.forced(), "a {what} frame waited for the sleeping drive");
    }
}

#[test]
fn offline_originals_never_block_a_frame() {
    let calls = Calls::default();
    let nas = Nas::asleep();
    let app = LightcraftApp::new(offline_library(&calls, &nas), Services { png: None, ..Default::default() });
    let mut h = Headless::new(app, [1200.0, 800.0], 1.0);
    let ui_thread = std::thread::current().id();
    h.app.ui.view = ViewMode::PhotoGrid;
    h.step();
    // The first frame installs fonts; finish the first layout before the drive matters.
    h.step();
    assert!(h.app.fonts_ready, "the UI is initialized");
    assert!(h.app.session.media.availability.is_background(), "the app checks files off the UI thread");

    // the grid: every cell asks for its thumbnail (which asks whether the original is there)
    h.app.session.execute("library.select", &json!({"ids": [1]})).unwrap();
    frames_while_asleep(&mut h, &nas, 20, "grid");

    // the Info panel of the active photo, in the loupe
    h.app.ui.view = ViewMode::Detail;
    h.app.ui.right = RightPanel::Info;
    frames_while_asleep(&mut h, &nas, 20, "Info panel");

    // the Rename dialog's preview (it checks which names are taken on disk)
    h.app.ui.view = ViewMode::PhotoGrid;
    h.app.ui.right = RightPanel::None;
    h.app.session.execute("library.select", &json!({"ids": [1, 2, 3]})).unwrap();
    h.app.ui.dialog = Some(crate::state::Dialog::Rename { template: "Trip-{seq:3}".into(), start: 1 });
    frames_while_asleep(&mut h, &nas, 20, "Rename dialog");
    h.app.ui.dialog = None;

    // the Missing Photos view: nothing is known yet, so nothing is listed, and frames go on
    h.app.session.execute("library.source", &json!({"kind": "missing"})).unwrap();
    assert_eq!(h.app.session.source, LibrarySource::Missing);
    frames_while_asleep(&mut h, &nas, 20, "Missing Photos");
    // the probe runs on the background worker: give it time to start on a loaded machine
    let asked = std::time::Instant::now();
    while calls.n.load(Ordering::SeqCst) == 0 && asked.elapsed() < crate::headless::test_wait(std::time::Duration::from_secs(5)) {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(calls.n.load(Ordering::SeqCst) > 0, "the probe was asked");
    assert_eq!(h.app.session.visible().len(), 0, "unknown files count as there");

    // the drive answers: the view fills in as the background checks find the files gone
    nas.wake();
    let t0 = Instant::now();
    while h.app.session.visible().len() < N as usize && t0.elapsed() < crate::headless::test_wait(Duration::from_secs(60)) {
        h.step();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(h.app.session.visible().len(), N as usize, "every photo found missing in the end");
    assert_eq!(calls.on(ui_thread), 0, "the slow probe never ran on the UI thread");
}

/// An import whose files take long to read (probe: decoding headers and hashing on a slow drive)
/// runs on a worker thread: frames go on while the drive holds every read, the probe never runs
/// on the UI thread, and Cancel stops it with what was read so far added.
#[test]
fn import_reads_files_off_the_ui_thread_and_can_be_cancelled() {
    let dir = std::env::temp_dir().join(format!("lc-ui-slow-import-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let n = 120;
    for i in 0..n {
        std::fs::write(dir.join(format!("IMG_{i:03}.jpg")), format!("not really a jpeg {i}")).unwrap();
    }
    let calls = Calls::default();
    let nas = Nas::asleep();
    let mut s = Session::new();
    let (c, drive, ui_thread) = (calls.clone(), nas.clone(), std::thread::current().id());
    s.media.file_probe = Some(Arc::new(move |p: &str| {
        c.record();
        // on the UI thread: answered at once, so a regression fails the thread check, not by hanging
        if std::thread::current().id() != ui_thread {
            drive.wait();
        }
        Ok(lightcraft_engine::media::ProbeInfo {
            width: 60,
            height: 40,
            format: "JPEG".into(),
            content_hash: Some(p.to_string()),
            ..Default::default()
        })
    }));
    let app = LightcraftApp::new(s, Services { png: None, ..Default::default() });
    let mut h = Headless::new(app, [1200.0, 800.0], 1.0);
    h.step();
    // The first frame installs fonts; finish the first layout before the drive matters.
    h.step();
    assert!(h.app.fonts_ready, "the UI is initialized");
    let undo0 = h.app.session.undo.len();
    crate::import::start_paths(&mut h.app, vec![dir.to_string_lossy().to_string()]).unwrap();
    // every read is held: frames go on, and the import's row shows (after 0.5 s) with its ✕
    frames_while_asleep(&mut h, &nas, 20, "import");
    assert!(h.app.import.is_some(), "importing");
    let id = h.app.session.activity.list().first().map(|t| t.id).expect("an import row");
    let cross = format!("activity:cancel:{id}");
    assert!(h.step_until(Duration::from_secs(60), |h| h.app.widgets.iter().any(|(w, _)| *w == cross)), "the row shows");
    assert!(!nas.forced(), "an import frame waited for the sleeping drive");
    // the drive answers one batch of reads: it joins the catalog while the next batch waits
    let batch = lightcraft_engine::import::batch_size();
    nas.let_through(batch);
    let t0 = Instant::now();
    while h.app.import.as_ref().is_some_and(|t| t.imported < batch) && t0.elapsed() < crate::headless::test_wait(Duration::from_secs(60)) {
        h.step();
        assert!(!nas.forced(), "an import frame waited for the sleeping drive");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(h.app.import.is_some(), "still importing");
    let status = h.app.import.as_ref().map(crate::import::ImportTask::status).unwrap_or_default();
    assert!(status["imported"].as_u64().unwrap_or(0) >= 8 && status["total"].as_u64().unwrap_or(0) >= 8, "{status}");
    // Cancel (the ✕ of its row in the activity stack): the files being read finish, nothing new starts
    let r = h.request("ui.clickWidget", json!({"id": cross}), Duration::from_secs(10));
    assert_eq!(r["ok"], true, "{r}");
    nas.wake();
    let t0 = Instant::now();
    while h.app.import.is_some() && t0.elapsed() < crate::headless::test_wait(Duration::from_secs(60)) {
        h.step();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(h.app.import.is_none(), "stopped");
    let added = h.app.session.catalog.len();
    assert!((8..n).contains(&added), "cancelled part-way: {added} of {n} added");
    assert_eq!(h.app.session.undo.len(), undo0 + 1, "one undo step");
    assert_eq!(calls.on(ui_thread), 0, "files were never read on the UI thread");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn offline_headline_finds_a_compatible_raw_preview_under_its_old_name() {
    use lightcraft_catalog::MediaKind;
    use lightcraft_engine::smart;
    let dir = std::env::temp_dir().join(format!("lc-ui-legacy-preview-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let source = Source::File { path: dir.join("offline.nef").to_string_lossy().into_owned() };
    let mut photo = Photo::new(PhotoId(1), source, "offline.nef", "NEF", 48, 32, "");
    // A rendered image still uses the content-only name that older releases used for all photos.
    photo.kind = MediaKind::Image;
    let legacy = dir.join(smart::file_name(&photo));
    photo.kind = MediaKind::Raw;
    let info = lightcraft_pipeline::SourceInfo { raw: true, ..Default::default() };
    let bytes = smart::encode(&lightcraft_raster::Rgb32f::filled(48, 32, [0.2; 3]), Some(&info)).unwrap();
    std::fs::write(&legacy, bytes).unwrap();
    let mut session = Session::new().with_fs();
    session.media.smart_dir = Some(dir.clone());
    let app = LightcraftApp::new(session, Default::default());
    let mut h = Headless::new(app, [1200.0, 800.0], 1.0);
    assert!(h.step_until(Duration::from_secs(10), |h| crate::thumb::offline_original(&h.app, &photo) == Some(true)));
    photo.preview_only = Some("embedded preview".into());
    assert_eq!(crate::thumb::offline_original(&h.app, &photo), Some(false));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn smart_preview_status_checks_files_off_the_ui_thread() {
    let calls = Calls::default();
    let nas = Nas::asleep();
    let app = LightcraftApp::new(offline_library(&calls, &nas), Services { png: None, ..Default::default() });
    let mut h = Headless::new(app, [1200.0, 800.0], 1.0);
    h.step();
    let ui = std::thread::current().id();
    let reply = h.send("engine.execute", json!({"command": "photo.smartPreview", "params": {"id": 1}})).unwrap();
    frames_while_asleep(&mut h, &nas, 5, "Smart Preview Status");
    assert!(reply.try_recv().is_err(), "status waits for the original probe on its worker");
    let retry = h.send("engine.execute", json!({"command": "photo.smartPreview", "params": {"id": 1}})).unwrap();
    frames_while_asleep(&mut h, &nas, 2, "Smart Preview Status");
    let busy = retry.try_recv().expect("a retry cannot start another blocked probe");
    assert_eq!(busy["ok"], false, "{busy}");
    assert_eq!(h.app.session.activity.list().iter().filter(|row| row.label == "Smart Preview Status").count(), 1);
    assert!(h.app.session.activity.list().iter().any(|row| row.label == "Smart Preview Status"));
    assert_eq!(calls.on(ui), 0);
    nas.wake();
    let deadline = Instant::now() + Duration::from_secs(10);
    let answer = loop {
        h.step();
        if let Ok(answer) = reply.try_recv() {
            break answer;
        }
        assert!(Instant::now() < deadline, "the status query answered");
        std::thread::sleep(Duration::from_millis(1));
    };
    assert_eq!(answer["ok"], true, "{answer}");
    assert_eq!(answer["result"], json!({"smartPreview": false, "originalOnline": false}));
    assert_eq!(calls.on(ui), 0);
    assert!(h.app.tasks.is_empty());
}

/// The historical receipt is an optional display, not a new default for
/// every known-gone Pick. A real existing normal thumbnail must remain painted
/// even when the selected photo has no survey pack at all.
#[test]
fn ordinary_cached_thumbnail_survives_missing_selected_pick_without_historical_receipt() {
    let library = crate::tests_fixtures::SyntheticLibrary::new("offline-cached-thumb");
    let mut app = library.app(); // intentionally no on-disk survey pack
    let id = app.session.active().expect("exact selected photo");
    app.session.execute("photo.flag", &json!({"ids":[id.0],"flag":"pick"})).unwrap();
    app.ui.view = ViewMode::PhotoGrid;
    let mut h = Headless::new(app, [1200.0, 800.0], 1.0);
    let t = Duration::from_secs(20);
    assert!(h.step_until(t, |h| h.app.renderer.thumb(id).is_some()), "ordinary online thumbnail rendered");
    let texture = h.app.renderer.thumb(id).unwrap().id();
    let painted = |h: &Headless| h.view.painted_shapes().iter().any(|s| matches!(s, egui::Shape::Mesh(mesh) if mesh.texture_id == texture));
    assert!(h.step_until(t, painted), "ordinary online thumbnail painted");

    let file = &library.paths()[0];
    let path = file.to_str().unwrap();
    std::fs::rename(file, file.with_extension("offline")).unwrap();
    h.app.session.media.availability.invalidate(path);
    let _ = h.app.session.media.availability.exists(path);
    assert!(h.step_until(t, |h| h.app.session.media.availability.is_gone(path)));
    assert!(h.app.offline_keeper_route(id), "same physical selected Pick and known gone");
    for _ in 0..4 {
        h.step();
        assert!(painted(&h), "normal cached thumbnail not blanked by a missing historical receipt");
        assert!(!h.app.offline_keeper_drawn(id), "no historical display authority manufactured");
    }
}

/// Start from an actual retained Cull keeper; only the explicit Locate
/// answer can change the original path, even after selecting another photo.
#[test]
fn historical_loupe_locates_only_the_explicit_missing_original() {
    let library = crate::tests_fixtures::SyntheticLibrary::with_dimensions("offline-keeper-locate", 2, [1728, 1152]);
    let original = &library.paths()[0];
    let other = &library.paths()[1];
    let moved = original.with_file_name("moved.png");
    let lib_path = original.parent().unwrap().join("lib");
    let mut warm = library.on_disk_app();
    warm.session.execute("library.xmpPreferences", &json!({"autoWrite":false})).unwrap();
    let id = warm.session.catalog.photos().find(|p| p.library_file() == original.to_str()).unwrap().id;
    let other_id = warm.session.catalog.photos().find(|p| p.library_file() == other.to_str()).unwrap().id;
    warm.session.execute("photo.flag", &json!({"ids":[id.0],"flag":"pick"})).unwrap();
    warm.session.execute("photo.rate", &json!({"ids":[id.0],"rating":4})).unwrap();
    warm.session.execute("photo.flag", &json!({"ids":[other_id.0],"flag":"reject"})).unwrap();
    warm.session.execute("photo.rate", &json!({"ids":[other_id.0],"rating":2})).unwrap();
    warm.session.execute("reads.scan", &json!({"ids":[id.0],"wait":true})).unwrap();
    assert_eq!(warm.session.execute("reads.of", &json!({"id":id.0})).unwrap()["status"], "measured");
    warm.session.close_library().unwrap();
    drop(warm);
    std::fs::rename(original, &moved).unwrap();

    let mut session = Session::new().with_fs();
    session.open_library(lib_path, false).unwrap();
    session.execute("library.select", &json!({"ids":[id.0],"active":id.0})).unwrap();
    session.execute("reads.pause", &json!({"on":true})).unwrap();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let recorded = asked.clone();
    let mut app = LightcraftApp::new(session, Services::default());
    app.services.picker = Some(Box::new(move |req| {
        let (tx, rx) = std::sync::mpsc::channel();
        recorded.lock().unwrap().push((req, tx));
        Ok(rx)
    }));
    app.run("lens.loupe", json!({})).unwrap();
    let mut h = Headless::new(app, [1200.0, 800.0], 1.0);
    let t = Duration::from_secs(30);
    assert!(h.step_until(t, |h| h.app.offline_keeper_route(id) && h.app.offline_keeper_drawn(id)));
    let has_action = |h: &Headless| h.app.widgets.iter().any(|(w, _)| w == "loupe:locateOfflineOriginal");
    assert!(h.step_until(t, has_action), "historical status offers Locate without leaving the photograph");
    assert!(h.app.image_rect.is_none(), "historical pixels grant no editing geometry");
    assert!(asked.lock().unwrap().is_empty(), "no chooser opens automatically");
    let path = |h: &Headless, p: PhotoId| h.app.session.catalog.photo(p).unwrap().library_file().unwrap().to_owned();
    assert_eq!(path(&h, id), original.to_string_lossy());

    for expected in 1..=2 {
        assert_eq!(h.request("ui.clickWidget", json!({"id":"loupe:locateOfflineOriginal"}), t)["ok"], true);
        assert!(h.step_until(t, |_| asked.lock().unwrap().len() == expected));
        assert_eq!(asked.lock().unwrap()[expected - 1].0.kind, crate::pick::PickKind::File);
        assert_eq!(path(&h, id), original.to_string_lossy(), "until the explicit answer the source is untouched");
        if expected == 1 {
            asked.lock().unwrap()[0].1.send(Vec::new()).unwrap();
            assert!(h.step_until(t, |h| h.app.pending_picks.is_empty()));
            assert_eq!(path(&h, id), original.to_string_lossy(), "Cancel preserves the source");
        }
    }
    h.app.run("library.select", json!({"ids":[other_id.0],"active":other_id.0})).unwrap();
    assert!(h.step_until(t, |h| !has_action(h)));
    asked.lock().unwrap()[1].1.send(vec![moved.to_string_lossy().into_owned()]).unwrap();
    assert!(h.step_until(t, |h| h.app.pending_picks.is_empty() && path(h, id) == moved.to_string_lossy()));
    assert_eq!(path(&h, other_id), other.to_string_lossy());
    assert_eq!(h.app.session.active(), Some(other_id));
    let keeper = h.app.session.catalog.photo(id).unwrap();
    let neighbour = h.app.session.catalog.photo(other_id).unwrap();
    assert_eq!((keeper.flag, keeper.rating), (lightcraft_catalog::Flag::Pick, 4));
    assert_eq!((neighbour.flag, neighbour.rating), (lightcraft_catalog::Flag::Reject, 2));
    assert!(moved.is_file() && other.is_file() && !original.exists());
}
