//! Dedicated culling workstation. The engine owns the frozen run and every
//! decision; this view owns only display, focus, zoom and the pending Return.
use egui::{RichText, Ui, vec2};
use lightcraft_catalog::PhotoId;
use lightcraft_cull::run::{Counts, Mark, Position, Scope};
use lightcraft_reads::Verdict;
use serde_json::{Value, json};

use crate::{LightcraftApp, i18n::tr, state::ViewMode, theme::Tokens};

mod board;
mod calendar;
mod keys;
mod pictures;
mod reads;
#[cfg(test)]
mod tests;

pub(crate) use keys::{default_key as scoped_default, handle_keys, run as run_view_key};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Mode {
    #[default]
    Start,
    Stage,
    Grid,
    Compare,
    AB,
    Board,
    Backlog,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Target {
    generation: u64,
    run: u64,
    photo: u64,
}
impl Target {
    fn params(self) -> Value {
        json!({"run":self.run,"libraryGeneration":self.generation,"photo":self.photo,"requireDecisionQuality":true})
    }
}

/// Observations from one drawn body. The host completion queue accepts
/// this only after that egui pass survives layout discard, and applies it
/// before reading input for the next frame.
#[derive(Default)]
pub(crate) struct Presentation {
    context: Option<Target>,
    shown: Vec<(PhotoId, lightcraft_preview::Hash128)>,
    stage: Option<(Target, bool)>,
    board_rows: Vec<(u32, Vec<u64>)>,
}

pub(crate) fn capture_presentation(app: &mut LightcraftApp) -> Presentation {
    let ready = std::mem::take(&mut app.cull_view.presentation);
    if app.ui.view != ViewMode::Cull
        || app.ui.dialog.is_some()
        || crate::panels::notices::blocks_input(app)
        || crate::panels::library_problem::blocks_dialog_input(app)
    {
        Presentation::default()
    } else {
        ready
    }
}

pub(crate) fn apply_presentation(app: &mut LightcraftApp, ctx: &egui::Context, p: Presentation, hidden: bool) {
    let Some(context) = p.context else {
        return;
    };
    let valid = app.ui.view == ViewMode::Cull
        && !hidden
        && app.session.library_generation() == context.generation
        && app.session.cull_run.as_ref().is_some_and(|r| r.serial == context.run)
        && app.ui.dialog.is_none()
        && !source_mismatch(app);
    if !valid {
        app.cull_view.armed = None;
        app.cull_view.displayed_ready = false;
        return;
    }
    for (id, stamp) in p.shown {
        if !app.session.cull_seen_decision(id) {
            let _ =
                app.run("cull.presented", json!({"run":context.run,"libraryGeneration":context.generation,"photo":id.0,"stamp":stamp.to_string()}));
        }
    }
    for (stop, frames) in p.board_rows {
        if frames.iter().all(|id| app.session.cull_seen_decision(PhotoId(*id))) {
            let params = json!({"run":context.run,"libraryGeneration":context.generation,"stop":stop,"frames":frames,"requireDecisionQuality":true});
            if let Ok(r) = app.run("cull.boardSeen", params) {
                app.cull_view.board = r;
            }
        }
    }
    if let Some((staged, ready)) = p.stage {
        let current = target(app);
        let ready = ready && current == Some(staged) && app.session.cull_seen_decision(PhotoId(staged.photo));
        app.cull_view.displayed = (current == Some(staged)).then_some(staged);
        app.cull_view.displayed_ready = ready;
        if let Some(current) = current {
            if app.cull_view.take_armed(current, ready) {
                command(app, "cull.commit", current.params());
                ctx.request_repaint();
            }
        } else {
            app.cull_view.armed = None;
        }
    }
}
/// View-only state, not part of a library or undo history.
pub(crate) struct State {
    pub(crate) mode: Mode,
    pub(crate) armed: Option<Target>,
    displayed: Option<Target>,
    displayed_ready: bool,
    presentation: Presentation,
    generation: u64,
    serial: u64,
    resumed: bool,
    reads: bool,
    background_faces: bool,
    hints: bool,
    details: bool,
    zoom: bool,
    center: egui::Pos2,
    face: usize,
    champion: Option<u64>,
    verdict: Option<Verdict>,
    textures: pictures::Cache,
    message: Option<String>,
    board: Value,
    board_cursor: (usize, usize),
    backlog: Value,
    calendar: calendar::Calendar,
    busy: bool,
}
impl Default for State {
    fn default() -> Self {
        Self {
            mode: Mode::Start,
            armed: None,
            displayed: None,
            displayed_ready: false,
            presentation: Presentation::default(),
            generation: 0,
            serial: 0,
            resumed: false,
            reads: true,
            background_faces: false,
            hints: true,
            details: false,
            zoom: false,
            center: egui::pos2(0.5, 0.5),
            face: 0,
            champion: None,
            verdict: None,
            textures: Default::default(),
            message: None,
            board: Value::Null,
            board_cursor: (0, 0),
            backlog: Value::Null,
            calendar: calendar::Calendar::default(),
            busy: false,
        }
    }
}
impl State {
    fn take_armed(&mut self, target: Target, ready: bool) -> bool {
        if self.armed != Some(target) {
            self.armed = None;
            return false;
        }
        if ready {
            self.armed = None;
        }
        ready
    }
}

#[derive(Clone)]
struct Snapshot {
    target: Target,
    name: String,
    pos: Position,
    counts: Counts,
    shown: usize,
    scope: Scope,
    auto: bool,
    land: bool,
    frames: Vec<Frame>,
    hidden: usize,
    frame_name: String,
    save_problem: Option<String>,
}
#[derive(Clone)]
struct Frame {
    id: u64,
    name: String,
    mark: Mark,
    stars: u8,
    skipped: bool,
    best: bool,
    index: usize,
}

fn snapshot(app: &LightcraftApp) -> Option<Snapshot> {
    let cull = app.session.cull_run.as_ref()?;
    let run = cull.run();
    let pos = run.position();
    let stop = run.place().stop;
    let all = run.stops().frames(stop as usize);
    let best = run.best(stop);
    let frames = all
        .iter()
        .enumerate()
        .filter(|(_, id)| run.shows(**id))
        .filter_map(|(index, &id)| {
            let p = app.session.catalog.photo(PhotoId(id))?;
            Some(Frame {
                id,
                name: p.file_name.clone(),
                mark: run.mark(id).unwrap_or_default(),
                stars: p.rating,
                skipped: run.is_skipped(id),
                best: best == Some(id),
                index,
            })
        })
        .collect::<Vec<_>>();
    let photo = cull.staged().unwrap_or(0);
    let frame_name = app.session.catalog.photo(PhotoId(photo)).map_or_else(String::new, |p| p.file_name.clone());
    let hidden = all.len().saturating_sub(frames.len()) + run.stops().left_out(stop as usize).count();
    Some(Snapshot {
        target: Target { generation: app.session.library_generation(), run: cull.serial, photo },
        name: cull.name.clone(),
        pos,
        counts: *run.counts(),
        shown: run.shown(),
        scope: run.scope(),
        auto: run.auto_advance(),
        land: run.land_on_best(),
        frames,
        hidden,
        frame_name,
        save_problem: cull.save_problem(),
    })
}
pub(crate) fn target(app: &LightcraftApp) -> Option<Target> {
    let cull = app.session.cull_run.as_ref()?;
    Some(Target { generation: app.session.library_generation(), run: cull.serial, photo: cull.staged()? })
}

pub(crate) fn enter(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
    // Starting from an existing open source may resume its place. A restart is
    // explicit, not implied by merely returning to the lens.
    let old = app.session.cull_run.as_ref().map(|r| r.serial);
    let mut params = if p.is_object() { p.clone() } else { json!({}) };
    params["observedOnly"] = json!(true);
    let response = app.run("cull.start", params)?;
    let serial = response["run"].as_u64().unwrap_or_default();
    let hints = app.ui.settings.cull_key_hints;
    app.cull_view = State { serial, generation: app.session.library_generation(), resumed: old == Some(serial), hints, ..Default::default() };
    app.ui.view = ViewMode::Cull;
    app.ui.fullscreen = false;
    app.ui.tool.clear();
    Ok(response)
}

fn contextual(app: &LightcraftApp, mut p: Value) -> Value {
    if let Some(cull) = &app.session.cull_run {
        p["run"] = json!(cull.serial);
        p["libraryGeneration"] = json!(app.session.library_generation());
    }
    p
}
fn command(app: &mut LightcraftApp, id: &str, p: Value) -> Option<Value> {
    app.cull_view.armed = None;
    let before = target(app);
    match app.run(id, p) {
        Ok(r) => {
            if target(app) != before {
                app.cull_view.displayed_ready = false;
                app.cull_view.displayed = None;
            }
            if r["moved"] == "finished" {
                app.cull_view.mode = Mode::End;
            }
            if r["moved"] == "edge" {
                app.cull_view.message = Some(tr("No more photos this way").into());
            }
            if id == "cull.commit" || id == "cull.keep" {
                let rejected = r["rejected"].as_array().map_or(0, Vec::len);
                let also = r["alsoKept"].as_array().map_or(0, Vec::len);
                let exposures = r["exposures"].as_array().map_or(0, Vec::len);
                let out = r["leftOut"].as_array().map_or(0, Vec::len);
                app.cull_view.message = Some(format!(
                    "{} {} · {} {} · {} {} · {} {}",
                    tr("Kept"),
                    1 + exposures,
                    tr("Rejected"),
                    rejected,
                    tr("Already picked"),
                    also,
                    tr("Left alone"),
                    out
                ));
            }
            Some(r)
        }
        Err(e) => {
            app.cull_view.message = Some(e);
            None
        }
    }
}
/// A change to the source/filter is not a change to a frozen run. Refuse
/// decisions until the person explicitly starts a run from the new source.
fn source_mismatch(app: &LightcraftApp) -> bool {
    let Some(run) = app.session.cull_run.as_ref() else {
        return false;
    };
    let Ok(source) = serde_json::from_str::<Value>(run.source_key()) else {
        return false;
    };
    if source.get("source").is_none() {
        return false;
    }
    let s = &app.session;
    source != json!({"source":s.source,"folder":s.library_folder,"filter":s.filter,"browse":s.browse,"narrow":s.narrow})
}
pub(crate) fn action(app: &mut LightcraftApp, id: &str, mut p: Value) {
    if source_mismatch(app) {
        app.cull_view.armed = None;
        app.cull_view.displayed_ready = false;
        app.cull_view.message = Some(tr("Source or filters changed. Start culling this source first.").into());
        return;
    }
    if let Some(t) = target(app) {
        if matches!(id, "cull.commit" | "cull.pick" | "cull.reject" | "cull.clear" | "cull.rate" | "cull.label") {
            p["photo"] = json!(t.photo);
            p["requireDecisionQuality"] = json!(true);
            if !app.cull_view.displayed_ready || app.cull_view.displayed != Some(t) || !app.session.cull_seen_decision(PhotoId(t.photo)) {
                if id == "cull.commit" {
                    app.cull_view.armed = Some(t);
                    app.cull_view.message = Some(tr("Waiting for the picture before keeping it").into());
                } else {
                    app.cull_view.armed = None;
                    app.cull_view.message = Some(tr("Wait for the picture before deciding").into());
                }
                return;
            }
        }
    }
    let p = contextual(app, p);
    command(app, id, p);
}
/// Menu flag/rating/label commands must target the displayed cull photo,
/// not the library's intentionally unchanged selection.
pub(crate) fn menu_decision(app: &mut LightcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    use lightcraft_catalog::{ColorLabel, Flag};
    if app.ui.view != ViewMode::Cull || p.get("ids").is_some() || p.get("id").is_some() {
        return None;
    }
    if id == "edit.undo" {
        return Some(run_view_key(app, "cullView.undo"));
    }
    if !matches!(
        id,
        "photo.pick"
            | "photo.reject"
            | "photo.unflag"
            | "photo.flag"
            | "photo.cycleFlag"
            | "photo.increaseFlag"
            | "photo.decreaseFlag"
            | "photo.rate"
            | "photo.label"
            | "photo.clearLabel"
    ) {
        return None;
    }
    let Some(target) = target(app) else {
        return Some(Err(tr("No shown photo is staged").into()));
    };
    if source_mismatch(app)
        || !matches!(app.cull_view.mode, Mode::Stage | Mode::Grid | Mode::Compare | Mode::AB)
        || app.cull_view.displayed != Some(target)
        || !app.cull_view.displayed_ready
        || !app.session.cull_seen_decision(PhotoId(target.photo))
    {
        return Some(Err(tr("Wait for the picture before deciding").into()));
    }
    let Some(photo) = app.session.catalog.photo(PhotoId(target.photo)) else {
        return Some(Err(tr("No shown photo is staged").into()));
    };
    let current = photo.flag;
    let label = photo.label;
    let flag = match id {
        "photo.pick" => Some(Flag::Pick),
        "photo.reject" => Some(Flag::Reject),
        "photo.unflag" => Some(Flag::None),
        "photo.flag" => p.get("flag").and_then(Value::as_str).and_then(Flag::parse),
        "photo.cycleFlag" => Some(match current {
            Flag::None => Flag::Pick,
            Flag::Pick => Flag::Reject,
            Flag::Reject => Flag::None,
        }),
        "photo.increaseFlag" => Some(if current == Flag::Reject { Flag::None } else { Flag::Pick }),
        "photo.decreaseFlag" => Some(if current == Flag::Pick { Flag::None } else { Flag::Reject }),
        _ => None,
    };
    let mut params = target.params();
    let cmd = if let Some(flag) = flag {
        match flag {
            Flag::Pick => "cull.pick",
            Flag::Reject => "cull.reject",
            Flag::None => "cull.clear",
        }
    } else if id == "photo.rate" {
        params["rating"] = p.get("rating").cloned().unwrap_or(Value::Null);
        "cull.rate"
    } else if id == "photo.label" || id == "photo.clearLabel" {
        let requested = p.get("label").cloned().unwrap_or(Value::Null);
        let toggled = p.get("toggle").and_then(Value::as_bool) == Some(true) && requested.as_str().and_then(ColorLabel::parse) == label;
        params["label"] = if toggled || id == "photo.clearLabel" { Value::Null } else { requested };
        "cull.label"
    } else {
        return Some(Err(tr("Unknown flag").into()));
    };
    Some(command(app, cmd, params).ok_or_else(|| app.cull_view.message.clone().unwrap_or_else(|| tr("Decision not made").into())))
}

pub(crate) fn commit_return(app: &mut LightcraftApp) {
    if source_mismatch(app) {
        let _ = enter(app, &json!({"sourceOnly":true}));
        return;
    }
    match app.cull_view.mode {
        Mode::Start => {
            app.cull_view.mode = Mode::Stage;
            app.cull_view.message = None;
        }
        Mode::Board => board::commit(app),
        Mode::Backlog => {
            if let Some(day) = app.cull_view.calendar.chosen_day() {
                board::day(app, &day);
            } else {
                board::start_sitting(app);
            }
        }
        Mode::End => {
            app.cull_view.mode = Mode::Stage;
            action(app, "cull.scope", json!({"scope":"undecided","fromStart":true}));
        }
        _ => action(app, "cull.commit", json!({})),
    }
}
pub(crate) fn back(app: &mut LightcraftApp) {
    app.cull_view.armed = None;
    if matches!(app.cull_view.mode, Mode::Stage | Mode::Start | Mode::End | Mode::Backlog) {
        app.ui.view = app.ui.grid();
        app.cull_view.textures.clear();
    } else {
        app.cull_view.mode = Mode::Stage;
    }
}
pub(crate) fn mode(app: &mut LightcraftApp, mode: Mode) {
    app.cull_view.armed = None;
    app.cull_view.mode = if app.cull_view.mode == mode { Mode::Stage } else { mode };
    app.cull_view.displayed_ready = false;
    app.cull_view.displayed = None;
    if app.cull_view.mode == Mode::Board {
        board::open(app, None);
    }
    if app.cull_view.mode == Mode::Backlog {
        board::backlog(app);
    }
    if app.cull_view.mode == Mode::AB {
        app.cull_view.champion = target(app).map(|t| t.photo);
    }
}
pub(crate) fn busy(app: &LightcraftApp) -> bool {
    app.ui.view == ViewMode::Cull && (app.cull_view.busy || app.cull_view.textures.waiting)
}

/// A bounded strip centered at the current stop, independent of total library size.
fn strip_window(current: usize, len: usize, width: f32) -> std::ops::Range<usize> {
    let slots = ((width / 100.0).floor() as usize).clamp(3, 24).min(len);
    let from = current.saturating_sub(slots / 2).min(len.saturating_sub(slots));
    from..from + slots
}

pub fn show(app: &mut LightcraftApp, ui: &mut Ui) {
    if app.session.cull_run.is_none() {
        ui.vertical_centered(|ui| {
            ui.heading(tr("Cull this source"));
            if button(ui, "Start culling", "Make a run from the selected source") {
                if let Err(e) = enter(app, &json!({"sourceOnly":true})) {
                    app.cull_view.message = Some(e);
                }
            }
            if let Some(e) = &app.cull_view.message {
                ui.label(e);
            }
        });
        return;
    }
    // A local view must not reuse textures or a pending gesture after changing libraries.
    let Some(initial) = snapshot(app) else { return };
    if app.cull_view.serial != initial.target.run || app.cull_view.generation != initial.target.generation {
        let hints = app.cull_view.hints;
        app.cull_view = State { serial: initial.target.run, generation: initial.target.generation, hints, ..Default::default() };
    }
    if source_mismatch(app) {
        app.cull_view.armed = None;
        app.cull_view.displayed_ready = false;
        ui.vertical_centered(|ui| {
            ui.add_space(40.0);
            ui.heading(tr("Source or filters changed"));
            ui.label(tr("Start a run from the new source. Your previous decisions are kept."));
            if button(ui, "Cull this source", "Start a new run (Return)") {
                let _ = enter(app, &json!({"sourceOnly":true}));
            }
            if button(ui, "Back to grid", "Return to the library") {
                app.cull_view.mode = Mode::Stage;
                back(app);
            }
        });
        return;
    }
    app.cull_view.textures.begin();
    let visible = initial.frames.iter().map(|f| PhotoId(f.id)).take(128).collect::<Vec<_>>();
    let (busy, verdict) = app.session.cull_survey_tick(&visible, false, 3);
    app.cull_view.busy = busy;
    app.cull_view.verdict = verdict;
    if busy || app.cull_view.armed.is_some() {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(40));
    }
    let Some(s) = snapshot(app) else { return };
    app.cull_view.presentation = Presentation { context: Some(s.target), ..Default::default() };
    if s.target.photo != 0 && matches!(app.cull_view.mode, Mode::Stage | Mode::Grid | Mode::Compare | Mode::AB) {
        pictures::warm_stage_texture(app, ui.ctx(), PhotoId(s.target.photo));
    }
    let t = Tokens::get(ui.ctx());
    let frame = egui::Frame::NONE.fill(t.chrome).inner_margin(egui::Margin::same(8));
    egui::Panel::top("cull-header").exact_size(44.0).frame(frame).show(ui, |ui| header(app, ui, &s));
    if matches!(app.cull_view.mode, Mode::Start | Mode::End | Mode::Backlog) {
        match app.cull_view.mode {
            Mode::Start => start_card(app, ui, &s),
            Mode::End => end_card(app, ui, &s),
            Mode::Backlog => board::show_backlog(app, ui),
            _ => {}
        }
    } else if app.cull_view.mode == Mode::Board {
        board::show(app, ui);
    } else {
        egui::Panel::bottom("cull-bottom").exact_size(if app.cull_view.hints { 112.0 } else { 88.0 }).frame(frame).show(ui, |ui| bottom(app, ui, &s));
        let rail_width = if ui.available_width() < 950.0 { 132.0 } else { 170.0 };
        let read_width = if ui.available_width() < 950.0 { 210.0 } else { 280.0 };
        egui::Panel::left("cull-rail").exact_size(rail_width).frame(frame).show(ui, |ui| rail(app, ui, &s));
        if app.cull_view.reads && ui.available_width() > read_width + 300.0 {
            egui::Panel::right("cull-reads").exact_size(read_width).frame(frame).show(ui, |ui| reads::show(app, ui, &s));
        }
        egui::CentralPanel::default().frame(egui::Frame::NONE.fill(t.canvas)).show(ui, |ui| pictures::stage(app, ui, &s));
    }
    app.cull_view.textures.finish();
    app.renderer.evict_thumbs(&Default::default());
}

fn release_pointer_focus(response: &egui::Response) -> &egui::Response {
    if response.clicked() && !crate::panels::scroll_focus::focus_by_keys(&response.ctx) {
        response.ctx.memory_mut(|m| m.surrender_focus(response.id));
    }
    response
}
fn button(ui: &mut Ui, text: &str, tip: &str) -> bool {
    let response = ui.add_sized([text.chars().count() as f32 * 7.5 + 20.0, 28.0], egui::Button::new(tr(text))).on_hover_text(tr(tip));
    release_pointer_focus(&response).clicked()
}
fn header(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot) {
    ui.horizontal_centered(|ui| {
        if button(ui, "Grid", "Back to grid (Esc)") {
            app.cull_view.mode = Mode::Stage;
            back(app);
        }
        ui.label(RichText::new(tr("Cull")).color(Tokens::get(ui.ctx()).accent).strong());
        ui.label(RichText::new(&s.name).strong());
        ui.separator();
        ui.monospace(format!("{} / {} {} · {} {}", s.shown, s.counts.photos, tr("shown"), s.counts.photos.saturating_sub(s.shown), tr("hidden")));
        if button(ui, "Board", "Review board (R)") {
            mode(app, Mode::Board);
        }
        if button(ui, "Backlog", "Open backlog") {
            mode(app, Mode::Backlog);
        }
    });
    if let Some(problem) = &s.save_problem {
        ui.colored_label(Tokens::get(ui.ctx()).caution, problem);
    }
}
fn start_card(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot) {
    ui.vertical_centered(|ui| {
        ui.add_space(64.0);
        ui.heading(tr("Ready to cull"));
        ui.add_space(12.0);
        ui.label(format!(
            "{} {} · {} {} · {} {}",
            s.counts.photos,
            tr("photos"),
            s.pos.stacks,
            tr("stacks"),
            s.counts.picked + s.counts.rejected,
            tr("already decided")
        ));
        if app.cull_view.resumed {
            ui.label(tr("Resuming the saved run"));
            if button(ui, "Start over", "Freeze a fresh run of this source") {
                let _ = enter(app, &json!({"restart":true}));
            }
        }
        ui.add_space(18.0);
        scope_controls(app, ui, s);
        let mut auto = s.auto;
        if release_pointer_focus(&ui.checkbox(&mut auto, tr("Auto-advance"))).changed() {
            action(app, "cull.option", json!({"autoAdvance":auto}));
        }
        let mut land = s.land;
        if release_pointer_focus(&ui.checkbox(&mut land, tr("Land on the recommended frame"))).changed() {
            action(app, "cull.option", json!({"landOnBest":land}));
        }
        let mut plain = app.session.cull_run.as_ref().is_some_and(|r| r.plain());
        if release_pointer_focus(&ui.checkbox(&mut plain, tr("Plain culling (no recommendations)"))).changed() {
            action(app, "cull.option", json!({"plain":plain}));
        }
        ui.add_space(14.0);
        if button(ui, "Start culling", "Start culling (Return)") {
            commit_return(app);
        }
    });
}
fn scope_name(scope: Scope) -> &'static str {
    match scope {
        Scope::All => "Everything",
        Scope::Undecided => "Undecided",
        Scope::Left => "Left undecided",
        Scope::Picks => "Picks",
        Scope::Rejects => "Rejects",
        Scope::Skipped => "Skipped",
        Scope::NeverSeen => "Never seen",
    }
}
fn scope_controls(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot) {
    ui.horizontal(|ui| {
        for scope in [Scope::All, Scope::Undecided, Scope::Picks, Scope::Rejects] {
            if release_pointer_focus(&ui.selectable_label(s.scope == scope, tr(scope_name(scope)))).clicked() {
                action(app, "cull.scope", json!({"scope":scope}));
            }
        }
    });
}
fn end_card(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot) {
    ui.vertical_centered(|ui| {
        ui.add_space(50.0);
        ui.heading(tr("Run complete"));
        ui.label(format!("{} {}", s.counts.photos, tr("photos in this run")));
        for (scope, n) in [
            (Scope::Picks, s.counts.picked),
            (Scope::Rejects, s.counts.rejected),
            (Scope::Left, s.counts.undecided),
            (Scope::Skipped, s.counts.skipped),
            (Scope::NeverSeen, s.counts.never_seen),
        ] {
            if n > 0 && button(ui, &format!("{n} {}", tr(scope_name(scope))), "Review these photos") {
                app.cull_view.mode = Mode::Stage;
                action(app, "cull.scope", json!({"scope":scope,"fromStart":true}));
            }
        }
        if button(ui, "Backlog", "Choose the next sitting") {
            mode(app, Mode::Backlog);
        }
        if button(ui, "Back to grid", "Return to library") {
            back(app);
        }
    });
}
fn rail(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot) {
    ui.label(RichText::new(tr("Current stack")).small().strong());
    if let (Some(first), Some(last)) = (s.frames.first(), s.frames.last()) {
        ui.label(RichText::new(if first.id == last.id { first.name.clone() } else { format!("{} – {}", first.name, last.name) }).monospace().small());
    }
    ui.monospace(format!("{} {} · {} {}", s.frames.len(), tr("shown"), s.hidden, tr("hidden")));
    if s.frames.is_empty() {
        ui.label(tr("No shown photos in this stack"));
        return;
    }
    egui::ScrollArea::vertical().id_salt("cull-rail-scroll").show_rows(ui, 100.0, s.frames.len(), |ui, range| {
        for frame in &s.frames[range] {
            let selected = frame.id == s.target.photo;
            let label = format!(
                "{} · {} {}{}",
                frame.index + 1,
                match frame.mark {
                    Mark::Pick => "P",
                    Mark::Reject => "X",
                    Mark::None =>
                        if frame.skipped {
                            "–"
                        } else {
                            "·"
                        },
                },
                if frame.best { "★ " } else { "" },
                if frame.stars > 0 { format!("{}★", frame.stars) } else { String::new() }
            );
            let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 76.0), egui::Sense::click());
            pictures::thumbnail(app, ui, PhotoId(frame.id), rect, selected, frame.mark);
            crate::widgets::announce_cell(&resp, format!("{} {}", label, frame.name), selected);
            crate::widgets::register(ui, format!("cull:frame:{}", frame.id), rect);
            if release_pointer_focus(&resp.on_hover_text(&frame.name)).clicked() {
                action(app, "cull.go", json!({"photo":frame.id}));
            }
            ui.monospace(label);
        }
    });
}
fn bottom(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot) {
    let current = s.pos.stop.saturating_sub(1);
    let stops = strip_window(current, s.pos.stops, ui.available_width());
    ui.horizontal(|ui| {
        if button(ui, "‹", "Previous stop (Left)") {
            action(app, "cull.previousStop", json!({}));
        }
        for stop in stops {
            let item = app.session.cull_run.as_ref().and_then(|c| {
                let run = c.run();
                let frames = run.stops().frames(stop);
                let first = frames.first().copied()?;
                let mark = run.mark(first).unwrap_or_default();
                Some((first, frames.len(), mark))
            });
            if let Some((id, n, mark)) = item {
                let (rect, resp) = ui.allocate_exact_size(vec2(84.0, 38.0), egui::Sense::click());
                if n == 1 {
                    pictures::thumbnail(app, ui, PhotoId(id), rect, stop == current, mark);
                } else {
                    let t = Tokens::get(ui.ctx());
                    ui.painter().rect_filled(rect, 4.0, t.cell);
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        format!("{} · {n}", stop + 1),
                        egui::FontId::monospace(12.0),
                        if stop == current { t.accent } else { t.text },
                    );
                    if stop == current {
                        ui.painter().rect_stroke(rect, 4.0, egui::Stroke::new(2.0, t.accent), egui::StrokeKind::Inside);
                    }
                }
                crate::widgets::announce_cell(&resp, format!("{} {} · {} {}", tr("Stop"), stop + 1, n, tr("photos")), stop == current);
                if release_pointer_focus(&resp).clicked() {
                    action(app, "cull.go", json!({"stop":stop}));
                }
            }
        }
        if button(ui, "›", "Next stop (Right)") {
            action(app, "cull.nextStop", json!({}));
        }
    });
    let done = s.counts.picked + s.counts.rejected;
    ui.horizontal(|ui| {
        ui.monospace(format!(
            "{} / {} · {} {} / {} · {} {} / {} · {}",
            s.pos.photo,
            s.pos.photos,
            tr("Stop"),
            s.pos.stop,
            s.pos.stops,
            tr("Frame"),
            s.pos.frame,
            s.pos.frames,
            s.frame_name
        ));
        let p = if s.counts.photos == 0 { 0.0 } else { done as f32 / s.counts.photos as f32 };
        ui.add(egui::ProgressBar::new(p).desired_width(80.0).text(format!("{done}/{}", s.counts.photos)));
        if button(ui, scope_name(s.scope), "Change what is shown (S)") {
            action(app, "cull.scope", json!({}));
        }
        if button(ui, if s.auto { "Auto on" } else { "Auto off" }, "Toggle auto-advance (A)") {
            action(app, "cull.option", json!({"autoAdvance":!s.auto}));
        }
    });
    if let Some(msg) = app.cull_view.message.clone() {
        ui.horizontal(|ui| {
            ui.label(msg);
            if button(ui, "Undo", "Undo last decision") {
                command(app, "edit.undo", json!({}));
                app.cull_view.mode = Mode::Stage;
            }
        });
    }
    if app.cull_view.hints {
        ui.label(
            RichText::new(tr("← → stops · ↑ ↓ frames · P pick · X reject · U clear · Return keep · Space skip · Z zoom · R board · ? keys")).small(),
        );
    }
}
