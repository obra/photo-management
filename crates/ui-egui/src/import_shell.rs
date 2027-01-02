//! Nonmodal import activity and earlier Teststrip migration. The engine owns
//! every import, count, refusal and mutation; ledger and legacy reads are jobs.
use crate::pick::{PickRequest, Picked};
use crate::{
    LightcraftApp,
    i18n::{tr, tr_format},
};
use craft::ui::buttons::Button;
use craft::ui::contract::{Props as _, Show as _};
use serde_json::{Value, json};

#[derive(Default)]
pub(crate) struct State {
    pub open: bool,
    explicit_in_cull: bool,
    generation: Option<u64>,
    state: Value,
    last_notified: Option<(u64, String)>,
    history: Vec<Value>,
    history_loaded: bool,
    receipt: Option<Value>,
    /// Reveal only the next completed, explicitly selected saved receipt.
    receipt_reveal: Option<u32>,
    message: Option<String>,
    legacy: Option<Legacy>,
    #[cfg(not(target_arch = "wasm32"))]
    legacy_job: Option<LegacyJob>,
    #[cfg(not(target_arch = "wasm32"))]
    history_job: Option<HistoryJob>,
}
#[cfg(not(target_arch = "wasm32"))]
struct HistoryJob {
    rx: std::sync::mpsc::Receiver<Result<Value, String>>,
    reveal: Option<u32>,
}
#[derive(Clone)]
struct Legacy {
    path: String,
    update: bool,
    report: Value,
}
#[cfg(not(target_arch = "wasm32"))]
struct LegacyJob {
    path: String,
    update: bool,
    expected: Option<Value>,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    rx: std::sync::mpsc::Receiver<Result<lightcraft_engine::teststrip_import::PreparedImport, String>>,
    _guard: lightcraft_engine::activity::TaskGuard,
}
#[cfg(not(target_arch = "wasm32"))]
impl Drop for LegacyJob {
    fn drop(&mut self) {
        self.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}
impl State {
    fn cancel_receipt_reveal(&mut self) {
        self.receipt_reveal = None;
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(job) = &mut self.history_job {
            job.reveal = None;
        }
    }

    fn consume_receipt_reveal(&mut self, ctx: &egui::Context, consumed: bool) {
        if consumed && !ctx.will_discard() {
            self.receipt_reveal = None;
        }
    }

    pub(crate) fn legacy_running(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.legacy_job.is_some()
        }
        #[cfg(target_arch = "wasm32")]
        {
            false
        }
    }
}
fn error(app: &mut LightcraftApp, error: String) {
    if app.ui.view != crate::state::ViewMode::Cull {
        app.import_shell.open = true;
    }
    app.import_shell.message = Some(error);
}
fn paths(p: &Value) -> Result<Option<Vec<String>>, String> {
    if let Some(v) = p.get("paths") {
        let a = v.as_array().ok_or_else(|| "paths must be a list".to_string())?;
        return a
            .iter()
            .map(|v| v.as_str().map(str::to_owned).ok_or_else(|| "each path must be text".to_string()))
            .collect::<Result<Vec<_>, _>>()
            .map(Some);
    }
    p.get("path").map(|v| v.as_str().map(|p| vec![p.to_owned()]).ok_or_else(|| "path must be text".to_string())).transpose()
}
pub(crate) fn command(app: &mut LightcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    if !matches!(id, "file.addInPlaceFolder" | "file.addInPlaceFiles" | "file.importTeststrip" | "view.importActivity") {
        return None;
    }
    if cfg!(target_arch = "wasm32") {
        return Some(Err("Importing photos in place and older catalogs requires the desktop app".into()));
    }
    if id == "view.importActivity" {
        sync_generation(app);
        app.import_shell.open = true;
        app.import_shell.explicit_in_cull = app.ui.view == crate::state::ViewMode::Cull;
        refresh_history(app, None, false);
        return Some(Ok(json!({"open":true})));
    }
    sync_generation(app);
    let legacy = id == "file.importTeststrip";
    let folder = id == "file.addInPlaceFolder";
    let paths = match paths(p) {
        Err(e) => return Some(Err(e)),
        Ok(Some(paths)) => paths,
        Ok(None) => {
            let request = if folder {
                PickRequest::folder(tr("Add folders in place…"))
            } else if legacy {
                PickRequest::file(tr("Choose an earlier Teststrip catalog"), tr("SQLite catalog"), &["sqlite", "sqlite3", "db"])
            } else {
                PickRequest::files(Some(tr("Add files in place…").into()), tr("Photos"), lightcraft_engine::import::EXTENSIONS)
            };
            match crate::pick::ask(app, id, p, if folder { "path" } else { "paths" }, request, |s| {
                if folder { s.pick_folder.as_mut().map(|f| f().into_iter().collect()) } else { s.pick_files.as_mut().map(|f| f()) }
            }) {
                Picked::Now(paths) => paths,
                Picked::Later => return Some(Ok(Value::Null)),
                Picked::Failed(e) => return Some(Err(e)),
                Picked::Unavailable => return Some(Err("No file picker is available; supply an absolute path".into())),
            }
        }
    };
    if paths.is_empty() {
        return Some(Ok(Value::Null));
    }
    if paths.iter().any(|p| !std::path::Path::new(p).is_absolute()) {
        return Some(Err("Choose absolute file or folder paths".into()));
    }
    if legacy {
        if paths.len() != 1 {
            return Some(Err("Choose one earlier Teststrip catalog".into()));
        }
        app.import_shell.open = true;
        app.import_shell.explicit_in_cull = app.ui.view == crate::state::ViewMode::Cull;
        return Some(start_legacy(app, paths[0].clone(), false, None).map(|_| json!({"preview":true,"running":true})));
    }
    let result = app.session.execute("ingest.start", &json!({"paths":paths})).map_err(|e| e.to_string());
    if let Ok(state) = &result {
        // An import started in Cull belongs in its status strip. Do not pop a
        // second window in front of the photo unless the person opens details.
        if app.ui.view != crate::state::ViewMode::Cull {
            app.import_shell.open = true;
        }
        app.import_shell.state = state.clone();
        app.import_shell.message = None;
        command_completed(app, "ingest.start");
    }
    Some(result)
}
#[cfg(not(target_arch = "wasm32"))]
fn start_legacy(app: &mut LightcraftApp, path: String, update: bool, expected: Option<Value>) -> Result<(), String> {
    use lightcraft_engine::{activity::Cancel, teststrip_import};
    use std::sync::{Arc, atomic::AtomicBool, mpsc};
    if app.import_shell.legacy_running() {
        return Err("Wait for the catalog preview to finish, or cancel it".into());
    }
    let prepare = teststrip_import::prepare_job(&app.session, path.clone().into(), update, 0, 200);
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    let (tx, rx) = mpsc::channel();
    let repaint = app.tasks.repaint.clone();
    let guard = app.session.activity.start("oldlib", "Reading earlier Teststrip catalog", Cancel::Flag(cancel.clone()));
    std::thread::Builder::new()
        .name("old-teststrip-preview".into())
        .spawn(move || {
            let result = prepare(&flag).map_err(|e| e.to_string());
            let _ = tx.send(result);
            if let Some(ctx) = repaint {
                ctx.request_repaint();
            }
        })
        .map_err(|e| e.to_string())?;
    app.import_shell.legacy_job = Some(LegacyJob { path, update, expected, cancel, rx, _guard: guard });
    app.import_shell.message = None;
    Ok(())
}
#[cfg(target_arch = "wasm32")]
fn start_legacy(_: &mut LightcraftApp, _: String, _: bool, _: Option<Value>) -> Result<(), String> {
    Err("Earlier catalogs require the desktop app".into())
}

#[cfg(not(target_arch = "wasm32"))]
fn refresh_history(app: &mut LightcraftApp, id: Option<u32>, reveal: bool) {
    if app.import_shell.history_job.is_some() {
        return;
    }
    let job: Box<dyn FnOnce() -> Result<Value, String> + Send> = match id {
        Some(id) => match lightcraft_engine::ingest::receipt_job(&mut app.session, id) {
            Ok(job) => Box::new(move || job().map(|v| json!({"receipt":v})).map_err(|e| e.to_string())),
            Err(e) => {
                error(app, e.to_string());
                return;
            }
        },
        None => {
            let job = lightcraft_engine::ingest::sessions_job(&mut app.session);
            Box::new(move || Ok(json!({"sessions":job()})))
        }
    };
    let (tx, rx) = std::sync::mpsc::channel();
    let repaint = app.tasks.repaint.clone();
    if let Err(e) = std::thread::Builder::new().name("import-receipt".into()).spawn(move || {
        let _ = tx.send(job());
        if let Some(ctx) = repaint {
            ctx.request_repaint();
        }
    }) {
        error(app, e.to_string());
        return;
    }
    app.import_shell.history_job = Some(HistoryJob { rx, reveal: id.filter(|_| reveal) });
}
#[cfg(target_arch = "wasm32")]
fn refresh_history(_: &mut LightcraftApp, _: Option<u32>, _: bool) {}

fn sync_generation(app: &mut LightcraftApp) {
    let generation = app.session.library_generation();
    if app.import_shell.generation.is_some_and(|g| g != generation) {
        app.import_shell = State { generation: Some(generation), ..Default::default() };
    } else {
        app.import_shell.generation = Some(generation);
    }
}

/// Immediate command feedback must not depend on the next periodic pump.
pub(crate) fn command_completed(app: &mut LightcraftApp, id: &str) {
    if !matches!(id, "ingest.start" | "ingest.pause" | "ingest.resume" | "ingest.cancel" | "ingest.retry") {
        return;
    }
    let ctx = app.egui_ctx.clone().or_else(|| app.tasks.repaint.clone()).unwrap_or_default();
    if let Ok(state) = app.session.execute("ingest.state", &json!({})) {
        observe(app, &ctx, state);
    }
    app.caches.ingest_next_pump = 0.0;
    ctx.request_repaint();
}

pub(crate) fn observe(app: &mut LightcraftApp, ctx: &egui::Context, state: Value) {
    let old_generation = app.import_shell.generation;
    sync_generation(app);
    if old_generation != app.import_shell.generation {
        app.import_shell.last_notified = state["last"]["id"].as_u64().map(|id| (id, state["last"]["status"].as_str().unwrap_or("").to_owned()));
    }
    // A retry may finish with the same receipt ID and status. Observe it
    // running first so the completion is announced again, once.
    if state["active"] == true && state["id"].as_u64().is_some_and(|id| app.import_shell.last_notified.as_ref().is_some_and(|(last, _)| *last == id))
    {
        app.import_shell.last_notified = None;
    }
    if state["active"] != true
        && let Some(id) = state["last"]["id"].as_u64()
    {
        let status = state["last"]["status"].as_str().unwrap_or("").to_owned();
        let key = (id, status.clone());
        if app.import_shell.last_notified.as_ref() != Some(&key) {
            app.import_shell.last_notified = Some(key);
            if app.import_shell.history_loaded {
                refresh_history(app, None, false);
            }
            let mut message = tr_format!(
                "Import {status}: {added} added, {refused} refused",
                status = tr(&status),
                added = count(&state["last"], "added"),
                refused = count(&state["last"], "refused")
            );
            if let Some(notice) = video_scope_notice(&state["last"]) {
                message.push_str(" · ");
                message.push_str(&notice);
            }
            app.toast(ctx, message);
        }
    }
    app.import_shell.state = state;
}

#[cfg(not(target_arch = "wasm32"))]
fn poll(app: &mut LightcraftApp, ctx: &egui::Context) {
    use std::sync::{atomic::Ordering, mpsc::TryRecvError};
    // Switching the library invalidates the displayed receipt and every pending job.
    sync_generation(app);
    if let Some(job) = app.import_shell.legacy_job.take() {
        match job.rx.try_recv() {
            Ok(Ok(prepared)) if !job.cancel.load(Ordering::Relaxed) => {
                let report = prepared.report().clone();
                let applying = job.expected.as_ref() == Some(&report);
                if applying {
                    match lightcraft_engine::teststrip_import::apply_prepared(&mut app.session, prepared) {
                        Ok(report) => {
                            app.toast(
                                ctx,
                                tr_format!(
                                    "Earlier Teststrip: {added} added, {changed} updated. Undo is available.",
                                    added = count(&report, "added"),
                                    changed = count(&report, "changed")
                                ),
                            );
                            app.import_shell.legacy = Some(Legacy { path: job.path.clone(), update: job.update, report });
                        }
                        Err(e) => error(app, e.to_string()),
                    }
                } else {
                    if job.expected.is_some() {
                        app.import_shell.message = Some(tr("The preview changed. Review these results before applying.").into());
                    }
                    app.import_shell.legacy = Some(Legacy { path: job.path.clone(), update: job.update, report });
                }
            }
            Ok(Err(e)) if !job.cancel.load(Ordering::Relaxed) => error(app, e),
            Ok(_) => {
                app.import_shell.message = Some(tr("Preview cancelled").into());
            }
            Err(TryRecvError::Empty) => {
                app.import_shell.legacy_job = Some(job);
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
            Err(TryRecvError::Disconnected) => error(app, "Catalog preview stopped unexpectedly".into()),
        }
    }
    if let Some(job) = app.import_shell.history_job.take() {
        match job.rx.try_recv() {
            Ok(Ok(v)) => {
                if let Some(s) = v["sessions"].as_array() {
                    app.import_shell.history = s.clone();
                    app.import_shell.history_loaded = true;
                }
                if let Some(receipt) = v.get("receipt") {
                    app.import_shell.receipt_reveal = job.reveal.filter(|id| receipt["id"].as_u64() == Some(u64::from(*id)));
                    app.import_shell.receipt = Some(receipt.clone());
                }
            }
            Ok(Err(e)) => {
                app.import_shell.history_loaded = true;
                error(app, e);
            }
            Err(TryRecvError::Empty) => {
                app.import_shell.history_job = Some(job);
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
            Err(TryRecvError::Disconnected) => {
                app.import_shell.history_loaded = true;
                error(app, "Import history could not be read".into());
            }
        }
    }
}
#[cfg(target_arch = "wasm32")]
fn poll(_: &mut LightcraftApp, _: &egui::Context) {}

fn count(v: &Value, key: &str) -> u64 {
    v[key].as_u64().unwrap_or(0)
}
fn button(ui: &mut egui::Ui, id: &str, label: &str, tip: &str) -> bool {
    let shown = Button::new(tr(label).to_owned()).id_salt(id).tooltip(tr(tip).to_owned()).show(ui);
    if !ui.is_sizing_pass() && !craft::ui::runtime::measure::active(ui.ctx()) {
        crate::widgets::register_response(format!("importShell:{id}"), shown.response.rect, &shown.response);
        shown.clicked()
    } else {
        false
    }
}
fn register_disclosure(ui: &egui::Ui, id: &str, response: &egui::Response) {
    if !ui.is_sizing_pass() && !craft::ui::runtime::measure::active(ui.ctx()) {
        crate::widgets::register_response(format!("importShell:{id}"), response.rect, response);
    }
}

/// Only the Add in Place ledger's separately classified videos. This is
/// a historical action receipt, not a fresh check that files exist.
fn video_scope_notice(v: &Value) -> Option<String> {
    match count(v, "videos") {
        0 => None,
        1 => Some(tr("1 video not added; left in place by this import").into()),
        n => Some(tr_format!("{n} videos not added; left in place by this import", n = n)),
    }
}

fn summary(ui: &mut egui::Ui, v: &Value) -> egui::Rect {
    let mut rect = ui
        .label(tr_format!(
            "{found} found  •  {added} added  •  {here} already here  •  {refused} refused",
            found = count(v, "found"),
            added = count(v, "added"),
            here = count(v, "here"),
            refused = count(v, "refused")
        ))
        .rect;
    if let Some(notice) = video_scope_notice(v) {
        rect = rect.union(ui.label(notice).rect);
    }
    if count(v, "waiting") > 0 {
        rect = rect.union(ui.label(tr_format!("{waiting} waiting", waiting = count(v, "waiting"))).rect);
    }
    if count(v, "unreadableFolders") > 0 {
        rect = rect.union(ui.label(tr_format!("{n} folders could not be read", n = count(v, "unreadableFolders"))).rect);
    }
    rect
}
enum Action {
    Command(&'static str, Value),
    ActiveControl(&'static str, u64),
    History(Option<u32>),
    SavedReceipt(Option<u32>),
    Legacy(String, bool, Option<Value>),
    CancelLegacy,
}
pub(crate) struct DockStatus {
    pub text: String,
    pub attention: bool,
}

/// Compact engine-backed import state, including a hidden dialog's errors or
/// pending preview. A completed successful import need not occupy the strip.
pub(crate) fn dock_status(app: &LightcraftApp) -> Option<DockStatus> {
    let state = &app.import_shell;
    if state.generation != Some(app.session.library_generation()) {
        return None;
    }
    let message = |text: String, attention| Some(DockStatus { text, attention });
    if state.message.is_some() {
        return message(tr("Import needs attention").into(), true);
    }
    if state.legacy_running() {
        return message(tr("Reading earlier catalog").into(), false);
    }
    if state.legacy.as_ref().is_some_and(|legacy| legacy.report["preview"] == true) {
        return message(tr("Review earlier catalog").into(), true);
    }
    let now = &state.state;
    if now["active"] == true {
        let paused = now["status"] == "paused";
        let stalled = now["stuckFolders"].as_array().is_some_and(|items| !items.is_empty())
            || now["drives"]
                .as_array()
                .is_some_and(|drives| drives.iter().any(|d| d["answers"] == false || d["stuck"].as_array().is_some_and(|items| !items.is_empty())));
        let attention = paused || stalled || count(now, "refused") > 0 || count(now, "unreadableFolders") > 0;
        let text = if paused {
            tr("Import paused").to_owned()
        } else if stalled {
            tr("Import waiting on a drive").to_owned()
        } else {
            tr_format!("Import · {n} added", n = count(now, "added"))
        };
        return message(text, attention);
    }
    if let Some(last) = now.get("last")
        && (last["canResume"] == true || count(last, "refused") > 0 || count(last, "unreadableFolders") > 0)
    {
        return message(tr("Review last import").into(), true);
    }
    None
}

fn draw_active(ui: &mut egui::Ui, now: &Value, t: &crate::theme::Tokens, action: &mut Option<Action>) {
    let paused = now["status"] == "paused";
    ui.heading(if paused { tr("Import paused") } else { tr("Adding photos in place") });
    summary(ui, now);
    let found = count(now, "found");
    let waiting = count(now, "waiting");
    let fraction = (now["walking"] == false && found > 0).then(|| (found.saturating_sub(waiting) as f64 / found as f64) as f32);
    if fraction.is_some() || !paused {
        let response = crate::progress::Progress::new(fraction).dimmed(paused).show_with_refresh(ui, crate::progress::BACKGROUND_REFRESH);
        crate::widgets::screen_reader_name(ui.ctx(), response.id, tr("Import progress"));
    }
    ui.horizontal(|ui| {
        if now["status"] == "paused" {
            if button(ui, "resume", "Resume", "Continue reading the paused import") {
                *action = Some(Action::ActiveControl("ingest.resume", count(now, "id")));
            }
        } else if button(ui, "pause", "Pause", "Pause reading; photos already added stay in the library") {
            *action = Some(Action::ActiveControl("ingest.pause", count(now, "id")));
        }
        if button(ui, "cancel", "Cancel import", "Stop this import; arrivals stay, Undo removes them") {
            *action = Some(Action::ActiveControl("ingest.cancel", count(now, "id")));
        }
    });
    if !paused && let Some(speed) = now["perSecond"].as_f64().filter(|n| n.is_finite() && *n > 0.0) {
        ui.label(tr_format!("{speed:.1} photos/second", speed = speed));
    }
    if let Some(secs) = now["secondsLeft"].as_u64() {
        ui.label(tr_format!("About {secs} seconds left", secs = secs));
    } else if now["walking"] == true {
        ui.label(tr(if paused { "Total not known yet." } else { "Still looking through folders. Total not known yet." }));
    }
    let stuck_folders = now["stuckFolders"].as_array().map_or(0, Vec::len);
    let stuck_files = now["drives"].as_array().into_iter().flatten().map(|d| d["stuck"].as_array().map_or(0, Vec::len)).sum::<usize>();
    if stuck_folders + stuck_files > 0 {
        ui.colored_label(t.caution, tr_format!("Waiting on {n} files or folders", n = stuck_folders + stuck_files));
    }
    if let Some(drives) = now["drives"].as_array() {
        let disclosure = egui::CollapsingHeader::new(tr_format!("Drive details ({n})", n = drives.len()))
            .id_salt("import-activity-drives")
            .default_open(false)
            .show(ui, |ui| {
                for d in drives.iter().take(32) {
                    ui.label(tr_format!(
                        "{name}: {waiting} waiting, {reading} reading",
                        name = d["name"].as_str().unwrap_or(""),
                        waiting = count(d, "waiting"),
                        reading = count(d, "reading")
                    ));
                    if let Some(stuck) = d["stuck"].as_array() {
                        for file in stuck.iter().take(10) {
                            ui.colored_label(t.caution, tr_format!("Waiting on {path}", path = file["path"].as_str().unwrap_or("")));
                        }
                    }
                }
                if let Some(stuck) = now["stuckFolders"].as_array() {
                    for folder in stuck.iter().take(32) {
                        ui.colored_label(t.caution, tr_format!("Waiting on {path}", path = folder["path"].as_str().unwrap_or("")));
                    }
                }
            });
        register_disclosure(ui, "drivesDisclosure", &disclosure.header_response);
    }
}

fn draw_last(ui: &mut egui::Ui, last: &Value, t: &crate::theme::Tokens, action: &mut Option<Action>) {
    ui.heading(tr("Last import"));
    summary(ui, last);
    ui.label(tr_format!("Status: {status}", status = tr(last["status"].as_str().unwrap_or(""))));
    if let Some(why) = last["why"].as_str().filter(|why| !why.is_empty()) {
        ui.colored_label(t.caution, why);
    }
    let id = count(last, "id");
    if last["canResume"] == true
        && id != 0
        && button(ui, "resumeLast", "Resume this import", "Continue the cancelled or interrupted import where it stopped")
    {
        *action = Some(Action::Command("ingest.resume", json!({"id":id})));
    }
    if last["status"] == "finished"
        && id != 0
        && (count(last, "refused") > 0 || count(last, "unreadableFolders") > 0)
        && button(ui, "retryLast", "Retry refused files", "Retry only refused files and unreadable folders from this receipt")
    {
        *action = Some(Action::Command("ingest.retry", json!({"id":id})));
    }
    if last["status"] == "finished"
        && count(last, "added") > 0
        && button(ui, "cullLast", "Cull this import", "Open the photos added by this import in the Cull lens")
    {
        *action = Some(Action::Command("lens.cullImport", json!({"id":id})));
    }
    if button(ui, "lastReceipt", "View receipt", "See paths and reasons for refused files") {
        *action = Some(Action::History(u32::try_from(id).ok()));
    }
}

fn draw_legacy(ui: &mut egui::Ui, state: &State, t: &crate::theme::Tokens, action: &mut Option<Action>) {
    if state.legacy_running() {
        ui.heading(tr("Reading earlier Teststrip catalog"));
        ui.label(tr("The old database and original files are read only."));
        if button(ui, "cancelLegacy", "Cancel preview", "Discard the preview without adding photos") {
            *action = Some(Action::CancelLegacy);
        }
    } else if let Some(legacy) = &state.legacy {
        let v = &legacy.report;
        ui.heading(if v["preview"] == true { tr("Preview earlier Teststrip decisions") } else { tr("Earlier Teststrip imported") });
        ui.label(&legacy.path);
        ui.label(tr_format!(
            "{added} added, {changed} updated, {preserved} preserved, {missing} missing, {failed} refused",
            added = count(v, "added"),
            changed = count(v, "changed"),
            preserved = count(v, "preserved"),
            missing = count(v, "missing"),
            failed = count(v, "failed")
        ));
        ui.label(tr_format!("{albums} albums and {batches} import batches", albums = count(v, "albums"), batches = count(v, "importBatches")));
        if v["preview"] == true {
            ui.label(tr(if legacy.update {
                "Older confirmed decisions may replace current ones."
            } else {
                "Current decisions are preserved. Only unset fields are filled."
            }));
            if button(
                ui,
                "legacyToggle",
                if legacy.update { "Keep current decisions" } else { "Preview replacing current decisions" },
                "Recalculate the preview with this choice",
            ) {
                *action = Some(Action::Legacy(legacy.path.clone(), !legacy.update, None));
            }
            if let Some(details) = v["details"].as_array() {
                let disclosure = egui::CollapsingHeader::new(tr_format!("Preview entries ({n})", n = count(v, "detailsCount")))
                    .id_salt("import-legacy-details")
                    .default_open(false)
                    .show(ui, |ui| {
                        for d in details.iter().take(200) {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(d["action"].as_str().unwrap_or(""));
                                ui.label(d["path"].as_str().or_else(|| d["name"].as_str()).unwrap_or(""));
                                if let Some(reason) = d["reason"].as_str() {
                                    ui.colored_label(t.caution, reason);
                                }
                            });
                        }
                    });
                register_disclosure(ui, "legacyDisclosure", &disclosure.header_response);
            }
            if count(v, "detailsCount") > 200 {
                ui.label(tr("Showing the first 200 report entries; totals include all records."));
            }
            if button(ui, "applyLegacy", "Apply preview", "Re-read and apply only if the preview still matches; one undo step") {
                *action = Some(Action::Legacy(legacy.path.clone(), legacy.update, Some(v.clone())));
            }
        } else {
            ui.label(tr("Use Edit > Undo to take back this import. The old catalog and original files were not written."));
        }
        if let Some(warnings) = v["warnings"].as_array() {
            for w in warnings.iter().take(100) {
                ui.colored_label(t.caution, w.as_str().unwrap_or(""));
            }
        }
    }
}

fn draw_receipt(ui: &mut egui::Ui, receipt: &Value, t: &crate::theme::Tokens, reveal: bool) -> bool {
    let heading = ui.heading(tr_format!("Receipt {id}", id = count(receipt, "id"))).rect;
    let rect = heading.union(summary(ui, receipt));
    // Reveal the small summary, not the potentially long list of refused paths.
    // A visible summary does not need to move; later manual scrolling is free.
    let consume_reveal = reveal && !ui.is_sizing_pass() && !craft::ui::runtime::measure::active(ui.ctx());
    if consume_reveal {
        let clip = ui.clip_rect();
        if rect.min.y < clip.min.y || rect.max.y > clip.max.y {
            ui.scroll_to_rect_animation(rect, Some(egui::Align::TOP), egui::style::ScrollAnimation::none());
        }
    }
    for key in ["refusedFiles", "unreadable"] {
        if let Some(items) = receipt[key].as_array() {
            for item in items.iter().take(200) {
                ui.colored_label(
                    t.caution,
                    tr_format!(
                        "{path}: {why}",
                        path = item["path"].as_str().unwrap_or(""),
                        why = item["detail"]
                            .as_str()
                            .filter(|detail| !detail.is_empty())
                            .or_else(|| item["text"].as_str())
                            .or_else(|| item["why"].as_str())
                            .unwrap_or("")
                    ),
                );
            }
            if items.len() > 200 {
                ui.label(tr_format!("{n} more entries in the engine receipt", n = items.len() - 200));
            }
        }
    }
    consume_reveal
}

fn draw_history(ui: &mut egui::Ui, state: &State, action: &mut Option<Action>) {
    ui.heading(tr("Import history"));
    #[cfg(not(target_arch = "wasm32"))]
    if state.history_job.is_some() {
        ui.label(tr("Reading import receipts…"));
    }
    if button(ui, "history", "Refresh history", "Read saved import receipts") {
        *action = Some(Action::History(None));
    }
    if !state.history.is_empty() {
        let disclosure = egui::CollapsingHeader::new(tr_format!("Saved imports ({n})", n = state.history.len()))
            .id_salt("import-activity-history")
            .default_open(false)
            .show(ui, |ui| {
                for row in state.history.iter().take(100) {
                    let id = count(row, "id");
                    ui.group(|ui| {
                        ui.label(tr_format!("Import {id}: {status}", id = id, status = tr(row["status"].as_str().unwrap_or(""))));
                        summary(ui, row);
                        ui.horizontal_wrapped(|ui| {
                            if row["canResume"] == true && button(ui, &format!("resume:{id}"), "Resume", "Continue this interrupted import") {
                                *action = Some(Action::Command("ingest.resume", json!({"id":id})));
                            }
                            if row["status"] == "finished"
                                && (count(row, "refused") > 0 || count(row, "unreadableFolders") > 0)
                                && button(ui, &format!("retry:{id}"), "Retry refused", "Retry only refused files and folders")
                            {
                                *action = Some(Action::Command("ingest.retry", json!({"id":id})));
                            }
                            if button(ui, &format!("receipt:{id}"), "View receipt", "Open the saved report with refusals and reasons") {
                                *action = Some(Action::SavedReceipt(u32::try_from(id).ok()));
                            }
                        });
                    });
                }
            });
        register_disclosure(ui, "historyDisclosure", &disclosure.header_response);
    }
}

pub(crate) fn show(app: &mut LightcraftApp, ctx: &egui::Context) {
    poll(app, ctx);
    if app.ui.view == crate::state::ViewMode::Cull {
        if !app.import_shell.explicit_in_cull {
            app.import_shell.open = false;
        }
    } else {
        app.import_shell.explicit_in_cull = false;
    }
    if !app.import_shell.open
        || crate::panels::notices::blocks_input(app)
        || crate::library_open::blocks_input(app)
        || crate::panels::library_problem::blocks_dialog_input(app)
        || app.ui.dialog.is_some()
    {
        app.import_shell.cancel_receipt_reveal();
        return;
    }
    let mut action = None;
    let mut open = true;
    let mut consumed_reveal = false;
    let state = &app.import_shell;
    let t = crate::theme::Tokens::get(ctx);
    egui::Window::new(tr("Import activity"))
        .id(egui::Id::unique("import-shell"))
        .open(&mut open)
        .default_width(520.0)
        .max_width(680.0)
        .collapsible(false)
        .resizable(true)
        .frame(egui::Frame::window(&ctx.global_style()).fill(t.chrome).stroke(egui::Stroke::new(1.0, t.divider)).inner_margin(egui::Margin::same(14)))
        .max_height((ctx.content_rect().height() - 64.0).max(80.0).min(ctx.content_rect().height()))
        .vscroll(true)
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            crate::widgets::announce_region(ui, egui::accesskit::Role::Region, tr("Import activity"));
            ui.horizontal_wrapped(|ui| {
                if button(ui, "addFolders", "Add folders in place…", "Add all photos under a folder without moving or copying") {
                    action = Some(Action::Command("file.addInPlaceFolder", json!({})));
                }
                if button(ui, "addFiles", "Add files in place…", "Add selected original files where they are") {
                    action = Some(Action::Command("file.addInPlaceFiles", json!({})));
                }
                if button(ui, "legacy", "Earlier Teststrip…", "Choose a catalog and preview confirmed decisions before importing") {
                    action = Some(Action::Command("file.importTeststrip", json!({})));
                }
            });
            if let Some(message) = &state.message {
                ui.colored_label(t.caution, message);
            }
            ui.separator();
            let now = &state.state;
            if now["active"] == true {
                draw_active(ui, now, &t, &mut action);
            } else if let Some(last) = now.get("last") {
                draw_last(ui, last, &t, &mut action);
            } else {
                ui.label(tr("No import is running. Add photos in place or choose an earlier catalog."));
            }
            if let Some(queued) = now["next"].as_array().filter(|a| !a.is_empty()) {
                ui.label(tr_format!("{n} imports queued", n = queued.len()));
            }
            ui.separator();
            // Keep an explicitly opened receipt ahead of unrelated history
            // controls in the retained, possibly short activity window.
            if let Some(receipt) = &state.receipt {
                let reveal = state.receipt_reveal.is_some_and(|id| receipt["id"].as_u64() == Some(u64::from(id)));
                consumed_reveal = draw_receipt(ui, receipt, &t, reveal);
                ui.separator();
            }
            draw_legacy(ui, state, &t, &mut action);
            ui.separator();
            draw_history(ui, state, &mut action);
        });
    app.import_shell.open = open;
    app.import_shell.consume_receipt_reveal(ctx, consumed_reveal);
    if !open {
        app.import_shell.explicit_in_cull = false;
        app.import_shell.cancel_receipt_reveal();
    }
    match action {
        Some(Action::Command(id, p)) if !crate::shell_nav::navigation_blocked(app, id) => match app.run(id, p) {
            Ok(_) => {}
            Err(e) => error(app, e),
        },
        Some(Action::Command(..)) => {}
        Some(Action::ActiveControl(id, expected)) => match app.session.execute("ingest.state", &json!({})) {
            Ok(now)
                if now["active"] == true
                    && now["id"].as_u64() == Some(expected)
                    && (id == "ingest.cancel" || (id == "ingest.resume") == (now["status"] == "paused")) =>
            {
                if let Err(e) = app.run(id, json!({})) {
                    error(app, e);
                }
            }
            _ => {
                command_completed(app, id);
                error(app, tr("The running import changed. Review its current status before controlling it.").into());
            }
        },
        Some(Action::History(id)) => refresh_history(app, id, false),
        Some(Action::SavedReceipt(id)) => refresh_history(app, id, open),
        Some(Action::Legacy(path, update, expected)) => {
            if let Err(e) = start_legacy(app, path, update, expected) {
                error(app, e);
            }
        }
        Some(Action::CancelLegacy) =>
        {
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(job) = &app.import_shell.legacy_job {
                job.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        }
        None => {}
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "import_shell_tests.rs"]
mod tests;

pub(crate) fn source_ids(app: &LightcraftApp) -> Vec<u32> {
    let state = &app.import_shell;
    let mut ids: Vec<_> = state.history.iter().filter_map(|v| v["id"].as_u64().and_then(|id| u32::try_from(id).ok())).collect();
    for v in [&state.state, &state.state["last"]] {
        if let Some(id) = v["id"].as_u64().and_then(|id| u32::try_from(id).ok())
            && !ids.contains(&id)
        {
            ids.push(id);
        }
    }
    ids.sort_unstable_by(|a, b| b.cmp(a));
    ids
}
pub(crate) fn request_source_history(app: &mut LightcraftApp) {
    if !app.import_shell.history_loaded {
        refresh_history(app, None, false);
    }
}

pub(crate) fn source_history_loaded(app: &LightcraftApp) -> bool {
    app.import_shell.history_loaded
}
