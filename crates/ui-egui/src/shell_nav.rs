//! Source/lens navigation. The lens never changes the stored source, filter,
//! or selection. The account uses an immutable snapshot off the UI thread.
use crate::{
    LightcraftApp,
    i18n::{tr, tr_format},
    state::{ViewMode, Workstation},
};
use craft::ui::buttons::Button;
use craft::ui::contract::{Props as _, Show as _};
use serde_json::{Value, json};

const LENSES: [(&str, &str, &str); 6] = [
    ("lens.cull", "Cull", "Review the current source"),
    ("lens.grid", "Grid", "See the current source as thumbnails"),
    ("lens.loupe", "Loupe", "See the current photo"),
    ("lens.compare", "Compare", "Compare photos without changing the selection"),
    ("lens.map", "Map", "See photos with locations"),
    ("lens.people", "People", "See confirmed people in the current source"),
];
#[derive(Default)]
pub(crate) struct State {
    #[cfg(not(target_arch = "wasm32"))]
    account_job: Option<(String, std::sync::mpsc::Receiver<Result<Value, String>>)>,
    account: Option<(String, Value)>,
    #[cfg(not(target_arch = "wasm32"))]
    next_check: f64,
    #[cfg(not(target_arch = "wasm32"))]
    account_key: String,
    error: Option<String>,
    // The temporary Review Find row owns focus only while the user is using it.
    pub(crate) review_search_open: bool,
    /// Explicitly revealed legacy photo controls; this is presentation only.
    pub(crate) library_controls_open: bool,
    /// Only the first-run, no-saved-profile host may opt into the compact
    /// Develop source-pane default. Explicit layout/sidebar choices retire it.
    pub(crate) fresh_develop_sidebar: bool,
}
/// Visible and native navigation must never replace a modal or route behind
/// a blocking library operation. The legacy direct control commands retain
/// their existing semantics; the UI and menu boundaries use this policy.
pub(crate) fn navigation_blocked(app: &LightcraftApp, id: &str) -> bool {
    // Archive's interim window is modal, not a new foreground catalog.
    // Every app-menu dispatch targets the underlying workstation; even a
    // non-route (Rate, Delete, a gradient, undo) can mutate it. Its own
    // controls use direct, separately scoped commands and text editing is
    // local to the focused field. Keep the host's Quit and explicit Back.
    if matches!(app.ui.dialog, Some(crate::state::Dialog::Archive)) {
        return !matches!(id, "view.back" | "app.quit");
    }
    // Old native menu IDs (and the shortcuts bound to them) are still
    // real route owners. Do not equate an old View command with a harmless
    // toggle: Compare can choose a pair and Cull can start a new sitting.
    let route = LENSES.iter().any(|(command, _, _)| *command == id)
        || matches!(
            id,
            "workspace.develop"
                | "archive.open"
                | "lens.cullImport"
                | "view.photoGrid"
                | "view.squareGrid"
                | "view.gridToggle"
                | "view.detail"
                | "view.compare"
                | "view.survey"
                | "view.cull"
                | "view.reference"
                | "view.people"
                | "view.person"
                | "view.map"
                | "panel.map"
                | "photo.showInMap"
                | "view.gridInfo"
                | "view.timeline"
                | "view.filterBar"
                | "view.libraryControls"
                | "tool.keywordPainter"
                | "panel.edit"
                | "panel.crop"
                | "panel.remove"
                | "panel.masking"
                | "panel.redeye"
                | "panel.negative"
                | "panel.profiles"
                | "panel.presets"
                | "view.rightPanel"
                | "view.colorMixer"
                | "view.visualizeSpots"
                | "photo.convertNegative"
        )
        || id.starts_with("section.");
    // view.back intentionally remains the ordinary modal dismissal route.
    route
        && (app.ui.dialog.is_some()
            || crate::library_open::blocks_input(app)
            || crate::panels::library_problem::blocks_dialog_input(app)
            || crate::panels::notices::blocks_input(app))
}

/// User-facing task switches are deliberately distinct from view commands.
/// In particular the selected Review button must not re-enter/restart a run.
pub(crate) fn activate_task(app: &mut LightcraftApp, id: &str) -> Result<Value, String> {
    if navigation_blocked(app, id) {
        return Err(tr("Close the open window before switching workspaces.").into());
    }
    if matches!((app.ui.workstation(), id), (Workstation::Review, "lens.cull") | (Workstation::Develop, "workspace.develop")) {
        return Ok(Value::Null);
    }
    app.run(id, json!({}))
}

pub(crate) const TASKS: [(&str, &str, &str, Workstation); 3] = [
    ("lens.grid", "Library", "Browse the current source", Workstation::Library),
    ("lens.cull", "Review", "Review the current source", Workstation::Review),
    ("workspace.develop", "Develop", "Develop the active photo", Workstation::Develop),
];

pub(crate) const ARCHIVE_TIP: &str = "Inspect drive identity, storage, verification, duplicates and catalog backups";

/// The actual SDK response owns press, focus and accessibility. Selection
/// is a semantic toggle on the task buttons, not an accent-only decoration.
pub(crate) fn task_button(app: &mut LightcraftApp, ui: &mut egui::Ui, rect: egui::Rect, id: &str, label: &str, tip: &str, task: Option<Workstation>) {
    let shortcut = crate::shortcuts::shortcut_of(&app.ui.settings.keymap, id)
        .map(|s| crate::menubar::shortcut_text(s, ui.ctx().os() == egui::os::OperatingSystem::Mac));
    let tooltip = shortcut.map_or_else(|| tr(tip).to_owned(), |sc| format!("{} ({sc})", tr(tip)));
    let enabled = !navigation_blocked(app, id) && (id != "workspace.develop" || can_develop(app));
    let live = !ui.is_sizing_pass() && !craft::ui::runtime::measure::active(ui.ctx());
    let owner = egui::Id::unique(("workspace-switcher", id));
    let mut b = Button::new(tr(label).to_owned())
        .id(owner)
        .tooltip(tooltip)
        // The SDK still owns the accessible name, hit, keyboard and focus
        // ring; its documented painted-label override lets the work-task
        // typography remain distinct from a normal 12pt field label.
        .painted("")
        .enabled(live && enabled)
        .variant(craft::theme::Variant::GHOST)
        .size(craft::theme::ControlSize::Md);
    if let Some(task) = task {
        let active = app.ui.workstation() == task;
        b = b.selected(active);
        if active && !craft::ui::style::StyleCx::with_root(ui.ctx(), |cx| cx.contrast() == craft::theme::Contrast::High) {
            let p = crate::theme::ShellPalette::current(ui.ctx());
            b = b.tint(craft::theme::Rgba::from(p.selected));
        }
    }
    let shown = b.show_at(ui, rect);
    if live {
        crate::widgets::register_response(id.replace('.', ":"), shown.response.rect, &shown.response);
        let p = crate::theme::ShellPalette::current(ui.ctx());
        let selected = task.is_some_and(|task| task == app.ui.workstation());
        ui.painter().text(
            shown.response.rect.center(),
            egui::Align2::CENTER_CENTER,
            tr(label),
            crate::theme::Tokens::get(ui.ctx()).semibold(14.0),
            if !shown.response.enabled() {
                p.muted
            } else if selected {
                p.active
            } else {
                p.text
            },
        );
        if selected {
            let r = shown.response.rect.shrink2(egui::vec2(10.0, 4.0));
            ui.painter().line_segment([r.left_bottom(), r.right_bottom()], egui::Stroke::new(2.0, p.active));
        }
        if enabled
            && (shown.clicked() || crate::widgets::same_pass_click(&shown.response))
            && let Err(e) = activate_task(app, id)
        {
            app.toast_error(ui.ctx(), e);
        }
    }
}

fn develop_refusal(app: &LightcraftApp) -> Option<&'static str> {
    if app.ui.dialog.is_some()
        || crate::library_open::blocks_input(app)
        || crate::panels::library_problem::blocks_dialog_input(app)
        || crate::panels::notices::blocks_input(app)
    {
        return Some("Close the open window before entering Develop.");
    }
    if !app.session.active().is_some_and(|id| crate::panels::compare::live(app, id)) {
        return Some("Choose a photo in the library to develop it.");
    }
    // Review's frozen cursor is not the library selection. A persistent task
    // switch must never silently develop the unrelated active Library photo.
    // This capability needs only the staged ID, not a scan of the frozen run.
    if app.ui.view == ViewMode::Cull
        && (app.cull_view.mode != crate::panels::cull::Mode::Stage
            || app.session.cull_run.as_ref().and_then(|run| run.staged()) != app.session.active().map(|id| id.0))
    {
        return Some("Return to Library and select the photo you want to develop.");
    }
    if app.ui.docking.as_ref().is_some_and(|w| w.locked && !app.ui.right.is_edit_tool() && !w.layout().contains(&crate::docking::Panel::Tools)) {
        return Some("Unlock the workspace to open the editing panel.");
    }
    None
}

/// Capability used by both the native menu and the new explicit task command.
pub(crate) fn can_develop(app: &LightcraftApp) -> bool {
    develop_refusal(app).is_none()
}

fn enter_develop(app: &mut LightcraftApp) -> Result<Value, String> {
    if let Some(why) = develop_refusal(app) {
        return Err(tr(why).into());
    }
    // A direct command also revalidates the current Review scope. Keep this
    // potentially nonconstant topology check off the ordinary menu path.
    if app.ui.view == ViewMode::Cull && crate::panels::cull::source_mismatch(app) {
        return Err(tr("Return to Library and select the photo you want to develop.").into());
    }
    // Finish a live edit before changing the task. A rejected write is a
    // refusal, not permission to hide it behind an apparently successful route.
    app.try_end_drag()?;
    if !app.ui.right.is_edit_tool() {
        // Reuse the existing explicit panel route when no editing panel is
        // parked. Reveal is allowed to refuse (e.g. a locked saved layout);
        // restore only the UI preferences if it does.
        let previous = app.ui.clone();
        if let Err(e) = app.run("panel.edit", json!({})) {
            let revision = app.ui.workstation_revision;
            app.ui = previous;
            // The failed transition is not shown, but any old press whose
            // ownership was invalidated during it must stay invalid.
            app.ui.workstation_revision = revision.wrapping_add(1);
            return Err(e);
        }
    }
    // If a valid editor was parked, don't activate/rearrange its dock group
    // or toggle it closed. Returning to Develop restores the saved layout.
    if app.ui.slideshow.is_some() {
        crate::panels::slideshow::end(app);
    }
    app.ui.fullscreen = false;
    app.ui.view = ViewMode::Detail;
    app.ui.workstation_intent = Some(Workstation::Develop);
    Ok(json!({"view":"detail","workspace":"develop"}))
}

/// Keep the old command IDs/selection effects. Only the UI task intent
/// follows a successful explicit route; unrelated/nested commands never
/// reclassify a browsing Detail by inspecting which editing dock is saved.
pub(crate) fn after_view_command(app: &mut LightcraftApp, id: &str, before: Workstation, before_view: ViewMode, succeeded: bool) {
    app.shell_nav.fresh_develop_sidebar &= !(succeeded && matches!(id, "view.leftPanel" | "view.allPanels" | "app.showInFolders"));
    if succeeded && Workstation::ambiguous(app.ui.view) {
        let local = if before == Workstation::Develop { Workstation::Develop } else { Workstation::Library };
        match id {
            "lens.loupe" => app.ui.workstation_intent = Some(Workstation::Library),
            "lens.compare" | "view.compare" | "view.survey" | "view.detail" => app.ui.workstation_intent = Some(local),
            "view.back" if before_view != app.ui.view => app.ui.workstation_intent = Some(local),
            "workspace.develop" | "view.colorMixer" | "panel.profiles" | "photo.convertNegative" => {
                app.ui.workstation_intent = Some(Workstation::Develop);
            }
            "view.rightPanel" if app.ui.view == ViewMode::Detail && app.ui.right.is_edit_tool() => {
                // F8 reopening an editor is an explicit editor route; F8
                // closing it does not leave Develop.
                app.ui.workstation_intent = Some(Workstation::Develop);
            }
            "panel.presets" if app.ui.view == ViewMode::Detail && app.ui.presets => {
                app.ui.workstation_intent = Some(Workstation::Develop);
            }
            "view.softProof" if app.ui.soft_proof => {
                app.ui.workstation_intent = Some(Workstation::Develop);
            }
            _ => {}
        }
    }
    let after = app.ui.workstation();
    app.ui.note_workstation_change(before);
    let archive_covered = id == "archive.open" && succeeded;
    if archive_covered {
        // An Archive open and dismissal may both arrive between frames.
        // Invalidate old task targets even when the final modal/view agrees.
        app.ui.workstation_revision = app.ui.workstation_revision.wrapping_add(1);
    }
    if before == Workstation::Review && (after != before || archive_covered) {
        crate::panels::cull::clear_route_input(app);
    }
    if before != after {
        // End a pre-existing gesture rather than let its next update/release
        // land in a different task. Saved dock layout and current tool choice
        // are not closed or rewritten here.
        app.cancel_brush_gesture();
        app.end_drag();
        app.gesture = None;
        app.space_hand = None;
        app.ui.dragging_control = None;
        app.ui.dragging_interaction = None;
        app.drop_cancel_requested = true;
        if after == Workstation::Library {
            // Temporary diagnostics/hover work do not belong to the newly
            // displayed photo. Keep persisted panel choices and committed recipe.
            app.hover_preview = None;
            app.ui.masks_hidden = None;
            app.ui.scope_region.selecting = false;
        }
    }
    if (before != after || archive_covered)
        && let Some(ctx) = &app.tasks.repaint
    {
        use craft::behavior::CancelReason;
        craft::ui::runtime::drag::cancel(ctx, CancelReason::HostChanged);
        craft::ui::runtime::edit::cancel_all(ctx, CancelReason::HostChanged);
        // Craft's captured button arena is separate from egui's pointer state.
        // Revoke the old task's press before its physical release can arrive.
        for id in ["lens.grid", "lens.cull", "workspace.develop", "archive.open", "review.finish", "review.menu", "library.add"] {
            craft::ui::primitives::cancel_press_of(ctx, egui::Id::unique(("workspace-switcher", id)));
        }
        if after == Workstation::Library {
            crate::widgets::drop_value_nudge(ctx);
            // Focus on a hidden slider, editor panel or canvas tool cannot own
            // the next Library keyboard event. Preserve unrelated top controls.
            let focused = ctx.memory(|m| m.focused());
            let rec = craft::ui::runtime::focus::focused_rec(ctx);
            let point = rec
                .as_ref()
                .and_then(|r| ctx.read_response(r.stop.root))
                .or_else(|| focused.and_then(|id| ctx.read_response(id)))
                .map(|r| r.rect.center());
            let hidden = point.is_some_and(|at| {
                ["panel:right_panel", "panel:waveform", "panel:vectorscope", "icon:edit", "icon:crop", "icon:remove", "icon:masking"]
                    .into_iter()
                    .any(|id| crate::control::widget_rect(app, id).is_some_and(|rect| rect.contains(at)))
            });
            if hidden || crate::canvas_keys::has_focus(ctx) || crate::widgets::slider_has_focus(ctx) {
                ctx.memory_mut(|m| {
                    if let Some(rec) = rec {
                        m.surrender_focus(rec.stop.root);
                    }
                    if let Some(id) = focused {
                        m.surrender_focus(id);
                    }
                });
            }
        }
        // A real host press has no PendingGesture. Use the same existing
        // reset-before-input lifecycle as a modal barrier or canceled
        // synthetic press, so a late release cannot be a new-task click.
        if ctx.input(|input| input.pointer.any_down()) {
            app.pointer_cleanup = true;
        }
        ctx.request_repaint();
    }
}

pub(crate) fn command(app: &mut LightcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    if id == "workspace.develop" {
        return Some(enter_develop(app));
    }
    if id == "archive.open" {
        app.ui.dialog = Some(crate::state::Dialog::Archive);
        return Some(Ok(json!({"dialog":"archive"})));
    }
    if id == "lens.cullImport" {
        let id = p.get("id").and_then(Value::as_u64);
        return Some(match id {
            Some(id) => app.run("library.source", json!({"kind":"import","id":id})).and_then(|_| app.run("lens.cull", json!({"sourceOnly":true}))),
            None => Err("An import number is required".into()),
        });
    }

    let fallback = |app: &mut LightcraftApp, why: &str| {
        app.ui.view = app.ui.grid();
        let ctx = app.tasks.repaint.clone().unwrap_or_default();
        app.toast(&ctx, tr(why));
        Ok(json!({"view":"grid","reason":why}))
    };
    if !LENSES.iter().any(|(command, _, _)| *command == id) {
        return None;
    }
    app.ui.fullscreen = false;
    Some(match id {
        "lens.cull" => {
            if lightcraft_engine::find_command("cull.start").is_none() {
                return Some(fallback(app, "Cull is not available in this build"));
            }
            let mut params = if p.is_null() {
                json!({})
            } else if p.is_object() {
                p.clone()
            } else {
                return Some(Err("Lens parameters must be an object".into()));
            };
            if params.get("ids").is_none() && params.get("id").is_none() {
                params["sourceOnly"] = json!(true);
            }
            let source_only = params.get("ids").is_none() && params.get("id").is_none() && params["sourceOnly"] == true;
            let old = app.session.cull_run.as_ref().map(|run| run.serial);
            let entered = if source_only { crate::panels::cull::enter_source_lens(app, &params) } else { app.run("view.cull", params) };
            match entered {
                Ok(v) => {
                    // New Review may start at the selected card ONLY if it was
                    // visibly painted in this exact source. A compatible
                    // existing run keeps its own independent cursor.
                    let selected = crate::contact_sheet::selected_entry(app);
                    let target = app.session.cull_run.as_ref().and_then(|run| {
                        let selected = selected?;
                        (source_only
                            && old != Some(run.serial)
                            && run.run().observed_only()
                            && app.session.catalog.shown_for(selected) == selected
                            && run.run().shows(selected.0)
                            && run.staged() != Some(selected.0))
                        .then_some((run.serial, selected))
                    });
                    if let Some((run, photo)) = target {
                        let generation = app.session.library_generation();
                        if let Ok(moved) = app.run("cull.go", json!({"photo":photo.0,"run":run,"libraryGeneration":generation}))
                            && moved["photo"] == photo.0
                        {
                            return Some(app.run("cull.state", json!({})));
                        }
                    }
                    Ok(v)
                }
                Err(e) => fallback(app, &e),
            }
        }
        "lens.grid" => {
            if app.ui.view == ViewMode::Cull {
                crate::contact_sheet::queue_return(app);
            }
            app.ui.view = app.ui.grid();
            Ok(json!({"view":"grid"}))
        }
        "lens.loupe" => {
            if app.session.active().is_none() {
                fallback(app, "Choose a photo in the grid to open Loupe")
            } else {
                app.ui.view = ViewMode::Detail;
                Ok(json!({"view":"loupe"}))
            }
        }
        "lens.compare" => {
            app.ui.compare = None;
            // The old Compare command selects the pair. A lens switch merely
            // chooses what to display; the current selection stays untouched.
            match crate::panels::compare::compare_pair(app) {
                Some((a, b)) => {
                    app.ui.view = ViewMode::Compare;
                    Ok(json!({"view":"compare","select":a.0,"candidate":b.0}))
                }
                None => fallback(app, "Compare needs at least two photos"),
            }
        }
        "lens.map" => {
            app.ui.view = ViewMode::Map;
            Ok(json!({"view":"map"}))
        }
        "lens.people" => {
            if let Some(name) = app.ui.person_page.take() {
                app.ui.last_person = Some(name);
            }
            app.ui.person_from = None;
            app.ui.view = ViewMode::People;
            Ok(json!({"view":"people"}))
        }
        _ => return None,
    })
}
/// Dense, quiet segmented choice. Keep the framework's actual press/focus and
/// accessibility semantics, but reserve colour for the active lens.
fn button(ui: &mut egui::Ui, id: &str, label: &str, tip: &str, active: bool) -> bool {
    let t = crate::theme::Tokens::get(ui.ctx());
    let shown = Button::new(label.to_owned())
        .id_salt(id)
        .tooltip(tip.to_owned())
        .size(craft::theme::ControlSize::Sm)
        .variant(craft::theme::Variant::GHOST)
        .selected(active)
        .show(ui);
    if active {
        let r = shown.response.rect.shrink2(egui::vec2(5.0, 2.0));
        ui.painter().line_segment([r.left_bottom(), r.right_bottom()], egui::Stroke::new(2.0, t.focus));
    }
    if !ui.is_sizing_pass() && !craft::ui::runtime::measure::active(ui.ctx()) {
        crate::widgets::register_response(id.replace('.', ":"), shown.response.rect, &shown.response);
        shown.clicked() || crate::widgets::same_pass_click(&shown.response)
    } else {
        false
    }
}
#[cfg(not(target_arch = "wasm32"))]
fn source_account_key(s: &lightcraft_engine::Session, now: &str) -> String {
    let minute = now.get(..16).unwrap_or(now);
    format!(
        "{}|{}|{}|{:?}|{:?}|{:?}|{:?}|{:?}|{}",
        s.library_generation(),
        s.catalog.revision,
        s.catalog.look_hash_revision(),
        s.source,
        s.filter,
        s.narrow(),
        s.browse,
        s.library_folder,
        minute
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn account(app: &mut LightcraftApp, ctx: &egui::Context) {
    use std::sync::mpsc::{self, TryRecvError};
    if lightcraft_engine::find_command("library.account").is_none() {
        app.shell_nav.error = Some(tr("Source account is unavailable in this build").into());
        return;
    }
    if app.session.source == lightcraft_engine::LibrarySource::Missing {
        app.shell_nav.account = None;
        app.shell_nav.account_key.clear();
        // Keep a previous worker's receiver until it finishes. Dropping it
        // here and switching back would start a second expensive snapshot.
        app.shell_nav.error = Some(tr("Missing-photo totals depend on the live drive check").into());
        return;
    }
    let now = ctx.input(|i| i.time);
    let s = &app.session;
    let captured_now = (s.clock)();
    let key = source_account_key(s, &captured_now);
    if app.shell_nav.account_key != key {
        app.shell_nav.account_key = key.clone();
        app.shell_nav.account = None;
        app.shell_nav.error = None;
        app.shell_nav.next_check = now;
    }
    if now < app.shell_nav.next_check {
        return;
    }
    app.shell_nav.next_check = now + 0.25;
    if let Some((asked, rx)) = app.shell_nav.account_job.take() {
        match rx.try_recv() {
            Ok(Ok(value)) if asked == key => app.shell_nav.account = Some((key.clone(), value)),
            Ok(Err(error)) if asked == key => app.shell_nav.error = Some(error),
            Ok(_) => {}
            Err(TryRecvError::Empty) => {
                app.shell_nav.account_job = Some((asked, rx));
                ctx.request_repaint_after(std::time::Duration::from_millis(250));
                return;
            }
            Err(TryRecvError::Disconnected) if asked == key => app.shell_nav.error = Some(tr("Source account stopped unexpectedly").into()),
            Err(TryRecvError::Disconnected) => {}
        }
    }
    if app.shell_nav.account.is_some() || app.shell_nav.error.is_some() {
        return;
    }
    let cat = s.catalog.clone(); // COW photo map in the integrated query branch
    let (source, filter, narrow, browse, folder) = (s.source, s.filter.clone(), s.narrow().cloned(), s.browse.clone(), s.library_folder.clone());
    let now = captured_now;
    let (tx, rx) = mpsc::channel();
    let repaint = ctx.clone();
    match std::thread::Builder::new().name("source-account".into()).spawn(move || {
        let mut detached = lightcraft_engine::Session::new();
        detached.catalog = cat;
        detached.source = source;
        detached.filter = filter;
        detached.host_set_narrow(narrow);
        detached.browse = browse;
        detached.library_folder = folder;
        detached.clock = Box::new(move || now.clone());
        let result = detached.execute("library.account", &json!({})).map_err(|e| e.to_string());
        let _ = tx.send(result);
        repaint.request_repaint();
    }) {
        Ok(_) => {
            app.shell_nav.account_job = Some((key, rx));
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        Err(e) => app.shell_nav.error = Some(e.to_string()),
    }
}
#[cfg(target_arch = "wasm32")]
fn account(app: &mut LightcraftApp, _: &egui::Context) {
    app.shell_nav.error = Some(tr("Source account runs in the desktop app").into());
}

/// Shared exact source account for the collection heading. The keyed worker
/// discards stale results on source/filter changes before handing them out.
pub(crate) fn account_for_header(app: &mut LightcraftApp, ctx: &egui::Context) -> Option<Value> {
    account(app, ctx);
    app.shell_nav.account.as_ref().map(|(_, value)| value.clone())
}

/// A stable-height, horizontally scrollable region for asynchronous chrome. Long translations
/// or newly arrived results must not move the filter bar under a pointer.
pub(crate) fn fixed_chrome_row(ui: &mut egui::Ui, id: &str, width: f32, draw: impl FnOnce(&mut egui::Ui)) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width.max(1.0), 34.0), egui::Sense::hover());
    let builder = egui::UiBuilder::new().scope_id(ui.scope_id().with(id)).max_rect(rect).layout(egui::Layout::top_down(egui::Align::Min));
    let mut child = ui.new_child(builder);
    child.set_clip_rect(ui.clip_rect().intersect(rect));
    egui::ScrollArea::horizontal().id_salt(id).auto_shrink([false, false]).max_height(rect.height()).show(&mut child, |ui| {
        ui.horizontal(|ui| draw(ui));
    });
}

/// A source header belongs to the Library (or the current Develop photo),
/// not to the global task selector. The frozen Review body already presents
/// its own run identity and exact shown/hidden account.
pub(crate) fn show(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    if app.ui.workstation() == Workstation::Review {
        return;
    }
    if !ui.is_sizing_pass() && !craft::ui::runtime::measure::active(ui.ctx()) {
        account(app, ui.ctx());
    }
    let displayed = app.shell_nav.account.as_ref().map(|(_, value)| value.clone());
    let p = crate::theme::ShellPalette::current(ui.ctx());
    let t = crate::theme::Tokens::get(ui.ctx());
    let width = ui.available_width();
    let wide = width >= 1240.0;
    let inset = if wide { 24 } else { 16 };
    let mut action = None;
    egui::Frame::NONE.fill(p.background).inner_margin(egui::Margin::symmetric(inset, 4)).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            // The gallery owns the collection heading; keep the shell context controls and account.
            if !matches!(app.ui.view, crate::state::ViewMode::PhotoGrid | crate::state::ViewMode::SquareGrid) {
                let source = if app.ui.workstation() == Workstation::Develop {
                    app.session
                        .active()
                        .and_then(|id| app.session.catalog.photo(id))
                        .map(|photo| photo.file_name.clone())
                        .unwrap_or_else(|| crate::i18n::source_title(&app.session))
                } else if app.ui.view == ViewMode::People {
                    // People owns the workspace; its page already names the person and scoped source.
                    tr("People").to_owned()
                } else {
                    crate::i18n::source_title(&app.session)
                };
                let size = if app.ui.workstation() == Workstation::Develop {
                    18.0
                } else if wide {
                    32.0
                } else {
                    26.0
                };
                let label = egui::Label::new(egui::RichText::new(&source).font(t.font(size)).color(p.text)).truncate();
                let need = ui.painter().layout_no_wrap(source.clone(), t.font(size), p.text).size().x;
                let title_width = need.min((width * 0.34).max(125.0));
                ui.add_sized(egui::vec2(title_width + 4.0, 40.0), label).on_hover_text(source);
            }
            if app.ui.workstation() == Workstation::Library {
                for (id, label, panel) in
                    [("panel.info", "Info", crate::state::RightPanel::Info), ("panel.keywords", "Keywords", crate::state::RightPanel::Keywords)]
                {
                    let blocked = app.ui.dialog.is_some()
                        || crate::library_open::blocks_input(app)
                        || crate::panels::library_problem::blocks_dialog_input(app)
                        || crate::panels::notices::blocks_input(app);
                    let active = app.ui.right == panel && crate::docking::drawn_exposed(app, crate::docking::Panel::Tools);
                    let live = !ui.is_sizing_pass() && !craft::ui::runtime::measure::active(ui.ctx());
                    let label_width = ui.painter().layout_no_wrap(tr(label).to_owned(), t.font(13.0), p.text).size().x;
                    let (_, rect) = ui.allocate_space(egui::vec2((label_width + 20.0).max(32.0), 32.0));
                    let shown = Button::new(tr(label).to_owned())
                        .tight()
                        .id_salt(("workspace-metadata", id))
                        .selected(active)
                        .enabled(live && !blocked && crate::menus::ui_enabled(app, id))
                        .variant(craft::theme::Variant::GHOST)
                        .show_at(ui, rect);
                    if live {
                        crate::widgets::register_response(
                            format!("workspace:{}", id.trim_start_matches("panel.")),
                            shown.response.rect,
                            &shown.response,
                        );
                        if shown.clicked() || crate::widgets::same_pass_click(&shown.response) {
                            action = Some((id, json!({})));
                        }
                    }
                }
            }
            if ui.available_rect_before_wrap().width() < 180.0 {
                ui.end_row();
            }
            let room = (ui.available_rect_before_wrap().width() - 1.0).max(1.0);
            fixed_chrome_row(ui, "source-account-row", room, |ui| draw_account(app, ui, displayed.as_ref(), width, &mut action));
        });
    });
    if let Some((id, p)) = action
        && let Err(e) = app.run(id, p)
    {
        app.toast_error(ui.ctx(), e);
    }
}

// In the compact automatic Photo Grid chrome the editorial body already
// supplies an exact exposure/original account. Keep the direct metadata and
// Cull/hidden controls in the shell, but avoid the second visible count.
// Be conservative about dock room so a compact body that cannot show the
// editorial header keeps its older account. Explicit extra controls retain it.
fn compact_editorial_owns_account(app: &LightcraftApp, ctx: &egui::Context) -> bool {
    let width = ctx.content_rect().width();
    let left = if app.ui.left_panel { app.ui.left_width + 8.0 } else { 0.0 };
    let right = if app.ui.right != crate::state::RightPanel::None && !app.ui.right.is_edit_tool() { app.ui.right_width + 8.0 } else { 0.0 };
    app.ui.workstation() == Workstation::Library
        && app.ui.view == ViewMode::PhotoGrid
        && (1025.0..crate::panels::topbar::LIBRARY_REFERENCE_MIN_WIDTH).contains(&width)
        && ctx.content_rect().height() >= 700.0
        && width - left - right >= 680.0
        && (app.ui.right == crate::state::RightPanel::None || app.ui.right.is_edit_tool())
        && app.dock_flyout.is_none()
        && app.dock_focus.is_none()
        && !app.shell_nav.library_controls_open
        && !(app.session.source == lightcraft_engine::LibrarySource::Folder && app.session.browse.is_some())
}

fn complete_account(v: &Value) -> bool {
    ["photos", "stacks", "picked", "rejected", "hiddenByFilters", "undecided", "companionsFolded"].iter().all(|key| v[*key].as_u64().is_some())
}

fn account_details(v: &Value) -> String {
    let n = |key: &str| v[key].as_u64().unwrap_or_default();
    tr_format!(
        "{photos} photos · {stacks} stacks · {picks} picks · {rejects} rejects",
        photos = n("photos"),
        stacks = n("stacks"),
        picks = n("picked"),
        rejects = n("rejected")
    )
}

/// The exact source-account summary used in the legacy strip, also available
/// on the editorial body count (hover and accessibility). No invented zeroes.
pub(crate) fn account_detail_for_header(app: &LightcraftApp, v: &Value) -> Option<String> {
    if !complete_account(v) {
        return None;
    }
    let mut tooltip = account_details(v);
    if let Some(n) = v["companionsFolded"].as_u64().filter(|n| *n > 0) {
        tooltip.push_str(&format!("\n{}", tr_format!("{n} companions folded", n = n)));
    }
    if let Some(n) = app.session.cull_skipped().filter(|n| *n > 0) {
        tooltip.push_str(&format!("\n{}", tr_format!("{n} skipped in the open run", n = n)));
    }
    Some(tooltip)
}

fn draw_account(app: &mut LightcraftApp, ui: &mut egui::Ui, displayed: Option<&Value>, width: f32, action: &mut Option<(&'static str, Value)>) {
    let t = crate::theme::Tokens::get(ui.ctx());
    let palette = crate::theme::ShellPalette::current(ui.ctx());
    if let Some(v) = displayed {
        let Some(photos) = v["photos"].as_u64() else {
            ui.label(egui::RichText::new(tr("Source totals unavailable")).color(t.text_dim));
            return;
        };
        let Some(tooltip) = account_detail_for_header(app, v) else {
            ui.label(egui::RichText::new(tr("Source totals unavailable")).color(palette.muted));
            return;
        };
        let n = |key: &str| v[key].as_u64().unwrap_or_default();
        if !compact_editorial_owns_account(app, ui.ctx()) || v["originalFiles"].as_u64().is_none() {
            let caption = if width < 1240.0 { tr_format!("{n} photos", n = photos) } else { account_details(v) };
            ui.label(egui::RichText::new(caption).font(crate::theme::Tokens::role(ui, craft::theme::TypeRole::Caption)).color(palette.muted))
                .on_hover_text(tooltip);
        }
        if n("hiddenByFilters") > 0 {
            let label = tr_format!("{n} hidden", n = n("hiddenByFilters"));
            if button(ui, "account.hidden", &label, tr("Clear filters to show the entire source"), false) {
                *action = Some(("library.clearFilter", json!({})));
            }
        }
        // Cull owns its current run, progress, and scope. Don't pile on
        // a second run-entry call while someone is already deciding.
        if n("undecided") > 0 && app.ui.view != ViewMode::Cull {
            let label = tr_format!("{n} undecided", n = n("undecided"));
            if button(ui, "account.cull", &label, tr("Cull the visible undecided results"), false) {
                let ids: Vec<_> = app
                    .session
                    .cull_source_ids()
                    .into_iter()
                    .filter(|id| app.session.catalog.photo(*id).is_some_and(|p| p.flag == lightcraft_catalog::Flag::None))
                    .map(|id| id.0)
                    .collect();
                if ids.is_empty() {
                    app.toast(ui.ctx(), tr("No undecided photos are visible; clear filters to see them"));
                } else {
                    *action = Some(("lens.cull", json!({"ids":ids})));
                }
            }
        }
    } else if let Some(error) = &app.shell_nav.error {
        ui.label(egui::RichText::new(tr("Source totals unavailable")).color(t.text_dim)).on_hover_text(error);
    } else {
        ui.label(egui::RichText::new(tr("Counting this source…")).color(t.text_dim));
    }
}

#[cfg(test)]
#[path = "shell_nav_tests.rs"]
mod tests;

/// The installed lens remains in place when the source changes. Its cached
/// comparison pair must not continue displaying the previous source.
pub(crate) fn source_changed(app: &mut LightcraftApp) {
    app.shell_nav.account = None;
    app.ui.compare = None;
    if app.ui.view == ViewMode::People {
        app.ui.person_page = None;
        app.ui.person_from = None;
    }
}
