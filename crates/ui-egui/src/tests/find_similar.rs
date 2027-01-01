//! Find Similar Photos reads every photo of the library the first time, which left the window not
//! responding for as long as that took (issue #3468): the photos are read on a worker thread under a
//! row of the activity stack.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lightcraft_catalog::{Op, Photo, PhotoId, Source};
use lightcraft_raster::Rgb32f;
use serde_json::{Value, json};

use crate::find_similar::LABEL;
use crate::headless::Headless;
use crate::state::ViewMode;
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(60);
const PHOTOS: u64 = 12;
/// How long a read waits for a drive that isn't opened, and how long the frames may take while it does.
const GUARD: Duration = Duration::from_secs(20);
const FRAMES: Duration = Duration::from_secs(15);

/// The photos' files: a read waits for `open` (a slow drive), at most `guard`, and is counted, as
/// are the reads made on the UI thread.
struct Drive {
    open: Arc<AtomicBool>,
    reads: Arc<AtomicUsize>,
    /// The files the search read, in order.
    read: Arc<Mutex<Vec<String>>>,
    on_ui: Arc<AtomicUsize>,
}

fn app_on_a_slow_drive(guard: Duration) -> (Headless, Drive) {
    let mut app = LightcraftApp::new(lightcraft_engine::Session::new(), Services { png: None, ..Default::default() });
    for i in 0..PHOTOS {
        let path = format!("/drive/IMG_{i:04}.arw");
        let p = Photo::new(PhotoId(i + 1), Source::File { path }, &format!("IMG_{i:04}.arw"), "ARW", 64, 64, "2026-01-01T00:00:00");
        app.session.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
    }
    let drive = Drive {
        open: Arc::new(AtomicBool::new(false)),
        reads: Arc::new(AtomicUsize::new(0)),
        read: Arc::new(Mutex::new(Vec::new())),
        on_ui: Arc::new(AtomicUsize::new(0)),
    };
    let (ui, open, reads, read, on_ui) =
        (std::thread::current().id(), drive.open.clone(), drive.reads.clone(), drive.read.clone(), drive.on_ui.clone());
    let deadline = Instant::now() + guard;
    app.session.media.file_loader = Some(Arc::new(move |path: &str, _, _| {
        // (the grid reads the photos for its thumbnails too, on threads of its own)
        let thread = std::thread::current();
        if thread.name().is_some_and(|n| n.starts_with("similar-") || n.contains(LABEL)) {
            reads.fetch_add(1, Ordering::SeqCst);
            read.lock().unwrap().push(path.to_string());
        }
        if thread.id() == ui {
            on_ui.fetch_add(1, Ordering::SeqCst);
        }
        // (a hang guard: the read goes on after it, so a regression fails the test instead of hanging it)
        while !open.load(Ordering::SeqCst) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        // even photos get brighter to the right, odd ones downwards
        let across = path.bytes().rfind(u8::is_ascii_digit).is_some_and(|d| d % 2 == 0);
        let image = Rgb32f::from_fn(64, 64, |x, y| {
            let v = if across { x } else { y };
            [v as f32 / 64.0; 3]
        });
        Ok((image, Default::default()))
    }));
    (Headless::new(app, [1200.0, 800.0], 1.0), drive)
}

fn rows(h: &Headless) -> Vec<lightcraft_engine::activity::TaskInfo> {
    h.app.session.activity.list().into_iter().filter(|r| r.kind == "similar").collect()
}

/// The row's wait is over once the task has gone.
fn until_done(h: &mut Headless) {
    assert!(h.step_until(T, |h| h.app.tasks.is_empty()), "the search never ended");
}

fn ask(h: &mut Headless) -> Receiver<Value> {
    h.send("engine.execute", json!({"command": "library.findSimilar", "params": {"id": 1}})).unwrap()
}

fn answer(h: &mut Headless, rx: &Receiver<Value>) -> Value {
    let t0 = Instant::now();
    loop {
        h.step();
        if let Ok(v) = rx.try_recv() {
            return v;
        }
        assert!(t0.elapsed() < crate::headless::test_wait(T), "never answered");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// The issue's report: from the menu, the command answers at once while the files are read, the
/// window takes its frames, the row counts and can stop, and the grid shows what was found.
#[test]
fn a_search_from_the_menu_reads_off_the_ui_thread_and_the_window_goes_on() {
    let (mut h, drive) = app_on_a_slow_drive(GUARD);
    h.app.ui.view = ViewMode::Detail;
    let t0 = Instant::now();
    let r = h.app.run("library.findSimilar", json!({"id": 1})).unwrap();
    assert_eq!(r, json!({"background": true, "count": PHOTOS}));
    for _ in 0..3 {
        h.step();
    }
    // nothing has been read yet: the command and the frames waited for none of it
    assert!(t0.elapsed() < FRAMES, "the window waited for the files: {:?}", t0.elapsed());
    assert_eq!(h.app.session.filter, Default::default(), "no answer before the files are read");
    // the worker sets the row's total when it starts, which a loaded machine can leave for later
    let waited = Instant::now();
    while rows(&h)[0].total == 0 && waited.elapsed() < crate::headless::test_wait(T) {
        h.step();
        std::thread::sleep(Duration::from_millis(1));
    }
    let row = &rows(&h)[0];
    assert_eq!(row.label, LABEL);
    assert_eq!(row.total, PHOTOS);
    assert!(row.cancellable, "the row can stop the search");

    drive.open.store(true, Ordering::SeqCst);
    until_done(&mut h);
    assert_eq!(drive.on_ui.load(Ordering::SeqCst), 0, "a file was read on the UI thread");
    assert_eq!(drive.reads.load(Ordering::SeqCst), PHOTOS as usize);
    assert!(rows(&h).is_empty(), "the row goes with the search");
    let shown = h.app.session.filter.only.len();
    assert_eq!(shown, PHOTOS as usize / 2, "the photos alike are shown");
    assert_eq!(h.app.ui.view, ViewMode::PhotoGrid);
    let toast = h.app.ui.toast.as_ref().map(|t| t.0.clone()).unwrap_or_default();
    assert!(toast.starts_with(&format!("{shown} similar photos")), "{toast}");
}

fn app_with_held_and_native_loaders(guard: Duration) -> (Headless, Drive) {
    let (mut h, drive) = app_on_a_slow_drive(guard);
    let held_loader = h.app.session.media.file_loader.take().expect("held reader");
    let (fs_loader, fs_probe) = lightcraft_engine::files::fs_hooks();
    h.app.session.media.file_probe = Some(fs_probe);
    h.app.session.media.file_loader =
        Some(Arc::new(
            move |path, max_edge, with| {
                if path.starts_with("/drive/") { held_loader(path, max_edge, with) } else { fs_loader(path, max_edge, with) }
            },
        ));
    (h, drive)
}

fn start_held_search_and_await_watch_arrival(
    h: &mut Headless,
    drive: &Drive,
    query: PhotoId,
    path: &str,
    size: u64,
    original_keys: &std::collections::HashSet<String>,
) -> (PhotoId, String) {
    assert_eq!(h.app.run("library.findSimilar", json!({"id":query.0})).unwrap(), json!({"background":true,"count":PHOTOS}));
    assert!(h.step_until(T, |_| drive.reads.load(Ordering::SeqCst) == 1));
    // Only the actual scheduled UI scans can add the seen entry. The first
    // pass observes size but mustn't import; the second stable pass starts
    // the actual asynchronous ImportTask. No fabricated listing or result.
    assert!(h.step_until(T, |h| h.app.session.auto_import_seen.get(path) == Some(&size)), "first real watch pass");
    assert_eq!(h.app.session.catalog.photos().count(), PHOTOS as usize);
    assert!(
        h.step_until(T, |h| h.app.session.catalog.photos().count() == PHOTOS as usize + 1 && h.app.import.is_none()),
        "real import didn't finish"
    );
    assert_eq!(h.app.session.auto_import_seen.get(path), Some(&u64::MAX));
    let new = h.app.session.catalog.photos().find(|p| p.file_name == "arrival.png").expect("actual Watch photo");
    let new_id = new.id;
    let new_key = lightcraft_engine::media::content_key(new);
    assert!(new.in_library());
    assert!(!original_keys.contains(&new_key));
    assert_eq!((new.flag, new.rating, new.label, new.deleted), (lightcraft_catalog::Flag::None, 0, None, false));
    assert_eq!(h.app.session.catalog.albums().find(|a| a.name == "Arrivals").expect("actual import album").photos, vec![new_id]);
    (new_id, new_key)
}

fn assert_frozen_signature_coverage(h: &Headless, original_keys: &std::collections::HashSet<String>, new_key: &str, query: PhotoId, new_id: PhotoId) {
    assert_eq!(h.app.session.signatures.len(), PHOTOS as usize);
    assert!(original_keys.iter().all(|key| h.app.session.signatures.contains_key(key)));
    assert!(!h.app.session.signatures.contains_key(new_key), "the new file wasn't in the frozen read plan");
    assert_eq!(h.app.session.filter.only.len(), PHOTOS as usize / 2);
    assert!(h.app.session.filter.only.contains(&query));
    assert!(!h.app.session.filter.only.contains(&new_id));
}

/// A real watched-folder arrival is not a newer user presentation. The two automatic
/// listing passes and UI ImportTask commit+restore run while the signature reader is held.
/// The old search still answers, but coverage refers to the enlarged current catalog.
#[test]
fn real_auto_import_arrival_preserves_held_menu_find_similar() {
    let root = tempfile::tempdir().unwrap();
    let watch = root.path().join("Watch");
    std::fs::create_dir(&watch).unwrap();
    let arrival = watch.join("arrival.png");
    let (w, hgt) = (48usize, 32usize);
    let image =
        lightcraft_raster::Rgba8 { width: w, height: hgt, data: (0..w * hgt).map(|i| [(i % w * 5) as u8, (i / w * 7) as u8, 173, 255]).collect() };
    let bytes = lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(&image), &lightcraft_codecs::EncodeMeta::default()).unwrap();
    std::fs::write(&arrival, &bytes).unwrap();
    let path = arrival.to_string_lossy().into_owned();
    let size = bytes.len() as u64;

    // Use the existing held-read fixture for the original twelve contents, but
    // native filesystem decode/probe for the actual new file. Unlike a fake
    // import report, the real PNG must pass the real import job and album addition.
    // Leave room for two scheduled listing passes; the guard is checked before
    // any release so a timed-out read cannot masquerade as a held worker.
    let guard = Duration::from_secs(90);
    let started = Instant::now();
    let (mut h, drive) = app_with_held_and_native_loaders(guard);
    h.app.present_route(ViewMode::PhotoGrid);
    let query = h.app.session.catalog.photos().find(|p| p.file_name == "IMG_0000.arw").unwrap().id;
    h.app.run("library.select", json!({"ids":[query.0],"mode":"replace"})).unwrap();
    let selection = h.app.session.selection.clone();
    assert_eq!(selection.active, Some(query));
    assert_eq!(selection.ids.as_slice(), &[query]);
    let source = h.app.session.source;
    let filter = h.app.session.filter.clone();
    let original_keys = h.app.session.catalog.photos().map(|p| lightcraft_engine::media::content_key(p)).collect::<std::collections::HashSet<_>>();
    let physical = |h: &Headless| {
        let mut rows = h.app.session.catalog.photos().map(|p| (p.id, p.flag, p.rating, p.label, p.deleted)).collect::<Vec<_>>();
        rows.sort_unstable_by_key(|row| row.0);
        rows
    };
    let originals = physical(&h);
    assert_eq!(originals.len(), PHOTOS as usize);
    assert_eq!(original_keys.len(), PHOTOS as usize);
    assert!(h.app.session.signatures.is_empty());

    // A named auto-import album exercises import_batch_done's real temporary
    // selection of the imported photo for album.addPhotos, before UI restore.
    h.app.run("library.autoImport", json!({"folder":watch,"copy":false,"album":"Arrivals"})).unwrap();
    let route = h.app.host_route_mutation_revision();
    assert!(route.is_some());
    let workstation = h.app.ui.workstation_revision;
    let host = h.app.session.host_scope_mutation_revision().unwrap();
    let scope = h.app.session.find_similar_presentation_revision();
    let (new_id, new_key) = start_held_search_and_await_watch_arrival(&mut h, &drive, query, &path, size, &original_keys);
    assert!(h.app.session.host_scope_mutation_revision().unwrap() > host, "real auto-import restore ran");
    assert_eq!(h.app.session.find_similar_presentation_revision(), scope, "same visible presentation was preserved");
    assert_eq!(h.app.session.selection, selection, "automatic import restored the exact logical selection");
    assert_eq!(h.app.session.selection.ids.generation(), selection.ids.generation(), "actual saved selection restored, not rebuilt");
    assert_eq!(h.app.session.source, source);
    assert_eq!(h.app.session.filter, filter);
    assert_eq!(h.app.host_route_mutation_revision(), route);
    assert_eq!(h.app.ui.workstation_revision, workstation);
    let after_arrival = physical(&h);
    assert_eq!(after_arrival.iter().copied().filter(|r| r.0 != new_id).collect::<Vec<_>>(), originals);
    assert!(h.app.session.signatures.is_empty(), "held search hasn't published any signatures");
    assert_eq!(rows(&h).len(), 1);
    assert_eq!(drive.reads.load(Ordering::SeqCst), 1);
    assert!(started.elapsed() < guard, "the held read's hang guard must not have expired");

    drive.open.store(true, Ordering::SeqCst);
    assert!(h.step_until(T, |h| rows(h).is_empty()), "search didn't finish");
    assert_frozen_signature_coverage(&h, &original_keys, &new_key, query, new_id);
    assert_eq!(h.app.session.selection, selection);
    assert_eq!(h.app.session.source, source);
    assert_eq!(h.app.ui.view, ViewMode::PhotoGrid);
    assert_eq!(physical(&h), after_arrival);
    assert!(h.app.session.cull_run.is_none());
    let toast = h.app.ui.toast.as_ref().map(|t| t.0.as_str()).unwrap_or_default();
    assert_eq!(toast, "6 matched · 12/13 catalog items compared");
}

/// One search at a time: the menu row is off while one runs and on again after it, and a second
/// request is refused without touching the first.
#[test]
fn a_second_search_waits_for_the_first() {
    // what the menu bar draws the row from
    let row_is_on = |h: &Headless| crate::menus::menu_entries(&h.app).into_iter().find(|e| e.id == "library.findSimilar").is_some_and(|e| e.enabled);
    let (mut h, drive) = app_on_a_slow_drive(GUARD);
    assert!(row_is_on(&h));
    h.app.run("library.findSimilar", json!({"id": 1})).unwrap();
    assert!(!row_is_on(&h), "the row is off while one runs");
    let e = h.app.run("library.findSimilar", json!({"id": 2})).unwrap_err();
    assert!(e.contains("already running"), "{e}");
    assert_eq!(rows(&h).len(), 1);
    drive.open.store(true, Ordering::SeqCst);
    until_done(&mut h);
    assert!(row_is_on(&h));
    assert!(h.app.session.filter.only.contains(&PhotoId(1)), "the first search answered");
}

/// ✕ on the row: the view stays as it was, nothing is said, and the next search doesn't read again
/// what was read.
#[test]
fn stopping_leaves_the_view_alone_and_the_next_search_reads_only_the_rest() {
    let (mut h, drive) = app_on_a_slow_drive(GUARD);
    h.app.ui.view = ViewMode::Detail;
    h.app.run("library.findSimilar", json!({"id": 1})).unwrap();
    // stopped while the searched photo is being read: that one read is all it does
    assert!(h.step_until(T, |_| drive.reads.load(Ordering::SeqCst) == 1), "the first read never started");
    h.app.session.activity.cancel(rows(&h)[0].id).unwrap();
    drive.open.store(true, Ordering::SeqCst);
    until_done(&mut h);
    assert!(rows(&h).is_empty());
    assert_eq!(h.app.session.filter, Default::default());
    assert_eq!(h.app.ui.view, ViewMode::Detail);
    assert!(h.app.ui.toast.is_none(), "{:?}", h.app.ui.toast);
    assert_eq!(drive.reads.load(Ordering::SeqCst), 1);

    // Frames may decode detail/thumbnail sources independently of search signatures.
    // Isolate the signature-cache/read-count check from those decoded pixels.
    h.app.session.media.clear_sources();
    let r = h.app.run("library.findSimilar", json!({"id": 1})).unwrap();
    assert_eq!(r["count"], PHOTOS - 1, "what was read isn't read again");
    until_done(&mut h);
    // A photo the loupe or the filmstrip decoded meanwhile is measured from memory, without a read
    // (issue #3823: 10 or 11 reads of 12 on a loaded machine), so what is checked is that no file
    // was read twice, the searched photo's above all; the answer below needs every photo.
    let read = drive.read.lock().unwrap().clone();
    let mut once = read.clone();
    once.sort();
    once.dedup();
    assert_eq!(once.len(), read.len(), "a file was read twice: {read:?}");
    assert_eq!(read.iter().filter(|p| p.ends_with("IMG_0000.arw")).count(), 1, "the searched photo was read again: {read:?}");
    // and every photo was measured, from a read or from memory, not only the ones alike
    assert_eq!(h.app.session.signatures.len(), PHOTOS as usize, "a photo was not measured");
    assert_eq!(h.app.session.filter.only.len(), PHOTOS as usize / 2);
}

/// Nothing to read: the answer comes on the next frames, with no photo read.
#[test]
fn a_search_of_what_is_known_reads_nothing() {
    let (mut h, drive) = app_on_a_slow_drive(Duration::ZERO);
    drive.open.store(true, Ordering::SeqCst);
    h.app.run("library.findSimilar", json!({"id": 1})).unwrap();
    until_done(&mut h);
    let reads = drive.reads.load(Ordering::SeqCst);
    let r = h.app.run("library.findSimilar", json!({"id": 2})).unwrap();
    assert_eq!(r["count"], 0);
    until_done(&mut h);
    assert_eq!(drive.reads.load(Ordering::SeqCst), reads);
    assert!(h.app.session.filter.only.contains(&PhotoId(2)));
}

/// A refusal comes at once and starts nothing (no photo active, a photo the library doesn't have).
#[test]
fn a_search_that_cannot_start_leaves_no_row() {
    let (mut h, drive) = app_on_a_slow_drive(Duration::ZERO);
    assert!(h.app.run("library.findSimilar", json!({"id": 999})).is_err());
    assert!(h.app.run("library.findSimilar", json!({"id": "x"})).is_err());
    assert!(h.app.tasks.is_empty());
    assert!(rows(&h).is_empty());
    assert_eq!(drive.reads.load(Ordering::SeqCst), 0);
}

/// A searched photo that can't be read says so where the person is.
#[test]
fn a_photo_that_cannot_be_read_says_so() {
    let (mut h, _) = app_on_a_slow_drive(Duration::ZERO);
    h.app.session.media.file_loader = Some(Arc::new(|path: &str, _, _| Err(format!("{path}: gone"))));
    h.app.run("library.findSimilar", json!({"id": 1})).unwrap();
    until_done(&mut h);
    let toast = h.app.ui.toast.as_ref().map(|t| t.0.clone()).unwrap_or_default();
    assert!(toast.contains("can't read the photo"), "{toast}");
    assert_eq!(h.app.session.filter, Default::default());

    // Headless frames can start process-wide GPU warm-up. Keep the original assertions and
    // GPU enabled, but do not let this one-test process exit while driver work is in flight.
    #[cfg(not(target_arch = "wasm32"))]
    {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !lightcraft_engine::gpu::ready() && lightcraft_engine::gpu::enabled() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(lightcraft_engine::gpu::ready() || !lightcraft_engine::gpu::enabled(), "GPU warm-up did not finish");
        assert!(lightcraft_engine::gpu::wait_idle(Duration::from_secs(30)), "GPU work did not finish");
    }
}

/// A control request is answered when the search ends, with the command's `{photos}`, and the window
/// takes its frames meanwhile. An agent's view isn't switched for it.
#[test]
fn a_control_request_is_answered_when_the_search_ends() {
    let (mut h, drive) = app_on_a_slow_drive(GUARD);
    h.app.ui.view = ViewMode::Detail;
    let t0 = Instant::now();
    let rx = ask(&mut h);
    for _ in 0..3 {
        h.step();
    }
    assert!(t0.elapsed() < FRAMES, "the frames waited for the files: {:?}", t0.elapsed());
    assert!(rx.try_recv().is_err(), "no answer before the files are read");
    assert_eq!(rows(&h).len(), 1);
    drive.open.store(true, Ordering::SeqCst);
    let reply = answer(&mut h, &rx);
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["result"]["photos"][0]["id"], 1, "{reply}");
    assert_eq!(reply["result"]["photos"].as_array().unwrap().len(), PHOTOS as usize / 2, "{reply}");
    assert_eq!(drive.on_ui.load(Ordering::SeqCst), 0);
    assert_eq!(h.app.ui.view, ViewMode::Detail);
    assert!(h.app.ui.toast.is_none(), "{:?}", h.app.ui.toast);
}

/// `activity.cancel` stops the search; the request is told so.
#[test]
fn stopping_answers_the_request_with_an_error() {
    let (mut h, drive) = app_on_a_slow_drive(GUARD);
    let rx = ask(&mut h);
    for _ in 0..3 {
        h.step();
    }
    let id = rows(&h)[0].id;
    let r = h.request("engine.execute", json!({"command": "activity.cancel", "params": {"id": id}}), T);
    assert_eq!(r["ok"], true, "{r}");
    drive.open.store(true, Ordering::SeqCst);
    let reply = answer(&mut h, &rx);
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(reply["error"].as_str().is_some_and(|e| e.contains("stopped")), "{reply}");
    assert_eq!(h.app.session.filter, Default::default());
}

/// A request that comes while a search runs is refused at once, not left to wait.
#[test]
fn a_second_request_is_refused_at_once() {
    let (mut h, drive) = app_on_a_slow_drive(GUARD);
    let first = ask(&mut h);
    for _ in 0..3 {
        h.step();
    }
    let second = ask(&mut h);
    let refused = answer(&mut h, &second);
    assert_eq!(refused["ok"], false, "{refused}");
    assert!(refused["error"].as_str().is_some_and(|e| e.contains("already running")), "{refused}");
    drive.open.store(true, Ordering::SeqCst);
    assert_eq!(answer(&mut h, &first)["ok"], true);
}

/// A caller whose request timed out asks again: what was read stays known, so it isn't read again.
#[test]
fn a_request_nobody_waits_for_any_more_leaves_what_it_read() {
    let (mut h, drive) = app_on_a_slow_drive(Duration::ZERO);
    drive.open.store(true, Ordering::SeqCst);
    drop(ask(&mut h));
    // (a frame takes the request and starts the search)
    h.step();
    until_done(&mut h);
    let reads = drive.reads.load(Ordering::SeqCst);
    assert_eq!(reads, PHOTOS as usize);
    let rx = ask(&mut h);
    assert_eq!(answer(&mut h, &rx)["ok"], true);
    assert_eq!(drive.reads.load(Ordering::SeqCst), reads);
}

/// Another library was opened: the search stops, and neither its answer nor what it read reaches the
/// new library.
#[test]
fn another_library_stops_the_search_and_gets_nothing_from_it() {
    let (mut h, drive) = app_on_a_slow_drive(GUARD);
    let rx = ask(&mut h);
    for _ in 0..3 {
        h.step();
    }
    let dir = std::env::temp_dir().join(format!("lc-ui-similar-other-{}", std::process::id()));
    h.app.session.open_library(&dir, false).unwrap();
    h.step();
    drive.open.store(true, Ordering::SeqCst);
    let reply = answer(&mut h, &rx);
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(reply["error"].as_str().is_some_and(|e| e.contains("another library")), "{reply}");
    let read = drive.reads.load(Ordering::SeqCst);
    assert!(read < PHOTOS as usize, "it stopped reading: {read}");
    assert!(h.app.session.signatures.is_empty());
    assert_eq!(h.app.session.filter, Default::default());
    let _ = std::fs::remove_dir_all(dir);
}

/// A held thumbnail-signature worker is still useful as a cache warmer,
/// but the explicit menu request no longer owns presentation after a
/// typed route A → B → A. The final view values alone look identical.
#[test]
fn migrated_route_aba_retires_a_held_menu_find_similar() {
    let (mut h, drive) = app_on_a_slow_drive(GUARD);
    h.app.present_route(ViewMode::Detail);
    let filter = h.app.session.filter.clone();
    let old_route = h.app.host_route_mutation_revision().unwrap();
    h.app.run("library.findSimilar", json!({"id": 1})).unwrap();
    assert!(h.step_until(T, |_| drive.reads.load(Ordering::SeqCst) == 1), "held search never started");
    h.app.present_route(ViewMode::Compare);
    h.app.present_route(ViewMode::Detail);
    assert!(h.app.host_route_mutation_revision().unwrap() > old_route);
    assert_eq!(h.app.session.filter, filter);
    drive.open.store(true, Ordering::SeqCst);
    until_done(&mut h);
    assert_eq!(h.app.session.filter, filter, "retired query must not constrain a new presentation");
    assert_eq!(h.app.ui.view, ViewMode::Detail, "retired query must not force Grid");
    assert_eq!(h.app.session.signatures.len(), PHOTOS as usize, "same-library successful reads are still useful");
    assert!(rows(&h).is_empty());
    let fresh = h.app.run("library.findSimilar", json!({"id": 1})).unwrap();
    assert_eq!(fresh["count"], 0, "fresh explicit search reuses the cache");
    until_done(&mut h);
    assert_eq!(h.app.session.filter.only.len(), PHOTOS as usize / 2);
    assert_eq!(h.app.ui.view, ViewMode::PhotoGrid);
}

/// A held real signature worker no longer owns the filter after a newer
/// explicit filter and selection, even while the same Grid route stays open.
#[test]
fn same_route_manual_filter_retires_held_menu_find_similar() {
    let started = Instant::now();
    let (mut h, drive) = app_on_a_slow_drive(GUARD);
    h.app.present_route(ViewMode::PhotoGrid);
    let fixture = |name: &str| h.app.session.catalog.photos().find(|p| p.file_name == name).expect("authored fixture").id;
    // The existing loader produces horizontal gradients for even filenames,
    // vertical for odd. The target of the newer filter is not a match.
    let query = fixture("IMG_0000.arw");
    let newer = fixture("IMG_0001.arw");
    let route = h.app.host_route_mutation_revision();
    assert!(route.is_some(), "same-route retirement witness must be available");
    let workstation = h.app.ui.workstation_revision;
    let library = h.app.session.library_generation();
    let physical = |h: &Headless| {
        let mut rows = h.app.session.catalog.photos().map(|p| (p.id, p.flag, p.rating, p.label, p.deleted)).collect::<Vec<_>>();
        rows.sort_unstable_by_key(|row| row.0);
        rows
    };
    let marks_before = physical(&h);

    h.app.run("library.findSimilar", json!({"id": query.0})).unwrap();
    assert!(h.step_until(T, |_| drive.reads.load(Ordering::SeqCst) == 1), "held search never started");
    assert_eq!(rows(&h).len(), 1);

    // Real command path, not writes to public Session fields or fake result IDs.
    // This filter obtains independent ownership of the visible cohort.
    h.app.run("library.filter", json!({"only": [newer.0], "wait": true})).unwrap();
    h.app.run("library.select", json!({"ids": [newer.0], "active": newer.0})).unwrap();
    let filter = h.app.session.filter.clone();
    assert_eq!(filter.only, vec![newer]);
    assert_eq!(h.app.session.visible_cloned(), vec![newer]);
    assert_eq!(h.app.session.active(), Some(newer));
    assert_eq!(h.app.session.selection.ids.as_slice(), &[newer]);
    assert_eq!(h.app.host_route_mutation_revision(), route, "must exercise same-route supersession");
    assert_eq!(h.app.ui.workstation_revision, workstation);
    assert_eq!(h.app.ui.view, ViewMode::PhotoGrid);
    assert_eq!(h.app.session.library_generation(), library);

    assert_eq!(drive.reads.load(Ordering::SeqCst), 1, "manual commands completed while real worker remained held");
    assert!(started.elapsed() < GUARD, "held worker guard expired before releasing the drive");
    drive.open.store(true, Ordering::SeqCst);
    until_done(&mut h);
    assert_eq!(h.app.session.signatures.len(), PHOTOS as usize, "same-library successful reads remain useful");
    assert!(rows(&h).is_empty());
    assert_eq!(h.app.session.filter, filter, "retired worker must not replace the newer visible filter");
    assert_eq!(h.app.session.visible_cloned(), vec![newer]);
    assert_eq!(h.app.session.active(), Some(newer));
    assert_eq!(h.app.session.selection.ids.as_slice(), &[newer]);
    assert_eq!(h.app.ui.view, ViewMode::PhotoGrid);
    assert_eq!(physical(&h), marks_before, "supersession must not change physical marks");
    assert!(
        !h.app.ui.toast.as_ref().is_some_and(|t| t.0.contains("similar photo") || t.0.contains("catalog items compared")),
        "retired result must not announce itself"
    );
}

// Same-route supersession is independent of old route cancellation.
// The controlled fixture still executes the real signature worker and
// derives ids from its authored catalog, never a fabricated result.
fn held_menu_scope_case(setup: impl FnOnce(&mut Headless, PhotoId, PhotoId), supersede: impl FnOnce(&mut Headless, PhotoId, PhotoId)) {
    let started = Instant::now();
    let (mut h, drive) = app_on_a_slow_drive(GUARD);
    h.app.present_route(ViewMode::PhotoGrid);
    let query = h.app.session.catalog.photos().find(|p| p.file_name == "IMG_0000.arw").unwrap().id;
    let newer = h.app.session.catalog.photos().find(|p| p.file_name == "IMG_0001.arw").unwrap().id;
    h.app.run("library.select", json!({"ids":[query.0],"active":query.0})).unwrap();
    setup(&mut h, query, newer);
    let physical = |h: &Headless| {
        let mut rows = h.app.session.catalog.photos().map(|p| (p.id, p.flag, p.rating, p.label, p.deleted)).collect::<Vec<_>>();
        rows.sort_unstable_by_key(|row| row.0);
        rows
    };
    let marks = physical(&h);
    assert!(h.app.session.cull_run.is_none(), "this is a Library fixture, not a live Cull receipt test");
    let route = h.app.host_route_mutation_revision();
    let workstation = h.app.ui.workstation_revision;
    let library = h.app.session.library_generation();
    assert!(route.is_some());
    h.app.run("library.findSimilar", json!({"id":query.0})).unwrap();
    assert!(h.step_until(T, |_| drive.reads.load(Ordering::SeqCst) == 1), "held search never started");
    assert_eq!(rows(&h).len(), 1);

    supersede(&mut h, query, newer);
    let filter = h.app.session.filter.clone();
    let source = h.app.session.source;
    let selection = h.app.session.selection.clone();
    let visible = h.app.session.visible_cloned();
    assert_eq!(h.app.host_route_mutation_revision(), route);
    assert_eq!(h.app.ui.workstation_revision, workstation);
    assert_eq!(h.app.ui.view, ViewMode::PhotoGrid);
    assert_eq!(h.app.session.library_generation(), library);
    assert_eq!(drive.reads.load(Ordering::SeqCst), 1);
    assert!(started.elapsed() < GUARD, "invalid setup: worker guard elapsed");
    drive.open.store(true, Ordering::SeqCst);
    until_done(&mut h);
    assert_eq!(h.app.session.signatures.len(), PHOTOS as usize, "retirement must retain genuine same-library reads");
    assert!(rows(&h).is_empty());
    assert_eq!(h.app.session.filter, filter);
    assert_eq!(h.app.session.source, source);
    assert_eq!(h.app.session.selection, selection);
    assert_eq!(h.app.session.visible_cloned(), visible);
    assert_eq!(physical(&h), marks);
    assert!(h.app.session.cull_run.is_none());
    assert_eq!(h.app.ui.view, ViewMode::PhotoGrid);
    assert!(!h.app.ui.toast.as_ref().is_some_and(|t| t.0.contains("similar photo") || t.0.contains("catalog items compared")));
}

#[test]
fn same_route_filter_aba_retires_held_menu_search() {
    held_menu_scope_case(
        |h, _, newer| {
            // Explicit even query is independent of the already selected odd
            // photo; filter ABA cannot be mistaken for selection retirement.
            h.app.run("library.select", json!({"ids":[newer.0],"active":newer.0})).unwrap();
        },
        |h, _, newer| {
            let initial = h.app.session.filter.clone();
            let selected = h.app.session.selection.clone();
            assert_eq!(selected.active, Some(newer));
            assert_eq!(selected.ids.as_slice(), &[newer]);
            h.app.run("library.filter", json!({"only":[newer.0],"wait":true})).unwrap();
            assert_ne!(h.app.session.filter, initial);
            assert_eq!(h.app.session.selection, selected, "filter alone changed");
            h.app.run("library.clearFilter", json!({})).unwrap();
            assert_eq!(h.app.session.filter, initial, "ABA occurred between paints");
            assert_eq!(h.app.session.selection, selected, "no selection-only retirement explanation");
        },
    );
}

#[test]
fn same_route_preset_aba_retires_held_menu_search() {
    held_menu_scope_case(
        |h, _, newer| {
            // Save and apply a real filter preset, not a forged in-memory spec.
            // This fixture's Session has no disk library; save_prefs is a no-op.
            h.app.run("library.filter", json!({"only":[newer.0],"wait":true})).unwrap();
            h.app.run("filter.savePreset", json!({"name":"Different visible cohort"})).unwrap();
            h.app.run("library.clearFilter", json!({})).unwrap();
            h.app.run("library.select", json!({"ids":[newer.0],"active":newer.0})).unwrap();
        },
        |h, _, newer| {
            let initial = h.app.session.filter.clone();
            let selected = h.app.session.selection.clone();
            assert_eq!(selected.active, Some(newer));
            assert_eq!(selected.ids.as_slice(), &[newer]);
            h.app.run("filter.applyPreset", json!({"name":"Different visible cohort"})).unwrap();
            assert_ne!(h.app.session.filter, initial);
            assert_eq!(h.app.session.selection, selected);
            h.app.run("library.clearFilter", json!({})).unwrap();
            assert_eq!(h.app.session.filter, initial);
            assert_eq!(h.app.session.selection, selected);
        },
    );
}

#[test]
fn same_route_source_aba_retires_held_menu_search() {
    held_menu_scope_case(
        |_, _, _| {},
        |h, _, _| {
            let initial = h.app.session.source;
            let selected = h.app.session.selection.clone();
            h.app.run("library.source", json!({"kind":"recentlyAdded","wait":true})).unwrap();
            assert_ne!(h.app.session.source, initial);
            h.app.run("library.source", json!({"kind":"all","wait":true})).unwrap();
            assert_eq!(h.app.session.source, initial);
            assert_eq!(h.app.session.selection, selected, "source-only ABA must not rely on a changed selection");
        },
    );
}

#[test]
fn same_value_explicit_filter_retires_held_menu_search() {
    held_menu_scope_case(
        |_, _, _| {},
        |h, _, _| {
            let initial = h.app.session.filter.clone();
            h.app.run("library.filter", json!({"only":[],"wait":true})).unwrap();
            assert_eq!(h.app.session.filter, initial, "explicit Filter intent, unchanged value");
        },
    );
}

#[test]
fn same_selection_host_restore_retires_held_menu_search() {
    held_menu_scope_case(
        |_, _, _| {},
        |h, _, _| {
            let selection = h.app.session.selection.clone();
            let revision = h.app.session.host_scope_mutation_revision().unwrap();
            h.app.session.host_replace_selection(selection.clone());
            assert_eq!(h.app.session.selection, selection);
            assert!(h.app.session.host_scope_mutation_revision().unwrap() > revision);
        },
    );
}

#[test]
fn same_route_new_selection_retires_held_menu_search() {
    held_menu_scope_case(
        |_, _, _| {},
        |h, _, newer| {
            h.app.run("library.select", json!({"ids":[newer.0],"active":newer.0})).unwrap();
            assert_eq!(h.app.session.active(), Some(newer));
        },
    );
}

#[test]
fn explicit_same_target_select_retires_held_menu_search() {
    held_menu_scope_case(
        |_, _, _| {},
        |h, query, _| {
            let selected = h.app.session.selection.clone();
            assert_eq!(selected.active, Some(query));
            assert_eq!(selected.ids.as_slice(), &[query]);
            // A deliberate reselect owns this presentation despite logically
            // identical membership. Policy is explicit intent, not generation equality.
            h.app.run("library.select", json!({"ids":[query.0],"active":query.0,"mode":"replace"})).unwrap();
            assert_eq!(h.app.session.selection, selected);
        },
    );
}

#[test]
fn same_route_passive_view_queries_and_host_noop_keep_held_search_current() {
    let started = Instant::now();
    let (mut h, drive) = app_on_a_slow_drive(GUARD);
    h.app.present_route(ViewMode::PhotoGrid);
    let query = h.app.session.catalog.photos().find(|p| p.file_name == "IMG_0000.arw").unwrap().id;
    h.app.run("library.select", json!({"ids":[query.0],"active":query.0})).unwrap();
    assert_eq!(h.app.session.active(), Some(query));
    let route = h.app.host_route_mutation_revision();
    h.app.run("library.findSimilar", json!({"id":query.0})).unwrap();
    assert!(h.step_until(T, |_| drive.reads.load(Ordering::SeqCst) == 1));
    let before = h.app.session.filter.clone();
    let selected = h.app.session.selection.clone();
    let host = h.app.session.host_scope_mutation_revision();
    let active = h.app.session.selection.active;
    assert_eq!(active, Some(query));
    h.app.session.host_set_active(active);
    assert_eq!(h.app.session.host_scope_mutation_revision(), host);
    h.app.run("library.viewState", json!({})).unwrap();
    h.app.run("library.waitView", json!({})).unwrap();
    assert!(h.app.run("library.filter", json!({"notAFilter":true})).is_err(), "invalid filter never took ownership");
    assert_eq!(h.app.session.filter, before);
    assert_eq!(h.app.session.selection, selected);
    assert_eq!(h.app.host_route_mutation_revision(), route);
    assert_eq!(drive.reads.load(Ordering::SeqCst), 1);
    assert!(started.elapsed() < GUARD);
    drive.open.store(true, Ordering::SeqCst);
    until_done(&mut h);
    assert_eq!(h.app.session.signatures.len(), PHOTOS as usize);
    assert_eq!(h.app.session.filter.only.len(), PHOTOS as usize / 2, "legitimate no-op must not discard useful answer");
    assert!(h.app.session.filter.only.contains(&query));
}

#[test]
fn same_route_filter_change_does_not_retire_read_only_control_answer() {
    let started = Instant::now();
    let (mut h, drive) = app_on_a_slow_drive(GUARD);
    h.app.present_route(ViewMode::PhotoGrid);
    let query = h.app.session.catalog.photos().find(|p| p.file_name == "IMG_0000.arw").unwrap().id;
    let newer = h.app.session.catalog.photos().find(|p| p.file_name == "IMG_0001.arw").unwrap().id;
    let rx = h.send("engine.execute", json!({"command":"library.findSimilar","params":{"id":query.0,"filter":false}})).unwrap();
    assert!(h.step_until(T, |_| drive.reads.load(Ordering::SeqCst) == 1));
    h.app.run("library.filter", json!({"only":[newer.0],"wait":true})).unwrap();
    let filter = h.app.session.filter.clone();
    assert_eq!(filter.only, vec![newer]);
    let source = h.app.session.source;
    let selection = h.app.session.selection.clone();
    let visible = h.app.session.visible_cloned();
    let physical = |h: &Headless| {
        let mut rows = h.app.session.catalog.photos().map(|p| (p.id, p.flag, p.rating, p.label, p.deleted)).collect::<Vec<_>>();
        rows.sort_unstable_by_key(|row| row.0);
        rows
    };
    let marks = physical(&h);
    assert!(h.app.session.cull_run.is_none());
    assert_eq!(drive.reads.load(Ordering::SeqCst), 1);
    assert!(started.elapsed() < GUARD);
    drive.open.store(true, Ordering::SeqCst);
    let reply = answer(&mut h, &rx);
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["result"]["photos"].as_array().unwrap().len(), PHOTOS as usize / 2);
    assert_eq!(reply["result"]["coverage"], json!({"scope":"library","unit":"catalogItem","eligible":PHOTOS,"compared":PHOTOS,"unavailable":0}));
    assert_eq!(h.app.session.signatures.len(), PHOTOS as usize);
    assert_eq!(h.app.session.filter, filter);
    assert_eq!(h.app.session.source, source);
    assert_eq!(h.app.session.selection, selection);
    assert_eq!(h.app.session.visible_cloned(), visible);
    assert_eq!(physical(&h), marks);
    assert!(h.app.session.cull_run.is_none());
    assert_eq!(h.app.ui.view, ViewMode::PhotoGrid);
}

/// A control request that would mutate the current filter must also
/// retire when a migrated host presentation changes, even if no paint
/// observes the intermediate route.
#[test]
fn migrated_route_aba_refuses_a_held_filtering_control_request() {
    let (mut h, drive) = app_on_a_slow_drive(GUARD);
    h.app.present_route(ViewMode::Detail);
    let filter = h.app.session.filter.clone();
    let rx = ask(&mut h);
    assert!(h.step_until(T, |_| drive.reads.load(Ordering::SeqCst) == 1));
    h.app.present_route(ViewMode::Compare);
    h.app.present_route(ViewMode::Detail);
    drive.open.store(true, Ordering::SeqCst);
    let reply = answer(&mut h, &rx);
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(reply["error"].as_str().is_some_and(|e| e.contains("presentation changed")), "{reply}");
    assert_eq!(h.app.session.filter, filter);
    assert_eq!(h.app.ui.view, ViewMode::Detail);
    assert_eq!(h.app.session.signatures.len(), PHOTOS as usize);
}

/// A read-only control request does not own the presentation. Navigation
/// does not suppress its truthful result/coverage within the same library.
#[test]
fn migrated_route_aba_preserves_a_held_read_only_control_answer() {
    let (mut h, drive) = app_on_a_slow_drive(GUARD);
    h.app.present_route(ViewMode::Detail);
    let filter = h.app.session.filter.clone();
    let rx = h.send("engine.execute", json!({"command": "library.findSimilar", "params": {"id": 1, "filter": false}})).unwrap();
    assert!(h.step_until(T, |_| drive.reads.load(Ordering::SeqCst) == 1));
    h.app.present_route(ViewMode::Compare);
    h.app.present_route(ViewMode::Detail);
    drive.open.store(true, Ordering::SeqCst);
    let reply = answer(&mut h, &rx);
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["result"]["photos"].as_array().unwrap().len(), PHOTOS as usize / 2);
    assert_eq!(
        reply["result"]["coverage"],
        json!({"scope": "library", "unit": "catalogItem", "eligible": PHOTOS, "compared": PHOTOS, "unavailable": 0})
    );
    assert_eq!(h.app.session.filter, filter);
    assert_eq!(h.app.ui.view, ViewMode::Detail);
}

/// Archive opens and closes through real app commands between frames.
/// The view, workstation, and migrated route revision end where they
/// were. Only the existing workstation revision recorded the coverage.
#[test]
fn archive_roundtrip_retires_a_held_menu_find_similar() {
    let (mut h, drive) = app_on_a_slow_drive(GUARD);
    h.app.present_route(ViewMode::Detail);
    let filter = h.app.session.filter.clone();
    h.app.run("library.findSimilar", json!({"id": 1})).unwrap();
    assert!(h.step_until(T, |_| drive.reads.load(Ordering::SeqCst) == 1), "held search never started");
    let route = h.app.host_route_mutation_revision();
    let workstation = h.app.ui.workstation();
    let revision = h.app.ui.workstation_revision;
    h.app.run("archive.open", json!({})).unwrap();
    assert!(matches!(h.app.ui.dialog, Some(crate::state::Dialog::Archive)));
    h.app.run("view.back", json!({})).unwrap();
    assert!(h.app.ui.dialog.is_none());
    assert_eq!(h.app.ui.view, ViewMode::Detail);
    assert_eq!(h.app.ui.workstation(), workstation);
    assert_eq!(h.app.host_route_mutation_revision(), route);
    assert_ne!(h.app.ui.workstation_revision, revision);
    drive.open.store(true, Ordering::SeqCst);
    until_done(&mut h);
    assert_eq!(h.app.session.filter, filter, "covered query must not constrain the resumed presentation");
    assert_eq!(h.app.ui.view, ViewMode::Detail, "covered query must not force Grid");
    assert_eq!(h.app.session.signatures.len(), PHOTOS as usize);
    assert!(rows(&h).is_empty());
}
