//! Continuous Review Board and backlog. Only an exact fully painted row may be applied.
use super::{Mode, State, action, command, contextual};
use crate::{LightcraftApp, i18n::tr, theme::Tokens};
use egui::{FontId, Rect, RichText, Stroke, StrokeKind, Ui, vec2};
use lightcraft_catalog::PhotoId;
use lightcraft_cull::run::Mark;
use serde_json::{Value, json};
use std::collections::BTreeSet;

const MIN_WINDOW_ROWS: usize = 6;
const MAX_WINDOW_ROWS: usize = 100;
const WIDE_STRIDE: f64 = 252.0;
const NARROW_STRIDE: f64 = 378.0;
const SCROLLBAR: f32 = 16.0;

/// Viewport coordinates never grow with an egui rectangle. Logical scroll
/// uses f64 even at a million stacks; each painted row has a local f32 rect.
pub(super) struct Viewport {
    scroll: f64,
    stride: f64,
    height: f64,
    area: Option<Rect>,
    shell_size: Option<egui::Vec2>,
    revision: u64,
    complete: BTreeSet<u32>,
    follow: bool,
    dragging: bool,
}

impl Default for Viewport {
    fn default() -> Self {
        Self {
            scroll: 0.0,
            stride: WIDE_STRIDE,
            height: 0.0,
            area: None,
            shell_size: None,
            revision: 0,
            complete: BTreeSet::new(),
            follow: false,
            dragging: false,
        }
    }
}

impl Viewport {
    pub(super) fn invalidate(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.complete.clear();
    }

    fn geometry(&mut self, area: Rect, shell_size: egui::Vec2) {
        if self.area != Some(area) || self.shell_size != Some(shell_size) {
            self.invalidate();
            let stride = if area.width() - 16.0 >= WIDE_STRIP { WIDE_STRIDE } else { NARROW_STRIDE };
            self.scroll = self.scroll / self.stride * stride;
            self.stride = stride;
            self.height = f64::from(area.height().max(1.0));
            self.area = Some(area);
            self.shell_size = Some(shell_size);
        }
    }

    fn scroll_to(&mut self, offset: f64, total: usize) {
        let next = offset.clamp(0.0, (total as f64 * self.stride - self.height).max(0.0));
        if self.scroll != next {
            self.scroll = next;
            self.invalidate();
        }
    }

    fn window(&self, total: usize) -> (usize, usize) {
        let first = (self.scroll / self.stride).floor() as usize;
        let count = ((self.height + self.scroll % self.stride) / self.stride).ceil() as usize;
        (first.min(total.saturating_sub(1)), count.clamp(MIN_WINDOW_ROWS, MAX_WINDOW_ROWS))
    }

    fn row_rect(&self, area: Rect, index: usize) -> Rect {
        let y = (index as f64 * self.stride - self.scroll) as f32;
        Rect::from_min_size(area.left_top() + vec2(0.0, y), vec2(area.width(), self.stride as f32 - 10.0))
    }

    fn follow_row(&mut self, index: usize, total: usize) {
        let top = index as f64 * self.stride;
        let bottom = top + self.stride;
        let scroll = if top < self.scroll || self.height < self.stride {
            top
        } else if bottom > self.scroll + self.height {
            bottom - self.height
        } else {
            self.scroll
        };
        self.scroll_to(scroll, total);
        self.follow = false;
    }
}

pub(super) fn ticket(app: &LightcraftApp) -> Option<(u64, u64)> {
    if app.cull_view.mode != Mode::Board {
        return None;
    }
    Some((app.cull_view.board["window"].as_u64()?, app.cull_view.board_viewport.revision))
}

/// Input precedes paint. Revoke yesterday's full-row proof before a
/// Return in the same native event batch as a resize or scrollbar gesture.
pub(super) fn revoke_for_input(app: &mut LightcraftApp, ctx: &egui::Context, events: &[egui::Event]) {
    let viewport_changed = app.cull_view.board_viewport.shell_size != Some(ctx.content_rect().size());
    let rail = crate::control::widget_rect(app, "cull:board:scrollbar");
    let primary_down = ctx.input(|i| i.pointer.primary_down());
    let scroll = events.iter().any(|event| match event {
        egui::Event::MouseWheel { .. } => true,
        egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, .. } => rail.is_some_and(|r| r.contains(*pos)),
        egui::Event::PointerMoved(pos) if primary_down => rail.is_some_and(|r| r.contains(*pos)),
        _ => false,
    });
    if viewport_changed || scroll || app.cull_view.board_viewport.dragging {
        app.cull_view.board_viewport.invalidate();
    }
}

fn replace_board(app: &mut LightcraftApp, value: Value) {
    if app.cull_view.board["window"] != value["window"] {
        app.cull_view.board_viewport.invalidate();
    }
    app.cull_view.board = value;
}

/// The host calls this only after a completed, non-discarded actual paint.
/// OnScreen from the engine is historical within a window; the current
/// physical viewport is an additional local authority boundary.
pub(super) fn completed(app: &mut LightcraftApp, painted: (u64, u64), rows: Vec<(u32, Vec<u64>)>) -> bool {
    if ticket(app) != Some(painted) {
        return false;
    }
    let prior = std::mem::take(&mut app.cull_view.board_viewport.complete);
    let mut current = BTreeSet::new();
    for (stop, frames) in rows {
        if frames.iter().any(|id| !app.session.cull_seen_decision(PhotoId(*id))) {
            continue;
        }
        let present = app.cull_view.board["rows"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|row| row["stop"] == stop && row["frames"] == json!(frames) && row["onScreen"] == true);
        if prior.contains(&stop) && present {
            current.insert(stop);
            continue;
        }
        let p = contextual(app, json!({"stop":stop,"frames":frames,"window":painted.0,"requireDecisionQuality":true}));
        if let Ok(reply) = app.run("cull.boardSeen", p) {
            if reply["window"].as_u64() != Some(painted.0) {
                replace_board(app, reply);
                return true;
            }
            if reply["rows"].as_array().into_iter().flatten().any(|row| row["stop"] == stop && row["onScreen"] == true) {
                current.insert(stop);
            }
            replace_board(app, reply);
        }
    }
    let changed = prior != current;
    if ticket(app) == Some(painted) {
        app.cull_view.board_viewport.complete = current;
    }
    changed
}

/// Quiet secondary controls and one clear primary action, using the same
/// contrast-qualified tokens as the rest of the workstation.
pub(super) fn control(ui: &mut Ui, id: &str, text: &str, tip: &str, enabled: bool, primary: bool) -> bool {
    control_named(ui, id, text, tip, enabled, primary, tr(tip))
}

fn control_named(ui: &mut Ui, id: &str, text: &str, tip: &str, enabled: bool, primary: bool, spoken: &str) -> bool {
    let t = Tokens::get(ui.ctx());
    let (fill, ink, border) = if primary && enabled {
        let (fill, ink) =
            if id.starts_with("cull:board:") { super::selection_colors(t, ui.visuals().dark_mode) } else { (t.photo_accent_fill, t.photo_mark) };
        (fill, ink, fill)
    } else {
        (t.button, t.text, t.button_border)
    };
    let label = RichText::new(tr(text)).color(ink).strong();
    let b = egui::Button::new(label).min_size(vec2(0.0, 32.0)).corner_radius(6.0).fill(fill).stroke(Stroke::new(1.0, border));
    // A virtual row may move to another viewport slot, and its status
    // labels may change. Its real button must keep the same AX identity.
    let response = if id.starts_with("cull:board:") {
        let scope = ui.scope_id().with(("board-control", id));
        ui.scope_builder(egui::UiBuilder::new().scope_id(scope), |ui| ui.add_enabled(enabled, b)).inner
    } else {
        ui.push_id(id, |ui| ui.add_enabled(enabled, b)).inner
    };
    let response = crate::widgets::named(response, spoken).on_hover_text(tr(tip));
    crate::widgets::register_response(id, response.rect, &response);
    enabled && super::release_pointer_focus(&response).clicked() && !ui.ctx().will_discard()
}

fn section(ui: &mut Ui, title: &str, detail: String) {
    let t = Tokens::get(ui.ctx());
    ui.label(RichText::new(tr(title)).size(23.0).strong().color(t.text));
    ui.label(RichText::new(detail).size(13.0).color(t.text_dim));
}

fn num(v: &Value, key: &str) -> u64 {
    v[key].as_u64().unwrap_or_default()
}
fn seen(app: &LightcraftApp, row: &Value) -> usize {
    ids(row).iter().filter(|&&id| app.session.cull_seen_decision(PhotoId(id))).count()
}
fn ready(app: &LightcraftApp, row: &Value) -> bool {
    let frames = ids(row);
    let keeps = keep(row);
    let material_change = app.session.cull_run.as_ref().is_some_and(|run| {
        frames.iter().any(|id| match run.run().mark(*id) {
            Some(Mark::Pick) | None => false,
            Some(Mark::Reject) => keeps.contains(id),
            Some(Mark::None) => (row["exposureVariation"] != true && row["clockProtection"].is_null()) || keeps.contains(id),
        })
    });
    row["oversized"].is_null()
        && fully_painted(app, row)
        && row["onScreen"] == true
        && !keeps.is_empty()
        && !frames.is_empty()
        && seen(app, row) == frames.len()
        && material_change
}

/// The existing decision and a board keep are distinct things. A prior pick
/// is protected by the engine; a prior reject may have been explicitly chosen
/// for a new keep, but is still a reject until the row commits.
fn tile_status(actual: Option<Mark>, selected: bool, proposed: bool, chosen: bool) -> (&'static str, &'static str) {
    match actual {
        Some(Mark::Pick) => ("Picked", "Already picked · protected"),
        Some(Mark::Reject) if selected => ("Reject → Keep", "Previously rejected · keep chosen"),
        Some(Mark::Reject) => ("Rejected", "Rejected"),
        Some(Mark::None) if selected && proposed && !chosen => ("Proposed", "Proposed keep"),
        Some(Mark::None) if selected => ("Keep", "Selected keep"),
        Some(Mark::None) => ("Undecided", "Undecided · not selected"),
        None => ("Unknown", "Decision state unavailable"),
    }
}

const GAP: f32 = 8.0;
const MIN_HEIGHT: f32 = 118.0;
const MAX_HEIGHT: f32 = 198.0;
const COMPACT_MAX_HEIGHT: f32 = 174.0;
const STRIP_METADATA: f32 = 170.0;
const STRIP_GUTTER: f32 = 14.0;
// Child placement/size is rounded by egui before interaction and painting.
// Give the real subclip a little physical slack inside the logical row,
// never a tolerance in the completed-row containment check.
const STRIP_PAINT_PAD: f32 = 2.0;
const WIDE_STRIP: f32 = 730.0;

#[derive(Debug)]
struct ContactSheet {
    start: usize,
    widths: Vec<f32>,
    height: f32,
}
impl ContactSheet {
    fn complete(&self, n: usize) -> bool {
        self.start == 0 && n > 0 && self.widths.len() == n
    }
}

fn tile_width(aspect: f32, height: f32) -> f32 {
    (aspect.clamp(0.55, 2.2) * height).clamp(96.0, 300.0)
}

/// Keep a comfortable decision-sized strip. Fit all frames if possible;
/// otherwise show a contiguous window around the keyboard cursor. A window
/// is never treated as a fully presented row.
fn contact_sheet(aspects: &[f32], available: f32, cursor: usize) -> ContactSheet {
    contact_sheet_at_height(aspects, available, cursor, MAX_HEIGHT)
}

fn contact_sheet_at_height(aspects: &[f32], available: f32, cursor: usize, maximum: f32) -> ContactSheet {
    let measure = |span: &[f32], h: f32| span.iter().map(|&a| tile_width(a, h)).sum::<f32>() + GAP * span.len().saturating_sub(1) as f32;
    let mut start = 0;
    let mut end = aspects.len();
    if measure(aspects, MIN_HEIGHT) > available {
        if aspects.is_empty() || available < 96.0 {
            return ContactSheet { start: 0, widths: vec![], height: MIN_HEIGHT };
        }
        start = cursor.min(aspects.len() - 1);
        end = start + 1;
        if measure(&aspects[start..end], MIN_HEIGHT) > available {
            return ContactSheet { start, widths: vec![], height: MIN_HEIGHT };
        }
        // Grow the window without skipping a frame, preferring capture order.
        loop {
            if end < aspects.len() && measure(&aspects[start..=end], MIN_HEIGHT) <= available {
                end += 1;
            } else if start > 0 && measure(&aspects[start - 1..end], MIN_HEIGHT) <= available {
                start -= 1;
            } else {
                break;
            }
        }
    }
    let span = &aspects[start..end];
    let mut low = MIN_HEIGHT;
    let mut high = maximum;
    for _ in 0..10 {
        let mid = (low + high) * 0.5;
        if measure(span, mid) <= available {
            low = mid;
        } else {
            high = mid;
        }
    }
    ContactSheet { start, widths: span.iter().map(|&a| tile_width(a, low)).collect(), height: low }
}
/// A row paints only its actual content span. Sparse groups do not occupy
/// the whole desktop with a large decorative card. The fixed logical slot
/// still governs clipping and completed-paint authority.
struct StripLayout {
    left: f32,
    content_width: f32,
    wide: bool,
    sheet: ContactSheet,
}

fn strip_paint_clip(row_clip: Rect, child: Rect) -> Rect {
    row_clip.intersect(child.expand(STRIP_PAINT_PAD))
}

fn strip_layout(aspects: &[f32], available: f32, cursor: usize) -> StripLayout {
    let available = available.max(0.0);
    let wide = available >= WIDE_STRIP;
    let sheet = if wide {
        contact_sheet(aspects, available - STRIP_METADATA - STRIP_GUTTER, cursor)
    } else {
        contact_sheet_at_height(aspects, available, cursor, COMPACT_MAX_HEIGHT)
    };
    let pictures = sheet.widths.iter().sum::<f32>() + GAP * sheet.widths.len().saturating_sub(1) as f32;
    let content_width = if wide { STRIP_METADATA + STRIP_GUTTER + pictures.max(230.0) } else { pictures.max(280.0) }.min(available);
    StripLayout { left: (available - content_width) * 0.5, content_width, wide, sheet }
}

pub(super) fn open(app: &mut LightcraftApp) {
    let p = contextual(app, json!({}));
    if let Some(reply) = command(app, "cull.boardWindow", p) {
        if app.cull_view.board["window"].is_null()
            || app.cull_view.board["totalRows"] != reply["totalRows"]
            || app.cull_view.board["firstRow"] != reply["firstRow"]
        {
            let first = num(&reply, "firstRow") as usize;
            app.cull_view.board_cursor = (first, 0);
            app.cull_view.board_viewport.scroll = first as f64 * app.cull_view.board_viewport.stride;
        }
        replace_board(app, reply);
    }
}

fn ids(row: &Value) -> Vec<u64> {
    row["frames"].as_array().into_iter().flatten().filter_map(Value::as_u64).collect()
}
fn keep(row: &Value) -> BTreeSet<u64> {
    row["keep"].as_array().into_iter().flatten().filter_map(Value::as_u64).collect()
}
fn at(app: &LightcraftApp, index: usize) -> Option<Value> {
    let first = num(&app.cull_view.board, "firstRow") as usize;
    app.cull_view.board["rows"].as_array()?.get(index.checked_sub(first)?).cloned()
}
fn choose(app: &mut LightcraftApp, id: u64, only: bool) {
    let params = contextual(app, json!({"photo":id,"window":app.cull_view.board["window"],"requireDecisionQuality":true}));
    let command_id = if only { "cull.boardKeepOnly" } else { "cull.boardToggle" };
    if let Some(reply) = command(app, command_id, params) {
        replace_board(app, reply);
    }
}

fn open_stack(app: &mut LightcraftApp, id: u64) {
    action(app, "cull.go", json!({"photo":id}));
    app.cull_view.board_viewport.invalidate();
    app.cull_view.mode = Mode::Stage;
}

fn open_oversized_stack(app: &mut LightcraftApp, stop: u64) {
    if super::source_mismatch(app) {
        return;
    }
    let p = contextual(app, json!({"stop":stop}));
    if command(app, "cull.go", p).is_some_and(|reply| reply["moved"] == "to") {
        app.cull_view.board_viewport.invalidate();
        app.cull_view.mode = Mode::Stage;
    }
}

pub(super) fn key(app: &mut LightcraftApp, key: egui::Key) -> bool {
    let total = num(&app.cull_view.board, "totalRows") as usize;
    if total == 0 {
        return false;
    }
    let (mut r, mut f) = app.cull_view.board_cursor;
    r = r.min(total - 1);
    let n = at(app, r).map_or(0, |row| ids(&row).len());
    let old = (r, f);
    match key {
        egui::Key::ArrowLeft | egui::Key::H => f = f.saturating_sub(1),
        egui::Key::ArrowRight | egui::Key::L => f = (f + 1).min(n.saturating_sub(1)),
        egui::Key::ArrowUp | egui::Key::K => r = r.saturating_sub(1),
        egui::Key::ArrowDown | egui::Key::J => r = (r + 1).min(total - 1),
        egui::Key::PageUp => {
            r = r.saturating_sub((app.cull_view.board_viewport.height / app.cull_view.board_viewport.stride).floor().max(1.0) as usize)
        }
        egui::Key::PageDown => {
            r = (r + (app.cull_view.board_viewport.height / app.cull_view.board_viewport.stride).floor().max(1.0) as usize).min(total - 1)
        }
        egui::Key::Home => r = 0,
        egui::Key::End => r = total - 1,
        egui::Key::Space => {
            if let Some(row) = at(app, r).filter(|row| fully_painted(app, row))
                && let Some(id) = ids(&row).get(f)
            {
                choose(app, *id, false);
            }
        }
        egui::Key::Num1
        | egui::Key::Num2
        | egui::Key::Num3
        | egui::Key::Num4
        | egui::Key::Num5
        | egui::Key::Num6
        | egui::Key::Num7
        | egui::Key::Num8
        | egui::Key::Num9 => {
            let index = match key {
                egui::Key::Num1 => 0,
                egui::Key::Num2 => 1,
                egui::Key::Num3 => 2,
                egui::Key::Num4 => 3,
                egui::Key::Num5 => 4,
                egui::Key::Num6 => 5,
                egui::Key::Num7 => 6,
                egui::Key::Num8 => 7,
                _ => 8,
            };
            if let Some(row) = at(app, r).filter(|row| fully_painted(app, row))
                && let Some(id) = ids(&row).get(index).copied()
            {
                f = index;
                choose(app, id, true);
            }
        }
        egui::Key::G => {
            if let Some(row) = at(app, r) {
                let stop = num(&row, "stop");
                if row["oversized"].as_u64().is_some() {
                    if crate::control::widget_hit(app, &format!("cull:board:open:{stop}")).is_some_and(|hit| hit.enabled) {
                        open_oversized_stack(app, stop);
                    }
                } else if let Some(id) = ids(&row).get(f)
                    && crate::control::widget_hit(app, &format!("cull:board:{stop}:{id}")).is_some()
                {
                    open_stack(app, *id);
                }
            }
        }
        _ => return false,
    }
    if old != (r, f) {
        // A changed input focus is not the prior completed row, even when
        // it remains inside the materialized engine window.
        app.cull_view.board_viewport.invalidate();
        app.cull_view.board_viewport.follow = true;
    }
    app.cull_view.board_cursor = (r, f);
    true
}

fn fully_painted(app: &LightcraftApp, row: &Value) -> bool {
    row["stop"].as_u64().and_then(|n| u32::try_from(n).ok()).is_some_and(|stop| app.cull_view.board_viewport.complete.contains(&stop))
}

fn apply_row(app: &mut LightcraftApp, row: &Value) {
    if !ready(app, row) {
        app.cull_view.set_unowned_message(Some(tr("Review the whole row first").into()));
        return;
    }
    let p = contextual(
        app,
        json!({
            "stop":row["stop"],"frames":row["frames"],"keep":row["keep"],
            "window":app.cull_view.board["window"],"requireDecisionQuality":true,
            "exposureVariation":row["exposureVariation"].as_bool().unwrap_or(false),
            "exposureProtectionUncertain":row["exposureProtectionUncertain"].as_bool().unwrap_or(false),
            "clockProtection":row["clockProtection"],
            "protectionTicket":row["protectionTicket"]
        }),
    );
    if let Some(reply) = command(app, "cull.boardCommitRow", p) {
        if !reply["leftAlone"].as_array().is_none_or(Vec::is_empty) {
            app.cull_view.set_unowned_message(Some(tr("Protected file decisions left unchanged").into()));
        }
        replace_board(app, reply);
        app.cull_view.board_viewport.invalidate();
    }
}

pub(super) fn commit(app: &mut LightcraftApp) {
    if let Some(row) = at(app, app.cull_view.board_cursor.0) {
        apply_row(app, &row);
    }
}

fn scrollbar(app: &mut LightcraftApp, ui: &mut Ui, rail: Rect, total: usize) {
    let v = &mut app.cull_view.board_viewport;
    let content = total as f64 * v.stride;
    let max = (content - v.height).max(0.0);
    let t = Tokens::get(ui.ctx());
    let track = rail.shrink2(vec2(4.0, 2.0));
    ui.painter().rect_filled(track, 4.0, t.inset);
    let extent = (f64::from(track.height()) * (v.height / content.max(1.0)).min(1.0)).max(18.0).min(f64::from(track.height()));
    let range = (f64::from(track.height()) - extent).max(0.0);
    let share = if max > 0.0 { v.scroll / max } else { 0.0 };
    let thumb = Rect::from_min_size(track.left_top() + vec2(0.0, (range * share) as f32), vec2(track.width(), extent as f32));
    ui.painter().rect_filled(thumb, 4.0, t.thumb);
    let response =
        ui.interact(rail, egui::Id::unique(("cull-board-scrollbar", app.cull_view.generation, app.cull_view.serial)), egui::Sense::click_and_drag());
    crate::widgets::register_response("cull:board:scrollbar", rail, &response);
    v.dragging = response.is_pointer_button_down_on() || response.dragged();
    if v.dragging {
        v.complete.clear();
    }
    if !ui.ctx().will_discard()
        && (response.clicked() || response.dragged())
        && let Some(pos) = response.interact_pointer_pos()
        && range > 0.0
    {
        let fraction = ((f64::from(pos.y - track.top()) - extent * 0.5) / range).clamp(0.0, 1.0);
        v.follow = false;
        let before = v.scroll;
        v.scroll_to(max * fraction, total);
        if v.scroll != before {
            ui.ctx().request_repaint();
        }
    }
}

pub(super) fn show(app: &mut LightcraftApp, ui: &mut Ui) {
    // Refresh bounded row material (marks/recommendations/picture proof).
    // Logical virtual position is unchanged by draft/decision/Undo.
    let p = contextual(app, json!({}));
    match app.run("cull.boardWindow", p) {
        Ok(reply) => {
            if app.cull_view.board["totalRows"] != reply["totalRows"] || app.cull_view.board["firstRow"] != reply["firstRow"] {
                let first = num(&reply, "firstRow") as usize;
                app.cull_view.board_cursor = (first, 0);
                app.cull_view.board_viewport.scroll = first as f64 * app.cull_view.board_viewport.stride;
            }
            replace_board(app, reply);
        }
        Err(error) => {
            app.cull_view.board_viewport.invalidate();
            app.cull_view.board = Value::Null;
            app.cull_view.set_unowned_message(Some(error));
        }
    }
    let total = num(&app.cull_view.board, "totalRows") as usize;
    let t = Tokens::get(ui.ctx());
    egui::Frame::NONE.fill(t.chrome).inner_margin(egui::Margin::symmetric(16, 8)).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        crate::widgets::announce_region(ui, egui::accesskit::Role::Toolbar, tr("Review board controls"));
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr("Review board")).size(22.0).strong().color(t.text));
            ui.label(RichText::new(format!("{total} {}", tr("stacks"))).color(t.text_dim));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if control(ui, "cull:board:back", "Back to stack", "Back to staged stack (Esc)", true, false) {
                    app.cull_view.board_viewport.invalidate();
                    app.cull_view.mode = Mode::Stage;
                }
                if control(ui, "cull:board:undo", "Undo", "Undo review decision (Backspace)", true, false) {
                    command(app, "edit.undo", json!({}));
                    app.cull_view.board_viewport.invalidate();
                }
            });
        });
        if let Some(msg) = app.cull_view.message.as_ref() {
            ui.add(egui::Label::new(RichText::new(msg).color(t.caution)).truncate());
        }
    });
    if app.cull_view.mode != Mode::Board {
        return;
    }
    if total == 0 {
        egui::Frame::NONE.fill(t.canvas).inner_margin(egui::Margin::same(24)).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.vertical_centered(|ui| {
                ui.add_space(28.0);
                let title = if app.cull_view.board.is_null() { "Review board unavailable" } else { "No stacks to review" };
                ui.label(RichText::new(tr(title)).size(20.0).strong());
                ui.add_space(10.0);
                if control(ui, "cull:board:emptyBack", "Return to culling", "Back to staged stack (Esc)", true, true) {
                    app.cull_view.board_viewport.invalidate();
                    app.cull_view.mode = Mode::Stage;
                }
            });
        });
        return;
    }
    let full = ui.available_rect_before_wrap();
    let content = Rect::from_min_max(full.min + vec2(14.0, 4.0), full.max - vec2(SCROLLBAR + 12.0, 6.0));
    if !content.is_positive() {
        app.cull_view.board_viewport.invalidate();
        return;
    }
    let rail = Rect::from_min_max(egui::pos2(full.right() - SCROLLBAR, content.top()), egui::pos2(full.right(), content.bottom()));
    ui.painter().rect_filled(full, 0.0, t.canvas);
    app.cull_view.board_viewport.geometry(content, ui.ctx().content_rect().size());
    let wheel = crate::panels::grid::wheel_step(ui, egui::Id::unique("cull-board-wheel"), content, content.height(), false);
    let cursor = app.cull_view.board_cursor.0.min(total - 1);
    {
        let v = &mut app.cull_view.board_viewport;
        if wheel.y != 0.0 && !ui.ctx().will_discard() {
            v.follow = false;
            v.scroll_to(v.scroll - f64::from(wheel.y), total);
        } else if v.follow {
            v.follow_row(cursor, total);
        } else {
            v.scroll_to(v.scroll, total);
        }
    }
    scrollbar(app, ui, rail, total);
    let (first, count) = app.cull_view.board_viewport.window(total);
    let expected = count.min(total.saturating_sub(first));
    if num(&app.cull_view.board, "firstRow") as usize != first || app.cull_view.board["rows"].as_array().map_or(0, Vec::len) != expected {
        let p = contextual(app, json!({"firstRow":first,"rows":count}));
        let Ok(reply) = app.run("cull.boardWindow", p) else {
            app.cull_view.board_viewport.invalidate();
            return;
        };
        replace_board(app, reply);
    }
    app.cull_view.board_cursor.0 = cursor;
    if let Some(row) = at(app, cursor) {
        app.cull_view.board_cursor.1 = app.cull_view.board_cursor.1.min(ids(&row).len().saturating_sub(1));
    }
    app.cull_view.presentation.board_window = ticket(app);
    let rows = app.cull_view.board["rows"].as_array().cloned().unwrap_or_default();
    let _ = ui.allocate_exact_size(full.size(), egui::Sense::hover());
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(content));
    child.set_clip_rect(content.intersect(ui.clip_rect()));
    crate::widgets::register(&child, "cull:board:scroll", content);
    for (i, row) in rows.iter().enumerate() {
        let index = first + i;
        let slot = app.cull_view.board_viewport.row_rect(content, index);
        if !slot.intersects(child.clip_rect()) {
            continue; // materialized overscan is not a visual/decision target
        }
        let full_row = !app.cull_view.board_viewport.dragging && child.clip_rect().contains_rect(slot);
        // id_salt alone gives a stable scope but an ordinal-dependent
        // unique_id. Explicit row identity keeps real focus tied to this
        // library/run/stop as the virtual window changes.
        let identity = child.scope_id().with(("board-slot", app.cull_view.generation, app.cull_view.serial, row["stop"].as_u64()));
        let mut row_ui = child.new_child(egui::UiBuilder::new().scope_id(identity).max_rect(slot));
        row_ui.set_clip_rect(slot.intersect(child.clip_rect()));
        let position = format!("{} {} {} {total}", tr("Review stack"), index + 1, tr("of"));
        // This is a card with nested controls, not a table or a flat list of
        // options. An accessible-only group name and actual widget names
        // retain the full logical ordinal, without extra visible prose.
        crate::widgets::announce_region_at(&row_ui, egui::accesskit::Role::Group, &position, row_ui.clip_rect());
        row_show(app, &mut row_ui, row, index, full_row, &position);
        if app.cull_view.mode != Mode::Board {
            break;
        }
    }
}

/// Use the label's actual font/style/language and the current available
/// width, including the inherited subclip. No allocated widget or new hit.
fn one_line_title_fits(ui: &Ui, text: &RichText) -> bool {
    let at = ui.next_widget_position();
    let clip = ui.clip_rect();
    let room = ui.available_width().min(clip.right() - at.x);
    if !room.is_finite() || room <= 0.0 || at.x < clip.left() {
        return false;
    }
    let galley = egui::WidgetText::from(text.clone()).into_galley(ui, Some(egui::TextWrapMode::Extend), room, egui::FontSelection::Default);
    !galley.elided
        && galley.rows.len() == 1
        && galley.mesh_bounds.is_positive()
        && at.x + galley.mesh_bounds.left() >= clip.left()
        && galley.size().x.max(galley.mesh_bounds.right()).ceil() <= room.floor()
}

/// Explain only the provenance delivered with this exact frozen Board row.
/// Missing/unknown reason and all other groups retain the ordinary title.
fn row_title(ui: &mut Ui, row: &Value, stop: u64, size: f32) {
    row_title_with_word(ui, row, stop, size, tr("Time group"));
}

/// Passing the localized word also permits the pure painter test to exercise
/// a long translation without changing the app's global language.
fn row_title_with_word(ui: &mut Ui, row: &Value, stop: u64, size: f32, time_word: &str) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    let generic = format!("{} {:02}", tr("Stack"), stop + 1);
    if row["why"] != "burst" {
        return ui.label(RichText::new(&generic).size(size).strong().color(t.text));
    }
    let title = format!("{time_word} {:02}", stop + 1);
    let rich = RichText::new(&title).size(size).strong().color(t.text);
    let (shown, response) = if one_line_title_fits(ui, &rich) {
        (title, ui.add(egui::Label::new(rich).extend()))
    } else {
        // Identical generic layout, including its normal wrapping. Never
        // elide the inferred title or change the row-completion geometry.
        let response = ui.label(RichText::new(&generic).size(size).strong().color(t.text));
        (generic, response)
    };
    let detail = tr("Inferred time group: grouped by capture timing, not a verified shutter burst");
    crate::widgets::screen_reader_name(ui.ctx(), response.id, &format!("{shown} · {detail}"));
    response.on_hover_text(detail)
}

/// This is explicitly a navigation card, not a partial contact sheet.
/// Neither its count nor opening Stage acts as a Board frame selection.
fn oversized_row(app: &mut LightcraftApp, ui: &mut Ui, row: &Value, stop: u64, total: u64, row_index: usize, position: &str) {
    let t = Tokens::get(ui.ctx());
    let active = app.cull_view.board_cursor.0 == row_index;
    let available = ui.max_rect().shrink2(vec2(8.0, 6.0));
    let width = available.width().min(460.0);
    let strip = Rect::from_min_size(egui::pos2(available.center().x - width * 0.5, available.top()), vec2(width, available.height()));
    let mut body = ui.new_child(egui::UiBuilder::new().scope_id(ui.scope_id().with("large-stack-summary")).max_rect(strip));
    body.set_clip_rect(ui.clip_rect().intersect(strip));
    row_title(&mut body, row, stop, 16.0);
    body.label(RichText::new(format!("{total} {}", tr("frames in frozen stack"))).color(t.text_dim));
    let tip = "Inspect the entire stack (G)";
    if control_named(&mut body, &format!("cull:board:open:{stop}"), "Open stack", tip, true, false, &format!("{position} · {}", tr(tip))) {
        open_oversized_stack(app, stop);
    }
    // Navigation summary, never a partial decision strip.
    body.painter().hline(
        strip.left()..=strip.right(),
        body.min_rect().bottom() + 6.0,
        Stroke::new(1.0, if active { t.ring_selected } else { t.divider }),
    );
}

fn row_show(app: &mut LightcraftApp, ui: &mut Ui, row: &Value, row_index: usize, full_row: bool, position: &str) {
    let Some(stop) = row["stop"].as_u64() else {
        return;
    };
    if let Some(total) = row["oversized"].as_u64() {
        oversized_row(app, ui, row, stop, total, row_index, position);
        return;
    }
    let ids = ids(row);
    let kept = keep(row);
    let t = Tokens::get(ui.ctx());
    let active = app.cull_view.board_cursor.0 == row_index;
    let proposed = row["proposed"].as_u64();
    let seen_count = seen(app, row);
    let hidden = num(row, "hidden");
    let current = app.cull_view.board_cursor.1;
    let names: Vec<_> =
        ids.iter().map(|&id| app.session.catalog.photo(PhotoId(id)).map_or_else(|| format!("#{id}"), |p| p.file_name.clone())).collect();
    let aspects: Vec<_> = ids
        .iter()
        .map(|&id| {
            app.session.catalog.photo(PhotoId(id)).map_or(1.5, |p| if p.width > 0 && p.height > 0 { p.width as f32 / p.height as f32 } else { 1.5 })
        })
        .collect();
    let mut all = false;
    let mut apply = false;
    let interior = ui.max_rect().shrink2(vec2(8.0, 6.0));
    if !interior.is_positive() {
        return;
    }
    let layout = strip_layout(&aspects, interior.width(), if active { current } else { 0 });
    let wide = layout.wide;
    let strip = Rect::from_min_size(interior.left_top() + vec2(layout.left, 0.0), vec2(layout.content_width, interior.height()));
    let mut info = |app: &mut LightcraftApp, ui: &mut Ui| {
        row_title(ui, row, stop, 15.0);
        if let (Some(first), Some(last)) = (names.first(), names.last()) {
            let name = if first == last { first.clone() } else { format!("{first} – {last}") };
            ui.add(egui::Label::new(RichText::new(&name).size(12.0).color(t.text_label)).truncate())
                .on_hover_text(format!("{}: {name}", tr("Capture order")));
        }
        let summary = format!("{} {} · {} {}", ids.len(), tr("frames"), kept.len(), tr("keeps"));
        ui.add(egui::Label::new(RichText::new(summary).size(12.0).color(t.text_dim)).truncate()).on_hover_text(format!(
            "{} / {} {}",
            seen_count,
            ids.len(),
            tr("decision pictures seen")
        ));
        if hidden > 0 {
            ui.label(RichText::new(format!("{hidden} {}", tr("hidden · left alone"))).size(12.0).color(t.caution));
        }
        let mut buttons = |ui: &mut Ui| {
            let protected = row["exposureVariation"] == true;
            let (label, tip) = if let Some(clock) = row["clockProtection"].as_str() {
                (
                    "Keep selected",
                    match (clock, protected, row["exposureProtectionUncertain"] == true) {
                        ("disagreement", true, true) => {
                            "Recorded capture clocks disagree; exposure evidence is uncertain. Other decisions stay unchanged. Return applies the focused row."
                        }
                        ("disagreement", true, false) => {
                            "Recorded capture clocks disagree; exposure variation is protected. Other decisions stay unchanged. Return applies the focused row."
                        }
                        ("previouslyDisagreed", true, true) => {
                            "Prior clock evidence protected this group; exposure evidence is uncertain. Other decisions stay unchanged. Return applies the focused row."
                        }
                        ("previouslyDisagreed", true, false) => {
                            "Prior clock evidence protected this group; exposure variation is protected. Other decisions stay unchanged. Return applies the focused row."
                        }
                        (_, true, true) => "Clock and exposure evidence uncertain; other decisions stay unchanged. Return applies the focused row.",
                        (_, true, false) => {
                            "Clock evidence uncertain; exposure variation is protected. Other decisions stay unchanged. Return applies the focused row."
                        }
                        ("disagreement", false, _) => {
                            "Recorded capture clocks disagree; other decisions stay unchanged. Return applies the focused row."
                        }
                        ("previouslyDisagreed", false, _) => {
                            "Prior clock evidence protected this group; other decisions stay unchanged. Return applies the focused row."
                        }
                        _ => "Clock evidence uncertain; other decisions stay unchanged. Return applies the focused row.",
                    },
                )
            } else if protected {
                (
                    "Keep selected",
                    if row["exposureProtectionUncertain"] == true {
                        "Exposure evidence uncertain; other decisions stay unchanged. Return applies the focused row."
                    } else {
                        "Exposure variation; other decisions stay unchanged. Return applies the focused row."
                    },
                )
            } else {
                (
                    "Keep + reject",
                    "Keep selected; reject other eligible undecided frames. Hidden and protected files stay unchanged. Return applies the focused row.",
                )
            };
            if control_named(
                ui,
                &format!("cull:board:apply:{stop}"),
                label,
                tip,
                full_row && ready(app, row),
                true,
                &format!("{position} · {}", tr(tip)),
            ) {
                apply = true;
            }
            let tip = "Inspect the entire stack (G)";
            if control_named(ui, &format!("cull:board:open:{stop}"), "Open stack", tip, !ids.is_empty(), false, &format!("{position} · {}", tr(tip)))
            {
                let at = if active { current.min(ids.len().saturating_sub(1)) } else { 0 };
                if let Some(id) = ids.get(at) {
                    open_stack(app, *id);
                }
            }
        };
        if wide {
            buttons(ui);
        } else {
            ui.horizontal_wrapped(buttons);
        }
    };
    let mut pictures = |app: &mut LightcraftApp, ui: &mut Ui| {
        let sheet = &layout.sheet;
        all = sheet.complete(ids.len());
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            for (offset, &width) in sheet.widths.iter().enumerate() {
                let f = sheet.start + offset;
                let id = ids[f];
                let selected = kept.contains(&id);
                let focus = app.cull_view.board_cursor == (row_index, f);
                let (rect, _) = ui.allocate_exact_size(vec2(width, sheet.height + 24.0), egui::Sense::hover());
                // Horizontal contact-sheet windows also move:
                // never recycle a position-based id for another photo.
                let response = ui.interact(rect, ui.scope_id().with(("board-photo", id)), egui::Sense::click());
                let image = Rect::from_min_max(rect.min + vec2(3.0, 3.0), rect.max - vec2(3.0, 23.0));
                ui.painter().rect_filled(rect, 5.0, t.canvas);
                all &= ui.clip_rect().contains_rect(rect);
                if ui.is_rect_visible(image) {
                    all &= super::pictures::board_image(app, ui, id, image);
                } else {
                    all = false;
                }
                ui.painter().rect_stroke(
                    rect,
                    5.0,
                    Stroke::new(if selected { 2.5 } else { 1.0 }, if selected { t.star } else { t.divider }),
                    StrokeKind::Inside,
                );
                if focus {
                    ui.painter().rect_stroke(rect.expand(2.0), 6.0, Stroke::new(2.0, t.focus), StrokeKind::Inside);
                }
                let actual = app.session.cull_run.as_ref().and_then(|run| run.run().mark(id));
                let (caption, detail) = tile_status(actual, selected, proposed == Some(id), row["chosen"] == true);
                let color = match actual {
                    Some(Mark::Pick) => t.pick,
                    Some(Mark::Reject) => t.reject,
                    _ if selected => t.star,
                    _ => t.text_dim,
                };
                let label = if actual == Some(Mark::None) && !selected { (f + 1).to_string() } else { format!("{} · {}", f + 1, tr(caption)) };
                let line = crate::widgets::one_line(ui.painter(), &label, FontId::proportional(12.0), color, rect.width() - 12.0);
                ui.painter().galley(rect.left_bottom() + vec2(6.0, -20.0), line, color);
                crate::widgets::announce_cell(&response, format!("{position} · {} {} · {} · {}", tr("Photo"), f + 1, names[f], tr(detail)), selected);
                if ui.is_rect_visible(rect) {
                    crate::widgets::register_response(format!("cull:board:{stop}:{id}"), rect, &response);
                }
                let response = response.on_hover_text(format!("{} · {}", names[f], tr(detail)));
                if super::release_pointer_focus(&response).clicked() && ui.clip_rect().contains_rect(rect) && !ui.ctx().will_discard() {
                    app.cull_view.board_cursor = (row_index, f);
                    choose(app, id, false);
                }
            }
        });
        if !sheet.complete(ids.len()) {
            let label = if sheet.widths.is_empty() {
                tr("Open the stack for decision-sized pictures.").to_owned()
            } else {
                format!(
                    "{} {}–{} / {} · {}",
                    tr("Showing"),
                    sheet.start + 1,
                    sheet.start + sheet.widths.len(),
                    ids.len(),
                    tr("Open stack to see the rest")
                )
            };
            ui.add(egui::Label::new(RichText::new(&label).size(12.0).color(t.caution)).truncate()).on_hover_text(label);
        }
    };
    // Explicit child geometry preserves stable row identities across
    // virtual windows; there is no background card or full-width divider.
    let meta_width = if wide { STRIP_METADATA } else { strip.width() };
    let meta = Rect::from_min_size(strip.min, vec2(meta_width, strip.height()));
    let mut metadata = ui.new_child(egui::UiBuilder::new().scope_id(ui.scope_id().with(("strip-info", stop))).max_rect(meta));
    metadata.set_clip_rect(strip_paint_clip(ui.clip_rect(), meta));
    metadata.set_width(meta_width);
    info(app, &mut metadata);
    let image_area = if wide {
        Rect::from_min_max(strip.min + vec2(STRIP_METADATA + STRIP_GUTTER, 0.0), strip.max)
    } else {
        Rect::from_min_max(egui::pos2(strip.left(), metadata.min_rect().bottom() + 4.0), strip.max)
    };
    if image_area.is_positive() {
        let mut photos = ui.new_child(egui::UiBuilder::new().scope_id(ui.scope_id().with(("strip-photos", stop))).max_rect(image_area));
        photos.set_clip_rect(strip_paint_clip(ui.clip_rect(), image_area));
        photos.set_width(image_area.width());
        pictures(app, &mut photos);
        all &= photos.clip_rect().contains_rect(photos.min_rect());
    }
    // A local hairline separates neighboring groups. The frame-selection
    // focus ring remains on the actual photo rather than on a giant card.
    ui.painter().hline(strip.left()..=strip.right(), strip.bottom(), Stroke::new(1.0, if active { t.ring_selected } else { t.divider }));
    let fully_visible =
        full_row && ui.clip_rect().contains_rect(strip) && metadata.clip_rect().contains_rect(metadata.min_rect()) && !ui.ctx().will_discard();
    if apply && fully_visible && all && app.cull_view.mode == Mode::Board {
        app.cull_view.board_cursor = (row_index, current.min(ids.len().saturating_sub(1)));
        apply_row(app, row);
    } else if all && fully_visible && app.cull_view.mode == Mode::Board {
        app.cull_view.presentation.board_rows.push((stop as u32, ids));
    }
}
pub(super) fn backlog(app: &mut LightcraftApp) {
    let summary = app.run("backlog.summary", json!({})).unwrap_or_default();
    let days = app.run("backlog.days", json!({})).unwrap_or_default();
    let shoots = app.run("backlog.shoots", json!({})).unwrap_or_default();
    app.cull_view.calendar = super::calendar::Calendar::from_json(&days["days"]);
    app.cull_view.backlog = json!({"summary":summary,"shoots":shoots["shoots"]});
}
pub(super) fn start_sitting(app: &mut LightcraftApp) {
    if app.cull_view.backlog["summary"]["undecided"].as_u64() == Some(0) {
        app.cull_view.set_unowned_message(Some(tr("No undecided photos remain in this backlog").into()));
        return;
    }
    if let Some(r) = command(app, "backlog.sitting", json!({"minutes":10,"observedOnly":true})) {
        adopt_run(app, r);
    }
}
fn adopt_run(app: &mut LightcraftApp, r: Value) {
    let hints = app.cull_view.hints;
    let recovery = app.cull_view.recovery.retired();
    app.cull_view = State {
        mode: Mode::Start,
        recovery,
        serial: r["run"].as_u64().unwrap_or(0),
        generation: app.session.library_generation(),
        hints,
        ..Default::default()
    };
}
pub(super) fn day(app: &mut LightcraftApp, day: &str) {
    if let Some(r) = command(app, "backlog.day", json!({"day":day,"observedOnly":true})) {
        adopt_run(app, r);
    }
}
pub(super) fn show_backlog(app: &mut LightcraftApp, ui: &mut Ui) {
    let data = std::mem::take(&mut app.cull_view.backlog);
    let t = Tokens::get(ui.ctx());
    let undone = data["summary"]["undecided"].as_u64();
    let total = data["summary"]["total"]["photos"].as_u64();
    let mut refreshed = false;
    egui::Frame::NONE.fill(t.chrome).inner_margin(egui::Margin::symmetric(16, 12)).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        let detail = match (undone, total) {
            (Some(n), Some(all)) => format!("{n} {} · {all} {}", tr("undecided"), tr("photos in the archive")),
            _ => tr("Backlog counts unavailable; refresh to retry.").to_owned(),
        };
        section(ui, "Not culled yet", detail);
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            if control(ui, "cull:backlog:refresh", "Refresh", "Refresh backlog counts", true, false) {
                backlog(app);
                refreshed = true;
            }
            if control(ui, "cull:backlog:back", "Back to run", "Return to culling", true, false) {
                app.cull_view.mode = Mode::Stage;
            }
        });
        if let Some(msg) = app.cull_view.message.as_ref() {
            ui.label(RichText::new(msg).color(t.caution));
        }
    });
    if refreshed || app.cull_view.mode != Mode::Backlog {
        ui.ctx().request_repaint();
        return;
    }
    egui::Frame::NONE.fill(t.canvas).inner_margin(egui::Margin::same(14)).show(ui, |ui| {
        let width = ui.available_width();
        if width >= 770.0 {
            let side = if width < 900.0 { 228.0 } else { 258.0 };
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(vec2(width - side - 16.0, ui.available_height()), egui::Layout::top_down(egui::Align::LEFT), |ui| {
                    ui.set_width(width - side - 16.0);
                    super::calendar::show(app, ui);
                });
                ui.add_space(8.0);
                if app.cull_view.mode == Mode::Backlog {
                    ui.allocate_ui_with_layout(vec2(side, 0.0), egui::Layout::top_down(egui::Align::LEFT), |ui| {
                        ui.set_width(side);
                        sitting_card(app, ui, &data);
                    });
                }
            });
        } else {
            compact_sitting_card(app, ui, &data);
            if app.cull_view.mode == Mode::Backlog {
                ui.add_space(12.0);
                super::calendar::show(app, ui);
            }
        }
    });
    if app.cull_view.mode == Mode::Backlog && app.cull_view.backlog.is_null() {
        app.cull_view.backlog = data;
    }
}

fn sitting_card(app: &mut LightcraftApp, ui: &mut Ui, data: &Value) {
    let t = Tokens::get(ui.ctx());
    let summary = &data["summary"];
    let undone = summary["undecided"].as_u64();
    egui::Frame::NONE.fill(t.chrome).stroke(Stroke::new(1.0, t.divider)).corner_radius(9.0).inner_margin(egui::Margin::same(14)).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.label(RichText::new(tr("Next sitting")).color(t.text_dim).size(12.0).strong());
        match undone {
            Some(0) => {
                ui.label(RichText::new(tr("You're caught up")).size(21.0).strong().color(t.accent));
                ui.label(RichText::new(tr("No undecided photos remain. You can still revisit a capture day in the calendar.")).color(t.text_dim));
            }
            Some(_) => {
                ui.label(RichText::new(tr("10 minutes")).size(25.0).strong().color(t.text));
                if let Some(shoot) = data["shoots"].as_array().and_then(|rows| rows.first()).map(|r| &r["shoot"]) {
                    let undecided = num(shoot, "photos").saturating_sub(num(shoot, "picked")).saturating_sub(num(shoot, "rejected"));
                    let date = shoot["fromMs"]
                        .as_i64()
                        .and_then(chrono::DateTime::<chrono::Utc>::from_timestamp_millis)
                        .map(|d| d.format("%Y-%m-%d").to_string())
                        .unwrap_or_else(|| tr("Undated shoot").to_owned());
                    ui.label(RichText::new(format!("{} · {date}", tr("First shoot"))).strong().color(t.text));
                    ui.label(RichText::new(format!("{undecided} {}", tr("undecided in this shoot"))).color(t.text_dim));
                }
                ui.label(
                    RichText::new(tr("Start with the newest unfinished work. The run is sized from your pace, not a fixed photo count."))
                        .size(12.0)
                        .color(t.text_dim),
                );
                ui.add_space(6.0);
                if control(ui, "cull:backlog:sitting", "Cull for 10 minutes", "Start the next sitting (Return)", true, true) {
                    start_sitting(app);
                }
            }
            None => {
                ui.label(RichText::new(tr("Backlog unavailable")).strong().size(18.0));
                ui.label(RichText::new(tr("Refresh before starting a sitting.")).color(t.text_dim));
            }
        }
        ui.add_space(10.0);
        ui.separator();
        ui.add_space(6.0);
        let time = &summary["time"];
        if time["guess"] == false
            && let Some(seconds) = time["seconds"].as_f64().filter(|n| n.is_finite() && *n >= 0.0)
        {
            let (value, label) = if seconds < 3600.0 {
                (format!("{:.0}", seconds / 60.0), tr("minutes at your pace"))
            } else {
                (format!("{:.1}", seconds / 3600.0), tr("hours at your pace"))
            };
            ui.label(RichText::new(value).size(22.0).strong().color(t.text));
            ui.label(RichText::new(label).size(12.0).color(t.text_dim));
            if let Some(n) = time["measured"].as_u64() {
                ui.label(RichText::new(format!("{} {n} {}", tr("Based on"), tr("completed stops"))).size(11.0).color(t.text_dim));
            }
        } else {
            ui.label(RichText::new(tr("Pace not measured yet")).strong().color(t.text));
            ui.label(RichText::new(tr("Your time estimate appears after more culling.")).size(12.0).color(t.text_dim));
        }
        ui.add_space(10.0);
        if let Some(bytes) = summary["total"]["rejectedBytes"].as_u64() {
            ui.label(RichText::new(format!("{:.1} GB", bytes as f64 / 1e9)).size(22.0).strong().color(t.text));
            ui.label(RichText::new(tr("Recorded bytes in rejects · not a reclaimable-space estimate")).size(12.0).color(t.text_dim));
        } else {
            ui.label(RichText::new(tr("Rejected bytes unknown")).color(t.text_dim));
        }
    });
}

fn compact_sitting_card(app: &mut LightcraftApp, ui: &mut Ui, data: &Value) {
    let t = Tokens::get(ui.ctx());
    let summary = &data["summary"];
    let undone = summary["undecided"].as_u64();
    egui::Frame::NONE.fill(t.chrome).stroke(Stroke::new(1.0, t.divider)).corner_radius(8.0).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(if undone == Some(0) { tr("You're caught up") } else { tr("Next sitting · 10 minutes") }).size(17.0).strong());
            if undone.is_some_and(|n| n > 0)
                && control(ui, "cull:backlog:sitting", "Cull for 10 minutes", "Start the next sitting (Return)", true, true)
            {
                start_sitting(app);
            }
        });
        if let Some(n) = undone {
            ui.label(RichText::new(format!("{n} {}", tr("undecided photos in the archive"))).color(t.text_dim));
        } else {
            ui.label(RichText::new(tr("Backlog unavailable; refresh to retry.")).color(t.text_dim));
        }
        ui.horizontal_wrapped(|ui| {
            let time = &summary["time"];
            if time["guess"] == false
                && let Some(seconds) = time["seconds"].as_f64().filter(|n| n.is_finite() && *n >= 0.0)
            {
                ui.label(RichText::new(format!("{:.1} {}", seconds / 3600.0, tr("hours at your pace"))).size(12.0).color(t.text_dim));
            } else {
                ui.label(RichText::new(tr("Pace not measured yet")).size(12.0).color(t.text_dim));
            }
            if let Some(bytes) = summary["total"]["rejectedBytes"].as_u64() {
                ui.label(RichText::new(format!("{:.1} GB {}", bytes as f64 / 1e9, tr("recorded in rejects"))).size(12.0).color(t.text_dim));
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_and_non_inferred_board_titles_remain_generic() {
        use crate::headless::HeadlessView;
        // Pure decoration test only; these values never enter Board state,
        // the command protocol, or any decision-capable row.
        for row in [
            json!({}),
            json!({"why":"unknown"}),
            json!({"why":"byHand"}),
            json!({"why":"bracket"}),
            json!({"why":"lookAlike"}),
            json!({"why":"single"}),
        ] {
            let mut view = HeadlessView::new();
            view.ctx.enable_accesskit();
            let mut generic = false;
            for frame in 0..3 {
                view.run(HeadlessView::raw_input(vec2(170.0, 80.0), 1.0, frame as f64 / 60.0, vec![]), |ui| row_title(ui, &row, 0, 15.0));
                if let Some(update) = &view.accesskit {
                    generic |= update.nodes.iter().any(|(_, node)| node.label().or(node.value()) == Some("Stack 01"));
                    assert!(!update.nodes.iter().any(|(_, node)| node.label().or(node.value()).is_some_and(|text| text.contains("Time group"))));
                }
            }
            assert!(generic, "unknown/non-time provenance must preserve the ordinary title");
        }
    }

    #[test]
    fn inferred_title_nonfit_keeps_generic_label_geometry_and_inferred_accessibility() {
        use crate::headless::HeadlessView;

        fn painted_lines(shape: &egui::Shape, title: &str) -> Option<usize> {
            match shape {
                egui::Shape::Text(t) if t.galley.job.text == title => Some(t.galley.rows.len()),
                egui::Shape::Vec(parts) => parts.iter().find_map(|p| painted_lines(p, title)),
                egui::Shape::PaintChunk(parts) => parts.iter().find_map(|p| painted_lines(&p.shape, title)),
                _ => None,
            }
        }

        let paint = |row: Value, width: f32, time_word: &str, expected: &str| {
            let mut view = HeadlessView::new();
            view.ctx.enable_accesskit();
            let mut geometry = None;
            let mut spoken = false;
            let mut inferred = false;
            for frame in 0..3 {
                view.run(HeadlessView::raw_input(vec2(260.0, 140.0), 1.0, frame as f64 / 60.0, vec![]), |ui| {
                    ui.set_width(width);
                    let start = ui.next_widget_position();
                    // Match the real strip's left paint pad without giving
                    // the text any additional right-side layout room.
                    let room = egui::Rect::from_min_size(start - vec2(STRIP_PAINT_PAD, 0.0), vec2(width + STRIP_PAINT_PAD, 120.0));
                    ui.set_clip_rect(ui.clip_rect().intersect(room));
                    let response = row_title_with_word(ui, &row, 0, 15.0, time_word);
                    geometry = Some((response.rect, ui.min_rect(), ui.next_widget_position()));
                });
                if let Some(update) = &view.accesskit {
                    for (_, node) in &update.nodes {
                        if let Some(label) = node.label().or(node.value()) {
                            spoken |= label.starts_with(expected);
                            inferred |= label.contains("grouped by capture timing, not a verified shutter burst");
                        }
                    }
                }
            }
            assert!(spoken, "visible title retains an accessible name");
            let lines = view.shapes.iter().find_map(|part| painted_lines(&part.shape, expected)).expect("actual title paint");
            let other = if expected == "Stack 01" { format!("{time_word} 01") } else { "Stack 01".to_owned() };
            assert!(!view.shapes.iter().any(|part| painted_lines(&part.shape, &other).is_some()), "one title only");
            assert_eq!(inferred, row["why"] == "burst");
            (geometry.expect("actual label layout"), lines)
        };

        // Width and deliberately long word are independent non-fit cases.
        for (width, word) in [(44.0, "Time group"), (170.0, "A much longer localized title about capture time inference")] {
            let generic = paint(json!({"why":"byHand"}), width, word, "Stack 01");
            let fallback = paint(json!({"why":"burst"}), width, word, "Stack 01");
            assert_eq!(generic, fallback, "fallback must leave actual label rect, metadata min_rect and cursor unchanged");
        }
        let (_, lines) = paint(json!({"why":"burst"}), 170.0, "Time group", "Time group 01");
        assert_eq!(lines, 1);
    }

    #[test]
    fn actual_board_apply_paints_the_same_qualified_teal_primary_and_preserves_its_accessible_hit() {
        use crate::headless::HeadlessView;
        use crate::theme::ThemeKind;
        use egui::accesskit::{Action, Role};

        for kind in ThemeKind::ALL {
            let mut view = HeadlessView::new();
            crate::theme::apply_kind(&view.ctx, kind);
            view.ctx.enable_accesskit();
            let t = Tokens::for_kind(kind);
            let (fill, ink) = super::super::selection_colors(t, kind.is_dark());
            assert!(crate::button::contrast(ink, fill) >= 4.5);
            let mut bound = None;
            let mut spoken = false;
            let mut clip = Rect::NOTHING;
            let full = "Review stack 1 of 3 · Keep selected; reject other eligible undecided frames. Hidden and protected files stay unchanged.";
            for i in 0..3 {
                view.run(HeadlessView::raw_input(vec2(200.0, 150.0), 1.0, i as f64 / 60.0, vec![]), |ui| {
                    clip = ui.clip_rect();
                    assert!(!control_named(ui, "cull:board:apply:0", "Keep + reject", full, true, true, full));
                });
                bound = crate::widgets::take_registry(&view.ctx).into_iter().find(|(id, _)| id == "cull:board:apply:0").map(|(_, rect)| rect);
                if let Some(update) = &view.accesskit {
                    spoken |= update.nodes.iter().any(|(_, node)| {
                        node.role() == Role::Button && node.label() == Some(full) && node.supports_action(Action::Click) && !node.is_disabled()
                    });
                }
            }
            let rect = bound.expect("actual apply response");
            assert!(rect.is_positive() && rect.height() >= 32.0 && clip.contains_rect(rect), "{kind:?} {rect:?}");
            assert!(spoken, "real enabled row action remains accessible: {kind:?}");
            let fill_painted = view.shapes.iter().any(|shape| {
                if let egui::Shape::Rect(s) = &shape.shape {
                    s.fill == fill
                        && rect.expand(1.0).contains_rect(s.rect)
                        && s.rect.width() >= rect.width() - 2.0
                        && s.rect.height() >= rect.height() - 2.0
                        && shape.clip_rect.contains_rect(s.rect)
                } else {
                    false
                }
            });
            assert!(fill_painted, "{kind:?}: actual action must paint the editorial teal fill");
            assert!(
                view.painted_shapes().iter().any(|shape| {
                    matches!(shape, egui::Shape::Text(t) if t.galley.job.text == "Keep + reject" && !t.galley.elided
                        && rect.contains_rect(t.visual_bounding_rect()))
                }),
                "complete actual label stays inside the target"
            );
            // Sample inside the actual painted button, away from the ink
            // and corners; a matching unrelated theme swatch is not enough.
            let rgb = view.paint(&std::collections::HashMap::new());
            let point = egui::pos2(rect.right() - 4.0, rect.center().y);
            assert_eq!(rgb.pixels[point.y.floor() as usize * rgb.size[0] + point.x.floor() as usize], fill, "{kind:?}");
            // Disabling the actual same action must not change its geometry
            // or let a colored background imply that it became actionable.
            let mut disabled_spoken = false;
            for i in 0..3 {
                view.run(HeadlessView::raw_input(vec2(200.0, 150.0), 1.0, 1.0 + i as f64 / 60.0, vec![]), |ui| {
                    assert!(!control_named(ui, "cull:board:apply:0", "Keep + reject", full, false, true, full));
                });
                let off = crate::widgets::take_registry(&view.ctx).into_iter().find(|(id, _)| id == "cull:board:apply:0").unwrap().1;
                assert_eq!(off, rect, "style does not resize the disabled hit target");
                if let Some(update) = &view.accesskit {
                    disabled_spoken |=
                        update.nodes.iter().any(|(_, node)| node.role() == Role::Button && node.label() == Some(full) && node.is_disabled());
                }
            }
            assert!(disabled_spoken, "same real row control still signals disabled");
            let rgb = view.paint(&std::collections::HashMap::new());
            assert_ne!(rgb.pixels[point.y.floor() as usize * rgb.size[0] + point.x.floor() as usize], fill, "{kind:?}");
        }
    }

    #[test]
    fn continuous_viewport_is_bounded_and_point_precise_at_a_million_rows() {
        let mut view = Viewport::default();
        let area = Rect::from_min_size(egui::pos2(14.0, 120.0), vec2(1200.0, 700.0));
        view.geometry(area, vec2(1440.0, 900.0));
        let total = 1_000_000;
        view.scroll_to(900_000.0 * view.stride + 70.0, total);
        let (first, rows) = view.window(total);
        assert_eq!(first, 900_000);
        assert!((3..=8).contains(&rows));
        let old = view.row_rect(area, first + 1);
        view.scroll_to(view.scroll + 1.0, total);
        assert!((view.row_rect(area, first + 1).top() - old.top() + 1.0).abs() <= 0.01);
        assert!(!area.contains_rect(view.row_rect(area, first)), "first fractional row is clipped");
        assert!(area.contains_rect(view.row_rect(area, first + 1)));
        view.scroll_to(f64::MAX, total);
        let (first, count) = view.window(total);
        assert!(first >= total - 8 && count <= 8);
        assert!(area.contains_rect(view.row_rect(area, total - 1)), "last row is reachable");
    }

    #[test]
    fn contact_sheet_fits_all_only_at_decision_size() {
        let ratios = [1.5, 0.67, 1.0];
        let sheet = contact_sheet(&ratios, 660.0, 0);
        assert!(sheet.complete(ratios.len()));
        assert!(sheet.height >= MIN_HEIGHT && sheet.height <= MAX_HEIGHT);
        assert!(sheet.widths[0] > sheet.widths[1]);
        assert!(sheet.widths.iter().sum::<f32>() + GAP * 2.0 <= 660.0);
        let narrow = contact_sheet(&[1.5; 20], 480.0, 14);
        assert!(!narrow.complete(20));
        assert!((narrow.start..narrow.start + narrow.widths.len()).contains(&14));
        assert!(narrow.widths.iter().sum::<f32>() + GAP * narrow.widths.len().saturating_sub(1) as f32 <= 480.0);
        let tiny = contact_sheet(&[1.5], 85.0, 0);
        assert!(tiny.widths.is_empty());
        assert!(!tiny.complete(1));
    }

    #[test]
    fn child_rounding_slack_is_a_real_subclip_not_a_visibility_tolerance() {
        let row = Rect::from_min_size(egui::pos2(14.0, 162.0), vec2(1398.0, 242.0));
        let child = Rect::from_min_size(egui::pos2(512.013, 168.0), vec2(522.075, 230.0));
        // Typical fractional content span, with a widget rectangle rounded
        // outwards by layout. The actual padded clip covers it.
        let rounded = Rect::from_min_max(egui::pos2(512.0, 168.0), egui::pos2(1034.125, 390.0));
        assert!(!child.contains_rect(rounded));
        assert!(strip_paint_clip(row, child).contains_rect(rounded));
        // The same widget partially offscreen still cannot be observed.
        let clipped = Rect::from_min_max(egui::pos2(14.0, 250.0), row.max);
        assert!(!strip_paint_clip(clipped, child).contains_rect(rounded));
        assert!(row.contains_rect(strip_paint_clip(row, child)));
    }

    #[test]
    fn sparse_contact_strip_is_centered_and_four_landscapes_fit() {
        let width = 1370.0;
        let pair = strip_layout(&[1.5; 2], width, 0);
        assert!(pair.sheet.complete(2));
        assert!(pair.sheet.height >= 180.0);
        assert!(pair.content_width < width * 0.70, "do not paint a full-width panel around two photographs");
        assert!((pair.left * 2.0 + pair.content_width - width).abs() < 1.0, "sparse strip is centered");
        let four = strip_layout(&[1.5; 4], width, 0);
        assert!(four.sheet.complete(4));
        assert!(four.left >= 0.0);
        assert!(four.content_width <= width);
        let long = strip_layout(&[1.5; 25], width, 17);
        assert!(!long.sheet.complete(25));
        assert!((long.sheet.start..long.sheet.start + long.sheet.widths.len()).contains(&17));
        assert!(long.content_width <= width);
        let compact = strip_layout(&[1.5; 3], 460.0, 2);
        assert!(compact.content_width <= 460.0);
        assert!(compact.sheet.height <= 174.0);
        assert!(compact.left >= 0.0);
    }

    #[test]
    fn board_labels_distinguish_protected_marks_from_pending_choices() {
        assert_eq!(tile_status(Some(Mark::Pick), true, true, false), ("Picked", "Already picked · protected"));
        assert_eq!(tile_status(Some(Mark::Reject), false, false, false).0, "Rejected");
        assert_eq!(tile_status(Some(Mark::Reject), true, false, true).0, "Reject → Keep");
        assert_eq!(tile_status(Some(Mark::None), true, true, false).0, "Proposed");
        assert_eq!(tile_status(Some(Mark::None), true, true, true).0, "Keep");
        assert_eq!(tile_status(Some(Mark::None), false, false, false).0, "Undecided");
        assert_eq!(tile_status(None, true, true, false).0, "Unknown");
    }
}
