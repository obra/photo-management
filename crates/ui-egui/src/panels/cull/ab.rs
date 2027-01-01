//! Exact two-frame Review presentation. Owns no catalog selection or flags;
//! completed display proof and an exact down/up own each comparison gesture.
use super::{KeepScope, Mode, Snapshot, Target, action, back, keep_words, snapshot, source_mismatch};
use crate::{
    LightcraftApp,
    i18n::tr,
    theme::{ShellPalette, Tokens},
    widgets,
};
use egui::{Align2, Pos2, Rect, Ui, pos2, vec2};
use lightcraft_catalog::PhotoId;
use lightcraft_cull::run::Commit;
use lightcraft_preview::Hash128;
use serde_json::json;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Pair {
    target: Target,
    candidate: u64,
    revision: u64,
    workstation: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct ViewportKey([u32; 3]);

fn viewport_key(ctx: &egui::Context) -> ViewportKey {
    let size = ctx.content_rect().size();
    ViewportKey([size.x.to_bits(), size.y.to_bits(), ctx.pixels_per_point().to_bits()])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct InspectionKey {
    zoom: bool,
    center: [u32; 2],
}

fn inspection_key(app: &LightcraftApp) -> InspectionKey {
    let center = app.cull_view.center;
    InspectionKey { zoom: app.cull_view.zoom, center: [center.x.to_bits(), center.y.to_bits()] }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Proof {
    pair: Pair,
    candidate_stamp: Hash128,
    active_stamp: Hash128,
    keep_scope: Option<KeepScope>,
    bracket: bool,
    catalog_revision: u64,
    viewport: ViewportKey,
    inspection: InspectionKey,
    // Exact exposed plan IDs, using the canonical engine planner for
    // both choices. Counts alone cannot authorize a different sibling.
    active_plan: Option<Arc<Commit>>,
    candidate_plan: Option<Arc<Commit>>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Gesture {
    Stage,
    Pick,
    Keep,
}
#[derive(Default)]
pub(super) struct State {
    revision: u64,
    displayed: Option<Proof>,
    press: Option<(Proof, Gesture, Rect)>,
    return_press: Option<(Pair, ViewportKey, ReturnOwner, Rect)>,
    title_return_pass: Option<(u64, Pair)>,
    pub(super) reads: bool,
}
impl State {
    pub(super) fn invalidate(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.displayed = None;
        self.press = None;
        self.return_press = None;
        self.title_return_pass = None;
    }
}

pub(super) fn revision(app: &LightcraftApp) -> u64 {
    app.cull_view.ab.revision
}

pub(super) fn pair(app: &LightcraftApp, s: &Snapshot) -> Option<Pair> {
    if app.cull_view.mode != Mode::AB || s.target.photo == 0 {
        return None;
    }
    pair_for_target(app, s.target, s.frames.iter().map(|f| f.id))
}

fn pair_for_target(app: &LightcraftApp, target: Target, ids: impl Iterator<Item = u64>) -> Option<Pair> {
    let champion = app.cull_view.champion.filter(|id| *id != target.photo);
    let mut candidate = None;
    for id in ids.filter(|id| *id != target.photo) {
        candidate.get_or_insert(id);
        if champion.is_none() || champion == Some(id) {
            candidate = Some(id);
            break;
        }
    }
    Some(Pair { target, candidate: candidate?, revision: app.cull_view.ab.revision, workstation: app.ui.workstation_revision })
}

/// The title needs the same exact candidate as the body but never a second
/// materialization of its frame list or a calculated rejection plan.
fn navigation_pair(app: &LightcraftApp) -> Option<Pair> {
    if app.ui.view != crate::state::ViewMode::Cull || app.cull_view.mode != Mode::AB || covered(app) || source_mismatch(app) {
        return None;
    }
    let cull = app.session.cull_run.as_ref()?;
    let generation = app.session.library_generation();
    if app.cull_view.serial != cull.serial || app.cull_view.generation != generation {
        return None;
    }
    let photo = cull.staged().filter(|p| *p != 0)?;
    let run = cull.run();
    let ids = run
        .stops()
        .frames(run.place().stop as usize)
        .iter()
        .copied()
        .filter(|id| run.shows(*id) && app.session.catalog.photo(PhotoId(*id)).is_some());
    pair_for_target(app, Target { generation, run: cull.serial, photo }, ids)
}

/// Only replace Finish in a spacious real Review title. Compact and
/// non-paired screens retain their old title and body return controls.
pub(crate) fn title_return_context(app: &LightcraftApp, ui: &Ui) -> Option<Pair> {
    let screen = ui.ctx().content_rect();
    if !ui.is_enabled() || screen.width() < 1380.0 || screen.height() < 840.0 || ui.ctx().input(|i| i.viewport().visible() == Some(false)) {
        return None;
    }
    navigation_pair(app)
}

pub(super) fn covered(app: &LightcraftApp) -> bool {
    app.ui.dialog.is_some()
        || crate::library_open::blocks_input(app)
        || crate::panels::notices::blocks_input(app)
        || crate::panels::library_problem::blocks_dialog_input(app)
}

/// Retiring a pair also retires old legacy staged readiness. An AB→singleton
/// or modal roundtrip cannot borrow the other body's completed picture.
pub(super) fn retire(app: &mut LightcraftApp) {
    app.cull_view.ab.invalidate();
    app.cull_view.armed = None;
    app.cull_view.displayed = None;
    app.cull_view.displayed_ready = false;
}

/// At native input dispatch, old paint authority cannot survive a resize
/// (including a tiny body with no decisions), scale change, or hidden host.
pub(super) fn revoke_for_input(app: &mut LightcraftApp, ctx: &egui::Context) {
    if covered(app)
        || ctx.input(|i| i.viewport().visible() == Some(false))
        || app.cull_view.ab.displayed.as_ref().is_some_and(|proof| proof.viewport != viewport_key(ctx))
    {
        let owned = app.cull_view.ab.displayed.is_some() || app.cull_view.displayed_ready;
        retire(app);
        if owned && ctx.input(|i| i.viewport().visible() != Some(false)) {
            ctx.request_repaint();
        }
    }
}

fn current_snapshot(app: &LightcraftApp) -> Option<Snapshot> {
    if app.ui.view != crate::state::ViewMode::Cull || source_mismatch(app) || covered(app) {
        return None;
    }
    snapshot(app)
}
fn current(app: &LightcraftApp) -> Option<Pair> {
    pair(app, &current_snapshot(app)?)
}

fn exact_plans(app: &LightcraftApp, pair: Pair) -> (Option<Commit>, Option<Commit>) {
    let Some(run) = &app.session.cull_run else { return (None, None) };
    (run.plan_for(&app.session.catalog, pair.target.photo), run.plan_for(&app.session.catalog, pair.candidate))
}

pub(super) fn matches_current(app: &LightcraftApp, proof: &Proof) -> bool {
    let Some(s) = current_snapshot(app) else { return false };
    if pair(app, &s) != Some(proof.pair)
        || app.session.catalog.revision != proof.catalog_revision
        || s.save_problem.is_some()
        || s.keep_scope != proof.keep_scope
        || s.bracket != proof.bracket
        || inspection_key(app) != proof.inspection
    {
        return false;
    }
    let (active, candidate) = exact_plans(app, proof.pair);
    active.as_ref() == proof.active_plan.as_deref() && candidate.as_ref() == proof.candidate_plan.as_deref()
}
pub(super) fn matches_presentation(app: &LightcraftApp, ctx: &egui::Context, proof: &Proof) -> bool {
    proof.viewport == viewport_key(ctx) && matches_current(app, proof)
}

fn valid(app: &LightcraftApp, proof: &Proof) -> bool {
    matches_current(app, proof)
        && app.session.cull_seen_stamp(PhotoId(proof.pair.candidate)) == Some(proof.candidate_stamp)
        && app.session.cull_seen_stamp(PhotoId(proof.pair.target.photo)) == Some(proof.active_stamp)
}

pub(super) fn completed(app: &mut LightcraftApp, ctx: &egui::Context, proof: Option<Proof>) {
    let next = proof.filter(|p| p.viewport == viewport_key(ctx) && valid(app, p));
    if app.cull_view.ab.displayed != next {
        if app.cull_view.ab.displayed.is_some() {
            // The event targets for the retiring proof must never be
            // reusable after an unpresented or different viewport.
            retire(app);
            ctx.request_repaint();
            return;
        }
        app.cull_view.ab.displayed = next;
        app.cull_view.ab.press = None;
        ctx.request_repaint();
    }
}

pub(super) fn ready(app: &LightcraftApp) -> bool {
    app.cull_view.ab.displayed.as_ref().is_some_and(|proof| valid(app, proof))
}

/// The singleton legacy route retains its original Stage gates, but not a
/// stale pair's presentation after a scope change.
pub(super) fn ready_or_single(app: &LightcraftApp) -> bool {
    if app.cull_view.mode != Mode::AB {
        return true;
    }
    !covered(app) && ((snapshot(app).is_some_and(|s| pair(app, &s).is_none()) && app.cull_view.ab.displayed.is_none()) || ready(app))
}

fn active_plan_for_commit(app: &LightcraftApp) -> Option<Arc<Commit>> {
    if covered(app) || source_mismatch(app) {
        return None;
    }
    let s = snapshot(app)?;
    if pair(app, &s).is_none() {
        if app.cull_view.ab.displayed.is_some() || s.keep_scope.is_none() || s.save_problem.is_some() {
            return None;
        }
        return app.session.cull_run.as_ref()?.plan_for(&app.session.catalog, s.target.photo).map(Arc::new);
    }
    let proof = app.cull_view.ab.displayed.as_ref().filter(|p| valid(app, p) && p.keep_scope.is_some())?;
    proof.active_plan.clone()
}

pub(super) fn active_expected_plan(app: &LightcraftApp) -> Option<serde_json::Value> {
    serde_json::to_value(active_plan_for_commit(app)?.as_ref()).ok()
}

/// The candidate shortcut requires the exact presented candidate's own
/// canonical plan. A missing plan is a refusal, never an inferred scope.
/// A currently presented blocked choice deserves a specific refusal, not a
/// suggestion that waiting could make the missing decision plan available.
pub(super) fn original_choice_blocked(app: &LightcraftApp, left: bool) -> bool {
    if let Some(pair) = current(app) {
        return app.cull_view.ab.displayed.as_ref().is_some_and(|p| valid(app, p))
            && super::requires_original_choice(app, if left { pair.candidate } else { pair.target.photo });
    }
    app.cull_view.mode == Mode::AB
        && !covered(app)
        && !source_mismatch(app)
        && super::target(app).is_some_and(|t| super::requires_original_choice(app, t.photo))
}

pub(super) fn keep_choice(app: &LightcraftApp, left: bool) -> Option<(u64, serde_json::Value)> {
    if let Some(pair) = current(app) {
        let proof = app.cull_view.ab.displayed.as_ref().filter(|p| valid(app, p))?;
        let (id, plan) = if left { (pair.candidate, &proof.candidate_plan) } else { (pair.target.photo, &proof.active_plan) };
        let plan = plan.as_ref().filter(|p| p.keep == id)?;
        return Some((id, serde_json::to_value(plan.as_ref()).ok()?));
    }
    let s = snapshot(app)?;
    // Legacy one-frame left/right both chose the one actual staged frame.
    // Require its completed Stage-quality presentation, never duplicate it.
    if app.cull_view.mode == Mode::AB
        && pair(app, &s).is_none()
        && !covered(app)
        && !source_mismatch(app)
        && app.cull_view.ab.displayed.is_none()
        && s.keep_scope.is_some()
        && s.save_problem.is_none()
        && app.cull_view.displayed == Some(s.target)
        && app.cull_view.displayed_ready
        && app.session.cull_seen_decision(PhotoId(s.target.photo))
    {
        Some((s.target.photo, active_expected_plan(app)?))
    } else {
        None
    }
}

#[cfg(test)]
pub(super) fn test_completed_presentation(app: &LightcraftApp) -> Option<super::Presentation> {
    let proof = app.cull_view.ab.displayed.clone()?;
    Some(super::Presentation {
        context: Some(proof.pair.target),
        workstation_revision: proof.pair.workstation,
        ab_revision: Some(proof.pair.revision),
        ab: Some(proof),
        ..Default::default()
    })
}

#[cfg(test)]
pub(super) fn test_forget_group_plan(app: &mut LightcraftApp) {
    if let Some(proof) = &mut app.cull_view.ab.displayed {
        proof.keep_scope = None;
        proof.active_plan = None;
    }
}

// The near-full desktop worktable can match the reference anchors. Smaller
// or inspector-constrained bodies keep their existing responsive geometry.
fn reference_wide(inner: Rect) -> bool {
    inner.width() >= 1320.0 && inner.height() >= 780.0
}

fn button(
    ui: &mut Ui,
    rect: Rect,
    identity: (&str, impl std::hash::Hash + std::fmt::Debug),
    text: &str,
    spoken: &str,
    enabled: bool,
    primary: bool,
) -> egui::Response {
    let (id, salt) = identity;
    let palette = ShellPalette::current(ui.ctx());
    let mut child = ui.new_child(
        egui::UiBuilder::new().id_salt(("ab-control", salt)).max_rect(rect).layout(egui::Layout::centered_and_justified(egui::Direction::TopDown)),
    );
    child.shrink_clip_rect(rect);
    let response = child.add_enabled(
        enabled,
        egui::Button::new(egui::RichText::new(text).size(if rect.height() >= 44.0 { 14.0 } else { 13.0 }).color(if primary {
            palette.on_accent
        } else {
            palette.text
        }))
        .fill(if primary { palette.accent } else { palette.control })
        .stroke(egui::Stroke::new(1.0, palette.divider))
        .corner_radius(6.0)
        .truncate()
        .min_size(rect.size()),
    );
    widgets::screen_reader_name(ui.ctx(), response.id, spoken);
    widgets::register_response(format!("cull:ab-{id}"), response.rect, &response);
    if let Some(legacy) = match id {
        "pick-active" => Some("cull:pick"),
        "keep" => Some("cull:keep"),
        _ => None,
    } {
        widgets::register_response(legacy, response.rect, &response);
    }
    response.on_hover_text(spoken)
}

fn identity(p: Pair) -> (u64, u64, u64, u64, u64, u64) {
    (p.target.generation, p.target.run, p.target.photo, p.candidate, p.revision, p.workstation)
}

/// In a batched host click, the first primary release must follow the down.
/// A stale up followed by a fresh down is not a complete new click. AX
/// activation is handled separately by the exact response ID.
pub(super) fn ordered_pointer_click(response: &egui::Response) -> bool {
    let ctx = &response.ctx;
    let order = ctx.input(|input| {
        let mut down = None;
        for event in &input.events {
            if let egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, .. } = event {
                if *pressed {
                    if down.is_some() {
                        return None;
                    }
                    down = Some(*pos);
                } else {
                    return down.map(|start| (start, *pos));
                }
            }
        }
        None
    });
    order.is_some_and(|(down, up)| {
        response.interact_rect.contains(down)
            && response.interact_rect.contains(up)
            && ctx.layer_id_at(down) == Some(response.layer_id)
            && ctx.input(|i| i.pointer.button_clicked(egui::PointerButton::Primary))
    })
}

fn activate(app: &mut LightcraftApp, response: &egui::Response, proof: &Proof, gesture: Gesture) -> bool {
    if !response.enabled()
        || response.ctx.will_discard()
        || proof.viewport != viewport_key(&response.ctx)
        || app.cull_view.ab.displayed.as_ref() != Some(proof)
    {
        return false;
    }
    let pressed = response.ctx.input(|i| i.pointer.primary_pressed());
    if !(pressed || response.clicked()) || !valid(app, proof) {
        return false;
    }
    if pressed && !response.clicked() && response.is_pointer_button_down_on() {
        app.cull_view.ab.press = Some((proof.clone(), gesture, response.interact_rect));
    }
    if !response.clicked() {
        return false;
    }
    let owns = !widgets::pointer_clicked(response)
        || app.cull_view.ab.press.as_ref().is_some_and(|(prior, action, hit)| prior == proof && *action == gesture && *hit == response.interact_rect)
        || ordered_pointer_click(response);
    if owns {
        app.cull_view.ab.press = None;
    }
    owns
}

// SDK's ID salt includes the real plan tuple, not just the count. Borrow
// exact IDs; there is no new content hashing or independently computed plan.
#[derive(Debug, Hash)]
struct PlanSalt<'a> {
    stop: u32,
    keep: u64,
    was_rejected: bool,
    also_kept: &'a [u64],
    exposures: &'a [u64],
    reject: &'a [u64],
    left_out: &'a [u64],
    single: bool,
    exposure_variation: bool,
    exposure_protection_uncertain: bool,
    clock_protection: Option<lightcraft_cull::run::ClockProtection>,
    protection_ticket: Option<&'a str>,
}

fn plan_identity(plan: Option<&Commit>) -> Option<PlanSalt<'_>> {
    plan.map(|p| PlanSalt {
        stop: p.stop,
        keep: p.keep,
        was_rejected: p.was_rejected,
        also_kept: &p.also_kept,
        exposures: &p.exposures,
        reject: &p.reject,
        left_out: &p.left_out,
        single: p.single,
        exposure_variation: p.exposure_variation,
        exposure_protection_uncertain: p.exposure_protection_uncertain,
        clock_protection: p.clock_protection,
        protection_ticket: p.protection_ticket.as_deref(),
    })
}

fn decision(app: &mut LightcraftApp, ui: &mut Ui, pair: Pair, rect: Rect, gesture: Gesture, labels: (&str, &str), displayed: Option<&Proof>) -> bool {
    let id = match gesture {
        Gesture::Stage => "stage-candidate",
        Gesture::Pick => "pick-active",
        Gesture::Keep => "keep",
    };
    // This is a receipt for the *refusal*, not a fallback decision plan.
    let blocked_keep = gesture == Gesture::Keep && super::requires_original_choice(app, pair.target.photo);
    let proof = displayed.filter(|p| gesture != Gesture::Keep || blocked_keep || (p.keep_scope.is_some() && p.active_plan.is_some()));
    let salt = proof.map(|p| {
        (
            p.candidate_stamp,
            p.active_stamp,
            p.keep_scope,
            p.bracket,
            p.catalog_revision,
            p.viewport,
            p.inspection,
            plan_identity(p.active_plan.as_deref()),
            plan_identity(p.candidate_plan.as_deref()),
        )
    });
    let (text, spoken) = labels;
    let response = button(ui, rect, (id, (identity(pair), gesture, salt)), text, spoken, proof.is_some(), gesture == Gesture::Keep && !blocked_keep);
    let activated = proof.is_some_and(|p| activate(app, &response, p, gesture));
    super::release_pointer_focus(&response);
    if activated && blocked_keep {
        super::original_choice_refusal(app);
        return false;
    }
    activated
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ReturnOwner {
    Title,
    Body,
    Tiny,
}

fn title_owns_return(app: &LightcraftApp, ui: &Ui, pair: Pair) -> bool {
    app.cull_view.ab.title_return_pass == Some((ui.ctx().cumulative_pass_nr(), pair))
}

/// One real navigation response, scoped to the pair, viewport, actual
/// owner and geometry. This is not a photo decision and needs no image
/// proof; it still cannot borrow a down or an AX target from a retired UI.
fn return_control(app: &mut LightcraftApp, ui: &mut Ui, rect: Rect, pair: Pair, owner: ReturnOwner) -> bool {
    let viewport = viewport_key(ui.ctx());
    let geometry = [rect.left().to_bits(), rect.top().to_bits(), rect.width().to_bits(), rect.height().to_bits()];
    let live = ui.is_enabled()
        && !covered(app)
        && !ui.is_sizing_pass()
        && !craft::ui::runtime::measure::active(ui.ctx())
        && ui.ctx().input(|i| i.viewport().visible() != Some(false));
    let response =
        button(ui, rect, ("return", (identity(pair), &viewport, owner, geometry)), tr("Return to frame"), tr("Return to frame"), live, false);
    if owner == ReturnOwner::Title && response.enabled() && live {
        app.cull_view.ab.title_return_pass = Some((ui.ctx().cumulative_pass_nr(), pair));
    }
    let pressed = ui.ctx().input(|i| i.pointer.primary_pressed());
    if !response.enabled() || !live || ui.ctx().will_discard() || !(pressed || response.clicked()) || navigation_pair(app) != Some(pair) {
        return false;
    }
    if pressed && !response.clicked() && response.is_pointer_button_down_on() {
        app.cull_view.ab.return_press = Some((pair, viewport, owner, response.interact_rect));
    }
    if !response.clicked() {
        return false;
    }
    let owns =
        !widgets::pointer_clicked(&response)
            || app.cull_view.ab.return_press.as_ref().is_some_and(|(old, size, old_owner, hit)| {
                *old == pair && *size == viewport && *old_owner == owner && *hit == response.interact_rect
            })
            || ordered_pointer_click(&response);
    super::release_pointer_focus(&response);
    if owns {
        app.cull_view.ab.return_press = None;
        back(app);
    }
    owns
}

pub(crate) fn draw_title_return(app: &mut LightcraftApp, ui: &mut Ui, rect: Rect, pair: Pair) {
    // An earlier real shell task may have changed the route in this pass.
    if title_return_context(app, ui) == Some(pair) {
        return_control(app, ui, rect, pair, ReturnOwner::Title);
    }
}

fn header(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot, pair: Pair, inner: Rect, top: f32) -> bool {
    let palette = ShellPalette::current(ui.ctx());
    let t = Tokens::get(ui.ctx());
    let width = inner.width();
    let back_rect = Rect::from_min_size(pos2(inner.right() - 164.0, top + 8.0), vec2(164.0, 34.0));
    let wide = reference_wide(inner);
    let heading = pos2(inner.left(), top + if wide { 14.0 } else { 8.0 });
    ui.painter().text(heading, Align2::LEFT_TOP, tr("Compare two frames"), t.semibold(if wide { 21.0 } else { 22.0 }), palette.text);
    // At the reference subtitle baseline the real linked/detail controls
    // occupy the same row. Clip the run name before the linked label.
    let title_top = top + if wide { 51.0 } else { 38.0 };
    let title_right = if wide {
        let linked_width = ui.painter().layout_no_wrap(tr("Linked view").to_owned(), t.font(13.0), palette.muted).size().x;
        (back_rect.left() - 176.0 - 14.0 - linked_width - 12.0).max(inner.left() + 1.0)
    } else {
        back_rect.left() - 8.0
    };
    let title_width = if wide { (title_right - inner.left()).max(1.0) } else { (width - 180.0).max(1.0) };
    let title_painter = ui.painter().with_clip_rect(Rect::from_min_max(pos2(inner.left(), title_top), pos2(title_right, title_top + 21.0)));
    let line = widgets::one_line(&title_painter, &s.name, t.font(13.0), palette.muted, title_width);
    title_painter.galley(pos2(inner.left(), title_top), line, palette.muted);
    if !title_owns_return(app, ui, pair) && return_control(app, ui, back_rect, pair, ReturnOwner::Body) {
        return false;
    }
    let zoom_rect = back_rect.translate(vec2(-176.0, 45.0));
    let reads_rect = back_rect.translate(vec2(0.0, 45.0));
    let linked =
        ui.painter().text(pos2(zoom_rect.left() - 14.0, zoom_rect.center().y), Align2::RIGHT_CENTER, tr("Linked view"), t.font(13.0), palette.muted);
    let linked_label = ui.interact(linked, ui.scope_id().with("ab-linked"), egui::Sense::hover());
    linked_label.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, tr("Both pictures follow the same normalized region")));
    let zoom = if app.cull_view.zoom { tr("Fit") } else { tr("Inspect detail") };
    let r = button(ui, zoom_rect, ("zoom", (identity(pair), "zoom")), zoom, zoom, true, false);
    if super::release_pointer_focus(&r).clicked() && !ui.ctx().will_discard() {
        app.cull_view.zoom = !app.cull_view.zoom;
        app.cull_view.armed = None;
        retire(app);
        return false;
    }
    let reads_label = if app.cull_view.ab.reads { tr("Hide Reads") } else { tr("Reads") };
    let r = button(ui, reads_rect, ("reads", (identity(pair), "reads")), reads_label, reads_label, true, false);
    if super::release_pointer_focus(&r).clicked() && !ui.ctx().will_discard() {
        app.cull_view.ab.reads = !app.cull_view.ab.reads;
        retire(app);
        return false;
    }
    true
}

struct PanePicture<'a> {
    id: u64,
    active: bool,
    area: Rect,
    zoom: bool,
    uv: Rect,
    detail: Option<Rect>,
    pic: Option<&'a super::pictures::Painted>,
    wide: bool,
}

fn pane(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot, pane: PanePicture<'_>) -> Option<super::pictures::ComparisonPaint> {
    let PanePicture { id, active, area, zoom, uv, detail, pic, wide } = pane;
    let frame = s.frames.iter().find(|f| f.id == id)?;
    let p = ShellPalette::current(ui.ctx());
    let text = format!("{:02} / {}", frame.index + 1, tr(if active { "Active frame" } else { "Candidate" }));
    let color = if active { p.active } else { p.text };
    let t = Tokens::get(ui.ctx());
    let heading = ui.painter().text(area.left_top() - vec2(0.0, if wide { 14.0 } else { 8.0 }), Align2::LEFT_BOTTOM, &text, t.semibold(15.0), color);
    let response = ui.interact(heading, ui.scope_id().with(("ab-pane-heading", id)), egui::Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, format!("{text}, {}", frame.name)));
    widgets::screen_reader_name(ui.ctx(), response.id, &format!("{text}, {}", frame.name));
    let rendered = super::pictures::comparison_image(app, ui, id, area, zoom, uv, pic);
    if active {
        let border = if wide { Rect::from_min_max(area.min - vec2(0.0, 3.0), area.max + vec2(0.0, 2.0)) } else { area.expand(2.0) };
        ui.painter().rect_stroke(
            border,
            if wide { 4.0 } else { 3.0 },
            egui::Stroke::new(if wide { 2.0 } else { 1.5 }, p.accent),
            egui::StrokeKind::Inside,
        );
    }
    if let Some(region) = detail {
        let crop = Rect::from_min_size(area.left_bottom() + vec2(8.0, 14.0), vec2(90.0, 90.0));
        super::pictures::comparison_excerpt(ui, id, crop, region, pic);
        let x = crop.right() + 16.0;
        let caption = if pic.is_some_and(|pic| pic.decision_ready()) { tr("Matching region") } else { tr("Region unavailable") };
        ui.painter().text(pos2(x, crop.top() + if wide { 22.0 } else { 20.0 }), Align2::LEFT_CENTER, caption, t.font(14.0), p.text);
        let line = widgets::one_line(ui.painter(), &frame.name, t.font(if wide { 13.0 } else { 12.0 }), p.muted, (area.right() - x).max(1.0));
        ui.painter().galley(pos2(x, crop.top() + 38.0), line, p.muted);
        if pic.is_some_and(|pic| pic.decision_ready()) {
            ui.painter().text(pos2(x, crop.top() + 72.0), Align2::LEFT_CENTER, tr("Preview crop"), t.font(12.0), p.muted);
        }
    } else {
        let filename = widgets::one_line(ui.painter(), &frame.name, t.font(12.0), p.muted, area.width());
        ui.painter().galley(pos2(area.left(), area.bottom() + 12.0), filename, p.muted);
    }
    rendered
}

/// Convert a real hit within a painted pane (including a zoomed crop) to
/// normalized image coordinates. Never derive a point from empty matte.
fn point_in_photo(p: &super::pictures::ComparisonPaint, at: Pos2) -> Pos2 {
    let offset = at - p.fitted.min;
    let x = (offset.x / p.fitted.width()).clamp(0.0, 1.0);
    let y = (offset.y / p.fitted.height()).clamp(0.0, 1.0);
    p.uv.min + vec2(x * p.uv.width(), y * p.uv.height())
}

fn inspect_pane(app: &mut LightcraftApp, ui: &mut Ui, pair: Pair, id: u64, paint: &super::pictures::ComparisonPaint) -> bool {
    if paint.stamp.is_none() || covered(app) || ui.ctx().will_discard() {
        return false;
    }
    // Keep an in-progress drag across its own successive presentation
    // revisions, while a different frame, run or workspace gets a new ID.
    let salt = (pair.target.generation, pair.target.run, pair.target.photo, pair.candidate, pair.workstation, id);
    let response = ui.interact(paint.fitted, ui.scope_id().with(("ab-inspection", salt)), egui::Sense::click_and_drag());
    let name = tr("Inspect matching region");
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    widgets::screen_reader_name(ui.ctx(), response.id, name);
    super::release_pointer_focus(&response);
    let old = inspection_key(app);
    let scroll = if response.hovered() { ui.input(|i| i.smooth_scroll_delta.y) } else { 0.0 };
    if response.dragged() && app.cull_view.zoom {
        let delta = ui.input(|i| i.pointer.delta());
        app.cull_view.center =
            paint.uv.center() - vec2(delta.x / paint.fitted.width() * paint.uv.width(), delta.y / paint.fitted.height() * paint.uv.height());
    } else if response.double_clicked() {
        app.cull_view.zoom = !app.cull_view.zoom;
        if let Some(at) = response.interact_pointer_pos() {
            app.cull_view.center = point_in_photo(paint, at);
        }
    } else if scroll.abs() > 0.5 && (scroll > 0.0) != app.cull_view.zoom {
        app.cull_view.zoom = scroll > 0.0;
        if let Some(at) = response.hover_pos() {
            app.cull_view.center = point_in_photo(paint, at);
        }
    } else if response.clicked() {
        if response.clicked_by(egui::PointerButton::Primary) {
            if let Some(at) = response.interact_pointer_pos() {
                app.cull_view.center = point_in_photo(paint, at);
            }
        } else {
            // Native keyboard/AX activation can toggle the same linked
            // inspection without depending on a mouse location.
            app.cull_view.zoom = !app.cull_view.zoom;
        }
    }
    let c = app.cull_view.center;
    app.cull_view.center = pos2(c.x.clamp(0.0, 1.0), c.y.clamp(0.0, 1.0));
    inspection_key(app) != old
}

fn reference_footer_widths(ui: &Ui, inner: Rect, keep_label: &str) -> Option<[f32; 3]> {
    if !reference_wide(inner) {
        return None;
    }
    let p = ShellPalette::current(ui.ctx());
    let t = Tokens::get(ui.ctx());
    let measure = |label: &str, minimum: f32| (ui.painter().layout_no_wrap(label.to_owned(), t.font(14.0), p.text).size().x + 16.0).max(minimum);
    let widths = [measure(keep_label, 215.0), measure(tr("Pick active"), 125.0), measure(tr("Stage candidate"), 125.0)];
    // Widen for real translated/scope text rather than truncate critical
    // action scope to the illustrative reference's fixed English widths.
    (widths.iter().sum::<f32>() + 142.0 <= inner.width()).then_some(widths)
}

fn footer(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot, pair: Pair, inner: Rect) {
    let p = ShellPalette::current(ui.ctx());
    let t = Tokens::get(ui.ctx());
    let (keep_label, keep_spoken) = keep_words(app, s);
    let widths = reference_footer_widths(ui, inner, &keep_label);
    let wide = widths.is_some();
    let [keep_width, pick_width, stage_width] = widths.unwrap_or([212.0, 142.0, 150.0]);
    let y = inner.bottom() - if wide { 96.0 } else { 62.0 };
    ui.painter().hline(inner.x_range(), y - if wide { 18.0 } else { 15.0 }, egui::Stroke::new(1.0, p.divider));
    let at = |right: f32, w: f32| Rect::from_min_size(pos2(right - w, y), vec2(w, if wide { 44.0 } else { 42.0 }));
    let gap = if wide { 11.0 } else { 12.0 };
    let keep = at(inner.right(), keep_width);
    let pick = at(keep.left() - gap, pick_width);
    let stage = at(pick.left() - gap, stage_width);
    let Some(frame) = s.frames.iter().find(|f| f.id == s.target.photo) else { return };
    let count = format!("{} {:02}", tr("Active frame"), frame.index + 1);
    if stage.left() - inner.left() > 110.0 {
        ui.painter().text(pos2(inner.left(), y + if wide { 13.0 } else { 21.0 }), Align2::LEFT_CENTER, count, t.font(14.0), p.text);
    }
    let candidate = s.frames.iter().find(|f| f.id == pair.candidate).map_or("", |f| f.name.as_str());
    let stage_name = format!("{}: {candidate}", tr("Stage candidate, without deciding"));
    let pick_name = format!("{}: {}", tr("Pick active frame only"), frame.name);
    let keep_name = format!("{keep_spoken} {}", frame.name);
    // One exact-plan validation for all three widgets in this paint.
    // Revalidate again on the actual native press/click before activation.
    let displayed = app.cull_view.ab.displayed.as_ref().filter(|p| p.viewport == viewport_key(ui.ctx()) && valid(app, p)).cloned();
    if decision(app, ui, pair, stage, Gesture::Stage, (tr("Stage candidate"), &stage_name), displayed.as_ref()) {
        app.cull_view.champion = Some(pair.target.photo);
        action(app, "cull.go", json!({"photo":pair.candidate}));
        return;
    }
    if decision(app, ui, pair, pick, Gesture::Pick, (tr("Pick active"), &pick_name), displayed.as_ref()) {
        action(app, "cull.pick", json!({}));
        return;
    }
    if decision(app, ui, pair, keep, Gesture::Keep, (&keep_label, &keep_name), displayed.as_ref()) {
        action(app, "cull.commit", json!({}));
    }
}

fn warnings(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot, pair: Pair, inner: Rect) -> Option<f32> {
    let p = ShellPalette::current(ui.ctx());
    let t = Tokens::get(ui.ctx());
    let mut y = inner.top();
    if let Some(problem) = &s.save_problem {
        let line = widgets::one_line(ui.painter(), problem, t.font(13.0), t.caution, inner.width());
        let at = pos2(inner.left(), y + 5.0);
        let r = Rect::from_min_size(at, line.size());
        ui.painter().galley(at, line, t.caution);
        ui.interact(r, ui.scope_id().with("ab-save-problem"), egui::Sense::hover()).on_hover_text(problem);
        y += 28.0;
    }
    if s.stack_updates_ready {
        ui.painter().text(pos2(inner.left(), y + 16.0), Align2::LEFT_CENTER, tr("Stack updates ready"), t.font(13.0), p.text);
        let rect = Rect::from_min_size(pos2(inner.right() - 160.0, y + 2.0), vec2(160.0, 30.0));
        let response = button(
            ui,
            rect,
            ("refresh", (identity(pair), "refresh")),
            tr("Refresh stacks"),
            tr("Update discovered stacks, keeping decisions and your place"),
            true,
            false,
        );
        if super::release_pointer_focus(&response).clicked() && !ui.ctx().will_discard() {
            action(app, "cull.refreshStacks", json!({}));
            return None;
        }
        y += 36.0;
    }
    Some(y)
}

pub(super) fn show(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot, pair: Pair) {
    let outer = ui.available_rect_before_wrap();
    let palette = ShellPalette::current(ui.ctx());
    ui.painter().rect_filled(outer, 0.0, palette.background);
    let pad = if outer.width() >= 1320.0 { 28.0 } else { 16.0 };
    let inner = outer.shrink2(vec2(pad, 0.0));
    let Some(top) = warnings(app, ui, s, pair, inner) else { return };
    if inner.width() < 588.0 || outer.bottom() - top < 340.0 {
        // At minimum supported window dimensions no actionable comparison
        // should be painted outside the viewport. Escape still returns.
        if app.cull_view.ab.displayed.is_some() || app.cull_view.ab.press.is_some() || app.cull_view.displayed_ready {
            retire(app);
        }
        ui.painter().text(inner.center(), Align2::CENTER_CENTER, tr("Enlarge window to compare"), Tokens::get(ui.ctx()).font(14.0), palette.text);
        let home = Rect::from_center_size(inner.center() + vec2(0.0, 36.0), vec2(156.0, 36.0));
        if !title_owns_return(app, ui, pair) {
            return_control(app, ui, home, pair, ReturnOwner::Tiny);
        }
        return;
    }
    if !header(app, ui, s, pair, inner, top) {
        return;
    }
    let wide = reference_wide(inner);
    let content_top = top + if wide { 121.0 } else { 112.0 };
    let with_regions = outer.height() >= 780.0 && inner.width() >= 940.0;
    let content_bottom = outer.bottom() - if with_regions { 240.0 } else { 108.0 };
    let mid = inner.center().x;
    let left = Rect::from_min_max(pos2(inner.left(), content_top), pos2(mid - 10.0, content_bottom));
    let right = Rect::from_min_max(pos2(mid + 10.0, content_top), pos2(inner.right(), content_bottom));
    ui.painter().vline(
        mid,
        (content_top - if wide { 36.0 } else { 24.0 })
            ..=(content_bottom
                + if wide && with_regions {
                    126.0
                } else if with_regions {
                    108.0
                } else {
                    34.0
                }),
        egui::Stroke::new(1.0, palette.divider),
    );
    let zoom = app.cull_view.zoom;
    let candidate = super::pictures::comparison_prepare(app, ui, pair.candidate, zoom);
    let active = super::pictures::comparison_prepare(app, ui, pair.target.photo, zoom);
    let textures = [candidate.as_ref(), active.as_ref()];
    let uv = super::pictures::comparison_window(ui, textures, left, zoom, app.cull_view.center);
    let center = if zoom { uv.center() } else { app.cull_view.center };
    let detail = with_regions.then(|| super::pictures::comparison_region(textures, center));
    let candidate_paint =
        pane(app, ui, s, PanePicture { id: pair.candidate, active: false, area: left, zoom, uv, detail, pic: candidate.as_ref(), wide });
    let active_paint =
        pane(app, ui, s, PanePicture { id: pair.target.photo, active: true, area: right, zoom, uv, detail, pic: active.as_ref(), wide });
    // Input is evaluated after painting both with the same immutable region.
    // A change retires the previous exact decision authority; the next paint
    // must complete the two newly framed images before the footer can act.
    let changed = candidate_paint.as_ref().is_some_and(|p| inspect_pane(app, ui, pair, pair.candidate, p))
        || active_paint.as_ref().is_some_and(|p| inspect_pane(app, ui, pair, pair.target.photo, p));
    if changed {
        retire(app);
        app.cull_view.presentation.ab = None;
        app.cull_view.presentation.stage = Some((pair.target, false));
        app.canvas_rect = Some(left.union(right));
        footer(app, ui, s, pair, inner);
        ui.ctx().request_repaint();
        return;
    }
    let candidate_stamp = candidate_paint.and_then(|p| p.stamp);
    let active_stamp = active_paint.and_then(|p| p.stamp);
    let proof = candidate_stamp.zip(active_stamp).map(|(candidate_stamp, active_stamp)| {
        let (active_plan, candidate_plan) = exact_plans(app, pair);
        Proof {
            pair,
            candidate_stamp,
            active_stamp,
            keep_scope: s.keep_scope,
            bracket: s.bracket,
            catalog_revision: app.session.catalog.revision,
            viewport: viewport_key(ui.ctx()),
            inspection: inspection_key(app),
            active_plan: active_plan.map(Arc::new),
            candidate_plan: candidate_plan.map(Arc::new),
        }
    });
    if app.cull_view.ab.displayed.is_some() && app.cull_view.ab.displayed != proof {
        // Retire the response identity even if the same stamps and plan
        // later return. This frame cannot establish its old revision anew.
        retire(app);
        app.cull_view.presentation.ab = None;
        app.cull_view.presentation.stage = Some((pair.target, false));
        app.canvas_rect = Some(left.union(right));
        footer(app, ui, s, pair, inner);
        ui.ctx().request_repaint();
        return;
    }
    app.cull_view.presentation.stage = Some((pair.target, proof.is_some()));
    app.cull_view.presentation.ab = proof;
    app.canvas_rect = Some(left.union(right));
    footer(app, ui, s, pair, inner);
    if !ui.input(|i| i.pointer.primary_down()) {
        app.cull_view.ab.press = None;
    }
}
