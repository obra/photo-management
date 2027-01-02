//! Native file dialogs for commands, off the UI thread (#191). A synchronous dialog blocks the
//! thread that shows it, and on the desktop that was the UI thread: the window stopped answering
//! the compositor (GNOME marked LightCraft "not responding" and offered to kill it), the menu the
//! command came from stayed drawn, and the control channel went quiet until the dialog closed.
//!
//! A host that can run a dialog elsewhere installs a [`Picker`] in `Services`: it starts the
//! dialog and answers through a channel. A command that needs a path the caller didn't give
//! [`ask`]s for one and returns at once; when the dialog closes, [`poll`] runs the command again
//! with the answer filled in under the parameter it was missing. Hosts without a `Picker` (the
//! web, where browser pickers are asynchronous already; tests) answer through the synchronous
//! services as before.

use crate::{LightcraftApp, Services};
use serde_json::{Value, json};
use std::sync::mpsc::{Receiver, TryRecvError};

/// What a dialog chooses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickKind {
    /// Any number of files.
    Files,
    /// One file.
    File,
    /// One folder.
    Folder,
    /// Where to save one file.
    Save,
}

/// A dialog to show. Texts are translated already.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickRequest {
    pub kind: PickKind,
    /// The dialog's title; the host's default when `None`.
    pub title: Option<String>,
    /// One file-type filter: its name and the extensions it admits (without dots).
    pub filter: Option<(String, &'static [&'static str])>,
    /// [`PickKind::Save`]: the suggested file name.
    pub file_name: Option<String>,
}

impl PickRequest {
    pub fn files(title: Option<String>, filter: impl Into<String>, extensions: &'static [&'static str]) -> Self {
        PickRequest { kind: PickKind::Files, title, filter: Some((filter.into(), extensions)), file_name: None }
    }

    pub fn file(title: impl Into<String>, filter: impl Into<String>, extensions: &'static [&'static str]) -> Self {
        PickRequest { kind: PickKind::File, title: Some(title.into()), filter: Some((filter.into(), extensions)), file_name: None }
    }

    pub fn folder(title: impl Into<String>) -> Self {
        PickRequest { kind: PickKind::Folder, title: Some(title.into()), filter: None, file_name: None }
    }

    pub fn save(title: impl Into<String>, filter: impl Into<String>, extensions: &'static [&'static str], file_name: impl Into<String>) -> Self {
        PickRequest { kind: PickKind::Save, title: Some(title.into()), filter: Some((filter.into(), extensions)), file_name: Some(file_name.into()) }
    }
}

/// What File ▸ Import Profiles & Presets… opens.
pub const PRESET_EXTENSIONS: &[&str] = &["lcpreset", "xmp", "lrtemplate", "zip", "dng", "lmp", "mplumpack", "cube", "dcp", "lceffect"];
/// What Import Profiles… opens: LUTs, camera profiles and look profiles (`.xmp`), alone or in a folder or zip; no
/// presets (an `.xmp` that turns out to be one is reported, not imported).
pub const PROFILE_EXTENSIONS: &[&str] = &["cube", "dcp", "zip", "xmp"];

/// Does `path` name something only profiles come from: a `.cube`, `.dcp` or `.zip` file, or a folder? (An `.xmp` may
/// be a preset or a profile: see [`is_xmp_path`].)
pub fn is_profile_path(path: &str) -> bool {
    let l = path.to_ascii_lowercase();
    ["cube", "dcp", "zip"].iter().any(|e| l.ends_with(&format!(".{e}"))) || std::path::Path::new(path).is_dir()
}

/// Does `path` name an `.xmp` file, which may hold a preset or a look profile?
pub fn is_xmp_path(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".xmp")
}

/// Does `path` name a file Import Presets… takes (by its extension)?
pub fn is_preset_path(path: &str) -> bool {
    let l = path.to_ascii_lowercase();
    PRESET_EXTENSIONS.iter().any(|e| l.ends_with(&format!(".{e}")))
}

/// Can this host ask for the files Import Profiles… takes? (The web build has no file dialog.)
pub fn can_pick_profiles(app: &LightcraftApp) -> bool {
    app.services.picker.is_some() || app.services.pick_preset_files.is_some()
}

/// What Import Point Curve Presets… opens.
pub const CURVE_PRESET_EXTENSIONS: &[&str] = &["lccurve", "json"];

/// The host's dialog starter: shows the request without blocking and answers through the
/// channel with the chosen paths (none = cancelled). `Err` when no dialog could be started.
pub type Picker = Box<dyn FnMut(PickRequest) -> Result<Receiver<Vec<String>>, String>>;

/// A dialog that is up for a command. When it closes, the command runs again with the answer
/// under `key`.
pub struct Pending {
    pub command: String,
    params: Value,
    key: &'static str,
    kind: PickKind,
    rx: Receiver<Vec<String>>,
    /// The library open when the dialog was asked for ([`lightcraft_engine::Session::library_generation`]): photo
    /// ids in `params` are numbered per library, so in another one they name other photos.
    library: u64,
}

/// How a command's request for a path was answered.
pub enum Picked {
    /// A synchronous dialog answered (an empty list: cancelled).
    Now(Vec<String>),
    /// The dialog is up (or was already); the command runs again when it closes.
    Later,
    /// This host has no such dialog.
    Unavailable,
    /// This host has a background dialog, but it couldn't start (and there is no other to ask): why.
    Failed(String),
}

/// Ask for a path for `command`, which was run with `params` but without `key`. With a [`Picker`]
/// the dialog runs off the UI thread and the command comes back through [`poll`] with `key` filled
/// in; a dialog already up for the command is not opened twice. Without one (or when it couldn't
/// start), `now` asks the synchronous service: `None` only when the host has none, an empty list
/// when it opened and was cancelled, so a cancel stays a cancel after a background start error.
pub fn ask(
    app: &mut LightcraftApp,
    command: &str,
    params: &Value,
    key: &'static str,
    request: PickRequest,
    now: impl FnOnce(&mut Services) -> Option<Vec<String>>,
) -> Picked {
    if app.pending_picks.iter().any(|p| p.command == command) {
        return Picked::Later;
    }
    let mut failed = None;
    if let Some(start) = app.services.picker.as_mut() {
        let kind = request.kind;
        match start(request) {
            Ok(rx) => {
                let library = app.session.library_generation();
                app.pending_picks.push(Pending { command: command.to_string(), params: params.clone(), key, kind, rx, library });
                return Picked::Later;
            }
            Err(e) => {
                log::warn!("{command}: no background file dialog ({e}); asking on the UI thread");
                failed = Some(e.to_string());
            }
        }
    }
    match (now(&mut app.services), failed) {
        (Some(paths), _) => Picked::Now(paths),
        (None, Some(e)) => Picked::Failed(e),
        (None, None) => Picked::Unavailable,
    }
}

/// Is a dialog for `command` up that was asked for another photo than `id`, or in another library than the open one?
/// ([`ask`] opens only one dialog per command, so a request for that other photo would be lost.)
pub fn pending_for_another_photo(app: &LightcraftApp, command: &str, id: u64) -> bool {
    let library = app.session.library_generation();
    app.pending_picks.iter().any(|p| p.command == command && (p.params.get("id").and_then(Value::as_u64) != Some(id) || p.library != library))
}

/// `params` with the dialog's answer under `key`: the whole list for a `paths` key, the first
/// path otherwise.
pub fn with_answer(params: &Value, key: &str, kind: PickKind, paths: &[String]) -> Value {
    let mut p = params.as_object().cloned().unwrap_or_default();
    let answer = match kind {
        PickKind::Files => json!(paths),
        _ => json!(paths.first().cloned().unwrap_or_default()),
    };
    p.insert(key.to_string(), answer);
    Value::Object(p)
}

/// Each frame: run the commands whose dialogs have closed with something chosen; forget the
/// cancelled ones and those whose dialog went away without an answer.
pub fn poll(app: &mut LightcraftApp, ctx: &egui::Context) {
    if app.pending_picks.is_empty() {
        return;
    }
    let mut answered = Vec::new();
    let mut waiting = Vec::new();
    for p in std::mem::take(&mut app.pending_picks) {
        match p.rx.try_recv() {
            Ok(paths) if paths.is_empty() => {}
            Ok(paths) => answered.push((p, paths)),
            Err(TryRecvError::Empty) => waiting.push(p),
            Err(TryRecvError::Disconnected) => log::warn!("{}: the file dialog ended without an answer", p.command),
        }
    }
    if !waiting.is_empty() {
        // the host repaints when a dialog closes; this is the net under it
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }
    app.pending_picks = waiting;
    for (p, paths) in answered {
        // photos named by id when the dialog opened: in a library opened since, those numbers are other photos
        if (p.params.get("ids").is_some() || matches!(p.command.as_str(), "photo.locate" | "photo.locateGroup"))
            && p.library != app.session.library_generation()
        {
            app.toast_error(ctx, crate::i18n::tr("Another library was opened while the dialog was up: nothing was done").to_string());
            continue;
        }
        let params = with_answer(&p.params, p.key, p.kind, &paths);
        // a library chosen in Open Library opens once the window says so (#2718)
        let r = match crate::library_open::later(app, &p.command, &params) {
            Some(r) => r,
            None => app.run(&p.command, params),
        };
        match r {
            Ok(r) => {
                if p.command == "photo.moveToFolder" {
                    // as when the dialog answers at once: the photos that left the view leave the selection
                    crate::panels::left::keep_selection_visible(app);
                }
                if let Some(text) = answered_message(&p.command, &r) {
                    app.toast(ctx, text);
                }
            }
            Err(e) => app.toast_error(ctx, e),
        }
    }
}

/// What `command`, run with a dialog's answer, says when it worked (`None`: its result shows
/// for itself). The same words whether the dialog answered at once or later.
pub fn answered_message(command: &str, result: &Value) -> Option<String> {
    match command {
        "folder.move" => crate::panels::left::folder_moved_message(result),
        "photo.moveToFolder" => {
            Some(crate::panels::left::moved_text(result["moved"].as_u64().unwrap_or(0), &folder_name(result["folder"].as_str().unwrap_or_default())))
        }
        _ => None,
    }
}

/// The last part of the folder path `path`, as a toast names it.
pub fn folder_name(path: &str) -> String {
    std::path::Path::new(path).file_name().map_or_else(|| path.to_string(), |n| n.to_string_lossy().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::headless::Headless;
    use crate::state::Dialog;
    use std::sync::mpsc::{Sender, channel};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    const SETTLE: Duration = Duration::from_secs(20);

    type Asked = Arc<Mutex<Vec<(PickRequest, Sender<Vec<String>>)>>>;

    /// A windowless app whose host shows dialogs "elsewhere": each request is recorded with the
    /// sender that answers it. Frames run through the headless harness, so [`poll`] and the import
    /// scan happen as in the app.
    fn app_with_picker() -> (Headless, Asked) {
        let mut app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), Default::default());
        let asked: Asked = Default::default();
        let a = asked.clone();
        app.services.picker = Some(Box::new(move |req| {
            let (tx, rx) = channel();
            a.lock().unwrap().push((req, tx));
            Ok(rx)
        }));
        let mut h = Headless::new(app, [1200.0, 800.0], 1.0);
        h.settle(SETTLE);
        (h, asked)
    }

    fn photo_in(dir: &std::path::Path) -> String {
        picture_in(dir, 50)
    }

    /// As [`photo_in`], with `blue` making each file another picture (never a duplicate to an import).
    fn picture_in(dir: &std::path::Path, blue: u8) -> String {
        std::fs::create_dir_all(dir).unwrap();
        let img = lightcraft_raster::Rgba8::from_fn(16, 12, |x, y| [(x * 9) as u8, (y * 11) as u8, blue, 255]);
        let o = lightcraft_engine::export::ExportOptions { format: lightcraft_engine::export::ExportFormat::Png, ..Default::default() };
        let path = dir.join("one.png");
        std::fs::write(&path, lightcraft_engine::export::encode_image(&img, &o).unwrap()).unwrap();
        path.to_string_lossy().to_string()
    }

    /// The import review's sources once frames have run (the review opens after a background
    /// scan of the chosen paths).
    fn import_sources(h: &mut Headless) -> Option<Vec<String>> {
        h.settle(SETTLE);
        match &h.app.ui.dialog {
            Some(Dialog::Import { opts }) => Some(opts.sources.clone()),
            _ => None,
        }
    }

    #[test]
    fn import_photos_waits_for_its_dialog_and_runs_with_the_answer() {
        let dir = std::env::temp_dir().join(format!("lc-pick-{}", std::process::id()));
        let photo = photo_in(&dir);
        let (mut h, asked) = app_with_picker();
        // the command returns at once: no review of its own yet, the native dialog is up
        assert_eq!(h.app.run("file.addPhotos", json!({})).unwrap(), Value::Null);
        assert!(import_sources(&mut h).is_none());
        assert_eq!(h.app.pending_picks.len(), 1);
        {
            let asked = asked.lock().unwrap();
            assert_eq!(asked.len(), 1);
            assert_eq!(asked[0].0.kind, PickKind::Files);
            assert_eq!(asked[0].0.filter.as_ref().map(|f| f.1), Some(lightcraft_engine::import::EXTENSIONS));
        }
        // asking again while it is up opens no second dialog
        assert_eq!(h.app.run("file.addPhotos", json!({})).unwrap(), Value::Null);
        h.settle(SETTLE);
        assert_eq!(asked.lock().unwrap().len(), 1);
        assert_eq!(h.app.pending_picks.len(), 1, "still waiting");
        // the user chooses a photo: the command runs again with it and opens the import review
        asked.lock().unwrap()[0].1.send(vec![photo.clone()]).unwrap();
        assert_eq!(import_sources(&mut h), Some(vec![photo]));
        assert!(h.app.pending_picks.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_cancelled_or_vanished_dialog_runs_nothing() {
        let (mut h, asked) = app_with_picker();
        h.app.run("file.addPhotos", json!({})).unwrap();
        asked.lock().unwrap()[0].1.send(vec![]).unwrap();
        assert!(import_sources(&mut h).is_none(), "cancelled: no import review");
        assert!(h.app.pending_picks.is_empty());
        // the dialog thread ends without answering (the host dropped the sender)
        h.app.run("file.addFolder", json!({})).unwrap();
        assert_eq!(h.app.pending_picks.len(), 1);
        asked.lock().unwrap().pop();
        assert!(import_sources(&mut h).is_none());
        assert!(h.app.pending_picks.is_empty());
    }

    #[test]
    fn a_folder_dialog_fills_in_one_path_and_a_save_dialog_names_the_file() {
        let dir = std::env::temp_dir().join(format!("lc-pick-folder-{}", std::process::id()));
        let _photo = photo_in(&dir);
        let (mut h, asked) = app_with_picker();
        h.app.run("file.addFolder", json!({})).unwrap();
        assert_eq!(asked.lock().unwrap()[0].0.kind, PickKind::Folder);
        asked.lock().unwrap()[0].1.send(vec![dir.to_string_lossy().to_string()]).unwrap();
        assert_eq!(import_sources(&mut h), Some(vec![dir.to_string_lossy().to_string()]));
        // a save dialog carries the suggested name; the command's other parameters survive
        h.app.run("file.exportPresets", json!({"group": "Mine"})).unwrap();
        let req = asked.lock().unwrap().last().map(|(r, _)| r.clone()).unwrap();
        assert_eq!(req.kind, PickKind::Save);
        assert_eq!(req.file_name.as_deref(), Some("Mine.lcpreset"));
        let p = with_answer(&json!({"group": "Mine"}), "path", PickKind::Save, &["/tmp/Mine.lcpreset".to_string(), "/tmp/other".to_string()]);
        assert_eq!(p, json!({"group": "Mine", "path": "/tmp/Mine.lcpreset"}));
        assert_eq!(with_answer(&Value::Null, "paths", PickKind::Files, &["a".to_string(), "b".to_string()]), json!({"paths": ["a", "b"]}));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The preset dialogs are titled after the menu item that opened them: a group's Export
    /// Group… names the group, File ▸ Import Profiles & Presets… says profiles too, a panel's
    /// Import Presets… doesn't.
    #[test]
    fn the_preset_dialogs_are_titled_after_their_menu_item() {
        let (mut h, asked) = app_with_picker();
        let mut title = |command: &str, p: Value| {
            h.app.pending_picks.clear();
            h.app.run(command, p).unwrap();
            asked.lock().unwrap().last().and_then(|(r, _)| r.title.clone()).unwrap_or_default()
        };
        assert_eq!(title("file.exportPresets", json!({})), "Export Presets");
        assert_eq!(title("file.exportPresets", json!({"group": "Portraits"})), "Export Group “Portraits”");
        assert_eq!(title("file.importPresets", json!({})), "Import Profiles & Presets");
        assert_eq!(title("file.importPresets", json!({"from": "panel"})), "Import Presets");
    }

    /// Photo ids are numbered per library: a Move to Folder… whose dialog is answered after another library was
    /// opened would name other photos there. It moves nothing and says why.
    #[test]
    fn a_move_answered_after_another_library_opened_moves_nothing() {
        let dir = std::env::temp_dir().join(format!("lc-pick-move-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let into = dir.join("into");
        std::fs::create_dir_all(&into).unwrap();
        let mut session = lightcraft_engine::Session::new().with_fs();
        session.open_library(dir.join("lib-a"), false).unwrap();
        let first = photo_in(&dir.join("a"));
        session.execute("library.import", &json!({"paths": [first]})).unwrap();
        let id = session.active().unwrap().0;
        let mut app = LightcraftApp::new(session, Default::default());
        let asked: Asked = Default::default();
        let a = asked.clone();
        app.services.picker = Some(Box::new(move |req| {
            let (tx, rx) = channel();
            a.lock().unwrap().push((req, tx));
            Ok(rx)
        }));
        let mut h = Headless::new(app, [1200.0, 800.0], 1.0);
        h.settle(SETTLE);
        assert!(matches!(
            ask(&mut h.app, "photo.moveToFolder", &json!({"ids": [id]}), "folder", PickRequest::folder("Move"), |_| None),
            Picked::Later
        ));
        // while the dialog is up, another library opens, with a photo of the same id
        h.app.session.open_library(dir.join("lib-b"), false).unwrap();
        let second = photo_in(&dir.join("b"));
        h.app.session.execute("library.import", &json!({"paths": [second]})).unwrap();
        assert_eq!(h.app.session.active().map(|p| p.0), Some(id), "the same number names another photo now");
        asked.lock().unwrap()[0].1.send(vec![into.to_string_lossy().to_string()]).unwrap();
        h.settle(SETTLE);
        assert!(h.app.pending_picks.is_empty());
        assert!(std::path::Path::new(&first).is_file() && std::path::Path::new(&second).is_file(), "nothing moved");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The file photo `id` points at.
    fn source(app: &LightcraftApp, id: u64) -> String {
        match app.session.catalog.photo(lightcraft_catalog::PhotoId(id)).map(|p| p.source.clone()) {
            Some(lightcraft_catalog::Source::File { path }) => path,
            _ => String::new(),
        }
    }

    /// Locate Missing File… relinks the photo it was asked for: the one named by `id` (the photo menu's, which
    /// may not be the active one), and with a dialog the one that was active when it opened, not when it closed.
    #[test]
    fn locate_relinks_the_photo_it_was_asked_for_not_the_active_one() {
        let dir = std::env::temp_dir().join(format!("lc-pick-locate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut session = lightcraft_engine::Session::new().with_fs();
        session.execute("library.import", &json!({"paths": [picture_in(&dir.join("a"), 10)]})).unwrap();
        let a = session.catalog.photos().next().unwrap().id.0;
        session.execute("library.import", &json!({"paths": [picture_in(&dir.join("b"), 20)]})).unwrap();
        let b = session.catalog.photos().map(|p| p.id.0).find(|id| *id != a).unwrap();
        let mut app = LightcraftApp::new(session, Default::default());
        let asked: Asked = Default::default();
        let recorded = asked.clone();
        app.services.picker = Some(Box::new(move |req| {
            let (tx, rx) = channel();
            recorded.lock().unwrap().push((req, tx));
            Ok(rx)
        }));
        let mut h = Headless::new(app, [1200.0, 800.0], 1.0);
        h.settle(SETTLE);
        let (was_a, was_b) = (source(&h.app, a), source(&h.app, b));
        // the photo menu on B, a selected photo that is not the active one
        h.app.session.execute("library.select", &json!({"ids": [a, b], "active": a})).unwrap();
        h.app.run("photo.locate", json!({"id": b, "path": picture_in(&dir.join("c"), 30)})).unwrap();
        let moved_b = source(&h.app, b);
        assert_ne!(moved_b, was_b, "the named photo is relinked");
        assert_eq!(source(&h.app, a), was_a, "the active photo keeps its file");
        // the dialog opens for the active photo B; A is clicked while it is up
        h.app.session.execute("library.select", &json!({"ids": [b]})).unwrap();
        assert_eq!(h.app.run("photo.locate", json!({})).unwrap(), Value::Null);
        // the same photo again is the same dialog; another photo is refused while it is up, and opens no second one
        assert_eq!(h.app.run("photo.locate", json!({"id": b})).unwrap(), Value::Null);
        h.app.session.execute("library.select", &json!({"ids": [a]})).unwrap();
        assert!(h.app.run("photo.locate", json!({"id": a})).is_err(), "A is refused while B's dialog is open");
        assert!(h.app.run("photo.locate", json!({})).is_err(), "so is the active photo, A by now");
        assert_eq!(asked.lock().unwrap().len(), 1, "no second dialog");
        asked.lock().unwrap()[0].1.send(vec![picture_in(&dir.join("d"), 40)]).unwrap();
        h.settle(SETTLE);
        assert!(h.app.pending_picks.is_empty());
        assert_ne!(source(&h.app, b), moved_b, "the photo the dialog was opened for is relinked");
        assert_eq!(source(&h.app, a), was_a, "the photo active when the dialog closed keeps its file");
        // an id that names no photo is refused before any dialog opens
        assert!(h.app.run("photo.locate", json!({"id": a.max(b) + 1})).is_err());
        assert_eq!(asked.lock().unwrap().len(), 1, "no dialog for a photo that isn't there");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn open_grouped_missing_review(h: &mut Headless, asked: &Asked, original: u64, independent: u64, copy: u64, new: &str) {
        // The photo-first shell can start with no sidebar; show the real Grid and Library panel.
        assert_eq!(h.request("ui.set", json!({"view":"photoGrid","leftPanel":true}), SETTLE)["ok"], true);
        assert!(h.settle_with_file_checks(SETTLE));
        assert!(h.step_until(SETTLE, |h| h.app.widgets.iter().any(|(id, _)| id == "source:missing")));
        assert_eq!(h.request("ui.clickWidget", json!({"id":"source:missing"}), SETTLE)["ok"], true);
        assert!(h.step_until(SETTLE, |h| h.app.widgets.iter().any(|(id, _)| id == &format!("thumb:{original}"))));
        assert_eq!(h.request("ui.clickWidget", json!({"id":format!("thumb:{original}"),"button":"right"}), SETTLE)["ok"], true);
        assert!(h.step_until(SETTLE, |h| h.app.widgets.iter().any(|(id, _)| id == "button:contextRelinkGroup")));
        let menu_row = |h: &Headless| h.app.widgets.iter().find(|(id, _)| id == "button:contextRelinkGroup").map(|(_, rect)| *rect);
        let screen = h.view.ctx.content_rect();
        // On a compact viewport, the existing context menu scrolls to its later rows.
        if !menu_row(h).is_some_and(|r| r.is_positive() && screen.contains_rect(r)) {
            let x = menu_row(h).expect("context menu row was registered").center().x;
            h.request("ui.move", json!({"x":x,"y":screen.bottom()-100.0}), SETTLE);
            h.request("ui.scroll", json!({"dy":-500.0}), SETTLE);
            assert!(h.step_until(SETTLE, |h| menu_row(h).is_some_and(|r| r.is_positive() && screen.contains_rect(r))));
        }
        assert_eq!(h.request("ui.clickWidget", json!({"id":"button:contextRelinkGroup"}), SETTLE)["ok"], true);
        assert_eq!(asked.lock().unwrap()[0].0.kind, PickKind::File);
        h.app.session.execute("library.select", &json!({"ids":[independent],"active":independent})).unwrap();
        asked.lock().unwrap()[0].1.send(vec![new.to_owned()]).unwrap();
        assert!(h.step_until(SETTLE, |h| h.app.widgets.iter().any(|(id, _)| id == &format!("check:relinkGroup:{copy}"))));
    }

    fn assert_grouped_review_matching_records_and_cancel(h: &mut Headless, original: u64, copy: u64, independent: u64, old: &str, other: &str) {
        assert_eq!(source(&h.app, original), old);
        assert_eq!(source(&h.app, independent), other);
        assert_eq!(source(&h.app, copy), old);
        assert!(!h.app.widgets.iter().any(|(id, _)| id == &format!("check:relinkGroup:{independent}")));
        assert!(h.painted_text().iter().any(|t| t.contains("Identity was not verified")));
        let dialog = h.app.widgets.iter().find(|(id, _)| id == "dialog:window").unwrap().1;
        assert!(h.view.ctx.content_rect().contains_rect(dialog), "review stays within compact viewport");
        let tree = h.view.accesskit.as_ref().unwrap();
        assert!(
            tree.nodes
                .iter()
                .any(|(_, node)| node.role() == egui::accesskit::Role::CheckBox && node.label().is_some_and(|label| label.contains("same path")))
        );
        assert_eq!(h.request("ui.dialog.confirm", json!({}), SETTLE)["ok"], false, "zero selections cannot apply");
        assert_eq!(h.request("ui.clickWidget", json!({"id":"button:dialogCancel"}), SETTLE)["ok"], true);
        assert_eq!(source(&h.app, copy), old);
    }

    fn assert_grouped_review_refuses_changed_files(h: &mut Headless, ids: (u64, u64, u64), paths: (&str, &str, &str), elsewhere: &std::path::Path) {
        let (original, copy, independent) = ids;
        let (old, other, new) = paths;
        for destination_gone in [true, false] {
            h.app.run("photo.locateGroup", json!({"id":original,"path":new})).unwrap();
            h.step();
            assert_eq!(h.request("ui.clickWidget", json!({"id":format!("check:relinkGroup:{copy}")}), SETTLE)["ok"], true);
            if destination_gone {
                std::fs::rename(new, elsewhere).unwrap();
            } else {
                std::fs::copy(new, old).unwrap();
            }
            assert_eq!(h.request("ui.dialog.confirm", json!({}), SETTLE)["ok"], false);
            h.step();
            assert!(h.painted_text().iter().any(|t| t.contains("Start a fresh review")));
            assert_eq!(source(&h.app, copy), old);
            assert_eq!(source(&h.app, original), old);
            assert_eq!(source(&h.app, independent), other);
            h.request("ui.dialog.cancel", json!({}), SETTLE);
            if destination_gone {
                std::fs::rename(elsewhere, new).unwrap();
            } else {
                std::fs::remove_file(old).unwrap();
            }
        }
    }

    /// Preserve the independent master while setting up a virtual copy whose
    /// physical path genuinely differs from its original's shared path.
    fn relink_independent_fixture(session: &mut lightcraft_engine::Session, independent: u64, old: &str, claimed: &str, other: &str) {
        use lightcraft_catalog::PhotoId;
        let owner = session.catalog.photos().find(|p| p.library_file() == Some(claimed)).unwrap().id;
        let id = PhotoId(independent);
        assert_ne!(owner, id);
        let source = |s: &lightcraft_engine::Session, id| s.catalog.photo(id).unwrap().library_file().unwrap().to_owned();
        assert_eq!(source(session, id), old);
        let err = session.execute("photo.relink", &json!({"id":independent,"path":claimed})).unwrap_err();
        assert!(err.to_string().contains("claimed by independent photo records"), "{err}");
        assert_eq!(source(session, id), old);
        assert_eq!(source(session, owner), claimed);
        session.execute("photo.relink", &json!({"id":independent,"path":other})).unwrap();
        assert_eq!(source(session, id), other);
        assert_eq!(source(session, owner), claimed);
    }

    #[test]
    fn shared_missing_file_review_chooses_only_checked_records_and_refuses_stale_review() {
        let dir = tempfile::tempdir().unwrap();
        let old = picture_in(&dir.path().join("old"), 10);
        let claimed = picture_in(&dir.path().join("other"), 20);
        let other = picture_in(&dir.path().join("independent"), 30);
        let new = dir.path().join("replacement.png").to_string_lossy().into_owned();
        let mut session = lightcraft_engine::Session::new().with_fs();
        let original = session.execute("library.import", &json!({"paths":[old, claimed],"mode":"add"})).unwrap()["imported"][0].as_u64().unwrap();
        let copy = session.execute("photo.virtualCopy", &json!({"ids":[original],"name":"same path"})).unwrap()["ids"][0].as_u64().unwrap();
        let independent = session.execute("photo.virtualCopy", &json!({"ids":[original],"name":"other path"})).unwrap()["ids"][0].as_u64().unwrap();
        relink_independent_fixture(&mut session, independent, &old, &claimed, &other);
        std::fs::rename(&old, &new).unwrap();
        let mut app = LightcraftApp::new(session, Default::default());
        let asked: Asked = Default::default();
        let recorded = asked.clone();
        app.services.picker = Some(Box::new(move |req| {
            let (tx, rx) = channel();
            recorded.lock().unwrap().push((req, tx));
            Ok(rx)
        }));
        let mut h = Headless::new(app, [1025.0, 700.0], 1.0);
        h.view.ctx.enable_accesskit();
        open_grouped_missing_review(&mut h, &asked, original, independent, copy, &new);
        assert_grouped_review_matching_records_and_cancel(&mut h, original, copy, independent, &old, &other);
        assert!(h.app.run("photo.locateGroup", json!({"id":original,"path":dir.path()})).is_err(), "directory isn't a file");
        h.app.run("photo.locateGroup", json!({"id":original,"path":new})).unwrap();
        h.step();
        assert_eq!(h.request("ui.clickWidget", json!({"id":format!("check:relinkGroup:{copy}")}), SETTLE)["ok"], true);
        assert!(h.step_until(SETTLE, |h| h.painted_text().iter().any(|t| t == "1 record selected")));
        assert_eq!(h.request("ui.clickWidget", json!({"id":"button:dialogOk"}), SETTLE)["ok"], true);
        assert_eq!(source(&h.app, copy), new);
        assert_eq!(source(&h.app, original), old);
        assert_eq!(source(&h.app, independent), other);
        h.app.run("edit.undo", json!({})).unwrap();
        assert_eq!(source(&h.app, copy), old);
        h.app.run("edit.redo", json!({})).unwrap();
        assert_eq!(source(&h.app, copy), new);
        h.app.run("edit.undo", json!({})).unwrap();
        h.app.run("photo.locateGroup", json!({"id":original,"path":new})).unwrap();
        h.step();
        assert_eq!(h.request("ui.clickWidget", json!({"id":format!("check:relinkGroup:{copy}")}), SETTLE)["ok"], true);
        h.app.run("photo.rate", json!({"ids":[independent],"rating":3})).unwrap();
        assert_eq!(h.request("ui.dialog.confirm", json!({}), SETTLE)["ok"], false);
        h.step();
        assert_eq!(source(&h.app, copy), old);
        assert!(h.painted_text().iter().any(|t| t.contains("Start a fresh review")));
        assert_eq!(h.request("ui.dialog.confirm", json!({}), SETTLE)["ok"], false);
        h.request("ui.dialog.cancel", json!({}), SETTLE);

        // The reviewed file may go away, or the original come back, while the dialog is up.
        // Neither change is a catalog edit, so the engine must also recheck actual filesystem facts.
        let elsewhere = dir.path().join("temporarily-away.png");
        assert_grouped_review_refuses_changed_files(&mut h, (original, copy, independent), (&old, &other, &new), &elsewhere);

        let pending = h.app.session.catalog.queue_xmp(lightcraft_catalog::PhotoId(copy)).unwrap();
        h.app.session.catalog.apply(pending).unwrap();
        h.app.run("photo.locateGroup", json!({"id":original,"path":new})).unwrap();
        h.step();
        assert!(h.painted_text().iter().any(|t| t.contains("Pending XMP write")));
        let tree = h.view.accesskit.as_ref().unwrap();
        let pending_row = &tree
            .nodes
            .iter()
            .find(|(_, node)| node.role() == egui::accesskit::Role::CheckBox && node.label().is_some_and(|label| label.contains("same path")))
            .unwrap()
            .1;
        assert!(pending_row.is_disabled(), "pending XMP record is disabled for assistive technology too");
        h.request("ui.clickWidget", json!({"id":format!("check:relinkGroup:{copy}")}), SETTLE);
        assert_eq!(h.request("ui.dialog.confirm", json!({}), SETTLE)["ok"], false);
        assert_eq!(source(&h.app, copy), old);
        assert_eq!(source(&h.app, independent), other);
    }

    // A registered row rectangle and painted_text alone do not establish that
    // the summary's glyphs were visible: the SDK body/footer can clip them.
    fn repair_summary_ink(shape: &egui::Shape, clip: egui::Rect, words: &str, out: &mut Vec<(egui::Rect, egui::Rect, bool)>) {
        match shape {
            egui::Shape::Text(text) if text.galley.text() == words => {
                out.push((text.visual_bounding_rect(), clip, text.galley.elided));
            }
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    repair_summary_ink(shape, clip, words, out);
                }
            }
            egui::Shape::PaintChunk(chunk) => {
                for child in chunk.iter() {
                    repair_summary_ink(&child.shape, clip.intersect(child.clip_rect), words, out);
                }
            }
            _ => {}
        }
    }

    fn assert_repair_summary_visible(h: &Headless, count: usize, unchanged: usize) {
        let rect = |id| crate::control::widget_rect(&h.app, id).unwrap_or_else(|| panic!("missing {id}"));
        let body = rect("dialog:body");
        let rows = rect("repair:rows");
        let confirm = rect("button:dialogOk");
        let allowed = egui::Rect::from_min_max(
            egui::pos2(body.left(), rows.bottom().max(body.top())),
            egui::pos2(body.right(), body.bottom().min(confirm.top())),
        );
        for words in [format!("{count} record{} selected", if count == 1 { "" } else { "s" }), format!("{unchanged} unchanged")] {
            let mut matches = Vec::new();
            for shape in &h.view.shapes {
                repair_summary_ink(&shape.shape, shape.clip_rect, &words, &mut matches);
            }
            assert!(
                matches.iter().any(|(ink, clip, elided)| !*elided
                    && ink.is_positive()
                    && allowed.expand(1.0).contains_rect(*ink)
                    && clip.expand(1.0).contains_rect(*ink)),
                "complete summary {words:?} not visible: ink/actual clip/elided {matches:?}, available above pinned footer {allowed:?}, body {body:?}, rows {rows:?}"
            );
        }
    }

    fn assert_archive_repair_foreground_geometry_and_labels(h: &Headless, independent: u64) {
        let geometry = |h: &Headless, id: &str| crate::control::widget_rect(&h.app, id).unwrap_or_else(|| panic!("missing {id}"));
        let screen = h.view.ctx.content_rect();
        let foreground = geometry(h, "dialog:window");
        assert!(screen.contains_rect(foreground));
        assert!(foreground.width() >= screen.width() * 0.95);
        let left = geometry(h, "repair:oldCard");
        let right = geometry(h, "repair:candidateCard");
        let rows = geometry(h, "repair:rows");
        let confirm = geometry(h, "button:dialogOk");
        assert!(left.is_positive() && right.is_positive() && left.right() <= right.left());
        assert!(left.top() < rows.top() && right.top() < rows.top());
        assert!(rows.bottom() <= confirm.top());
        assert!(h.painted_text().iter().any(|t| t.contains("Candidate image not inspected")));
        assert!(h.painted_text().iter().any(|t| t.contains("Identity was not verified")));
        assert!(h.painted_text().iter().any(|t| t == "2 unchanged"));
        assert!(crate::control::widget_rect(&h.app, &format!("check:relinkGroup:{independent}")).is_none());
    }

    /// Real registered regions at the selected wide reference size. Keep
    /// the existing authority test intact and add the visual witness before
    /// the real checkbox click/apply/Undo. The tolerances allow font metrics
    /// and SDK title/frame padding, not the old short-card/late-footer layout.
    fn assert_repair_reference_anchors(h: &Headless) {
        let rect = |id| crate::control::widget_rect(&h.app, id).unwrap_or_else(|| panic!("missing actual {id}"));
        let title = rect("repair:heading");
        let left = rect("repair:oldCard");
        let right = rect("repair:candidateCard");
        let rows = rect("repair:rows");
        let summary = rect("repair:summary");
        let ok = rect("button:dialogOk");
        let cancel = rect("button:dialogCancel");
        assert!((75.0..=115.0).contains(&title.top()), "actual heading {title:?}");
        for card in [left, right] {
            assert!((155.0..=185.0).contains(&card.top()), "actual card starts {card:?}");
            assert!((390.0..=435.0).contains(&card.height()), "actual tall card {card:?}");
        }
        assert!((10.0..=19.0).contains(&(right.left() - left.right())), "actual card gutter {left:?}, {right:?}");
        for id in ["repair:oldPreview", "repair:candidatePreview"] {
            let preview = rect(id);
            assert!(preview.width() >= 290.0 && preview.height() >= 230.0, "actual honest preview well {preview:?}");
            assert!((215.0..=246.0).contains(&preview.top()), "actual preview y:{preview:?}");
        }
        assert!((627.0..=670.0).contains(&rows.top()), "actual record region {rows:?}");
        assert!(rows.bottom() <= summary.top() && summary.bottom() <= ok.top(), "scope and action overlap");
        assert!((765.0..=817.0).contains(&ok.top()) && (ok.top() - cancel.top()).abs() <= 1.0, "{ok:?} {cancel:?}");
        assert!(ok.width() >= 195.0 && cancel.width() >= 121.0 && ok.height() >= 46.0 && cancel.height() >= 46.0);
        for id in ["button:dialogOk", "button:dialogCancel"] {
            assert_eq!(h.app.widgets.iter().filter(|(key, _)| key == id).count(), 1, "one actual {id}, never a painted duplicate");
        }
    }

    #[test]
    fn archive_repair_foreground_is_exact_and_requires_return_from_archive() {
        let dir = tempfile::tempdir().unwrap();
        let old = picture_in(&dir.path().join("old"), 10);
        let claimed = picture_in(&dir.path().join("other"), 20);
        let other = picture_in(&dir.path().join("independent"), 30);
        let new = dir.path().join("candidate.png").to_string_lossy().into_owned();
        let mut session = lightcraft_engine::Session::new().with_fs();
        session.open_library(dir.path().join("library"), false).unwrap();
        let original = session.execute("library.import", &json!({"paths":[old, claimed],"mode":"add"})).unwrap()["imported"][0].as_u64().unwrap();
        let copy = session.execute("photo.virtualCopy", &json!({"ids":[original],"name":"same path"})).unwrap()["ids"][0].as_u64().unwrap();
        let independent =
            session.execute("photo.virtualCopy", &json!({"ids":[original],"name":"independent path"})).unwrap()["ids"][0].as_u64().unwrap();
        relink_independent_fixture(&mut session, independent, &old, &claimed, &other);
        session.execute("library.select", &json!({"ids":[independent],"active":independent})).unwrap();
        std::fs::rename(&old, &new).unwrap();
        let mut h = Headless::new(LightcraftApp::new(session, Default::default()), [1440.0, 900.0], 1.0);
        h.view.ctx.enable_accesskit();
        h.app.run("archive.open", json!({})).unwrap();
        assert!(h.settle(SETTLE));
        let before = h.app.session.selection.clone();
        assert!(h.app.run("photo.locateGroup", json!({"id":original,"path":new})).is_err());
        assert!(matches!(h.app.ui.dialog, Some(Dialog::Archive)));
        assert_eq!(source(&h.app, original), old);
        assert_eq!(source(&h.app, copy), old);
        assert_eq!(h.request("ui.clickWidget", json!({"id":"button:dialogOk"}), SETTLE)["ok"], true);
        assert!(h.app.ui.dialog.is_none());
        assert_eq!(h.app.session.selection, before);

        // Explicit deliberate exact-ID route, never the active unrelated photo.
        h.app.run("photo.locateGroup", json!({"id":original,"path":new})).unwrap();
        assert!(h.settle(SETTLE));
        let Some(Dialog::RelinkGroup { review, selected, .. }) = &h.app.ui.dialog else { panic!("missing actual repair") };
        assert_eq!(review["reviewedId"], original);
        assert_eq!(review["oldPath"], old);
        assert_eq!(review["path"], new);
        assert_eq!(review["identityVerified"], false);
        assert!(selected.is_empty());
        assert_archive_repair_foreground_geometry_and_labels(&h, independent);
        assert_repair_reference_anchors(&h);
        assert_repair_summary_visible(&h, 0, 2);
        assert_eq!(h.request("ui.dialog.confirm", json!({}), SETTLE)["ok"], false);
        assert_eq!(h.request("ui.clickWidget", json!({"id":format!("check:relinkGroup:{copy}")}), SETTLE)["ok"], true);
        assert!(h.step_until(SETTLE, |h| h.painted_text().iter().any(|t| t == "1 record selected")));
        assert!(h.painted_text().iter().any(|t| t == "1 unchanged"));
        assert_repair_summary_visible(&h, 1, 1);
        assert_repair_reference_anchors(&h);
        assert_eq!(h.request("ui.clickWidget", json!({"id":"button:dialogOk"}), SETTLE)["ok"], true);
        assert_eq!(source(&h.app, original), old);
        assert_eq!(source(&h.app, copy), new);
        assert_eq!(source(&h.app, independent), other);
        assert!(std::path::Path::new(&new).is_file() && !std::path::Path::new(&old).exists());
        h.app.run("edit.undo", json!({})).unwrap();
        assert_eq!(source(&h.app, copy), old);
        assert_eq!(source(&h.app, independent), other);
    }

    #[test]
    fn archive_repair_cached_catalog_render_must_be_the_exact_reviewed_record() {
        use lightcraft_catalog::PhotoId;
        let dir = tempfile::tempdir().unwrap();
        let old = picture_in(&dir.path().join("old"), 10);
        let other = picture_in(&dir.path().join("other"), 20);
        let new = dir.path().join("candidate.png").to_string_lossy().into_owned();
        let mut session = lightcraft_engine::Session::new().with_fs();
        session.execute("library.import", &json!({"paths":[old,other],"mode":"add"})).unwrap();
        let id = session.active().unwrap();
        let old = session.catalog.photo(id).unwrap().library_file().unwrap().to_owned();
        let mut h = Headless::new(LightcraftApp::new(session, Default::default()), [1440.0, 900.0], 1.0);
        h.app.run("lens.grid", json!({})).unwrap();
        assert!(h.step_until(SETTLE, |h| h.app.session.catalog.photo(id).is_some_and(|p| h.app.renderer.thumb_of_current(p).is_some())));
        let expected = h.app.renderer.thumb_of_current(h.app.session.catalog.photo(id).unwrap()).unwrap().id();
        std::fs::rename(&old, &new).unwrap();
        h.app.run("photo.locateGroup", json!({"id":id.0,"path":new})).unwrap();
        // Immediately inspect the actual resident render: the preview helper
        // is read-only and never schedules a candidate or source render.
        let Some(Dialog::RelinkGroup { library, review, .. }) = &h.app.ui.dialog else { panic!("review missing") };
        let review = review.clone();
        let library = *library;
        let lookup = crate::dialogs::relink_group::cached_reviewed_thumb;
        assert_eq!(lookup(&h.app, library, &review).map(|t| t.id()), Some(expected));
        let wrong_id = h.app.session.catalog.photos().find(|p| p.id != id).unwrap().id;
        let mut invalid = review.clone();
        invalid["reviewedId"] = json!(wrong_id.0);
        assert!(lookup(&h.app, library, &invalid).is_none());
        invalid = review.clone();
        invalid["oldPath"] = json!(new);
        assert!(lookup(&h.app, library, &invalid).is_none());
        assert!(lookup(&h.app, library.wrapping_add(1), &review).is_none());
        assert!(lookup(&h.app, library, &json!({"reviewedId":PhotoId(u64::MAX).0,"oldPath":old})).is_none());
        // The real picker/plan stays unapplied; showing a cached picture never
        // becomes evidence that a candidate is identical.
        assert_eq!(review["identityVerified"], false);
        assert_eq!(source(&h.app, id.0), old);
        assert_eq!(h.request("ui.dialog.confirm", json!({}), SETTLE)["ok"], false);
        h.request("ui.dialog.cancel", json!({}), SETTLE);
        assert_eq!(source(&h.app, id.0), old);
    }

    fn repair_compact_visibility_case(size: [f32; 2], scale: f32) {
        let dir = tempfile::tempdir().unwrap();
        let old = picture_in(&dir.path().join("old"), 10);
        let new = dir.path().join("candidate.png").to_string_lossy().into_owned();
        let mut session = lightcraft_engine::Session::new().with_fs();
        session.execute("library.import", &json!({"paths":[old],"mode":"add"})).unwrap();
        let id = session.active().unwrap().0;
        std::fs::rename(&old, &new).unwrap();
        let mut h = Headless::new(LightcraftApp::new(session, Default::default()), size, scale);
        h.view.ctx.enable_accesskit();
        h.app.run("photo.locateGroup", json!({"id":id,"path":new})).unwrap();
        assert!(h.settle(SETTLE));
        let rect = |h: &Headless, id: &str| crate::control::widget_rect(&h.app, id).unwrap_or_else(|| panic!("missing {id}"));
        let ok = rect(&h, "button:dialogOk");
        let cancel = rect(&h, "button:dialogCancel");
        let rows = rect(&h, "repair:rows");
        let comparison = rect(&h, "repair:comparison");
        assert!(h.view.ctx.content_rect().contains_rect(ok) && h.view.ctx.content_rect().contains_rect(cancel));
        assert!(comparison.is_positive() && comparison.bottom() <= rows.top() && rows.bottom() <= ok.top());
        assert!(rows.height() >= 30.0, "comparison must leave room for actual records: {rows:?}");
        assert_repair_summary_visible(&h, 0, 1);
        let check = format!("check:relinkGroup:{id}");
        let hit = crate::control::widget_hit(&h.app, &check).unwrap();
        assert!(hit.enabled && crate::control::widget_target_visible(&h.view.ctx, Some(hit), hit.interact_rect.center()));
        assert_eq!(h.request("ui.dialog.confirm", json!({}), SETTLE)["ok"], false);
        assert_eq!(h.request("ui.clickWidget", json!({"id":check}), SETTLE)["ok"], true);
        assert!(h.step_until(SETTLE, |h| h.painted_text().iter().any(|t| t == "1 record selected")));
        assert_repair_summary_visible(&h, 1, 0);
        assert_eq!(h.request("ui.clickWidget", json!({"id":"button:dialogCancel"}), SETTLE)["ok"], true);
        assert_eq!(source(&h.app, id), old);
        assert!(std::path::Path::new(&new).is_file());
    }

    #[test]
    fn archive_repair_compact_review_keeps_real_controls_and_exact_empty_selection() {
        repair_compact_visibility_case([600.0, 400.0], 1.5);
    }

    #[test]
    fn archive_repair_tiny_review_keeps_one_scrollable_record_and_the_full_summary() {
        repair_compact_visibility_case([400.0, 300.0], 2.0);
    }

    #[test]
    fn shared_missing_file_review_scrolls_to_last_record_without_losing_footer() {
        let dir = tempfile::tempdir().unwrap();
        let long = dir.path().join("長い写真フォルダー-".repeat(7)).join("旅行の写真-".repeat(12));
        let old = picture_in(&long, 10);
        let new_dir = dir.path().join("移動した写真-".repeat(12)).join("アーカイブ-".repeat(12));
        std::fs::create_dir_all(&new_dir).unwrap();
        let new = new_dir.join("一枚.png").to_string_lossy().into_owned();
        let mut session = lightcraft_engine::Session::new().with_fs();
        session.execute("library.import", &json!({"paths":[old],"mode":"add"})).unwrap();
        let original = session.active().unwrap().0;
        let copies = session.execute("photo.virtualCopy", &json!({"ids":vec![original;127],"name":"現像コピー"})).unwrap();
        assert_eq!(copies["ids"].as_array().unwrap().len(), 127);
        std::fs::rename(&old, &new).unwrap();
        let app = LightcraftApp::new(session, Default::default());
        let mut h = Headless::new(app, [1025.0, 700.0], 1.0);
        h.app.run("photo.locateGroup", json!({"id":original,"path":new})).unwrap();
        // Measure only the completed modal pass, not its first sizing/layout frame.
        assert!(h.step_until(SETTLE, |h| h.app.widgets.iter().any(|(id, _)| id == "button:dialogOk")));
        assert!(h.settle(SETTLE));
        let Some(Dialog::RelinkGroup { review, .. }) = &h.app.ui.dialog else { panic!("relink review missing") };
        let records = review["records"].as_array().unwrap();
        assert_eq!(records.len(), 128);
        let first = format!("check:relinkGroup:{}", records[0]["id"].as_u64().unwrap());
        let last = format!("check:relinkGroup:{}", records[127]["id"].as_u64().unwrap());
        let last_id = records[127]["id"].as_u64().unwrap();
        let rect = |h: &Headless, id: &str| h.app.widgets.iter().find(|(key, _)| key == id).map(|(_, r)| *r);
        let footer = rect(&h, "button:dialogOk").unwrap();
        let cancel = rect(&h, "button:dialogCancel").unwrap();
        let first_rect = rect(&h, &first).unwrap();
        assert_repair_summary_visible(&h, 0, 128);
        assert!(first_rect.is_positive() && first_rect.bottom() < footer.top());
        assert!(h.view.ctx.content_rect().contains_rect(footer) && h.view.ctx.content_rect().contains_rect(cancel));
        assert!(!rect(&h, &last).is_some_and(|r| r.is_positive()), "off-screen checkbox cannot expose a hit rectangle");
        h.request("ui.clickWidget", json!({"id":last}), SETTLE);
        assert!(matches!(&h.app.ui.dialog, Some(Dialog::RelinkGroup { selected, .. }) if selected.is_empty()));
        h.request("ui.move", json!({"x":first_rect.center().x,"y":first_rect.center().y}), SETTLE);
        for _ in 0..8 {
            h.request("ui.scroll", json!({"dy":-5000.0}), SETTLE);
            h.step();
        }
        assert!(h.step_until(SETTLE, |h| rect(h, &last).is_some_and(|r| r.is_positive() && r.bottom() < footer.top())));
        let bottom = rect(&h, &last).unwrap();
        let footer = rect(&h, "button:dialogOk").unwrap();
        assert!(bottom.bottom() <= footer.top() && h.view.ctx.content_rect().contains_rect(footer));
        assert_eq!(h.request("ui.clickWidget", json!({"id":last}), SETTLE)["ok"], true);
        assert!(h.step_until(SETTLE, |h| h.painted_text().iter().any(|t| t == "1 record selected")));
        assert_repair_summary_visible(&h, 1, 127);
        assert_eq!(h.request("ui.clickWidget", json!({"id":"button:dialogOk"}), SETTLE)["ok"], true);
        assert_eq!(source(&h.app, last_id), new);
        assert_eq!(source(&h.app, original), old, "the other 127 records remain at the original path");
        assert_eq!(h.app.session.catalog.photos().filter(|p| p.library_file() == Some(old.as_str())).count(), 127);
    }

    #[test]
    fn shared_missing_file_picker_and_review_cannot_cross_libraries() {
        let dir = tempfile::tempdir().unwrap();
        let old = picture_in(&dir.path().join("old"), 10);
        let new = dir.path().join("replacement.png").to_string_lossy().into_owned();
        let other = picture_in(&dir.path().join("other"), 20);
        let mut session = lightcraft_engine::Session::new().with_fs();
        session.open_library(dir.path().join("a"), false).unwrap();
        session.execute("library.import", &json!({"paths":[old]})).unwrap();
        let id = session.active().unwrap().0;
        std::fs::rename(&old, &new).unwrap();
        let mut app = LightcraftApp::new(session, Default::default());
        let asked: Asked = Default::default();
        let recorded = asked.clone();
        app.services.picker = Some(Box::new(move |req| {
            let (tx, rx) = channel();
            recorded.lock().unwrap().push((req, tx));
            Ok(rx)
        }));
        let mut h = Headless::new(app, [1025.0, 700.0], 1.0);
        h.app.run("photo.locateGroup", json!({"id":id})).unwrap();
        h.app.session.open_library(dir.path().join("b"), false).unwrap();
        h.app.session.execute("library.import", &json!({"paths":[other]})).unwrap();
        assert_eq!(h.app.session.active().unwrap().0, id);
        asked.lock().unwrap()[0].1.send(vec![new.clone()]).unwrap();
        assert!(h.step_until(SETTLE, |h| h.app.pending_picks.is_empty()));
        assert!(h.app.ui.dialog.is_none(), "a picker for another library cannot open a review");
        assert_eq!(source(&h.app, id), other);

        h.app.session.open_library(dir.path().join("a"), false).unwrap();
        h.app.run("photo.locateGroup", json!({"id":id,"path":new})).unwrap();
        h.step();
        assert_eq!(h.request("ui.clickWidget", json!({"id":format!("check:relinkGroup:{id}")}), SETTLE)["ok"], true);
        h.app.session.open_library(dir.path().join("b"), false).unwrap();
        assert_eq!(h.request("ui.dialog.confirm", json!({}), SETTLE)["ok"], false);
        assert_eq!(source(&h.app, id), other, "stale review does not edit a reused photo ID");
        h.app.session.open_library(dir.path().join("a"), false).unwrap();
        assert_eq!(source(&h.app, id), old, "the original record is also untouched");
    }

    /// As a move: a Locate Missing File… answered after another library was opened would relink the photo with
    /// that number there. It relinks nothing.
    #[test]
    fn a_locate_answered_after_another_library_opened_relinks_nothing() {
        let dir = std::env::temp_dir().join(format!("lc-pick-locate-lib-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut session = lightcraft_engine::Session::new().with_fs();
        session.open_library(dir.join("lib-a"), false).unwrap();
        session.execute("library.import", &json!({"paths": [picture_in(&dir.join("a"), 10)]})).unwrap();
        let id = session.active().unwrap().0;
        let mut app = LightcraftApp::new(session, Default::default());
        let asked: Asked = Default::default();
        let recorded = asked.clone();
        app.services.picker = Some(Box::new(move |req| {
            let (tx, rx) = channel();
            recorded.lock().unwrap().push((req, tx));
            Ok(rx)
        }));
        let mut h = Headless::new(app, [1200.0, 800.0], 1.0);
        h.settle(SETTLE);
        assert_eq!(h.app.run("photo.locate", json!({})).unwrap(), Value::Null);
        assert_eq!(h.app.pending_picks.len(), 1, "the dialog is up");
        // while it is up, another library opens, with a photo of the same id
        h.app.session.open_library(dir.join("lib-b"), false).unwrap();
        h.app.session.execute("library.import", &json!({"paths": [picture_in(&dir.join("b"), 20)]})).unwrap();
        assert_eq!(h.app.session.active().map(|p| p.0), Some(id), "the same number names another photo now");
        let was = source(&h.app, id);
        assert!(h.app.run("photo.locate", json!({})).is_err(), "a Locate in the new library is refused while the old one's dialog is up");
        assert_eq!(asked.lock().unwrap().len(), 1, "no second dialog");
        asked.lock().unwrap()[0].1.send(vec![picture_in(&dir.join("c"), 30)]).unwrap();
        h.settle(SETTLE);
        assert!(h.app.pending_picks.is_empty());
        assert_eq!(source(&h.app, id), was, "the other library's photo keeps its file");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn without_a_picker_the_synchronous_dialog_answers_at_once() {
        let dir = std::env::temp_dir().join(format!("lc-pick-sync-{}", std::process::id()));
        let photo = photo_in(&dir);
        let mut app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), Default::default());
        let p = photo.clone();
        app.services.pick_files = Some(Box::new(move || vec![p.clone()]));
        let mut h = Headless::new(app, [1200.0, 800.0], 1.0);
        h.app.run("file.addPhotos", json!({})).unwrap();
        assert!(h.app.pending_picks.is_empty());
        assert_eq!(import_sources(&mut h), Some(vec![photo]));
        // and a host with neither shows nothing, as before
        let mut bare = LightcraftApp::new(lightcraft_engine::Session::with_demo(), Default::default());
        assert_eq!(bare.run("file.addPhotos", json!({})).unwrap(), Value::Null);
        assert!(bare.run("file.importPresets", json!({})).is_err(), "no dialog on this platform");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Review of #3656: the background dialog fails to start, the synchronous one opens and is
    /// cancelled. That is a cancel, not the start error; the start error is only for a host with no
    /// synchronous dialog to fall back to.
    #[test]
    fn a_cancel_after_the_background_dialog_failed_to_start_is_a_cancel() {
        let mut app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), Default::default());
        let first = app.session.visible_cloned()[0];
        app.session.selection = lightcraft_engine::Selection::single(first);
        app.services.picker = Some(Box::new(|_| Err("the portal is not running".to_string())));
        let picked = ask(&mut app, "file.addFolder", &json!({}), "folder", PickRequest::folder("Folder"), |_| Some(Vec::new()));
        assert!(matches!(picked, Picked::Now(ref v) if v.is_empty()), "an opened and cancelled fallback is a cancel");
        let picked = ask(&mut app, "file.addFolder", &json!({}), "folder", PickRequest::folder("Folder"), |_| None);
        assert!(matches!(picked, Picked::Failed(ref e) if e == "the portal is not running"), "no fallback: the start error");
        assert!(app.pending_picks.is_empty());
        // through the commands, with the host's Lightroom, folder and tracklog dialogs cancelled
        app.services.pick_lightroom_catalog = Some(Box::new(|| None));
        app.services.pick_folder = Some(Box::new(|| None));
        app.services.pick_tracklog = Some(Box::new(Vec::new));
        for command in ["file.importLightroom", "file.addFolder", "photo.tagFromTracklog"] {
            assert_eq!(app.run(command, json!({})), Ok(Value::Null), "{command}: a cancel, not an error");
        }
        assert!(app.pending_picks.is_empty());
    }
}
