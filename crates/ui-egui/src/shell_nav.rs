//! Source/lens navigation. The lens never changes the stored source, filter,
//! or selection. The account uses an immutable snapshot off the UI thread.
use crate::{
    LightcraftApp,
    i18n::{tr, tr_format},
    state::ViewMode,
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
}
pub(crate) fn command(app: &mut LightcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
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
            match app.run("view.cull", params) {
                Ok(v) => Ok(v),
                Err(e) => fallback(app, &e),
            }
        }
        "lens.grid" => {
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
fn current(app: &LightcraftApp) -> &'static str {
    match app.ui.view {
        ViewMode::Cull => "lens.cull",
        ViewMode::PhotoGrid | ViewMode::SquareGrid => "lens.grid",
        ViewMode::Detail => "lens.loupe",
        ViewMode::Compare => "lens.compare",
        ViewMode::Map => "lens.map",
        ViewMode::People => "lens.people",
        ViewMode::Survey | ViewMode::Reference => "",
    }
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
        s.narrow,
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
    let (source, filter, narrow, browse, folder) = (s.source, s.filter.clone(), s.narrow.clone(), s.browse.clone(), s.library_folder.clone());
    let now = captured_now;
    let (tx, rx) = mpsc::channel();
    let repaint = ctx.clone();
    match std::thread::Builder::new().name("source-account".into()).spawn(move || {
        let mut detached = lightcraft_engine::Session::new();
        detached.catalog = cat;
        detached.source = source;
        detached.filter = filter;
        detached.narrow = narrow;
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

/// Draw the lens/source row into its parent's ordinary layout. A nested
/// Panel::top does not contribute its height to the SDK's Stack and previously
/// left every lens clipped out of the actual window.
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

pub(crate) fn show(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    if !ui.is_sizing_pass() && !craft::ui::runtime::measure::active(ui.ctx()) {
        account(app, ui.ctx());
    }
    let displayed = app.shell_nav.account.as_ref().map(|(_, value)| value.clone());
    let t = crate::theme::Tokens::get(ui.ctx());
    let mut action = None;
    let width = ui.available_width();
    egui::Frame::NONE.fill(t.chrome).inner_margin(egui::Margin::symmetric(10, 3)).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        crate::widgets::announce_region(ui, egui::accesskit::Role::Toolbar, tr("Source and lens"));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            ui.label(
                egui::RichText::new(lightcraft_engine::product::NAME.to_uppercase())
                    .font(crate::theme::Tokens::role(ui, craft::theme::TypeRole::Mono))
                    .color(t.text_label)
                    .strong(),
            );
            ui.separator();
            let source = crate::i18n::source_title(&app.session);
            let source_width = (width * 0.16).clamp(84.0, 240.0);
            let label =
                egui::Label::new(egui::RichText::new(&source).font(crate::theme::Tokens::role(ui, craft::theme::TypeRole::BodyStrong)).color(t.text))
                    .truncate();
            ui.add_sized(egui::vec2(source_width, 24.0), label).on_hover_text(source);
            ui.separator();
            // A single lens group stays together in the normal desktop widths;
            // the outer row may wrap in translated or compact windows.
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 1.0;
                for (id, label, tip) in LENSES {
                    let shortcut = crate::shortcuts::shortcut_of(&app.ui.settings.keymap, id)
                        .map(|s| crate::menubar::shortcut_text(s, ui.ctx().os() == egui::os::OperatingSystem::Mac));
                    let tooltip = shortcut.map_or_else(|| tr(tip).to_owned(), |sc| format!("{} ({sc})", tr(tip)));
                    if button(ui, id, tr(label), &tooltip, current(app) == id) {
                        action = Some((id, json!({})));
                    }
                }
            });
            ui.separator();
            if button(ui, "archive.open", tr("Archive"), tr("Inspect drive identity, storage, verification, duplicates and catalog backups"), false) {
                action = Some(("archive.open", json!({})));
            }
            ui.separator();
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

fn draw_account(app: &mut LightcraftApp, ui: &mut egui::Ui, displayed: Option<&Value>, width: f32, action: &mut Option<(&'static str, Value)>) {
    let t = crate::theme::Tokens::get(ui.ctx());
    if let Some(v) = displayed {
        let n = |key: &str| v[key].as_u64().unwrap_or(0);
        let details = tr_format!(
            "{photos} photos · {stacks} stacks · {picks} picks · {rejects} rejects",
            photos = n("photos"),
            stacks = n("stacks"),
            picks = n("picked"),
            rejects = n("rejected")
        );
        let compact = if width < 1240.0 { tr_format!("{n} photos", n = n("photos")) } else { details.clone() };
        let mut tooltip = details;
        if n("companionsFolded") > 0 {
            tooltip.push_str(&format!(
                "
{}",
                tr_format!("{n} companions folded", n = n("companionsFolded"))
            ));
        }
        if let Some(skipped) = app.session.cull_skipped().filter(|n| *n > 0) {
            tooltip.push_str(&format!(
                "
{}",
                tr_format!("{n} skipped in the open run", n = skipped)
            ));
        }
        ui.label(egui::RichText::new(compact).font(crate::theme::Tokens::role(ui, craft::theme::TypeRole::Caption)).color(t.text_label))
            .on_hover_text(tooltip);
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
