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
    next_check: f64,
    account_key: String,
    error: Option<String>,
}
pub(crate) fn command(app: &mut LightcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    let fallback = |app: &mut LightcraftApp, why: &str| {
        app.ui.view = app.ui.grid();
        let ctx = app.tasks.repaint.clone().unwrap_or_default();
        app.toast(&ctx, tr(why));
        Ok(json!({"view":"grid","reason":why}))
    };
    Some(match id {
        "lens.cull" => {
            if !app.session.commands().iter().any(|c| c.id == "cull.start") {
                return Some(fallback(app, "Cull is not available in this build"));
            }
            match app.run("view.cull", p.clone()) {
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
    // Cull's enum variant arrives from the independent cullview branch.
    // The stable serialized view name is its adapter until that merge.
    match app.ui.view {
        ViewMode::PhotoGrid | ViewMode::SquareGrid => "lens.grid",
        ViewMode::Detail => "lens.loupe",
        ViewMode::Compare => "lens.compare",
        ViewMode::Map => "lens.map",
        ViewMode::People => "lens.people",
        #[allow(unreachable_patterns)]
        _ => {
            if serde_json::to_value(app.ui.view).is_ok_and(|v| v == "cull") {
                "lens.cull"
            } else {
                ""
            }
        }
    }
}
fn button(ui: &mut egui::Ui, id: &str, label: &str, tip: &str, active: bool) -> bool {
    let shown = Button::new(tr(label))
        .id_salt(id)
        .tooltip(tr(tip))
        .variant(if active { craft::theme::Variant::PRIMARY } else { craft::theme::Variant::SECONDARY })
        .show(ui);
    if !ui.is_sizing_pass() && !craft::ui::runtime::measure::active(ui.ctx()) {
        crate::widgets::register_response(id.replace('.', ":"), shown.response.rect, &shown.response);
        shown.clicked()
    } else {
        false
    }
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
        app.shell_nav.error = Some(tr("Missing-photo totals depend on the live drive check").into());
        return;
    }
    let now = ctx.input(|i| i.time);
    if now < app.shell_nav.next_check {
        return;
    }
    app.shell_nav.next_check = now + 0.25;
    let s = &app.session;
    let key = format!(
        "{}|{}|{:?}|{:?}|{:?}|{:?}|{:?}",
        s.library_generation(),
        s.catalog.revision,
        s.source,
        s.filter,
        s.narrow,
        s.browse,
        s.library_folder
    );
    if app.shell_nav.account_key != key {
        app.shell_nav.account_key = key.clone();
        app.shell_nav.account = None;
        app.shell_nav.error = None;
    }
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
            Err(TryRecvError::Disconnected) => app.shell_nav.error = Some(tr("Source account stopped unexpectedly").into()),
        }
    }
    if app.shell_nav.account.is_some() || app.shell_nav.error.is_some() {
        return;
    }
    let cat = s.catalog.clone(); // COW photo map in the integrated query branch
    let (source, filter, narrow, browse, folder) = (s.source, s.filter.clone(), s.narrow.clone(), s.browse.clone(), s.library_folder.clone());
    let now = (s.clock)();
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

pub(crate) fn show(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    account(app, ui.ctx());
    let t = crate::theme::Tokens::get(ui.ctx());
    let mut action = None;
    egui::Panel::top("shell-lenses").frame(egui::Frame::NONE.fill(t.chrome).inner_margin(egui::Margin::symmetric(10, 4))).show(ui, |ui| {
        crate::widgets::announce_region(ui, egui::accesskit::Role::Toolbar, tr("Source and lens"));
        ui.horizontal_wrapped(|ui| {
            for (id, label, tip) in LENSES {
                let shortcut = crate::shortcuts::shortcut_of(&app.ui.settings.keymap, id)
                    .map(|s| crate::menubar::shortcut_text(s, ui.ctx().os() == egui::os::OperatingSystem::Mac));
                let tooltip = shortcut.map_or_else(|| tr(tip).to_owned(), |sc| format!("{} ({sc})", tr(tip)));
                if button(ui, id, label, &tooltip, current(app) == id) {
                    action = Some((id, json!({})));
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.strong(crate::i18n::source_title(&app.session));
            if let Some((_, v)) = &app.shell_nav.account {
                let n = |key: &str| v[key].as_u64().unwrap_or(0);
                ui.label(tr_format!(
                    "{photos} photos · {stacks} stacks · {picks} picks · {rejects} rejects",
                    photos = n("photos"),
                    stacks = n("stacks"),
                    picks = n("picked"),
                    rejects = n("rejected")
                ));
                if n("hiddenByFilters") > 0 {
                    let label = tr_format!("{n} hidden by filters", n = n("hiddenByFilters"));
                    if button(ui, "account.hidden", &label, "Clear filters to show the entire source", false) {
                        action = Some(("library.clearFilter", json!({})));
                    }
                }
                if n("undecided") > 0 {
                    let label = tr_format!("{n} undecided in source", n = n("undecided"));
                    if button(ui, "account.cull", &label, "Cull the visible undecided results", false) {
                        let ids: Vec<_> = app
                            .session
                            .visible_base_shared()
                            .1
                            .iter()
                            .filter(|id| app.session.catalog.photo(**id).is_some_and(|p| p.flag == lightcraft_catalog::Flag::None))
                            .map(|id| id.0)
                            .collect();
                        if ids.is_empty() {
                            app.toast(ui.ctx(), tr("No undecided photos are visible; clear filters to see them"));
                        } else {
                            action = Some(("lens.cull", json!({"ids":ids})));
                        }
                    }
                }
                if n("companionsFolded") > 0 {
                    ui.label(tr_format!("{n} companions folded", n = n("companionsFolded")));
                }
                // The detached calculation cannot know the live run's skips.
            } else if let Some(error) = &app.shell_nav.error {
                ui.label(error);
            } else {
                ui.label(tr("Counting this source…"));
            }
        });
    });
    if let Some((id, p)) = action
        && let Err(e) = app.run(id, p)
    {
        app.toast_error(ui.ctx(), e);
    }
}

#[cfg(test)]
#[path = "shell_nav_tests.rs"]
mod tests;
