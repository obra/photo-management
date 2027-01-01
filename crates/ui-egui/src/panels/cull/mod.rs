//! Dedicated culling workstation. The engine owns the frozen run and every
//! decision; this view owns only display, focus, zoom and the pending Return.
use egui::{RichText, Ui, vec2};
use lightcraft_catalog::PhotoId;
use lightcraft_cull::run::{Counts, Mark, Position, Scope};
use lightcraft_cull::stops::Why;
use lightcraft_reads::Verdict;
use serde_json::{Value, json};

use crate::{LightcraftApp, i18n::tr, state::ViewMode, theme::Tokens};

mod ab;
mod board;
mod calendar;
mod keys;
mod pictures;
mod reads;
mod recovery;
mod review_chrome;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_ab;
#[cfg(test)]
mod tests_adaptive_stage;
#[cfg(test)]
mod tests_review_chrome;

pub(crate) use ab::{draw_title_return, title_return_context};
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

/// The exact decision scope of the last accepted body, not an authority
/// to re-evaluate the group after a delayed picture or held gesture.
#[derive(Clone, Debug, PartialEq, Eq)]
struct KeepAuthority {
    target: Target,
    revision: u64,
    workstation: u64,
    plan: Value,
}

fn keep_authority(app: &LightcraftApp) -> Option<KeepAuthority> {
    if !matches!(app.cull_view.mode, Mode::Stage | Mode::Grid | Mode::Compare | Mode::AB) {
        return None;
    }
    let plan = app.session.cull_run.as_ref()?.plan(&app.session.catalog)?;
    Some(KeepAuthority {
        target: target(app)?,
        revision: app.session.catalog.revision,
        workstation: app.ui.workstation_revision,
        plan: serde_json::to_value(plan).ok()?,
    })
}

// The widget identity itself changes when a painted mark scope changes,
// so a held native button cannot activate a freshly broadened Keep.
fn keep_widget_key(app: &LightcraftApp) -> Option<(u64, u64, u64, u64, u64, String)> {
    let a = keep_authority(app)?;
    Some((a.target.generation, a.target.run, a.target.photo, a.workstation, a.revision, a.plan.to_string()))
}

/// Observations from one drawn body. The host completion queue accepts
/// this only after that egui pass survives layout discard, and applies it
/// before reading input for the next frame.
#[derive(Default)]
pub(crate) struct Presentation {
    context: Option<Target>,
    workstation_revision: u64,
    shown: Vec<(PhotoId, lightcraft_preview::Hash128)>,
    stage: Option<(Target, bool)>,
    stage_display_request: Option<lightcraft_engine::survey::StageDisplayOwner>,
    stage_display_receipt: Option<(lightcraft_engine::survey::StageDisplayOwner, u64)>,
    keep_authority: Option<KeepAuthority>,
    ab_revision: Option<u64>,
    ab: Option<ab::Proof>,
    board_window: Option<(u64, u64)>,
    board_rows: Vec<(u32, Vec<u64>)>,
    recovery: Option<recovery::Proof>,
    saved_new: Option<SavedNewProof>,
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

pub(super) fn stage_display_owner(app: &LightcraftApp) -> Option<lightcraft_engine::survey::StageDisplayOwner> {
    if app.ui.view != ViewMode::Cull || app.cull_view.mode != Mode::Stage || app.cull_view.zoom || ab::covered(app) || source_mismatch(app) {
        return None;
    }
    app.session.stage_display_owner(app.cull_view.stage_route.clone())
}

/// Retire both the host epoch and its engine intent before any other route
/// can reuse an old completed Stage texture or arm a gesture.
pub(crate) fn retire_stage_display(app: &mut LightcraftApp) {
    app.cull_view.stage_route = std::sync::Arc::new(());
    app.session.stage_display_request(None);
    if std::mem::take(&mut app.cull_view.stage_display_active) {
        app.cull_view.displayed = None;
        app.cull_view.displayed_ready = false;
        app.cull_view.displayed_keep = None;
        app.cull_view.armed = None;
        app.cull_view.armed_keep = None;
        app.cull_view.presentation.stage_display_request = None;
        app.cull_view.presentation.stage_display_receipt = None;
    }
}

/// Revoke the old fit-view owner before changing zoom, including an on/off
/// pair of inputs that arrives before either can paint.
fn set_stage_zoom(app: &mut LightcraftApp, zoom: bool) {
    if app.cull_view.zoom != zoom {
        retire_stage_display(app);
        app.cull_view.presentation.stage_display_request = None;
        app.cull_view.presentation.stage_display_receipt = None;
        app.cull_view.zoom = zoom;
    }
}

fn complete_stage_display(app: &mut LightcraftApp, ctx: &egui::Context, p: &mut Presentation) -> bool {
    let current_stage_owner = stage_display_owner(app);
    let requested = p.stage_display_request.take().filter(|owner| current_stage_owner.as_ref() == Some(owner));
    let receipt = p.stage_display_receipt.take();
    let had_receipt = receipt.is_some();
    let mut accepted = !had_receipt;
    if let Some(owner) = requested {
        app.cull_view.stage_display_active = true;
        app.session.stage_display_request(Some(owner.clone()));
        if let Some((painted, serial)) = receipt
            && painted == owner
        {
            accepted = app.session.stage_display_presented(&owner, serial);
        }
        if !had_receipt && (app.session.stage_display_waiting() || app.session.stage_display_picture(&owner).is_some()) {
            ctx.request_repaint_after(std::time::Duration::from_millis(40));
        }
    } else {
        retire_stage_display(app);
    }
    // A rejected Stage body may never borrow a different body's decision
    // acknowledgment or leave an armed gesture for a later paint.
    if !accepted {
        // Recover after a rejected real Stage receipt even if its request
        // is no longer current. Ordinary idle frames have no receipt.
        ctx.request_repaint_after(std::time::Duration::from_millis(40));
        p.keep_authority = None;
        app.cull_view.displayed_ready = false;
        app.cull_view.displayed_keep = None;
        app.cull_view.armed = None;
        app.cull_view.armed_keep = None;
    }
    accepted
}

pub(crate) fn apply_presentation(app: &mut LightcraftApp, ctx: &egui::Context, mut p: Presentation, hidden: bool) {
    recovery::complete(app, ctx, p.recovery.take(), hidden);
    complete_saved_new(app, ctx, p.saved_new.take(), hidden);
    if app.cull_view.mode == Mode::AB {
        ab::revoke_for_input(app, ctx);
    }
    let Some(context) = p.context else {
        retire_stage_display(app);
        app.cull_view.displayed_keep = None;
        app.cull_view.armed = None;
        if app.cull_view.mode == Mode::AB && (hidden || ab::covered(app) || app.ui.view != ViewMode::Cull) {
            ab::retire(app);
        }
        return;
    };
    if p.workstation_revision != app.ui.workstation_revision {
        retire_stage_display(app);
        app.cull_view.displayed_keep = None;
        app.cull_view.armed = None;
        return; // a prior Review/Archive route cannot provide current readiness
    }
    let valid = app.ui.view == ViewMode::Cull
        && !hidden
        && app.session.library_generation() == context.generation
        && app.session.cull_run.as_ref().is_some_and(|r| r.serial == context.run)
        && app.ui.dialog.is_none()
        && !source_mismatch(app);
    if !valid {
        retire_stage_display(app);
        app.cull_view.displayed_keep = None;
        app.cull_view.armed = None;
        app.cull_view.displayed_ready = false;
        if app.cull_view.mode == Mode::AB {
            ab::retire(app);
        }
        return;
    }
    if p.ab_revision != (app.cull_view.mode == Mode::AB).then(|| ab::revision(app)) {
        retire_stage_display(app);
        return; // even a singleton needs its own completed current body
    }
    if p.ab.as_ref().is_some_and(|proof| !ab::matches_presentation(app, ctx, proof)) {
        retire_stage_display(app);
        if app.cull_view.mode == Mode::AB {
            ab::retire(app);
            ctx.request_repaint();
        }
        return; // a retired exact pair cannot authorize any decision
    }
    if p.board_window.is_some() && p.board_window != board::ticket(app) {
        retire_stage_display(app);
        return; // no observations from a retired viewport or mode
    }
    let stage_body_accepted = complete_stage_display(app, ctx, &mut p);
    for (id, stamp) in p.shown {
        if app.session.cull_seen_stamp(id).is_none() {
            let _ =
                app.run("cull.presented", json!({"run":context.run,"libraryGeneration":context.generation,"photo":id.0,"stamp":stamp.to_string()}));
        }
    }
    if let Some(ticket) = p.board_window
        && board::completed(app, ticket, p.board_rows)
    {
        ctx.request_repaint();
    }
    let paired_paint = p.ab.is_some();
    if app.cull_view.mode == Mode::AB {
        ab::completed(app, ctx, p.ab);
    }
    if let Some((staged, ready)) = p.stage {
        let current = target(app);
        let ready = ready
            && stage_body_accepted
            && current == Some(staged)
            && app.session.cull_seen_decision(PhotoId(staged.photo))
            && (!paired_paint || ab::ready(app));
        app.cull_view.displayed = (current == Some(staged)).then_some(staged);
        app.cull_view.displayed_ready = ready;
        let authority = keep_authority(app);
        app.cull_view.displayed_keep = p.keep_authority.filter(|a| Some(a) == authority.as_ref() && current == Some(staged));
        if let Some(current) = current {
            if let Some(frozen) = app.cull_view.take_armed_keep(current, ready) {
                let mut params = current.params();
                if app.cull_view.mode == Mode::AB && ab::active_expected_plan(app).as_ref() != Some(&frozen.plan) {
                    return;
                }
                params["expectedPlan"] = frozen.plan;
                command(app, "cull.commit", params);
                ctx.request_repaint();
            }
        } else {
            app.cull_view.armed = None;
        }
    }
}
/// Changes in the actual target, scope or contact strip geometry deserve
/// a new anchor. An ordinary wheel pass with the same context does not.
#[derive(Clone, Copy, PartialEq, Eq)]
struct SiblingAnchor {
    photo: u64,
    scope: Scope,
    shown: usize,
    fit_width: u32,
    cell_width: u32,
}

/// A generic Review entry cannot reinterpret a frozen explicit selection as
/// the whole current source. This ticket owns only the two visible choices,
/// not a photo decision or persisted scope.
struct SavedSelectionChoice {
    target: Target,
    scope: crate::contact_sheet::Scope,
    catalog_revision: u64,
    nonce: u64,
    revoked: bool,
    viewport: Option<ChoiceViewport>,
    painted: Option<[u32; 3]>,
    displayed_new: Option<SavedNewProof>,
    pressed_new: Option<SavedNewProof>,
}

#[derive(Clone, PartialEq)]
struct SavedNewProof {
    nonce: u64,
    host: ChoiceViewport,
    painted: [u32; 3],
    id: egui::Id,
    hit: egui::Rect,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ChoiceViewport {
    inner: Option<[u32; 2]>,
    outer: Option<[u32; 2]>,
    native_scale: Option<u32>,
    focused: bool,
}

fn choice_viewport(ctx: &egui::Context) -> Option<ChoiceViewport> {
    ctx.input(|i| {
        if i.raw.viewport_id != egui::ViewportId::ROOT || i.viewport().visible() == Some(false) {
            return None;
        }
        Some(ChoiceViewport {
            inner: i.viewport().inner_rect.map(|r| [r.width().to_bits(), r.height().to_bits()]),
            outer: i.viewport().outer_rect.map(|r| [r.width().to_bits(), r.height().to_bits()]),
            native_scale: i.viewport().native_pixels_per_point.map(f32::to_bits),
            focused: i.raw.focused,
        })
    })
}

fn reconcile_choice_viewport(app: &mut LightcraftApp, ctx: &egui::Context, establish: bool) {
    if !pending_saved_choice(app) {
        return;
    }
    let current = choice_viewport(ctx);
    let Some(choice) = &mut app.cull_view.saved_selection_choice else { return };
    if choice.viewport.is_some() && choice.viewport != current {
        choice.revoked = true;
    }
    if establish {
        let size = ctx.content_rect().size();
        let painted = [size.x.to_bits(), size.y.to_bits(), ctx.pixels_per_point().to_bits()];
        if choice.painted.is_some_and(|previous| previous != painted) {
            choice.revoked = true;
        }
        if !choice.revoked && choice.viewport.is_none() {
            choice.viewport = current;
            choice.painted = Some(painted);
        }
    }
}

fn selection_source(source: &str) -> bool {
    serde_json::from_str::<Value>(source).ok().is_some_and(|v| v.get("source").is_none() && v.get("selection").is_some())
}

fn valid_selection_source(source: &str) -> bool {
    let Ok(v) = serde_json::from_str::<Value>(source) else { return false };
    let Some(object) = v.as_object() else { return false };
    let Some(ids) = v.get("selection").and_then(Value::as_array) else { return false };
    !ids.is_empty()
        && object.keys().all(|key| matches!(key.as_str(), "selection" | "pairMode"))
        && v.get("pairMode").is_none_or(|pair| pair == true)
        && ids.iter().all(|id| id.as_u64().is_some_and(|id| id != 0))
        && ids.windows(2).all(|pair| pair[0].as_u64() < pair[1].as_u64())
}

// The retained run can be unfinished while its current display scope is
// empty. Preserve its identity even when there is no staged frame.
fn saved_choice_target(app: &LightcraftApp) -> Option<Target> {
    let run = app.session.cull_run.as_ref()?;
    Some(Target { generation: app.session.library_generation(), run: run.serial, photo: run.staged().unwrap_or(0) })
}

fn next_saved_choice_nonce() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

fn new_saved_selection_choice(app: &LightcraftApp) -> Option<SavedSelectionChoice> {
    Some(SavedSelectionChoice {
        target: saved_choice_target(app)?,
        scope: crate::contact_sheet::Scope::new(&app.session),
        catalog_revision: app.session.catalog.revision,
        nonce: next_saved_choice_nonce(),
        revoked: false,
        viewport: None,
        painted: None,
        displayed_new: None,
        pressed_new: None,
    })
}

fn pending_saved_choice(app: &LightcraftApp) -> bool {
    app.ui.view == ViewMode::Cull && app.cull_view.saved_selection_choice.is_some()
}

fn saved_choice_current(app: &LightcraftApp) -> bool {
    pending_saved_choice(app)
        && !ab::covered(app)
        && !app.session.view_updating()
        && app.cull_view.saved_selection_choice.as_ref().is_some_and(|choice| {
            !choice.revoked
                && saved_choice_target(app) == Some(choice.target)
                && choice.scope.matches(&app.session)
                && choice.catalog_revision == app.session.catalog.revision
        })
}

fn revoke_saved_choice(app: &mut LightcraftApp) {
    if let Some(choice) = &mut app.cull_view.saved_selection_choice {
        choice.revoked = true;
        choice.displayed_new = None;
        choice.pressed_new = None;
    }
}

fn reconcile_saved_choice(app: &mut LightcraftApp) {
    if pending_saved_choice(app) && !saved_choice_current(app) {
        revoke_saved_choice(app);
    }
}

fn saved_choice_can_resume(app: &LightcraftApp) -> bool {
    saved_choice_current(app)
        && app.session.cull_run.as_ref().is_some_and(|run| {
            run.run().observed_only()
                && valid_selection_source(run.source_key())
                && run.pair_scope_matches(&app.session.catalog)
                && run.staged().is_some_and(|id| app.session.catalog.photo(PhotoId(id)).is_some())
        })
}

fn resume_saved_selection(app: &mut LightcraftApp) {
    if !saved_choice_can_resume(app) {
        revoke_saved_choice(app);
        return;
    }
    // No cull.start: keep exactly the catalog-owned serial, target, frozen
    // partition, and marks. A new actual Stage paint must earn readiness.
    clear_route_input(app);
    app.cull_view.saved_selection_choice = None;
    app.cull_view.mode = Mode::Stage;
    app.cull_view.set_unowned_message(None);
}

/// Only this action-local refusal is bound to a presented Review place.
/// Other messages retain their existing lifetime and replacement policy.
#[derive(Clone, Debug, PartialEq, Eq)]
struct OriginalChoiceNoticeOwner {
    target: Target,
    mode: Mode,
    workstation: u64,
    navigation: lightcraft_cull::run::NavigationWitness,
}

/// View-only state, not part of a library or undo history.
pub(crate) struct State {
    pub(crate) mode: Mode,
    pub(crate) armed: Option<Target>,
    displayed: Option<Target>,
    displayed_ready: bool,
    displayed_keep: Option<KeepAuthority>,
    armed_keep: Option<KeepAuthority>,
    presentation: Presentation,
    stage_route: std::sync::Arc<()>,
    stage_display_active: bool,
    generation: u64,
    serial: u64,
    resumed: bool,
    saved_selection_choice: Option<SavedSelectionChoice>,
    reads: bool,
    reads_explicit: bool,
    reads_quiet: bool,
    background_faces: bool,
    hints: bool,
    details: bool,
    zoom: bool,
    center: egui::Pos2,
    face: usize,
    champion: Option<u64>,
    ab: ab::State,
    verdict: Option<Verdict>,
    textures: pictures::Cache,
    message: Option<String>,
    original_choice_notice_owner: Option<OriginalChoiceNoticeOwner>,
    board: Value,
    board_cursor: (usize, usize),
    board_viewport: board::Viewport,
    backlog: Value,
    calendar: calendar::Calendar,
    busy: bool,
    rail_photo: Option<u64>,
    sibling_anchor: Option<SiblingAnchor>,
    // One bounded, view-only rejection of a fold that could not actually
    // paint. Owned by this sitting and its pre-dock viewport geometry.
    compact_companion_rejected: Option<CompactCompanionContext>,
    recovery: recovery::State,
}
impl Default for State {
    fn default() -> Self {
        Self {
            mode: Mode::Start,
            armed: None,
            displayed: None,
            displayed_ready: false,
            displayed_keep: None,
            armed_keep: None,
            presentation: Presentation::default(),
            stage_route: std::sync::Arc::new(()),
            stage_display_active: false,
            generation: 0,
            serial: 0,
            resumed: false,
            saved_selection_choice: None,
            reads: true,
            reads_explicit: false,
            reads_quiet: false,
            background_faces: false,
            hints: false,
            details: false,
            zoom: false,
            center: egui::pos2(0.5, 0.5),
            face: 0,
            champion: None,
            ab: ab::State::default(),
            verdict: None,
            textures: Default::default(),
            message: None,
            original_choice_notice_owner: None,
            board: Value::Null,
            board_cursor: (0, 0),
            board_viewport: board::Viewport::default(),
            backlog: Value::Null,
            calendar: calendar::Calendar::default(),
            busy: false,
            rail_photo: None,
            sibling_anchor: None,
            compact_companion_rejected: None,
            recovery: Default::default(),
        }
    }
}
impl State {
    fn set_unowned_message(&mut self, message: Option<String>) {
        self.original_choice_notice_owner = None;
        self.message = message;
    }

    fn retire_original_choice_notice(&mut self) {
        if self.original_choice_notice_owner.take().is_some() {
            self.message = None;
        }
    }

    fn take_armed_keep(&mut self, target: Target, ready: bool) -> Option<KeepAuthority> {
        if self.armed_keep.is_none() || self.armed_keep != self.displayed_keep {
            self.armed = None;
            self.armed_keep = None;
            return None;
        }
        self.take_armed(target, ready).then(|| self.armed_keep.take()).flatten()
    }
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
    captured: Option<String>,
    bracket: bool,
    why: Why,
    keep_scope: Option<KeepScope>,
    implicit_protection: bool,
    board_summary_only: bool,
    save_problem: Option<String>,
    stack_updates_ready: bool,
}
// The same exposure-level plan the engine would apply, after its physical
// companion safety filters. It is not a count of files or visible thumbnails.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct KeepScope {
    rejects: usize,
    bracket_siblings: usize,
    was_rejected: bool,
    also_kept: usize,
    left_out: usize,
    exposure_variation: bool,
    exposure_protection_uncertain: bool,
    clock_protection: Option<lightcraft_cull::run::ClockProtection>,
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
    // The Board header doesn't need the old staged stack's frame list or
    // rejection plan. A giant stage anchor must not defeat the Board's
    // bounded materialization just by remaining the current run place.
    let board_summary_only = app.cull_view.mode == Mode::Board
        && all.len().saturating_add(run.stops().left_out_count(stop as usize)) > lightcraft_cull::board::MAX_WINDOW_STACK_FRAMES;
    let implicit_protection = !board_summary_only && cull.implicit_protection(&app.session.catalog, stop as usize);
    let best = run.best(stop).filter(|_| !implicit_protection);
    let frames = all
        .iter()
        .take(if board_summary_only { 0 } else { all.len() })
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
    // Not consumed by the Board header; Stage recomputes this exact count.
    let hidden = if board_summary_only { 0 } else { all.len().saturating_sub(frames.len()) + run.stops().left_out_count(stop as usize) };
    let why = run.stops().why(stop as usize);
    let keep_scope = if board_summary_only {
        None
    } else {
        cull.plan(&app.session.catalog).map(|plan| KeepScope {
            rejects: plan.reject.len(),
            bracket_siblings: plan.exposures.len(),
            was_rejected: plan.was_rejected,
            also_kept: plan.also_kept.len(),
            left_out: plan.left_out.len(),
            exposure_variation: plan.exposure_variation,
            exposure_protection_uncertain: plan.exposure_protection_uncertain,
            clock_protection: plan.clock_protection,
        })
    };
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
        captured: all.first().and_then(|id| app.session.catalog.photo(PhotoId(*id))).and_then(|p| p.captured.clone()),
        bracket: why == Why::Bracket,
        why,
        keep_scope,
        implicit_protection,
        board_summary_only,
        save_problem: cull.save_problem(),
        stack_updates_ready: cull.stack_updates_ready(),
    })
}
pub(crate) fn target(app: &LightcraftApp) -> Option<Target> {
    let cull = app.session.cull_run.as_ref()?;
    Some(Target { generation: app.session.library_generation(), run: cull.serial, photo: cull.staged()? })
}

pub(crate) fn enter(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
    enter_with_policy(app, p, false)
}

/// The persistent Review task is a resume affordance, unlike an explicit
/// named/ID-based Cull command. A different source requires a new, explicit
/// sitting; retain the old cursor and present the existing restart card.
pub(crate) fn enter_source_lens(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
    enter_with_policy(app, p, true)
}

fn enter_with_policy(app: &mut LightcraftApp, p: &Value, source_lens: bool) -> Result<Value, String> {
    // Starting from an existing open source may resume its place. A restart is
    // explicit, not implied by merely returning to the lens.
    let from_grid = app.ui.view.is_grid();
    let place = crate::contact_sheet::entry(app);
    let old = app.session.cull_run.as_ref().map(|r| r.serial);
    let mut params = if p.is_object() { p.clone() } else { json!({}) };
    params["observedOnly"] = json!(true);
    // Returning to Cull must show its explicit restart offer for a stale
    // legacy grouping, rather than silently replacing the run or bouncing to Grid.
    let saved_selection = source_lens
        && params["restart"] != true
        && app.session.cull_run.as_ref().is_some_and(|run| selection_source(run.source_key()) && run.run().counts().to_go() > 0);
    let stale = params["restart"] != true
        && (app.session.cull_run.as_ref().is_some_and(|run| !run.pair_scope_matches(&app.session.catalog)) || (source_lens && source_mismatch(app)));
    let response = if stale || saved_selection { app.run("cull.state", json!({}))? } else { app.run("cull.start", params)? };
    let saved_selection_choice = if saved_selection { new_saved_selection_choice(app) } else { None };
    let serial = saved_selection_choice.as_ref().map_or_else(|| response["run"].as_u64().unwrap_or_default(), |choice| choice.target.run);
    let hints = app.ui.settings.cull_key_hints;
    let recovery = app.cull_view.recovery.retired();
    app.cull_view = State {
        serial,
        generation: app.session.library_generation(),
        resumed: old == Some(serial),
        saved_selection_choice,
        hints,
        recovery,
        ..Default::default()
    };
    app.ui.view = ViewMode::Cull;
    app.ui.fullscreen = false;
    app.ui.tool.clear();
    if from_grid {
        crate::contact_sheet::entered(app, place);
    }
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
            app.cull_view.set_unowned_message(None);
            if target(app) != before || id == "cull.refreshStacks" {
                app.cull_view.displayed_ready = false;
                app.cull_view.displayed = None;
            }
            if r["moved"] == "finished" {
                retire_stage_display(app);
                app.cull_view.mode = Mode::End;
            }
            if r["moved"] == "edge" {
                app.cull_view.set_unowned_message(Some(tr("No more photos this way").into()));
            }
            if id == "cull.commit" || id == "cull.keep" {
                let rejected = r["rejected"].as_array().map_or(0, Vec::len);
                let also = r["alsoKept"].as_array().map_or(0, Vec::len);
                let exposures = r["exposures"].as_array().map_or(0, Vec::len);
                let out = r["leftOut"].as_array().map_or(0, Vec::len);
                app.cull_view.set_unowned_message(Some(format!(
                    "{} {} · {} {} · {} {} · {} {}",
                    tr("Kept"),
                    1 + exposures,
                    tr("Rejected"),
                    rejected,
                    tr("Already picked"),
                    also,
                    tr("Left alone"),
                    out
                )));
            }
            Some(r)
        }
        Err(e) => {
            app.cull_view.set_unowned_message(Some(e));
            None
        }
    }
}
/// A change to the source/filter is not a change to a frozen run. Refuse
/// decisions until the person explicitly starts a run from the new source.
pub(crate) fn source_mismatch(app: &LightcraftApp) -> bool {
    // A pending choice owns no Stage/Board/recovery decision authority.
    if pending_saved_choice(app) {
        return true;
    }
    let Some(run) = app.session.cull_run.as_ref() else {
        return false;
    };
    let s = &app.session;
    if !run.pair_scope_matches(&s.catalog) {
        return true;
    }
    let Ok(source) = serde_json::from_str::<Value>(run.source_key()) else {
        return true;
    };
    if source.get("source").is_none() {
        return false;
    }
    let mut current = json!({"source":s.source,"folder":s.library_folder,"filter":s.filter,"browse":s.browse,"narrow":s.narrow()});
    if s.catalog.settings().pairs {
        current["pairMode"] = json!(true);
    }
    source != current
}
fn requires_original_choice(app: &LightcraftApp, key: u64) -> bool {
    app.session.cull_run.as_ref().is_some_and(|run| run.requires_original_choice(&app.session.catalog, key))
}
fn original_choice_notice_context(app: &LightcraftApp) -> Option<OriginalChoiceNoticeOwner> {
    if app.ui.view != ViewMode::Cull || source_mismatch(app) {
        return None;
    }
    Some(OriginalChoiceNoticeOwner {
        target: target(app)?,
        mode: app.cull_view.mode,
        workstation: app.ui.workstation_revision,
        navigation: app.session.cull_run.as_ref()?.run().navigation_witness()?,
    })
}

fn reconcile_original_choice_notice(app: &mut LightcraftApp) {
    if let Some(owner) = app.cull_view.original_choice_notice_owner.as_ref()
        && (original_choice_notice_context(app).as_ref() != Some(owner) || !requires_original_choice(app, owner.target.photo))
    {
        app.cull_view.retire_original_choice_notice();
    }
}

/// In the AB body there is no Stage dock message. One existing toast
/// explains a blocked gesture there; Stage retains its inline message.
fn original_choice_refusal(app: &mut LightcraftApp) {
    app.cull_view.armed = None;
    app.cull_view.armed_keep = None;
    let message = tr("Different original decisions. Open Exposure files or turn linked actions off to mark a file separately.");
    if app.cull_view.mode == Mode::AB {
        app.toast_error_now(message);
    } else if let Some(owner) = original_choice_notice_context(app) {
        app.cull_view.set_unowned_message(Some(message.into()));
        app.cull_view.original_choice_notice_owner = Some(owner);
    } else {
        // An exhausted or unavailable live witness cannot own an inline
        // refusal. Preserve its immediate explanation without leaving
        // unowned stage-local text behind.
        app.cull_view.retire_original_choice_notice();
        app.toast_error_now(message);
    }
}
pub(crate) fn action(app: &mut LightcraftApp, id: &str, mut p: Value) {
    if source_mismatch(app) {
        app.cull_view.armed = None;
        app.cull_view.displayed_ready = false;
        app.cull_view.set_unowned_message(Some(tr("Source or filters changed. Start culling this source first.").into()));
        return;
    }
    if matches!(id, "cull.commit" | "cull.pick" | "cull.reject" | "cull.clear" | "cull.rate" | "cull.label")
        && target(app).is_some_and(|t| requires_original_choice(app, t.photo))
    {
        original_choice_refusal(app);
        return;
    }
    if matches!(id, "cull.commit" | "cull.pick" | "cull.reject" | "cull.clear" | "cull.rate" | "cull.label") && !ab::ready_or_single(app) {
        app.cull_view.armed = None;
        app.cull_view.set_unowned_message(Some(tr("Wait for both comparison pictures").into()));
        return;
    }
    let keep = if id == "cull.commit" {
        let Some(a) = keep_authority(app).filter(|a| Some(a) == app.cull_view.displayed_keep.as_ref()) else {
            app.cull_view.armed = None;
            app.cull_view.set_unowned_message(Some(tr("Review decision scope changed; press Keep again").into()));
            return;
        };
        if app.cull_view.mode == Mode::AB && ab::active_expected_plan(app).as_ref() != Some(&a.plan) {
            app.cull_view.armed = None;
            app.cull_view.set_unowned_message(Some(tr("The exact comparison group scope is unavailable").into()));
            return;
        }
        p["expectedPlan"] = a.plan.clone();
        Some(a)
    } else {
        None
    };
    if let Some(t) = target(app)
        && matches!(id, "cull.commit" | "cull.pick" | "cull.reject" | "cull.clear" | "cull.rate" | "cull.label")
    {
        p["photo"] = json!(t.photo);
        p["requireDecisionQuality"] = json!(true);
        if !app.cull_view.displayed_ready || app.cull_view.displayed != Some(t) || !app.session.cull_seen_decision(PhotoId(t.photo)) {
            if id == "cull.commit" {
                app.cull_view.armed = Some(t);
                app.cull_view.armed_keep = keep;
                app.cull_view.set_unowned_message(Some(tr("Waiting for the picture before keeping it").into()));
            } else {
                app.cull_view.armed = None;
                app.cull_view.set_unowned_message(Some(tr("Wait for the picture before deciding").into()));
            }
            return;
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
        || !ab::ready_or_single(app)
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
    if pending_saved_choice(app) {
        return; // only a native choice button may resolve this route
    }
    if source_mismatch(app) {
        let _ = enter(app, &json!({"sourceOnly":true,"restart":true}));
        return;
    }
    match app.cull_view.mode {
        Mode::Start => {
            app.cull_view.recovery.retire();
            app.cull_view.mode = Mode::Stage;
            app.cull_view.set_unowned_message(None);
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
/// Revoke exact A/B proof at the common command boundary, including calls
/// that bypass the review button helpers and return to the same pair before
/// another paint. Read queries and renderer acknowledgments are not gestures.
pub(crate) fn ab_before_command(app: &mut LightcraftApp, id: &str) -> bool {
    recovery::before_command(app, id);
    // Explicit engine mutations keep their existing behavior; invalidate
    // this UI choice even when a mutation returns to the same staged ID.
    if id.starts_with("cull.") && !matches!(id, "cull.state" | "cull.summary" | "cull.undoLastInfo" | "cull.taste" | "cull.presented" | "cull.survey")
    {
        revoke_saved_choice(app);
    }
    reconcile_saved_choice(app);
    let covered = ab::covered(app);
    if covered {
        retire_stage_display(app);
    }
    if app.cull_view.mode == Mode::AB
        && (covered
            || (id.starts_with("cull.") && !matches!(id, "cull.state" | "cull.presented" | "cull.survey"))
            || matches!(id, "edit.undo" | "edit.redo"))
    {
        ab::retire(app);
    }
    covered
}
pub(crate) fn ab_after_command(app: &mut LightcraftApp, covered_before: bool) {
    // Also runs for the direct Control/engine.execute navigation path.
    // Check after each command so a leave-and-return before paint cannot
    // revive the old refusal. Reads and same-target go remain harmless.
    reconcile_original_choice_notice(app);
    reconcile_saved_choice(app);
    if covered_before || ab::covered(app) || app.ui.view != ViewMode::Cull || app.cull_view.mode != Mode::Stage || source_mismatch(app) {
        retire_stage_display(app);
    }
    if app.cull_view.mode == Mode::AB && (covered_before || ab::covered(app) || source_mismatch(app)) {
        // Even if a direct Control cancel closes the modal before another
        // paint, the command that opened it already retired the proof.
        ab::retire(app);
    }
}

/// Hidden/logic-only root viewport metadata can retire a cold recovery
/// without a new body or inspection of the previous UI input.
pub(crate) fn recovery_logic_boundary(app: &mut LightcraftApp, ctx: &egui::Context) {
    reconcile_choice_viewport(app, ctx, false);
    recovery::logic_boundary(app, ctx);
    if ctx.input(|i| i.viewport().visible() == Some(false)) || ab::covered(app) || app.ui.view != ViewMode::Cull || app.cull_view.mode != Mode::Stage
    {
        retire_stage_display(app);
    }
}

/// An explicit host resize/scale or direct dialog dismissal is not
/// routed through run_typed. Revoke input authority before returning to
/// a script which may submit another command ahead of the next paint.
pub(crate) fn ab_host_boundary(app: &mut LightcraftApp) {
    retire_stage_display(app);
    revoke_saved_choice(app);
    app.cull_view.recovery.retire();
    if app.cull_view.mode == Mode::AB {
        ab::retire(app);
    }
}

/// Only transient UI input/ready proof is invalidated. The frozen run,
/// scope, observed decisions and current cursor stay in the engine.
pub(crate) fn clear_route_input(app: &mut LightcraftApp) {
    retire_stage_display(app);
    app.cull_view.retire_original_choice_notice();
    revoke_saved_choice(app);
    app.cull_view.recovery.retire();
    app.cull_view.ab.invalidate();
    app.cull_view.armed = None;
    app.cull_view.displayed = None;
    app.cull_view.displayed_ready = false;
    app.cull_view.presentation = Presentation::default();
    app.cull_view.board_viewport.invalidate();
    // Also fence a presentation already captured by the host but not yet
    // applied, including Archive opened and closed before another frame.
    app.ui.workstation_revision = app.ui.workstation_revision.wrapping_add(1);
}

pub(crate) fn back(app: &mut LightcraftApp) {
    app.cull_view.recovery.retire();
    if app.cull_view.mode == Mode::AB {
        ab::retire(app);
    }
    app.cull_view.armed = None;
    if matches!(app.cull_view.mode, Mode::Stage | Mode::Start | Mode::End | Mode::Backlog) {
        crate::contact_sheet::queue_return(app);
        clear_route_input(app);
        app.ui.view = app.ui.grid();
        app.cull_view.textures.clear();
    } else {
        app.cull_view.board_viewport.invalidate();
        app.cull_view.mode = Mode::Stage;
        reconcile_original_choice_notice(app);
    }
}
pub(crate) fn mode(app: &mut LightcraftApp, mode: Mode) {
    if pending_saved_choice(app) {
        return;
    }
    retire_stage_display(app);
    app.cull_view.recovery.retire();
    if app.cull_view.mode == Mode::AB || mode == Mode::AB {
        ab::retire(app);
    }
    app.cull_view.board_viewport.invalidate();
    app.cull_view.armed = None;
    app.cull_view.mode = if app.cull_view.mode == mode { Mode::Stage } else { mode };
    reconcile_original_choice_notice(app);
    app.cull_view.displayed_ready = false;
    app.cull_view.displayed = None;
    if app.cull_view.mode == Mode::Board {
        board::open(app);
    }
    if app.cull_view.mode == Mode::Backlog {
        board::backlog(app);
    }
    if app.cull_view.mode == Mode::AB {
        app.cull_view.champion = target(app).map(|t| t.photo);
        app.cull_view.ab.reads = false;
    }
}
pub(crate) fn busy(app: &LightcraftApp) -> bool {
    app.ui.view == ViewMode::Cull && (app.cull_view.busy || app.cull_view.textures.waiting)
}

/// A bounded strip centered at the current stop, independent of total library size.
fn strip_window(current: usize, len: usize, width: f32) -> std::ops::Range<usize> {
    let slots = (((width - 100.0).max(0.0) / 124.0).floor() as usize).clamp(1, 24).min(len);
    let from = current.saturating_sub(slots / 2).min(len.saturating_sub(slots));
    from..from + slots
}

pub fn show(app: &mut LightcraftApp, ui: &mut Ui) {
    reconcile_original_choice_notice(app);
    if pending_saved_choice(app) {
        saved_selection_card(app, ui);
        return;
    }
    if app.session.cull_run.is_none() {
        ui.vertical_centered(|ui| {
            ui.heading(tr("Cull this source"));
            if button(ui, "Start culling", "Make a run from the selected source")
                && let Err(e) = enter(app, &json!({"sourceOnly":true}))
            {
                app.cull_view.set_unowned_message(Some(e));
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
        let recovery = app.cull_view.recovery.retired();
        app.cull_view = State { serial: initial.target.run, generation: initial.target.generation, hints, recovery, ..Default::default() };
    }
    if source_mismatch(app) {
        app.cull_view.armed = None;
        app.cull_view.displayed_ready = false;
        ui.vertical_centered(|ui| {
            ui.add_space(40.0);
            let pairing_changed = app.session.cull_run.as_ref().is_some_and(|run| !run.pair_scope_matches(&app.session.catalog));
            ui.heading(tr(if pairing_changed { "Exposure grouping changed" } else { "Source or filters changed" }));
            ui.label(tr("Start a run from the new source. Your previous decisions are kept."));
            if button(ui, "Cull this source", "Start a new run (Return)") {
                let _ = enter(app, &json!({"sourceOnly":true,"restart":true}));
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
    // Keyboard/control input may have moved the staged photo since the last
    // background poll. Synchronize the request before the survey pump can
    // hand a prepared Review tensor to the aesthetic worker.
    #[cfg(not(target_arch = "wasm32"))]
    crate::panels::aesthetics::update_request(app, ui.ctx());
    let (busy, verdict) = app.session.cull_survey_tick(&visible, false, 3);
    app.cull_view.busy = busy;
    app.cull_view.verdict = verdict;
    if busy || app.cull_view.armed.is_some() {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(40));
    }
    let Some(s) = snapshot(app) else { return };
    app.cull_view.presentation = Presentation {
        context: Some(s.target),
        workstation_revision: app.ui.workstation_revision,
        ab_revision: (app.cull_view.mode == Mode::AB).then(|| ab::revision(app)),
        keep_authority: keep_authority(app),
        ..Default::default()
    };
    if let Some(pair) = ab::pair(app, &s) {
        let matte = crate::theme::ShellPalette::current(ui.ctx()).background;
        if app.cull_view.ab.reads && ui.available_width() >= 900.0 {
            let frame = egui::Frame::NONE.fill(Tokens::get(ui.ctx()).chrome).inner_margin(egui::Margin::same(8));
            egui::Panel::right("ab-reads").exact_size(230.0).frame(frame).show(ui, |ui| reads::show(app, ui, &s));
        }
        egui::CentralPanel::default().frame(egui::Frame::NONE.fill(matte)).show(ui, |ui| ab::show(app, ui, &s, pair));
        app.cull_view.textures.finish();
        app.renderer.evict_thumbs(&Default::default());
        return;
    }
    let compact_fit_owner = CompactFitOwner::capture(app, &s);
    let picture = if s.target.photo != 0 && matches!(app.cull_view.mode, Mode::Stage | Mode::Grid | Mode::Compare | Mode::AB) {
        pictures::warm_stage_texture(app, ui.ctx(), PhotoId(s.target.photo))
    } else {
        None
    };
    let t = Tokens::get(ui.ctx());
    let frame = egui::Frame::NONE.fill(t.chrome).inner_margin(egui::Margin::same(8));
    let wide_layout = wide_worktable(ui, grouped_stage(app, &s));
    // Keep reference photo y101 under either 56pt legacy or 60pt editorial
    // title chrome; warning rows remain additional real reservations.
    let shell_top = ui.available_rect_before_wrap().top();
    let header_height = if wide_layout { (98.0 - shell_top).clamp(38.0, 42.0) } else { 46.0 };
    let header_height = header_height + if s.save_problem.is_some() { 22.0 } else { 0.0 };
    let header_frame = if wide_layout {
        egui::Frame::NONE.fill(crate::theme::ShellPalette::current(ui.ctx()).background).inner_margin(egui::Margin {
            left: 0,
            right: 0,
            top: (64.0 - shell_top).clamp(4.0, 8.0) as i8,
            bottom: 4,
        })
    } else {
        frame
    };
    egui::Panel::top("cull-header")
        .exact_size(header_height)
        .show_separator_line(!wide_layout)
        .frame(header_frame)
        .show(ui, |ui| header(app, ui, &s, wide_layout));
    if s.board_summary_only && app.cull_view.mode != Mode::Board {
        // Never show Stage using a header-only snapshot after a route
        // change. The next pass computes the full explicit Stage snapshot.
        app.cull_view.textures.finish();
        app.renderer.evict_thumbs(&Default::default());
        ui.ctx().request_repaint();
        return;
    }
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
        let grouped = grouped_stage(app, &s);
        // The grouped worktable and multi-photo contact comparison both
        // default to photographs, not a permanent evidence inspector.
        // Preserve deliberate disclosure choices across the sitting; single
        // exposures and the other review modes keep their existing default.
        let quiet_reads = grouped || multi_compare_reads(app, &s);
        if quiet_reads != app.cull_view.reads_quiet {
            if !app.cull_view.reads_explicit {
                app.cull_view.reads = !quiet_reads;
            }
            app.cull_view.reads_quiet = quiet_reads;
        }
        let wide = wide_layout && grouped;
        // Both the dock and stage use this one decision, computed from the
        // pinned real preview and the exact panel reservation, not a prior
        // frame imageRect or catalog dimensions.
        // Freeze the compact notice's actual wrapped text and footprint
        // before allocating the dock or handling a decision control.
        let mut dock = stage_dock_layout(app, ui, &s, grouped, wide, frame);
        dock.prepared_decision_ready = picture.as_ref().is_some_and(pictures::Painted::decision_ready);
        let content = ui.available_rect_before_wrap();
        let stage = egui::Rect::from_min_max(content.min, content.max - vec2(0.0, dock.height));
        let side = wide && wide_side_room(stage, picture.as_ref(), app.cull_view.zoom);
        stage_bottom(app, ui, &s, wide, side, &dock, frame);
        // Keep both inspection rails while leaving the photograph dominant.
        // The original threshold kept the wide rails on 1025/1100px desktop
        // windows, reducing the actual canvas to roughly half the window.
        let compact = ui.available_width() < 1200.0;
        let rail_width = if compact { 140.0 } else { 184.0 };
        let read_width = if compact { 220.0 } else { 292.0 };
        // A single exposure needs no duplicate contact thumbnail. A real
        // group, even with only one shown frame, retains its scope and rail.
        if !grouped && !solitary_stage(app, &s) {
            egui::Panel::left("cull-rail").exact_size(rail_width).frame(frame).show(ui, |ui| rail(app, ui, &s));
        }
        if !grouped && app.cull_view.reads && ui.available_width() > read_width + 300.0 {
            egui::Panel::right("cull-reads").exact_size(read_width).frame(frame).show(ui, |ui| reads::show(app, ui, &s));
        }
        let matte = if wide { crate::theme::ShellPalette::current(ui.ctx()).background } else { t.canvas };
        egui::CentralPanel::default().frame(egui::Frame::NONE.fill(matte)).show(ui, |ui| {
            if grouped {
                grouped_worktable(app, ui, &s, wide, side, picture, compact_fit_owner.as_ref());
            } else {
                pictures::stage(app, ui, &s);
            }
        });
    }
    app.cull_view.textures.finish();
    app.renderer.evict_thumbs(&Default::default());
}

/// A compact notice is never squeezed between decision buttons. Its actual
/// galley is measured once and then painted in the reserved full-width row.
/// Hints remain a separate, explicitly requested line.
#[derive(Default)]
struct CompactDockNotice {
    message: Option<CompactNoticeRow>,
    hints: bool,
    extra_height: f32,
}

struct CompactNoticeRow {
    text: String,
    galley: std::sync::Arc<egui::Galley>,
    content_height: f32,
}

fn compact_dock_notice(app: &LightcraftApp, ui: &Ui, grouped: bool, frame: egui::Frame) -> CompactDockNotice {
    let hints = app.cull_view.hints;
    let t = Tokens::get(ui.ctx());
    let line = ui.text_style_height(&egui::TextStyle::Small).ceil();
    // Reserve the ordinary compact dock's frame and even a solid scrollbar,
    // so the same prewrapped galley fits if an unusually long error scrolls.
    let scroll = &ui.spacing().scroll;
    let scrollbar = scroll.allocated_width().max(scroll.bar_width + scroll.bar_inner_margin + scroll.bar_outer_margin);
    let width = (ui.available_width() - frame.total_margin().sum().x - scrollbar - 2.0).max(1.0);
    let max_height = (line * 4.0).min(ui.available_height() * 0.20).max(line);
    let message = app.cull_view.message.as_ref().map(|text| {
        let galley = egui::WidgetText::from(RichText::new(text).small().color(t.text_label)).into_galley(
            ui,
            Some(egui::TextWrapMode::Wrap),
            width,
            egui::TextStyle::Body,
        );
        let content_height = galley.size().y.ceil().min(max_height);
        CompactNoticeRow { text: text.clone(), galley, content_height }
    });
    // Match bottom()'s actual row gap; two points cover rounding/clip.
    // Notice height is not a fixed, sometimes unused 26pt row.
    let message_height = message.as_ref().map_or(0.0, |row| row.content_height + if grouped { 5.0 } else { 7.0 });
    let extra_height = message_height + if hints { 26.0 } else { 0.0 };
    CompactDockNotice { message, hints, extra_height }
}

fn paint_compact_notice(ui: &mut Ui, notice: &CompactNoticeRow) {
    let label = |ui: &mut Ui| {
        let response = ui.add(egui::Label::new(notice.galley.clone())).on_hover_text(&notice.text);
        crate::widgets::screen_reader_name(ui.ctx(), response.id, &notice.text);
    };
    if notice.galley.size().y > notice.content_height {
        egui::ScrollArea::vertical()
            .id_salt("compact-review-notice")
            .min_scrolled_height(0.0)
            .max_height(notice.content_height)
            .auto_shrink([false, true])
            .show(ui, label);
    } else {
        label(ui);
    }
}

struct StageDockLayout {
    height: f32,
    notice: CompactDockNotice,
    companion_fold: Option<CompactCompanionFold>,
    prepared_decision_ready: bool,
}

// Freeze the actual sibling geometry and one full status galley before
// budgeting the dock. Never make a second, optimistic width estimate
// after the stage has been allocated.
struct CompactCompanionFold {
    strip: SiblingStripLayout,
    mixed: bool,
    galley: std::sync::Arc<egui::Galley>,
    context: CompactCompanionContext,
}

// All geometry is sampled before reserving the dock. In particular neither
// its height nor the failed label slot belongs in this key: restoring the
// separate row would then invalidate the rejection on every second paint.
#[derive(Clone, Copy, PartialEq)]
struct CompactCompanionContext {
    viewport: egui::Rect,
    available: egui::Rect,
    clip: egui::Rect,
    pixels_per_point: f32,
    line_height: f32,
}

impl CompactCompanionContext {
    fn current(ui: &Ui) -> Self {
        Self {
            viewport: ui.ctx().content_rect(),
            available: ui.available_rect_before_wrap(),
            clip: ui.clip_rect(),
            pixels_per_point: ui.ctx().pixels_per_point(),
            line_height: ui.text_style_height(&egui::TextStyle::Small),
        }
    }

    fn same_root(self, ctx: &egui::Context) -> bool {
        self.viewport == ctx.content_rect() && self.pixels_per_point == ctx.pixels_per_point()
    }
}

fn compact_companion_fold(app: &LightcraftApp, ui: &Ui, s: &Snapshot, frame: egui::Frame, mixed: bool) -> Option<CompactCompanionFold> {
    // Panel::bottom owns the same available rect, with this frame's
    // margins subtracted from the actual inner UI. The two-point text
    // allowance in companion_slot covers rounding at fractional scale.
    let context = CompactCompanionContext::current(ui);
    if ui.ctx().viewport_id() != egui::ViewportId::ROOT
        || app.cull_view.compact_companion_rejected == Some(context)
        || context.available.intersect(context.clip).width() + 1.0 < ui.available_width()
    {
        return None;
    }
    let width = (ui.available_width() - frame.total_margin().sum().x).max(1.0);
    let strip = sibling_strip_layout(s, width, false);
    let galley = egui::WidgetText::from(companion_words(ui, mixed)).into_galley(ui, Some(egui::TextWrapMode::Extend), width, egui::TextStyle::Body);
    let row = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(width, strip.height));
    if galley.elided || galley.rows.len() != 1 || strip.companion_slot(row, galley.size()).is_none() {
        return None;
    }
    Some(CompactCompanionFold { strip, mixed, galley, context })
}

// A compact inferred group may lose its multiple-reject plan after a
// structural edit/Undo while retaining the same actual ready photograph.
// Project the existing current protection, never a new decision authority.
fn compact_protected_scope(app: &LightcraftApp, s: &Snapshot, ready: bool) -> bool {
    if !ready
        || app.ui.view != ViewMode::Cull
        || app.cull_view.mode != Mode::Stage
        || app.cull_view.presentation.context != Some(s.target)
        || app.cull_view.armed.is_some()
        || s.why != Why::Burst
        || s.bracket
        || !s.keep_scope.is_some_and(|p| {
            p.rejects == 0 && p.left_out > 0 && ((p.exposure_variation && p.exposure_protection_uncertain) || p.clock_protection.is_some())
        })
        || target(app) != Some(s.target)
        || requires_original_choice(app, s.target.photo)
        || !app.session.cull_seen_decision(PhotoId(s.target.photo))
    {
        return false;
    }
    // Header commands can have changed the frozen plan without changing the
    // selected file. Never paint the old snapshot's status on the new plan.
    let Some(painted) = app.cull_view.presentation.keep_authority.as_ref() else { return false };
    keep_authority(app).as_ref() == Some(painted)
        && app.session.cull_run.as_ref().is_some_and(|c| c.run().stops().why(c.run().place().stop as usize) == Why::Burst)
}

fn stage_dock_layout(app: &LightcraftApp, ui: &Ui, s: &Snapshot, grouped: bool, wide: bool, frame: egui::Frame) -> StageDockLayout {
    let notice = if wide { CompactDockNotice::default() } else { compact_dock_notice(app, ui, grouped, frame) };
    let base_dock = if grouped {
        if wide {
            190.0 + 26.0 * (usize::from(app.cull_view.hints) + usize::from(app.cull_view.message.is_some())) as f32
        } else {
            grouped_dock_height(ui.available_width()) + notice.extra_height
        }
    } else {
        132.0 + notice.extra_height
    };
    // Only a paired exposure adds a dock row. Budget its actual small-text
    // height and the inter-row gap rather than clipping the progress/actions.
    let companion = companion_decisions(app, PhotoId(s.target.photo));
    let companion_fold = if grouped && !wide { companion.and_then(|mixed| compact_companion_fold(app, ui, s, frame, mixed)) } else { None };
    // Matching files are disclosed in wide photo/source context rather than
    // wasting a dock row. Divergent marks remain a visible dock warning.
    let companion_row = if companion_fold.is_none() && (companion == Some(true) || (!wide && companion.is_some())) {
        ui.text_style_height(&egui::TextStyle::Small).ceil() + 10.0
    } else {
        0.0
    };
    // With one total stop, the compact navigator lives in the progress
    // row. No second thumbnail of the already staged exposure is needed.
    let stop_row = if !grouped && s.pos.stops == 1 { 49.0 } else { 0.0 };
    StageDockLayout { height: base_dock + companion_row - stop_row, notice, companion_fold, prepared_decision_ready: false }
}

fn stage_bottom(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot, wide: bool, side: bool, dock: &StageDockLayout, frame: egui::Frame) {
    let bottom_frame = if wide { egui::Frame::NONE.fill(crate::theme::ShellPalette::current(ui.ctx()).background) } else { frame };
    egui::Panel::bottom("cull-bottom").exact_size(dock.height).show_separator_line(!wide).frame(bottom_frame).show(ui, |ui| {
        if wide {
            wide_grouped_bottom(app, ui, s, side);
        } else {
            bottom(app, ui, s, dock);
        }
    });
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
/// Culling's quiet teal accent derives from the existing green and blue
/// theme roles. Light chrome needs a deeper mix; dark chrome uses the
/// existing photo-mark colors. The surrounding application's palette is
/// unchanged, and the contrast contract is exercised for all four themes.
fn selection_colors(t: Tokens, dark: bool) -> (egui::Color32, egui::Color32) {
    if dark { (t.photo_include.lerp_to_gamma(t.photo_accent, 0.5), t.photo_shade) } else { (t.plot_green.lerp_to_gamma(t.accent, 0.5), t.on_accent) }
}
fn selection_color(ctx: &egui::Context) -> egui::Color32 {
    selection_colors(Tokens::get(ctx), ctx.global_style().visuals.dark_mode).0
}

/// Quiet, keyboard-aware controls. Register the real response so pointer
/// automation and accessibility use the same target as a human click.
fn control(ui: &mut Ui, id: &str, text: &str, tip: &str, primary: bool) -> bool {
    named_control(ui, id, text, tip, primary, None)
}
fn named_control(ui: &mut Ui, id: &str, text: &str, tip: &str, primary: bool, name: Option<&str>) -> bool {
    named_control_height(ui, id, text, tip, primary, name, 30.0)
}

fn named_control_height(ui: &mut Ui, id: &str, text: &str, tip: &str, primary: bool, name: Option<&str>, height: f32) -> bool {
    let width = if primary { 122.0 } else { 36.0 };
    named_control_size(ui, id, text, tip, primary, name, vec2(width, height))
}
fn named_control_size(ui: &mut Ui, id: &str, text: &str, tip: &str, primary: bool, name: Option<&str>, size: egui::Vec2) -> bool {
    let t = Tokens::get(ui.ctx());
    let (fill, ink, stroke) = if primary {
        let (selection, ink) = selection_colors(t, ui.visuals().dark_mode);
        (selection, ink, egui::Stroke::NONE)
    } else {
        (t.cell, t.text, egui::Stroke::new(1.0, t.divider))
    };
    let button = egui::Button::new(RichText::new(text).size(13.0).color(ink).strong()).fill(fill).stroke(stroke).corner_radius(6.0).min_size(size);
    let response = ui.add(button).on_hover_text(tr(tip));
    if let Some(name) = name {
        crate::widgets::screen_reader_name(ui.ctx(), response.id, name);
    }
    crate::widgets::register_response(format!("cull:{id}"), response.rect, &response);
    release_pointer_focus(&response).clicked()
}
fn shortcut(app: &LightcraftApp, id: &str) -> String {
    let key = crate::shortcuts::binding(&app.ui.settings.keymap, id, keys::default_key(id)).unwrap_or("");
    match key {
        "Enter" => "↵",
        "Space" => "Space",
        "Backspace" => "⌫",
        "Escape" => "Esc",
        "Left" => "←",
        "Right" => "→",
        "Up" => "↑",
        "Down" => "↓",
        other => other,
    }
    .to_owned()
}
fn keyed(app: &LightcraftApp, text: &str, id: &str) -> String {
    let key = shortcut(app, id);
    if key.is_empty() { tr(text).to_owned() } else { format!("{}  {}", tr(text), key) }
}
fn header(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot, wide: bool) {
    let t = Tokens::get(ui.ctx());
    if wide {
        review_chrome::header(app, ui, s);
    } else {
        ui.allocate_ui_with_layout(vec2(ui.available_width(), 30.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            if control(ui, "back", "‹", "Back to grid (Esc)", false) {
                app.cull_view.mode = Mode::Stage;
                back(app);
            }
            ui.label(RichText::new(tr("CULL")).color(selection_color(ui.ctx())).small().strong());
            let account = format!("{} {} · {} {}", s.shown, tr("shown"), s.counts.photos.saturating_sub(s.shown), tr("hidden"));
            let reserved = if s.stack_updates_ready { 450.0 } else { 312.0 };
            let width = (ui.available_width() - reserved).max(50.0);
            let source_label = format!("{} · {account}", s.name);
            let r = ui.add_sized([width, 24.0], egui::Label::new(RichText::new(&s.name).size(14.0).strong()).truncate()).on_hover_text(&source_label);
            crate::widgets::screen_reader_name(ui.ctx(), r.id, &source_label);
            if s.stack_updates_ready
                && control(ui, "refresh-stacks", tr("Refresh stacks"), "Update discovered stacks, keeping decisions and your place", false)
            {
                action(app, "cull.refreshStacks", json!({}));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if control(ui, "backlog", tr("Backlog"), "Open backlog", false) {
                    mode(app, Mode::Backlog);
                }
                if control(ui, "board", tr("Board"), "Review board (R)", false) {
                    mode(app, Mode::Board);
                }
                // Source hover and accessibility retain complete counts if
                // compact controls need the room for a meaningful refresh.
                if !s.stack_updates_ready {
                    ui.add(egui::Label::new(RichText::new(account).color(t.text_label).size(12.0)).truncate());
                }
            });
        });
    }
    if let Some(problem) = &s.save_problem {
        ui.add(egui::Label::new(RichText::new(problem).color(t.caution)).truncate()).on_hover_text(problem);
    }
}

/// A centered surface with enough room for keyboard and pointer actions,
/// independent of viewport width. On shorter windows the card scrolls.
fn card(ui: &mut Ui, max_width: f32, height: f32, contents: impl FnOnce(&mut Ui)) {
    let t = Tokens::get(ui.ctx());
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.add_space(((ui.available_height() - height) / 2.0).max(16.0));
        ui.vertical_centered(|ui| {
            let width = (ui.available_width() - 32.0).clamp(160.0, max_width);
            ui.allocate_ui_with_layout(vec2(width, 0.0), egui::Layout::top_down(egui::Align::Center), |ui| {
                egui::Frame::NONE
                    .fill(t.chrome)
                    .stroke(egui::Stroke::new(1.0, t.divider))
                    .corner_radius(14.0)
                    .inner_margin(egui::Margin::same(24))
                    .show(ui, |ui| {
                        ui.set_width((width - 50.0).max(110.0));
                        ui.vertical_centered(contents);
                    });
            });
        });
    });
}
fn metric(ui: &mut Ui, number: usize, label: &str, color: egui::Color32) {
    ui.vertical_centered(|ui| {
        ui.label(RichText::new(number.to_string()).size(30.0).strong().color(color));
        ui.label(RichText::new(tr(label)).size(12.0).color(Tokens::get(ui.ctx()).text_label));
    });
}
fn saved_choice_control(ui: &mut Ui, id: &str, label: &str, tip: &str, primary: bool) -> bool {
    ui.push_id(id, |ui| control(ui, id, label, tip, primary)).inner
}

fn saved_new_valid(app: &LightcraftApp, ctx: &egui::Context, proof: &SavedNewProof) -> bool {
    saved_choice_current(app)
        && !crate::shortcuts::popup_open(app, ctx)
        && choice_viewport(ctx) == Some(proof.host)
        && proof.host.focused
        && app.cull_view.saved_selection_choice.as_ref().is_some_and(|choice| choice.nonce == proof.nonce && choice.painted == Some(proof.painted))
}

fn complete_saved_new(app: &mut LightcraftApp, ctx: &egui::Context, shown: Option<SavedNewProof>, hidden: bool) {
    if !pending_saved_choice(app) {
        return;
    }
    if let Some(proof) = shown
        && !hidden
        && saved_new_valid(app, ctx, &proof)
    {
        if let Some(choice) = &mut app.cull_view.saved_selection_choice {
            choice.displayed_new = Some(proof);
        }
    } else if hidden || app.cull_view.saved_selection_choice.as_ref().is_some_and(|choice| choice.displayed_new.is_some()) {
        // An accepted body disappeared, was covered, or no longer owns its
        // control. A previous press or accessibility node cannot replace it.
        revoke_saved_choice(app);
    }
}

/// A completed body may settle by a few points while the same host, source,
/// selection, revision and frozen run still own the choice. It must not
/// authorize a click at the old rectangle, but an unarmed layout settle is
/// not a source change. Re-key the native controls and require a new completed
/// proof; a held/pressed pointer still retires the whole ticket.
fn retire_saved_new_layout(choice: &mut SavedSelectionChoice, pointer_active: bool) {
    if choice.pressed_new.is_some() || pointer_active {
        choice.revoked = true;
    } else {
        choice.nonce = next_saved_choice_nonce();
    }
    choice.displayed_new = None;
    choice.pressed_new = None;
}

fn saved_new_clicked(app: &mut LightcraftApp, ui: &mut Ui, nonce: u64) -> bool {
    let t = Tokens::get(ui.ctx());
    let label = tr("Start new review");
    let tip = tr("Freeze a new review of the current source");
    let response = ui
        .push_id("start-new-source", |ui| {
            ui.add(
                egui::Button::new(RichText::new(label).size(13.0).color(t.text).strong())
                    .fill(t.cell)
                    .stroke(egui::Stroke::new(1.0, t.divider))
                    .corner_radius(6.0)
                    .min_size(vec2(36.0, 30.0)),
            )
        })
        .inner
        .on_hover_text(tip);
    crate::widgets::register_response("cull:start-new-source", response.rect, &response);
    if ui.is_sizing_pass() || ui.ctx().will_discard() {
        return false;
    }
    let Some(host) = choice_viewport(ui.ctx()) else { return false };
    let size = ui.ctx().content_rect().size();
    let proof = SavedNewProof {
        nonce,
        host,
        painted: [size.x.to_bits(), size.y.to_bits(), ui.ctx().pixels_per_point().to_bits()],
        id: response.id,
        hit: response.interact_rect,
    };
    if !response.enabled() || !proof.hit.is_positive() || !crate::widgets::on_live_layer(&response) || !saved_new_valid(app, ui.ctx(), &proof) {
        revoke_saved_choice(app);
        return false;
    }
    let Some(choice) = &mut app.cull_view.saved_selection_choice else { return false };
    if choice.displayed_new.as_ref().is_some_and(|prior| *prior != proof) {
        // saved_new_valid above already checked exact semantic authority,
        // live host/viewport, focus, and absence of a popup. Invalidate even
        // an AX/keyboard click reported in this drifting body, not just pointer
        // input. The fresh nonce makes any old native accessibility ID stale.
        let pointer_active = ui.ctx().input(|i| i.pointer.primary_down() || i.pointer.primary_pressed() || i.pointer.primary_released());
        retire_saved_new_layout(choice, pointer_active);
        app.cull_view.presentation.saved_new = None;
        ui.ctx().request_repaint();
        return false;
    }
    app.cull_view.presentation.saved_new = Some(proof.clone());
    if choice.displayed_new.as_ref() != Some(&proof) {
        return false;
    }
    if ui.ctx().input(|i| i.pointer.primary_pressed()) && !response.clicked() && response.is_pointer_button_down_on() {
        choice.pressed_new = Some(proof.clone());
    }
    if !release_pointer_focus(&response).clicked() {
        if ui.ctx().input(|i| i.pointer.primary_released()) {
            choice.pressed_new = None;
        }
        return false;
    }
    let owns = if crate::widgets::pointer_clicked(&response) {
        choice.pressed_new.as_ref() == Some(&proof) || ab::ordered_pointer_click(&response)
    } else {
        !ui.ctx().input(|i| i.pointer.primary_down())
    };
    choice.pressed_new = None;
    owns
}

fn saved_selection_card(app: &mut LightcraftApp, ui: &mut Ui) {
    reconcile_saved_choice(app);
    let established = !ui.is_sizing_pass() && !ui.ctx().will_discard();
    reconcile_choice_viewport(app, ui.ctx(), established);
    let Some(choice) = app.cull_view.saved_selection_choice.as_ref() else { return };
    let nonce = choice.nonce;
    let current = saved_choice_current(app);
    let resume = saved_choice_can_resume(app);
    let name = app.session.cull_run.as_ref().map_or_else(String::new, |run| run.name.clone());
    let new_source = crate::i18n::source_title(&app.session);
    let live = !ui.is_sizing_pass()
        && !ui.ctx().will_discard()
        && ui.ctx().viewport_id() == egui::ViewportId::ROOT
        && ui.ctx().input(|i| i.viewport().visible() != Some(false))
        && !ab::covered(app);
    ui.push_id(("saved-selection-choice", nonce), |ui| {
        card(ui, 480.0, 270.0, |ui| {
            ui.label(RichText::new(tr("Saved review")).size(26.0).strong());
            if current {
                ui.label(&name);
                if resume
                    && saved_choice_control(ui, "resume-saved", tr("Resume saved stack"), "Continue the exact saved group", true)
                    && live
                    && !ui.ctx().will_discard()
                {
                    reconcile_choice_viewport(app, ui.ctx(), false);
                    resume_saved_selection(app);
                    return;
                }
                if !resume {
                    ui.label(tr("The saved group cannot be resumed safely."));
                }
                ui.add_space(12.0);
                ui.label(&new_source);
                if saved_new_clicked(app, ui, nonce) && live && !ui.ctx().will_discard() {
                    reconcile_choice_viewport(app, ui.ctx(), false);
                    if !saved_choice_current(app) {
                        return;
                    }
                    if let Err(error) = enter(app, &json!({"sourceOnly":true,"restart":true})) {
                        app.toast_error(ui.ctx(), error);
                    }
                    return;
                }
            } else {
                ui.label(tr("The source changed. Return to the library to choose again."));
            }
            if saved_choice_control(ui, "cancel-saved-choice", tr("Back to Library"), "Return without changing the saved review", false)
                && live
                && !ui.ctx().will_discard()
            {
                back(app);
            }
        });
    });
}

fn start_card(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot) {
    let t = Tokens::get(ui.ctx());
    let recovery = recovery::prepare(app, ui.ctx());
    let height = if recovery.is_some() { 416.0 } else { 380.0 };
    card(ui, 580.0, height, |ui| {
        ui.label(RichText::new(tr("YOUR NEXT SITTING")).small().strong().color(selection_color(ui.ctx())));
        ui.label(RichText::new(tr("Ready to cull")).size(30.0).strong());
        ui.label(RichText::new(&s.name).color(t.text_label).size(14.0));
        ui.add_space(16.0);
        ui.columns(3, |cols| {
            metric(&mut cols[0], s.counts.photos, "Photos", t.text);
            metric(&mut cols[1], s.pos.stacks, "Stacks", t.text);
            let selection = selection_color(cols[2].ctx());
            metric(&mut cols[2], s.counts.to_go(), "To decide", selection);
        });
        ui.add_space(12.0);
        ui.separator();
        ui.label(RichText::new(tr("What to show")).strong());
        scope_controls(app, ui, s);
        ui.add_space(8.0);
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
        ui.add_space(12.0);
        recovery::draw(app, ui, recovery);
        let label = if app.cull_view.resumed { "Resume culling" } else { "Start culling" };
        if control(ui, "start", &keyed(app, label, "cullView.start"), "Start culling (Return)", true) {
            commit_return(app);
        }
        if app.cull_view.resumed {
            if s.save_problem.is_none() {
                ui.label(RichText::new(tr("Resuming the saved run")).color(t.text_dim).small());
            }
            if control(ui, "restart", tr("Start over"), "Freeze a fresh run of this source", false) {
                let _ = enter(app, &json!({"restart":true}));
            }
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
    ui.horizontal_wrapped(|ui| {
        for scope in [Scope::All, Scope::Undecided, Scope::Picks, Scope::Rejects] {
            if release_pointer_focus(&ui.selectable_label(s.scope == scope, tr(scope_name(scope)))).clicked() {
                action(app, "cull.scope", json!({"scope":scope}));
            }
        }
    });
}
fn end_card(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot) {
    let t = Tokens::get(ui.ctx());
    card(ui, 620.0, 350.0, |ui| {
        ui.label(RichText::new(tr("SITTING COMPLETE")).small().strong().color(selection_color(ui.ctx())));
        ui.label(RichText::new(tr("Run complete")).size(30.0).strong());
        ui.label(RichText::new(format!("{} {}", s.counts.photos, tr("photos in this run"))).color(t.text_label));
        ui.add_space(16.0);
        ui.columns(3, |cols| {
            let picked = if cols[0].visuals().dark_mode { t.photo_include } else { t.plot_green };
            metric(&mut cols[0], s.counts.picked, "Picked", picked);
            metric(&mut cols[1], s.counts.rejected, "Rejected", t.reject);
            metric(&mut cols[2], s.counts.to_go(), "Remaining", t.text);
        });
        ui.add_space(12.0);
        ui.separator();
        ui.label(RichText::new(tr("Review decisions")).strong());
        ui.horizontal_wrapped(|ui| {
            for (scope, n, key) in [
                (Scope::Picks, s.counts.picked, "1"),
                (Scope::Rejects, s.counts.rejected, "2"),
                (Scope::Left, s.counts.undecided, "3"),
                (Scope::Skipped, s.counts.skipped, "4"),
                (Scope::NeverSeen, s.counts.never_seen, "5"),
            ] {
                if n > 0 && control(ui, &format!("review-{key}"), &format!("{n} {}  {key}", tr(scope_name(scope))), "Review these photos", false) {
                    app.cull_view.mode = Mode::Stage;
                    action(app, "cull.scope", json!({"scope":scope,"fromStart":true}));
                }
            }
        });
        ui.add_space(16.0);
        if control(
            ui,
            "continue",
            tr(if s.counts.to_go() > 0 { "Continue undecided" } else { "Back to library" }),
            "Continue or return to library",
            true,
        ) {
            if s.counts.to_go() > 0 {
                commit_return(app);
            } else {
                back(app);
            }
        }
        if control(ui, "next-sitting", tr("Choose next sitting"), "Open backlog", false) {
            mode(app, Mode::Backlog);
        }
        if s.counts.to_go() > 0 && control(ui, "end-back", tr("Back to grid"), "Return to library", false) {
            back(app);
        }
    });
}
fn stack_name(first: &str, last: &str) -> String {
    if first == last {
        return first.to_owned();
    }
    fn numbered(name: &str) -> Option<(&str, &str, &str)> {
        let (stem, ext) = name.rsplit_once('.')?;
        let n = stem.as_bytes().iter().rev().take_while(|b| b.is_ascii_digit()).count();
        if n == 0 {
            return None;
        }
        let (prefix, digits) = stem.split_at(stem.len() - n);
        (!prefix.is_empty()).then_some((prefix, digits, ext))
    }
    if let (Some((a, x, ext)), Some((b, y, other_ext))) = (numbered(first), numbered(last))
        && a == b
        && ext == other_ext
        && x.len() == y.len()
    {
        format!("{a}{x}–{y}.{ext}")
    } else {
        format!("{first} – {last}")
    }
}
fn frame_decision(frame: &Frame) -> &'static str {
    match frame.mark {
        Mark::Pick => "Picked",
        Mark::Reject => "Rejected",
        Mark::None if frame.skipped => "Skipped",
        Mark::None => "Undecided",
    }
}

fn solitary_stage(app: &LightcraftApp, s: &Snapshot) -> bool {
    app.cull_view.mode == Mode::Stage
        && s.why == Why::Single
        && !s.bracket
        && s.hidden == 0
        && s.frames.len() == 1
        && s.target.photo != 0
        && s.frames[0].id == s.target.photo
}

fn rail(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot) {
    let t = Tokens::get(ui.ctx());
    ui.label(RichText::new(tr("CURRENT STACK")).color(t.text_label).small().strong());
    if let (Some(first), Some(last)) = (s.frames.first(), s.frames.last()) {
        let name = stack_name(&first.name, &last.name);
        let full = if first.id == last.id { first.name.clone() } else { format!("{} – {}", first.name, last.name) };
        ui.add(egui::Label::new(RichText::new(&name).size(12.0).strong()).truncate()).on_hover_text(full);
    }
    let time = s.captured.as_deref().and_then(|time| time.get(11..16)).unwrap_or("");
    ui.label(RichText::new(format!("{} {} · {} {} {}", s.frames.len(), tr("shown"), s.hidden, tr("hidden"), time)).size(11.0).color(t.text_dim));
    if s.bracket {
        ui.label(RichText::new(tr("Exposure bracket")).small().color(t.caution));
    } else if s.why == Why::Burst {
        let explanation = tr("Inferred time group: grouped by capture timing, not a verified shutter burst");
        let response = ui.label(RichText::new(tr("Inferred time group")).small().color(t.text_label)).on_hover_text(explanation);
        crate::widgets::screen_reader_name(ui.ctx(), response.id, explanation);
    }
    ui.add_space(5.0);
    if s.frames.is_empty() {
        ui.label(tr("No shown photos in this stack"));
        return;
    }
    let width = ui.available_width().max(1.0);
    let natural = (width * 0.67).clamp(76.0, 116.0);
    let spacing = 5.0;
    ui.spacing_mut().item_spacing.y = spacing;
    // A normal short burst remains unclipped when the whole set fits at a
    // useful contact-sheet size. Long bursts retain legible previews.
    let n = s.frames.len();
    let available = ui.available_height();
    let fit = ((available - spacing * n.saturating_sub(1) as f32 - 4.0) / n as f32).floor();
    let height = if n <= 6 && fit >= 74.0 { natural.min(fit) } else { natural };
    let overflow = n as f32 * height + spacing * n.saturating_sub(1) as f32 > available;
    if overflow {
        ui.label(RichText::new(format!("{} {n} {}", tr("Scroll for all"), tr("frames"))).size(11.0).color(t.text_label));
    }
    let mut scroll = egui::ScrollArea::vertical().id_salt("cull-rail-scroll").auto_shrink([false, false]);
    if overflow {
        scroll = scroll.scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible);
    }
    // Center the current frame when walking by keys, but don't fight a user's
    // own scroll while the staged photo is unchanged.
    if app.cull_view.rail_photo != Some(s.target.photo) {
        app.cull_view.rail_photo = Some(s.target.photo);
        if let Some(index) = s.frames.iter().position(|f| f.id == s.target.photo) {
            let row_height = height + ui.spacing().item_spacing.y;
            scroll = scroll.vertical_scroll_offset((index as f32 * row_height - ui.available_height() * 0.4).max(0.0));
        }
    }
    scroll.show_rows(ui, height, s.frames.len(), |ui, range| {
        for frame in &s.frames[range] {
            let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), height), egui::Sense::click());
            sibling_cell(app, ui, s, frame, rect, resp, false);
        }
    });
}
/// Grouped Stage alone uses a single current-sibling worktable.  No
/// separate rail or run-representative thumbnail carousel is needed.
fn grouped_stage(app: &LightcraftApp, s: &Snapshot) -> bool {
    app.cull_view.mode == Mode::Stage && !solitary_stage(app, s) && s.target.photo != 0
}

/// The contact comparison shows multiple photographs at once. Evidence is
/// a deliberate disclosure; a one-frame fallback keeps the existing behavior.
fn multi_compare_reads(app: &LightcraftApp, s: &Snapshot) -> bool {
    app.cull_view.mode == Mode::Compare && s.frames.len() > 1
}

/// Tall and roomy Review alone uses the separate contact/action bands.
fn wide_worktable(ui: &Ui, grouped: bool) -> bool {
    grouped && ui.available_width() >= 1320.0 && ui.ctx().content_rect().height() >= 840.0
}

fn grouped_strip_height(width: f32) -> f32 {
    if width >= 1200.0 { 64.0 } else { 56.0 }
}

fn grouped_dock_height(width: f32) -> f32 {
    // Panel::exact_size includes the 8pt frame margin on both sides.
    // Budget the sibling row, 40pt Keep, 30pt navigation, two 3pt row
    // gaps, both frame margins and a small rounding allowance.
    grouped_strip_height(width) + 40.0 + 30.0 + 24.0
}

/// The drawer lives inside the worktable's right matte, not an outside
/// right panel that shifts the center. If the image needs the horizontal
/// space (wide photos/smaller viewports), reserve matching side gutters.
fn wide_photo_area(photo: egui::Rect) -> egui::Rect {
    egui::Rect::from_min_max(photo.left_top() + vec2(16.0, 3.0), photo.right_bottom() - vec2(16.0, 8.0))
}

fn wide_side_room(stage: egui::Rect, picture: Option<&pictures::Painted>, zoom: bool) -> bool {
    // 244pt on each side covers the 205pt metadata and real 244pt
    // inspection drawer; the extra 4pt is a rounding/clip guard.
    !zoom
        && stage.height() >= 430.0
        && picture.is_some_and(|p| {
            let fitted = p.fitted(wide_photo_area(stage));
            fitted.left() >= stage.left() + 248.0 && fitted.right() <= stage.right() - 248.0
        })
}

/// Per-body authority for using the exact warmed Stage texture. The header
/// and dock can navigate or change the route before the stage is painted;
/// never give a stale warm lookup the new body's geometry or pixels.
struct CompactFitOwner {
    target: Target,
    navigation: lightcraft_cull::run::NavigationWitness,
    workstation: u64,
    revision: u64,
    stage_route: std::sync::Arc<()>,
}

impl CompactFitOwner {
    fn capture(app: &LightcraftApp, s: &Snapshot) -> Option<Self> {
        if !grouped_stage(app, s) || app.cull_view.zoom || target(app) != Some(s.target) {
            return None;
        }
        Some(Self {
            target: s.target,
            navigation: app.session.cull_run.as_ref()?.run().navigation_witness()?,
            workstation: app.ui.workstation_revision,
            revision: app.session.catalog.revision,
            stage_route: app.cull_view.stage_route.clone(),
        })
    }

    fn matches(&self, app: &LightcraftApp, s: &Snapshot) -> bool {
        app.ui.view == ViewMode::Cull
            && grouped_stage(app, s)
            && !app.cull_view.zoom
            && self.target == s.target
            && target(app) == Some(self.target)
            && app.session.cull_run.as_ref().and_then(|r| r.run().navigation_witness()).is_some_and(|nav| nav == self.navigation)
            && app.ui.workstation_revision == self.workstation
            && app.session.catalog.revision == self.revision
            && std::sync::Arc::ptr_eq(&app.cull_view.stage_route, &self.stage_route)
            && !ab::covered(app)
            && !source_mismatch(app)
    }
}

/// Reclaim just enough unused left matte for the pinned real landscape,
/// retaining the old right and vertical inset. In particular, widening the
/// outer child must not recalculate the compact 10/16pt inset at its new width.
fn compact_reads_fit(
    available: egui::Rect,
    symmetric_outer: egui::Rect,
    root_width: f32,
    picture: &pictures::Painted,
) -> Option<(egui::Rect, egui::Rect)> {
    let closed = pictures::stage_area(available, root_width);
    let inner = pictures::stage_area(symmetric_outer, root_width);
    if !closed.is_finite() || !closed.is_positive() || !inner.is_finite() || !inner.is_positive() {
        return None;
    }
    let reference = egui::Rect::from_min_max(egui::pos2(closed.left(), inner.top()), egui::pos2(closed.right(), inner.bottom()));
    let wanted = picture.fitted(reference).width();
    if !wanted.is_finite() {
        return None;
    }
    let extension = (wanted - inner.width()).clamp(0.0, (inner.left() - closed.left()).max(0.0));
    let extend_left = |r: egui::Rect| egui::Rect::from_min_max(r.left_top() - vec2(extension, 0.0), r.right_bottom());
    Some((extend_left(symmetric_outer), extend_left(inner)))
}

fn grouped_worktable(
    app: &mut LightcraftApp,
    ui: &mut Ui,
    s: &Snapshot,
    wide: bool,
    side: bool,
    picture: Option<pictures::Painted>,
    fit_owner: Option<&CompactFitOwner>,
) {
    let available = ui.available_rect_before_wrap();
    let read_width = if available.width() >= 1200.0 { 244.0 } else { 200.0 };
    let show_reads = app.cull_view.reads && available.width() > 2.0 * read_width + 240.0;
    let photo = if show_reads && !side { available.shrink2(vec2(read_width, 0.0)) } else { available };
    let compact_fit = if !wide
        && !side
        && show_reads
        && ui.ctx().viewport_id() == egui::ViewportId::ROOT
        && !ui.ctx().input(|i| i.viewport().visible() == Some(false))
        && fit_owner.is_some_and(|owner| owner.matches(app, s))
    {
        picture
            .as_ref()
            .filter(|p| p.ready_for(PhotoId(s.target.photo)))
            .and_then(|p| compact_reads_fit(available, photo, ui.ctx().content_rect().width(), p))
    } else {
        None
    };
    let (photo, compact_area) = compact_fit.map_or((photo, None), |(photo, area)| (photo, Some(area)));
    let ready = picture.as_ref().is_some_and(pictures::Painted::decision_ready);
    let mut stage = ui.new_child(egui::UiBuilder::new().id_salt("grouped-stage").max_rect(photo));
    stage.shrink_clip_rect(photo);
    if wide {
        let area = wide_photo_area(photo);
        pictures::wide_stage(app, &mut stage, s, area, picture, side);
    } else if let (Some(area), Some(picture)) = (compact_area, picture) {
        pictures::compact_grouped_stage(app, &mut stage, s, area, picture);
    } else {
        pictures::stage(app, &mut stage, s);
    }
    if side {
        review_chrome::left_context(app, ui, s, available, ready);
        review_chrome::right_context(app, ui, s, available);
    }
    if show_reads {
        // Fit-only side controls live above the drawer, which remains the
        // original scrollable exact-file/face-setup inspector. Fallback
        // starts the full drawer at top when the photo needs the matte.
        let top = available.top() + if side { 78.0 } else { 0.0 };
        let drawer = egui::Rect::from_min_max(egui::pos2(available.right() - read_width, top), available.right_bottom());
        let t = Tokens::get(ui.ctx());
        let fill = if wide { crate::theme::ShellPalette::current(ui.ctx()).background } else { t.chrome };
        ui.painter().rect_filled(drawer, 0.0, fill);
        if !wide {
            ui.painter().vline(drawer.left(), drawer.y_range(), egui::Stroke::new(1.0, t.divider));
        }
        let inside = drawer.shrink(8.0);
        let mut reads_ui = ui.new_child(egui::UiBuilder::new().id_salt("grouped-reads").max_rect(inside));
        reads_ui.shrink_clip_rect(inside);
        reads::show(app, &mut reads_ui, s);
    }
}

fn sibling_cell(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot, frame: &Frame, rect: egui::Rect, resp: egui::Response, wide: bool) {
    let selected = frame.id == s.target.photo;
    let standing = app
        .cull_view
        .verdict
        .as_ref()
        .filter(|v| {
            use lightcraft_reads::Reason;
            !v.early
                && !s.bracket
                && matches!(v.reason, Reason::Sharper { .. } | Reason::OthersHaveIssues { .. } | Reason::TooClose { .. } | Reason::FocusMoved { .. })
        })
        .and_then(|v| v.frames.get(frame.index))
        .and_then(|f| f.standing)
        .filter(|v| v.is_finite());
    if wide {
        // Quiet by default. Comparative measurement remains on-demand in
        // Reads and available to the actual card's AX/hover below.
        let visible_standing = if app.cull_view.reads { standing } else { None };
        pictures::worktable_tile(app, ui, rect, frame, selected, visible_standing);
    } else {
        pictures::rail_tile(app, ui, rect, frame, selected, standing);
    }
    let decision = tr(frame_decision(frame));
    let mut spoken = format!("{} · {} · {}", frame.index + 1, frame.name, decision);
    if frame.best {
        spoken.push_str(&format!(" · {}", tr("Recommended")));
    }
    if frame.stars > 0 {
        spoken.push_str(&format!(" · {} {}", frame.stars, tr("stars")));
    }
    if wide && let Some(score) = standing {
        spoken.push_str(&format!(" · {} {:.0}%", tr("Relative technical standing"), score.clamp(0.0, 1.0) * 100.0));
    }
    crate::widgets::announce_cell(&resp, &spoken, selected);
    crate::widgets::register_response(format!("cull:frame:{}", frame.id), rect, &resp);
    if release_pointer_focus(&resp.on_hover_text(spoken)).clicked() {
        action(app, "cull.go", json!({"photo":frame.id}));
    }
}

fn sibling_content_width(shown: usize, cell_width: f32, gap: f32, hidden: bool) -> f32 {
    let advance = cell_width + gap;
    if hidden { shown as f32 * advance + 99.0 } else { shown as f32 * advance - gap }
}

fn hidden_card_balance_offset(hidden: bool, overflow: bool, available: f32, fit_width: f32) -> f32 {
    if hidden && !overflow { ((available - fit_width) * 0.5).clamp(0.0, 16.0) } else { 0.0 }
}

/// In a complete one-stop manual stack the visible compact header already
/// owns the exact same count. Do not reserve two empty side gutters and
/// repeat that count if the actual photographic row fits. All distinct group
/// counts, hidden siblings, inferred/bracket provenance, refresh and genuine
/// overflow keep their existing contextual strip.
fn compact_strip_has_redundant_scope(s: &Snapshot, width: f32, content_width: f32, gap: f32) -> bool {
    s.pos.stops == 1
        && s.why == Why::ByHand
        && !s.bracket
        && s.hidden == 0
        && s.shown == s.frames.len()
        && s.shown == s.counts.photos
        && !s.stack_updates_ready
        && content_width + 2.0 * gap <= width
}

#[derive(Clone, Copy)]
struct SiblingStripLayout {
    height: f32,
    cell_width: f32,
    gap: f32,
    hidden_card: bool,
    content_width: f32,
    compact_full_row: bool,
    scope_width: f32,
    fit_width: f32,
    overflow: bool,
    offset: f32,
}

impl SiblingStripLayout {
    fn strip_rect(self, row: egui::Rect) -> egui::Rect {
        egui::Rect::from_center_size(row.center() + vec2(self.offset, 0.0), vec2(self.fit_width, self.height))
    }

    // The right of the *actual complete strip*, not an optimistic fixed
    // gutter. Never invade a continuously scrolling sibling row or reserve
    // space that would narrow its hit targets.
    fn companion_slot(self, row: egui::Rect, text: egui::Vec2) -> Option<egui::Rect> {
        if self.overflow || self.hidden_card || !text.x.is_finite() || !text.y.is_finite() || text.x <= 0.0 || text.y <= 0.0 {
            return None;
        }
        let left = self.strip_rect(row).right() + 8.0;
        let right = row.right() - 8.0;
        let height = text.y.ceil() + 2.0;
        let width = text.x.ceil() + 2.0;
        if width > right - left || height > row.height() - 4.0 {
            return None;
        }
        Some(egui::Rect::from_min_size(egui::pos2(left, row.center().y - height * 0.5), vec2(width, height)))
    }
}

fn sibling_strip_layout(s: &Snapshot, width: f32, wide: bool) -> SiblingStripLayout {
    let height = if wide { 108.0 } else { grouped_strip_height(width) };
    let cell_width = if wide {
        114.0
    } else if width >= 1200.0 {
        100.0
    } else {
        90.0
    };
    let gap = if wide { 10.0 } else { 5.0 };
    let hidden_card = wide && s.hidden > 0;
    let content_width = sibling_content_width(s.frames.len(), cell_width, gap, hidden_card);
    // Use the matte for progress and exact scope; preserve nine actual
    // normal siblings at 1440 and a continuous scrollbar for longer groups.
    let compact_full_row = !wide && compact_strip_has_redundant_scope(s, width, content_width, gap);
    let scope_width = if wide {
        ((width - content_width - 2.0 * gap) * 0.5).clamp(144.0, 230.0)
    } else if compact_full_row {
        0.0
    } else {
        (width * 0.20).min(152.0)
    };
    let available = (width - 2.0 * (scope_width + gap)).max(1.0);
    let fit_width = content_width.max(1.0).min(available);
    let overflow = content_width > available;
    // The terminal nonphoto tile is lighter and narrower than a photo
    // card; balance the visible photographic row a little to the right
    // within spare matte. Never alter scroll or six-photo-only geometry.
    let offset = hidden_card_balance_offset(hidden_card, overflow, available, fit_width);
    SiblingStripLayout { height, cell_width, gap, hidden_card, content_width, compact_full_row, scope_width, fit_width, overflow, offset }
}

/// Scope is independent from frame count. Paint only actual shown exposure
/// IDs and retain one real hit/AX node per visible card. Horizontal scroll is
/// a continuous contact strip, not a second collection of run stops.
fn sibling_strip(
    app: &mut LightcraftApp,
    ui: &mut Ui,
    s: &Snapshot,
    wide: bool,
    side: bool,
    companion: Option<&CompactCompanionFold>,
    prepared_decision_ready: bool,
) {
    let width = ui.available_width();
    let layout = companion.map_or_else(|| sibling_strip_layout(s, width, wide), |fold| fold.strip);
    let SiblingStripLayout { height, cell_width, gap, hidden_card, content_width, compact_full_row, scope_width, fit_width, overflow, .. } = layout;
    let (row, _) = ui.allocate_exact_size(vec2(width, height), egui::Sense::hover());
    let cells = s.frames.len() + usize::from(hidden_card);
    let scope_rect = egui::Rect::from_min_size(row.min, vec2(scope_width, height));
    let strip_rect = layout.strip_rect(row);
    if wide {
        wide_progress(app, ui, s, scope_rect, overflow, side);
        wide_group_navigation(app, ui, s, egui::Rect::from_min_size(row.right_top() - vec2(scope_width, 0.0), vec2(scope_width, height)));
    } else if !compact_full_row {
        // Do not reserialize a large protected plan for a scrolling strip
        // whose scope matte must retain its existing overflow hint.
        let protected_scope = !overflow && compact_protected_scope(app, s, prepared_decision_ready);
        compact_strip_scope(ui, s, scope_rect, overflow, protected_scope);
    }
    let mut strip = ui.new_child(egui::UiBuilder::new().id_salt("grouped-siblings").max_rect(strip_rect));
    strip.shrink_clip_rect(strip_rect);
    // Keep the reserved height even when content is shorter, so a floating
    // horizontal scrollbar remains below the actual cell hit targets.
    let mut scroll = egui::ScrollArea::horizontal().id_salt("cull-sibling-scroll").auto_shrink([false, false]);
    if overflow {
        scroll = scroll.scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible);
    } else {
        scroll = scroll.scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
    }
    if !overflow {
        scroll = scroll.horizontal_scroll_offset(0.0);
    }
    let anchor = SiblingAnchor {
        photo: s.target.photo,
        scope: s.scope,
        shown: s.frames.len(),
        fit_width: fit_width.round() as u32,
        cell_width: cell_width as u32,
    };
    if app.cull_view.sibling_anchor != Some(anchor) {
        app.cull_view.sibling_anchor = Some(anchor);
        if overflow && let Some(index) = s.frames.iter().position(|f| f.id == s.target.photo) {
            let offset = (index as f32 * (cell_width + gap) + cell_width * 0.5 - fit_width * 0.5).clamp(0.0, content_width - fit_width);
            scroll = scroll.horizontal_scroll_offset(offset);
        }
    }
    scroll.show_viewport(&mut strip, |ui, vp| {
        let cell_height = if wide || overflow { height - 12.0 } else { height };
        let (content, _) = ui.allocate_exact_size(vec2(content_width.max(1.0), cell_height), egui::Sense::hover());
        let advance = cell_width + gap;
        let first = (vp.left() / advance).floor().max(0.0) as usize;
        let last = ((vp.right() / advance).ceil().max(0.0) as usize).min(cells);
        for (i, frame) in s.frames.iter().enumerate().take(last).skip(first) {
            let rect = egui::Rect::from_min_size(content.left_top() + vec2(i as f32 * advance, 0.0), vec2(cell_width, cell_height));
            let resp = ui.interact(rect, ui.scope_id().with(("cull-frame", frame.id)), egui::Sense::click());
            sibling_cell(app, ui, s, frame, rect, resp, wide);
        }
        if hidden_card && first <= s.frames.len() && last > s.frames.len() {
            let rect =
                egui::Rect::from_min_size(content.left_top() + vec2(s.frames.len() as f32 * advance + 3.0, 4.0), vec2(96.0, cell_height - 4.0));
            hidden_scope_card(ui, s, rect);
        }
    });
    if let Some(fold) = companion {
        paint_folded_companion(app, ui, s, fold, row);
    }
}
fn compact_strip_scope(ui: &mut Ui, s: &Snapshot, scope_rect: egui::Rect, overflow: bool, protected_scope: bool) {
    let t = Tokens::get(ui.ctx());
    let mut scope = ui.new_child(egui::UiBuilder::new().id_salt("grouped-scope").max_rect(scope_rect));
    scope.shrink_clip_rect(scope_rect);
    scope.spacing_mut().item_spacing.y = 1.0;
    let label = format!("{} {} · {} {}", s.frames.len(), tr("shown"), s.hidden, tr("hidden"));
    scope.label(RichText::new(label).small().strong().color(t.text_label));
    if s.bracket {
        scope.label(RichText::new(tr("Exposure bracket")).small().color(t.caution));
    } else if s.why == Why::Burst {
        let explanation = tr("Inferred time group: grouped by capture timing, not a verified shutter burst");
        let response = scope.label(RichText::new(tr("Inferred time group")).small().color(t.text_label)).on_hover_text(explanation);
        crate::widgets::screen_reader_name(scope.ctx(), response.id, explanation);
    }
    if overflow {
        scope.label(RichText::new(format!("{} {} {}", tr("Scroll for all"), s.frames.len(), tr("frames"))).small().color(t.text_label));
    } else if protected_scope && let Some(plan) = s.keep_scope {
        paint_compact_protection(&mut scope, plan);
    }
}

// Count and group provenance own their existing matte first. Use only the
// remaining real, clipped space for this passive optional safety disclosure.
// No extra dock reservation, truncated translation or new action.
fn paint_compact_protection(ui: &mut Ui, plan: KeepScope) {
    let text = tr("No bulk rejects");
    let tokens = Tokens::get(ui.ctx());
    let galley = egui::WidgetText::from(RichText::new(text).small().color(tokens.text_label)).into_galley(
        ui,
        Some(egui::TextWrapMode::Extend),
        ui.available_width(),
        egui::TextStyle::Body,
    );
    let room = ui.available_rect_before_wrap();
    let clip = room.intersect(ui.clip_rect());
    let origin = room.min.to_vec2();
    let bounds = egui::Rect::from_min_size(room.min, vec2(galley.size().x.ceil() + 1.0, galley.size().y.ceil() + 1.0));
    if !clip.is_positive()
        || galley.elided
        || galley.rows.len() != 1
        || !clip.contains_rect(bounds)
        || !clip.contains_rect(galley.mesh_bounds.translate(origin))
    {
        return;
    }
    let mut detail = format!("{text}. ");
    if let Some(reason) = plan.clock_protection {
        detail.push_str(tr(clock_protection_detail(reason)));
    }
    if plan.exposure_variation {
        if plan.clock_protection.is_some() {
            detail.push(' ');
        }
        detail.push_str(tr(if plan.exposure_protection_uncertain {
            "Exposure evidence uncertain; other decisions stay unchanged."
        } else {
            "Exposure variation; other decisions stay unchanged."
        }));
    }
    let response = ui.add(egui::Label::new(galley)).on_hover_text(&detail);
    crate::widgets::screen_reader_name(ui.ctx(), response.id, &detail);
}
fn stop_strip(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot) {
    let current = s.pos.stop.saturating_sub(1);
    let stops = strip_window(current, s.pos.stops, ui.available_width());
    ui.horizontal(|ui| {
        if control(ui, "previous-stop", "‹", "Previous stop (Left)", false) {
            action(app, "cull.previousStop", json!({}));
        }
        for stop in stops {
            // Bound the preview search, never request a photo merely because
            // it is a hidden member of this frozen run.
            let item = app.session.cull_run.as_ref().map(|c| {
                let run = c.run();
                let frames = run.stops().frames(stop);
                let id = run.best(stop as u32).filter(|id| run.shows(*id)).or_else(|| frames.iter().copied().take(128).find(|id| run.shows(*id)));
                (id, frames.len())
            });
            if let Some((id, n)) = item {
                let (rect, resp) = ui.allocate_exact_size(vec2(116.0, 44.0), egui::Sense::click());
                pictures::stop_tile(app, ui, rect, id.map(PhotoId), stop + 1, n, stop == current);
                crate::widgets::announce_cell(&resp, format!("{} {} · {} {}", tr("Stop"), stop + 1, n, tr("photos")), stop == current);
                crate::widgets::register_response(format!("cull:stop:{}", stop + 1), rect, &resp);
                if release_pointer_focus(&resp.on_hover_text(format!("{} {} · {} {}", tr("Stop"), stop + 1, n, tr("photos")))).clicked() {
                    action(app, "cull.go", json!({"stop":stop}));
                }
            }
        }
        if control(ui, "next-stop", "›", "Next stop (Right)", false) {
            action(app, "cull.nextStop", json!({}));
        }
    });
}
/// The one-stop version has the same real navigation responses and exact
/// cull.go destination as the photo strip. Clicking the current stop can still
/// return to its landing frame; next still ends the sitting at its edge.
fn compact_stop_nav(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot) {
    if named_control(ui, "previous-stop", "‹", "Previous stop (Left)", false, Some(tr("Previous stop"))) {
        action(app, "cull.previousStop", json!({}));
    }
    current_stop_control(app, ui, s, false);
    if named_control(ui, "next-stop", "›", "Next stop (Right)", false, Some(tr("Next stop"))) {
        action(app, "cull.nextStop", json!({}));
    }
}
fn current_stop_control(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot, wide: bool) {
    let current = s.pos.stop.saturating_sub(1);
    let n = app.session.cull_run.as_ref().map_or(0, |c| c.run().stops().frames(current).len());
    let t = Tokens::get(ui.ctx());
    let label = if wide {
        format!("{} {} {} {}", tr("Group"), s.pos.stop, tr("of"), s.pos.stops)
    } else {
        format!("{} {}/{}", tr("Stop"), s.pos.stop, s.pos.stops)
    };
    let spoken = format!("{} {} · {n} {}", tr("Stop"), s.pos.stop, tr(if n == 1 { "photo" } else { "photos" }));
    let response = ui.add(
        egui::Button::new(RichText::new(label).size(12.0).strong().color(t.text))
            .fill(t.cell_selected)
            .stroke(egui::Stroke::new(1.5, selection_color(ui.ctx())))
            .corner_radius(6.0)
            .min_size(vec2(64.0, 30.0)),
    );
    crate::widgets::announce_cell(&response, &spoken, true);
    crate::widgets::register_response(format!("cull:stop:{}", s.pos.stop), response.rect, &response);
    if release_pointer_focus(&response.on_hover_text(spoken)).clicked() {
        action(app, "cull.go", json!({"stop":current}));
    }
}

fn can_split_before_frame(s: &Snapshot) -> bool {
    // The inferred temporal group is an editable review stop, not a
    // shutter event. Only offer a boundary after an earlier shown frame.
    s.why == Why::Burst && s.frames.iter().position(|f| f.id == s.target.photo).is_some_and(|i| i > 0)
}
fn split_before_frame(app: &mut LightcraftApp, displayed: Target) {
    // Structural changes must not execute a previously armed Return or
    // redirect a stale More-menu choice to another staged photo/library.
    app.cull_view.armed = None;
    if target(app) != Some(displayed) || !snapshot(app).is_some_and(|s| can_split_before_frame(&s)) {
        return;
    }
    action(app, "cull.splitStack", json!({"photo":displayed.photo}));
}
fn actions_menu(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot) {
    let menu = ui.menu_button(tr("More"), |ui| actions_menu_items(app, ui, s));
    crate::widgets::register_response("cull:more", menu.response.rect, &menu.response);
}
fn actions_menu_items(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot) {
    if can_split_before_frame(s) {
        let split = ui.button(tr("Split before this frame")).on_hover_text(tr("Make a new review stop here without changing flags"));
        crate::widgets::register_response("cull:split-before-frame", split.rect, &split);
        if release_pointer_focus(&split).clicked() {
            split_before_frame(app, s.target);
            ui.close();
        }
    }
    if app.session.cull_run.as_ref().is_some_and(|run| run.stack_updates_ready()) {
        if release_pointer_focus(&ui.button(tr("Refresh stacks")).on_hover_text(tr("Update discovered stacks, keeping decisions and your place")))
            .clicked()
        {
            action(app, "cull.refreshStacks", json!({}));
            ui.close();
        }
    } else if app.session.cull_run.as_ref().is_some_and(|run| run.clock_refresh_available())
        && release_pointer_focus(
            &ui.button(tr("Re-evaluate grouping")).on_hover_text(tr("Review retained clock protection; keep decisions and your place")),
        )
        .clicked()
    {
        action(app, "cull.refreshStacks", json!({}));
        ui.close();
    }
    for (id, text) in [
        ("cullView.pick", "Pick"),
        ("cullView.reject", "Reject"),
        ("cullView.clear", "Clear flag"),
        ("cullView.grid", "Stack grid"),
        ("cullView.compare", "Compare"),
        ("cullView.ab", "Side by side"),
        ("cullView.left", "Keep left"),
        ("cullView.right", "Keep right"),
        ("cullView.zoom", "Toggle zoom"),
        ("cullView.nextFace", "Next face"),
        ("cullView.details", "Photo details"),
        ("cullView.reads", "Reads panel"),
        ("cullView.backgroundFaces", "Background faces"),
        ("cullView.scope", "Change scope"),
        ("cullView.auto", "Auto-advance"),
        ("cullView.hints", "Key hints"),
    ] {
        if release_pointer_focus(&ui.button(keyed(app, text, id))).clicked() {
            let _ = keys::run(app, id);
            ui.close();
        }
    }
    ui.separator();
    ui.label(tr("Rating"));
    ui.horizontal_wrapped(|ui| {
        for n in 0..=5 {
            if release_pointer_focus(&ui.button(format!("{n}★"))).clicked() {
                let _ = keys::run(app, &format!("cullView.rate{n}"));
                ui.close();
            }
        }
    });
    ui.label(tr("Colour label"));
    for (id, text) in [
        ("cullView.red", "Red"),
        ("cullView.yellow", "Yellow"),
        ("cullView.green", "Green"),
        ("cullView.blue", "Blue"),
        ("cullView.purple", "Purple"),
        ("cullView.clearLabel", "Clear label"),
    ] {
        if release_pointer_focus(&ui.button(keyed(app, text, id))).clicked() {
            let _ = keys::run(app, id);
            ui.close();
        }
    }
}

fn companion_decisions(app: &LightcraftApp, id: PhotoId) -> Option<bool> {
    let catalog = &app.session.catalog;
    let companions = catalog.companions(id);
    let raw = catalog.photo(id)?;
    (!companions.is_empty())
        .then(|| companions.iter().filter_map(|id| catalog.photo(*id)).any(|p| (p.flag, p.rating, p.label) != (raw.flag, raw.rating, raw.label)))
}

fn clock_protection_detail(reason: lightcraft_cull::run::ClockProtection) -> &'static str {
    use lightcraft_cull::run::ClockProtection::*;
    match reason {
        Disagreement => "Recorded capture clocks disagree; other decisions stay unchanged.",
        PreviouslyDisagreed => "Prior clock evidence protected this group; other decisions stay unchanged.",
        UncertainScope => "Clock evidence unavailable; other decisions stay unchanged.",
    }
}

fn clock_protection_context(reason: lightcraft_cull::run::ClockProtection) -> &'static str {
    use lightcraft_cull::run::ClockProtection::*;
    match reason {
        Disagreement => "Capture clocks disagree · no bulk rejects",
        PreviouslyDisagreed => "Prior clock evidence · no bulk rejects",
        UncertainScope => "Clock evidence uncertain · no bulk rejects",
    }
}

fn keep_words(app: &LightcraftApp, s: &Snapshot) -> (String, String) {
    if requires_original_choice(app, s.target.photo) {
        let label = tr("Keep blocked");
        let reason = tr("Different original decisions. Open Exposure files or turn linked actions off to mark a file separately.");
        return (label.to_owned(), format!("{label}. {reason}"));
    }
    let Some(scope) = s.keep_scope else {
        let unknown = tr("Keep; stack decision scope unavailable");
        return if app.cull_view.armed == Some(s.target) {
            (tr("Waiting for image").to_owned(), format!("{}. {unknown}", tr("Waiting for image")))
        } else {
            (keyed(app, "Keep (scope unknown)", "cullView.start"), unknown.to_owned())
        };
    };
    let mut label = if s.bracket {
        tr("Keep bracket").to_owned()
    } else if scope.rejects > 0 {
        format!("{} {}", tr("Keep + reject"), scope.rejects)
    } else {
        tr("Keep").to_owned()
    };
    let mut name = tr(if scope.was_rejected { "Keep selected previously rejected exposure" } else { "Keep selected exposure" }).to_owned();
    if s.bracket && scope.bracket_siblings > 0 {
        name.push_str(&format!(
            " {} {} {}",
            tr("and pick"),
            scope.bracket_siblings,
            tr(if scope.bracket_siblings == 1 { "other shown undecided bracket exposure" } else { "other shown undecided bracket exposures" })
        ));
    } else if scope.rejects > 0 {
        name.push_str(&format!(
            " {} {} {}",
            tr("and reject"),
            scope.rejects,
            tr(if scope.rejects == 1 { "other shown undecided exposure" } else { "other shown undecided exposures" })
        ));
    }
    name.push_str(". ");
    if let Some(reason) = scope.clock_protection {
        name.push_str(tr(clock_protection_detail(reason)));
        if scope.exposure_variation {
            name.push(' ');
        }
    }
    if scope.exposure_variation {
        name.push_str(tr(if scope.exposure_protection_uncertain {
            "Exposure evidence uncertain; other decisions stay unchanged."
        } else {
            "Exposure variation; other decisions stay unchanged."
        }));
    } else if scope.clock_protection.is_none() {
        name.push_str(tr("Other existing decisions and hidden or protected exposures are left alone."));
    }
    name.push(' ');
    name.push_str(tr("Advance to the next stop."));
    if app.cull_view.armed == Some(s.target) {
        label = tr("Waiting for image").to_owned();
        name = format!("{}. {name}", tr("Waiting for image"));
    } else {
        let key = shortcut(app, "cullView.start");
        if !key.is_empty() {
            label.push_str(&format!("  {key}"));
            name.push_str(&format!(" ({key})"));
        }
    }
    (label, name)
}

/// The omitted singleton thumbnail used to disclose its current mark and
/// rating. Preserve the same exposure-level truth next to the actions, with
/// spoken words for the star glyph. Physical companion marks stay in Reads.
fn solitary_status(ui: &mut Ui, frame: &Frame) {
    let decision = tr(frame_decision(frame));
    let (visible, spoken) = if frame.stars == 0 {
        (decision.to_owned(), decision.to_owned())
    } else {
        let stars = frame.stars;
        (format!("{decision} · {stars}★"), format!("{decision} · {stars} {}", tr(if stars == 1 { "star" } else { "stars" })))
    };
    let t = Tokens::get(ui.ctx());
    let response = ui.add(egui::Label::new(RichText::new(visible).size(12.0).strong().color(t.text)).truncate()).on_hover_text(&spoken);
    crate::widgets::screen_reader_name(ui.ctx(), response.id, &spoken);
}

// Resolve the same Button styles that the real UI paints. Reserve the
// maximum across interaction states so overflow never moves merely on hover.
fn dock_button_styles(ui: &Ui, framed: bool) -> [egui::widget_style::AtomLayoutStyle; 4] {
    use egui::class::HasClasses as _;
    use egui::widget_style::{ButtonStyle, StyleArgs, WidgetState};

    let mut button = egui::Button::new("");
    if framed {
        // fill/stroke in named_control_size both force the frame class.
        button = button.frame(true);
    }
    // Query the provider directly: no sizing widgets, phantom hit IDs or
    // previous-frame response dependency.
    [WidgetState::Inactive, WidgetState::Hovered, WidgetState::Active, WidgetState::Noninteractive].map(|state| {
        let ButtonStyle { atom_layout } =
            ui.ctx().get_widget_style(&StyleArgs { classes: button.classes(), state, stack: ui.stack(), style: ui.style(), ctx: ui.ctx() });
        atom_layout
    })
}

// Measure the same one-text-atom button, including its resolved frame
// margins and explicit stroke override rather than guessing from characters.
fn dock_button_width(ui: &Ui, styles: &[egui::widget_style::AtomLayoutStyle], text: &str, min_width: f32, stroke_width: Option<f32>) -> f32 {
    let words = if stroke_width.is_some() { egui::WidgetText::from(RichText::new(text).size(13.0).strong()) } else { egui::WidgetText::from(text) };
    let mut width = min_width;
    for atom_layout in styles {
        let frame = if let Some(stroke) = stroke_width {
            atom_layout.frame.stroke(egui::Stroke::new(stroke, egui::Color32::TRANSPARENT))
        } else {
            atom_layout.frame
        };
        let galley = words.clone().into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, atom_layout.text_style.font_id.clone());
        width = width.max(atom_layout.min_size.x).max(galley.size().x + frame.total_margin().sum().x);
    }
    // Budget conservatively for subpixel allocation rounding.
    width.ceil()
}

fn dock_separator_width(ui: &Ui) -> f32 {
    use egui::widget_style::{SeparatorStyle, StyleArgs, WidgetState};
    let SeparatorStyle { spacing, .. } = ui.ctx().get_widget_style(&StyleArgs {
        classes: &egui::class::Classes::default(),
        state: WidgetState::Noninteractive,
        stack: ui.stack(),
        style: ui.style(),
        ctx: ui.ctx(),
    });
    spacing.ceil()
}

fn dock_key_control(app: &mut LightcraftApp, ui: &mut Ui, id: &str, text: &str, label: &str, compact: bool) {
    let full = compact.then(|| keyed(app, text, id));
    let tip = full.as_deref().unwrap_or(text);
    if named_control(ui, id.trim_start_matches("cullView."), label, tip, false, full.as_deref()) {
        let _ = keys::run(app, id);
    }
}

fn bottom(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot, dock: &StageDockLayout) {
    let notice = &dock.notice;
    let companion = dock.companion_fold.as_ref();
    let t = Tokens::get(ui.ctx());
    let grouped = grouped_stage(app, s);
    ui.spacing_mut().item_spacing.y = if grouped { 3.0 } else { 5.0 };
    let one_stop = s.pos.stops == 1;
    let solitary = solitary_stage(app, s);
    if grouped {
        sibling_strip(app, ui, s, false, false, companion, dock.prepared_decision_ready);
    } else if !one_stop {
        stop_strip(app, ui, s);
    }
    if companion.is_none() {
        companion_line(app, ui, s);
    }
    ui.horizontal(|ui| {
        let (mut label, name) = keep_words(app, s);
        // A blocked gesture remains an enabled refusal, but it is not a
        // positive decision. Keep its existing dock footprint and real hit.
        let blocked = requires_original_choice(app, s.target.photo);
        let mut skip = keyed(app, "Skip", "cullView.skip");
        let mut undo = keyed(app, "Undo", "cullView.undo");
        let reads = keyed(app, "Reads", "cullView.reads");
        let zoom = if app.cull_view.zoom { "Fit" } else { "100%" };
        let direct = [
            ("cullView.pick", "Pick"),
            ("cullView.reject", "Reject"),
            ("cullView.clear", "Clear"),
            ("cullView.compare", "Compare"),
            ("cullView.zoom", zoom),
        ];
        let direct_labels = direct.map(|(id, text)| keyed(app, text, id));
        let gap = ui.spacing().item_spacing.x;
        let available = ui.available_width();
        let named_styles = dock_button_styles(ui, true);
        let more_width = dock_button_width(ui, &dock_button_styles(ui, false), tr("More"), 0.0, None);
        let named_width = |text: &str| dock_button_width(ui, &named_styles, text, 36.0, Some(1.0));
        let mandatory_width = |keep: &str, skip: &str, undo: &str| {
            dock_button_width(ui, &named_styles, keep, 122.0, Some(if blocked { 1.0 } else { 0.0 }))
                + named_width(skip)
                + more_width
                + named_width(undo)
                + 3.0 * gap
        };
        let compact = mandatory_width(&label, &skip, &undo) > available;
        if compact {
            // Long key bindings/translated labels may need the space of the
            // visible shortcut suffixes. Keep every decision scope word and
            // retain the full names, tooltips and actual keyboard routes.
            let key = shortcut(app, "cullView.start");
            if !key.is_empty()
                && let Some(short) = label.strip_suffix(format!("  {key}").as_str())
            {
                label = short.to_owned();
            }
            skip = tr("Skip").to_owned();
            undo = tr("Undo").to_owned();
        }
        let mut spare = available - mandatory_width(&label, &skip, &undo);
        // Prefer the single inspector toggle before the coherent group of
        // five direct decisions/navigation controls. More already exposes
        // every one of these routes if they cannot fit.
        let reads_width = named_width(&reads) + gap;
        let show_reads = (grouped || multi_compare_reads(app, s)) && reads_width <= spare;
        if show_reads {
            spare -= reads_width;
        }
        if solitary {
            let frame = &s.frames[0];
            let decision = tr(frame_decision(frame));
            let words = if frame.stars == 0 { decision.to_owned() } else { format!("{decision} · {}★", frame.stars) };
            let galley = egui::WidgetText::from(RichText::new(words).size(12.0).strong()).into_galley(
                ui,
                Some(egui::TextWrapMode::Extend),
                f32::INFINITY,
                egui::TextStyle::Body,
            );
            spare -= galley.size().x.ceil() + gap;
        }
        let direct_width = direct_labels.iter().map(|text| named_width(text)).sum::<f32>() + dock_separator_width(ui) + 6.0 * gap;
        let show_direct = direct_width <= spare;

        if ui
            .push_id(keep_widget_key(app), |ui| {
                named_control_size(ui, "keep", &label, &name, !blocked, Some(&name), vec2(122.0, if grouped { 40.0 } else { 30.0 }))
            })
            .inner
        {
            commit_return(app);
        }
        dock_key_control(app, ui, "cullView.skip", "Skip", &skip, compact);
        if show_direct {
            ui.separator();
            for ((id, text), label) in direct.into_iter().zip(&direct_labels) {
                dock_key_control(app, ui, id, text, label, false);
            }
        }
        if show_reads {
            let name = format!("{} · {}", tr("Technical reads"), tr(if app.cull_view.reads { "Open" } else { "Closed" }));
            if named_control(ui, "reads-toggle", &reads, &name, false, Some(&name)) {
                let _ = keys::run(app, "cullView.reads");
            }
        }
        actions_menu(app, ui, s);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            dock_key_control(app, ui, "cullView.undo", "Undo", &undo, compact);
            if solitary {
                solitary_status(ui, &s.frames[0]);
            }
        });
    });
    ui.horizontal(|ui| {
        let done = s.counts.picked + s.counts.rejected;
        let p = if s.counts.photos == 0 { 0.0 } else { done as f32 / s.counts.photos as f32 };
        if one_stop || grouped {
            compact_stop_nav(app, ui, s);
        }
        let mut pos = format!("{} / {}", s.pos.photo, s.pos.photos);
        if solitary {
            pos.push_str(&format!("   ·   {}", tr("Single exposure")));
        }
        // Stop and frame are navigated in their photographic strips. Keep
        // their exact positions available without repeating both counters.
        let spoken = format!("{pos}   ·   {} {} / {}   ·   {} {} / {}", tr("Stop"), s.pos.stop, s.pos.stops, tr("Frame"), s.pos.frame, s.pos.frames);
        let response = ui.label(RichText::new(pos).size(12.0).strong()).on_hover_text(&spoken);
        crate::widgets::screen_reader_name(ui.ctx(), response.id, &spoken);
        let progress = egui::ProgressBar::new(p.clamp(0.0, 1.0)).desired_width(100.0).desired_height(5.0).fill(selection_color(ui.ctx()));
        ui.add(progress);
        ui.label(RichText::new(format!("{done}/{} {}", s.counts.photos, tr("decided"))).small().color(t.text_label));
        if ui.available_width() > 200.0 {
            let label = keyed(app, scope_name(s.scope), "cullView.scope");
            if control(ui, "scope", &label, "Change what is shown (S)", false) {
                action(app, "cull.scope", json!({}));
            }
            let label = keyed(app, if s.auto { "Auto on" } else { "Auto off" }, "cullView.auto");
            if control(ui, "auto", &label, "Toggle auto-advance (A)", false) {
                action(app, "cull.option", json!({"autoAdvance":!s.auto}));
            }
        }
        let filename = if solitary {
            s.captured.as_deref().and_then(|time| time.get(11..16)).map_or_else(|| s.frame_name.clone(), |time| format!("{} · {time}", s.frame_name))
        } else {
            s.frame_name.clone()
        };
        ui.add(egui::Label::new(RichText::new(&filename).size(11.0).color(t.text_dim)).truncate()).on_hover_text(&filename);
    });
    if let Some(row) = &notice.message {
        paint_compact_notice(ui, row);
    }
    if notice.hints {
        key_hints_line(app, ui);
    }
    // A control can create or clear a notice in this paint. Never put the
    // new words in the old, differently sized row; reserve them next pass.
    if notice.message.as_ref().map(|row| row.text.as_str()) != app.cull_view.message.as_deref() || notice.hints != app.cull_view.hints {
        ui.ctx().request_repaint();
    }
}

fn companion_words(ui: &Ui, mixed: bool) -> RichText {
    let t = Tokens::get(ui.ctx());
    let message = if mixed { "RAW+JPEG/HEIF · Mixed decisions" } else { "RAW+JPEG/HEIF · One exposure" };
    RichText::new(tr(message)).small().color(if mixed { t.caution } else { t.text_label })
}

fn register_companion_line(response: egui::Response) {
    let response = response
        .on_hover_text(tr("Both originals are retained. Mixed file decisions are not changed automatically; inspect individual files in Reads."));
    crate::widgets::register_response("cull:companions", response.rect, &response);
}

fn companion_line(app: &LightcraftApp, ui: &mut Ui, s: &Snapshot) {
    if let Some(mixed) = companion_decisions(app, PhotoId(s.target.photo)) {
        let words = companion_words(ui, mixed);
        register_companion_line(ui.label(words));
    }
}

fn reject_clipped_companion_fold(app: &mut LightcraftApp, ui: &Ui, fold: &CompactCompanionFold) {
    // Only the current root's actual clipped paint retires this layout
    // optimization. No stale/foreign/discarded paint can pin the fallback.
    if ui.ctx().viewport_id() == egui::ViewportId::ROOT && !ui.ctx().will_discard() {
        app.cull_view.compact_companion_rejected = Some(fold.context);
    }
    ui.ctx().request_repaint();
}

fn paint_folded_companion(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot, fold: &CompactCompanionFold, row: egui::Rect) {
    // A sibling click can retire the painted owner before we reach its
    // passive status. Never label a newly staged exposure with old marks.
    if app.ui.view != ViewMode::Cull
        || app.cull_view.mode != Mode::Stage
        || target(app) != Some(s.target)
        || companion_decisions(app, PhotoId(s.target.photo)) != Some(fold.mixed)
        || !fold.context.same_root(ui.ctx())
    {
        ui.ctx().request_repaint();
        return;
    }
    let Some(slot) = fold.strip.companion_slot(row, fold.galley.size()).filter(|slot| ui.clip_rect().contains_rect(*slot)) else {
        // Preflight cannot know every late host clip. Keep the next
        // identical upstream layout on the ordinary complete row rather
        // than repeatedly suppressing its status and spinning repaints.
        reject_clipped_companion_fold(app, ui, fold);
        return;
    };
    let mut status =
        ui.new_child(egui::UiBuilder::new().id_salt("compact-companion-matte").max_rect(slot).layout(egui::Layout::top_down(egui::Align::Min)));
    status.shrink_clip_rect(slot);
    let response = status.add(egui::Label::new(fold.galley.clone()));
    if !status.clip_rect().expand(1.0).contains_rect(response.rect) || !response.interact_rect.expand(1.0).contains_rect(response.rect) {
        reject_clipped_companion_fold(app, &status, fold);
        return;
    }
    crate::widgets::screen_reader_name(status.ctx(), response.id, fold.galley.text());
    register_companion_line(response);
}
fn key_hints_line(app: &mut LightcraftApp, ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    ui.horizontal(|ui| {
        for (id, label) in [
            ("cullView.previousStop", "Previous"),
            ("cullView.nextStop", "Next stop"),
            ("cullView.previousFrame", "Up"),
            ("cullView.nextFrame", "Down"),
            ("cullView.grid", "Stack grid"),
            ("cullView.ab", "Side by side"),
            ("cullView.reads", "Reads"),
            ("cullView.hints", "Keys"),
        ] {
            let key = shortcut(app, id);
            if !key.is_empty() && ui.available_width() > 64.0 {
                let r = ui.add(egui::Button::new(RichText::new(format!("{key}  {}", tr(label))).size(11.0).color(t.text_label)).frame(false));
                if release_pointer_focus(&r).clicked() {
                    let _ = keys::run(app, id);
                }
            }
        }
    });
}

fn wide_child(ui: &mut Ui, id: &'static str, rect: egui::Rect, layout: egui::Layout) -> Ui {
    let mut child = ui.new_child(egui::UiBuilder::new().id_salt(id).max_rect(rect).layout(layout));
    child.shrink_clip_rect(rect);
    child
}

fn wide_progress(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot, area: egui::Rect, overflow: bool, side: bool) {
    let p = crate::theme::ShellPalette::current(ui.ctx());
    let left = area.left() + 24.0;
    let width = (area.width() - 32.0).max(1.0);
    let line = |offset, height| egui::Rect::from_min_size(egui::pos2(left, area.top() + offset), vec2(width, height));
    let done = s.counts.picked + s.counts.rejected;
    let progress = if s.counts.photos == 0 { 0.0 } else { done as f32 / s.counts.photos as f32 };
    let pos = format!(
        "{} / {} · {} {} / {} · {} {} / {}",
        s.pos.photo,
        s.pos.photos,
        tr("Stop"),
        s.pos.stop,
        s.pos.stops,
        tr("Frame"),
        s.pos.frame,
        s.pos.frames
    );
    let compact = format!("{done}/{} {}", s.counts.photos, tr("decided"));
    let remaining = s.counts.photos.saturating_sub(done);
    let spoken = format!(
        "{compact} · {}% · {remaining} {} · {pos}",
        (progress * 100.0).round() as u32,
        tr(if remaining == 1 { "photograph left" } else { "photographs left" })
    );
    let mut count = wide_child(ui, "wide-count", line(12.0, 19.0), egui::Layout::top_down(egui::Align::Min));
    let tokens = Tokens::get(count.ctx());
    let label = if count.painter().layout_no_wrap(compact.clone(), tokens.semibold(13.0), p.text).size().x <= width {
        compact
    } else {
        format!("{done}/{}", s.counts.photos)
    };
    let r = count.add(egui::Label::new(RichText::new(label).font(tokens.semibold(13.0)).color(p.text)).truncate()).on_hover_text(&spoken);
    crate::widgets::screen_reader_name(count.ctx(), r.id, &spoken);
    let mut bar = wide_child(ui, "wide-progress", line(36.0, 5.0), egui::Layout::top_down(egui::Align::Min));
    bar.visuals_mut().extreme_bg_color = p.divider;
    bar.add(egui::ProgressBar::new(progress.clamp(0.0, 1.0)).desired_height(5.0).desired_width(width.min(152.0)).fill(p.accent));
    let mut scope_text = wide_child(ui, "wide-scope-context", line(45.0, 28.0), egui::Layout::top_down(egui::Align::Min));
    scope_text.spacing_mut().item_spacing.y = 0.0;
    let label = format!("{} {} · {} {}", s.frames.len(), tr("shown"), s.hidden, tr("hidden"));
    // A separate actual hidden-count card already says how many are omitted.
    // Keep the exact accessible combined scope without repeating its count.
    let visible = if s.hidden > 0 && !overflow { format!("{} {}", s.frames.len(), tr("shown")) } else { label.clone() };
    if !side || overflow {
        let response = scope_text.add(egui::Label::new(RichText::new(visible).size(11.0).color(p.muted)).truncate()).on_hover_text(&label);
        crate::widgets::screen_reader_name(scope_text.ctx(), response.id, &label);
    }
    if overflow {
        scope_text.add(
            egui::Label::new(RichText::new(format!("{} {} {}", tr("Scroll for all"), s.frames.len(), tr("frames"))).small().color(p.muted))
                .truncate(),
        );
    }
    let scope = egui::Rect::from_min_size(line(76.0, 30.0).min, vec2(width.min(124.0), 30.0));
    review_chrome::scope(app, ui, s, scope);
}

fn wide_group_navigation(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot, area: egui::Rect) {
    review_chrome::navigation(app, ui, s, area);
}

fn hidden_scope_card(ui: &mut Ui, s: &Snapshot, rect: egui::Rect) {
    let p = crate::theme::ShellPalette::current(ui.ctx());
    ui.painter().rect_filled(rect, 6.0, p.background.lerp_to_gamma(p.field, 0.55));
    ui.painter().rect_stroke(rect, 6.0, egui::Stroke::new(1.0, p.divider), egui::StrokeKind::Inside);
    let icon = egui::Rect::from_center_size(rect.center_top() + vec2(0.0, 20.0), vec2(18.0, 18.0));
    review_chrome::hidden_icon(ui.painter(), icon, p.muted);
    let inset = rect.shrink(5.0);
    let mut card = wide_child(ui, "wide-hidden-card", inset, egui::Layout::top_down(egui::Align::Center));
    card.add_space(26.0);
    let label = format!("{} {}", s.hidden, tr("hidden"));
    card.label(RichText::new(label).size(13.0).strong().color(p.text));
    if s.keep_scope.is_some() {
        card.label(RichText::new(tr("Left unchanged")).size(11.0).color(p.muted));
    }
}

fn wide_grouped_bottom(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot, side: bool) {
    let area = ui.available_rect_before_wrap();
    let t = Tokens::get(ui.ctx());
    let contact = egui::Rect::from_min_size(area.left_bottom() - vec2(0.0, 185.0), vec2(area.width(), 108.0));
    // Honest warnings/hints use the additional reserved area above the band,
    // rather than eating into the contact row or covering its actual hits.
    let notice = egui::Rect::from_min_max(area.left_top() + vec2(24.0, 2.0), egui::pos2(area.right() - 24.0, contact.top() - 2.0));
    if notice.is_positive() {
        let mut notices = wide_child(ui, "wide-status", notice, egui::Layout::top_down(egui::Align::Min));
        notices.spacing_mut().item_spacing.y = 2.0;
        if companion_decisions(app, PhotoId(s.target.photo)) == Some(true) {
            companion_line(app, &mut notices, s);
        }
        if let Some(status) = app.cull_view.message.as_deref() {
            notices.add(egui::Label::new(RichText::new(status).color(t.text_label).small()).truncate()).on_hover_text(status);
        }
        if app.cull_view.hints {
            key_hints_line(app, &mut notices);
        }
    }
    let mut strip = wide_child(ui, "wide-contact", contact, egui::Layout::top_down(egui::Align::Min));
    sibling_strip(app, &mut strip, s, true, side, None, false);
    let p = crate::theme::ShellPalette::current(ui.ctx());
    let divider = area.bottom() - 75.0;
    ui.painter().rect_filled(egui::Rect::from_min_max(egui::pos2(area.left(), divider), area.right_bottom()), 0.0, p.chrome);
    ui.painter().hline(area.x_range(), divider, egui::Stroke::new(1.0, p.divider));
    review_chrome::dock(app, ui, s, area, side);
}
