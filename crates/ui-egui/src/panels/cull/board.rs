//! Board and backlog. A page commits only fully presented and current rows.
use super::{Mode, State, action, command, contextual};
use crate::{LightcraftApp, i18n::tr, theme::Tokens};
use egui::{FontId, Rect, RichText, Stroke, StrokeKind, Ui, vec2};
use lightcraft_catalog::PhotoId;
use lightcraft_cull::run::Mark;
use serde_json::{Value, json};
use std::collections::BTreeSet;

const ROWS: usize = 6;

/// Quiet secondary controls and one clear primary action, using the same
/// contrast-qualified tokens as the rest of the workstation.
pub(super) fn control(ui: &mut Ui, id: &str, text: &str, tip: &str, enabled: bool, primary: bool) -> bool {
    let t = Tokens::get(ui.ctx());
    let label = RichText::new(tr(text)).color(if primary && enabled { t.photo_mark } else { t.text }).strong();
    let b = egui::Button::new(label)
        .min_size(vec2(0.0, 32.0))
        .corner_radius(6.0)
        .fill(if primary && enabled { t.photo_accent_fill } else { t.button })
        .stroke(Stroke::new(1.0, if primary && enabled { t.photo_accent_fill } else { t.button_border }));
    let response = crate::widgets::named(ui.push_id(id, |ui| ui.add_enabled(enabled, b)).inner, tr(tip)).on_hover_text(tr(tip));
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
    row["onScreen"] == true && !keep(row).is_empty() && !ids(row).is_empty() && seen(app, row) == ids(row).len()
}

/// The existing decision and a board keep are distinct things. A prior pick
/// is protected by the engine; a prior reject may have been explicitly chosen
/// for a new keep, but is still a reject until the page commits.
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
const MAX_HEIGHT: f32 = 174.0;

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
    let mut high = MAX_HEIGHT;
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
pub(super) fn open(app: &mut LightcraftApp, page: Option<u64>) {
    let mut p = json!({"rows":ROWS});
    if let Some(page) = page {
        p["page"] = json!(page);
    }
    let p = contextual(app, p);
    if let Some(r) = command(app, "cull.board", p) {
        if app.cull_view.board["page"] != r["page"] {
            app.cull_view.board_cursor = (0, 0);
        }
        app.cull_view.board = r;
    }
}
fn ids(row: &Value) -> Vec<u64> {
    row["frames"].as_array().into_iter().flatten().filter_map(Value::as_u64).collect()
}
fn keep(row: &Value) -> BTreeSet<u64> {
    row["keep"].as_array().into_iter().flatten().filter_map(Value::as_u64).collect()
}
fn choose(app: &mut LightcraftApp, id: u64, only: bool) {
    let params = contextual(app, json!({"photo":id,"requireDecisionQuality":true}));
    let command_id = if only { "cull.boardKeepOnly" } else { "cull.boardToggle" };
    if let Some(r) = command(app, command_id, params) {
        app.cull_view.board = r;
    }
}
pub(super) fn key(app: &mut LightcraftApp, key: egui::Key) -> bool {
    let rows = app.cull_view.board["rows"].as_array().cloned().unwrap_or_default();
    if rows.is_empty() {
        return false;
    }
    let (mut r, mut f) = app.cull_view.board_cursor;
    r = r.min(rows.len() - 1);
    let n = ids(&rows[r]).len();
    match key {
        egui::Key::ArrowLeft | egui::Key::H => {
            f = f.saturating_sub(1);
        }
        egui::Key::ArrowRight | egui::Key::L => {
            f = (f + 1).min(n.saturating_sub(1));
        }
        egui::Key::ArrowUp | egui::Key::K => {
            r = r.saturating_sub(1);
            f = f.min(ids(&rows[r]).len().saturating_sub(1));
        }
        egui::Key::ArrowDown | egui::Key::J => {
            r = (r + 1).min(rows.len() - 1);
            f = f.min(ids(&rows[r]).len().saturating_sub(1));
        }
        egui::Key::Space => {
            if let Some(id) = ids(&rows[r]).get(f).copied() {
                choose(app, id, false);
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
            if let Some(id) = ids(&rows[r]).get(index).copied() {
                f = index;
                choose(app, id, true);
            }
        }
        egui::Key::G => {
            if let Some(id) = ids(&rows[r]).get(f).copied() {
                action(app, "cull.go", json!({"photo":id}));
                app.cull_view.mode = Mode::Stage;
            }
        }
        _ => return false,
    }
    app.cull_view.board_cursor = (r, f);
    true
}
pub(super) fn commit(app: &mut LightcraftApp) {
    let rows = app.cull_view.board["rows"].as_array().cloned().unwrap_or_default();
    let chosen: Vec<_> = rows
        .iter()
        .filter(|r| ready(app, r))
        .filter_map(|r| {
            let ks = keep(r);
            (!ks.is_empty()).then(|| json!({"stop":r["stop"],"keep":ks}))
        })
        .collect();
    if chosen.is_empty() {
        app.cull_view.message = Some(tr("No fully seen row with a keep; nothing changed").into());
        return;
    }
    let omitted = rows.len().saturating_sub(chosen.len());
    let old_page = app.cull_view.board["page"].clone();
    let p = contextual(app, json!({"rows":chosen,"requireDecisionQuality":true}));
    if let Some(r) = command(app, "cull.boardCommit", p) {
        let left = omitted + r["leftAlone"].as_array().map_or(0, Vec::len);
        app.cull_view.message = Some(format!("{} {} · {} {}", r["changed"], tr("changes"), left, tr("rows left alone")));
        if r["page"] != old_page {
            app.cull_view.board_cursor = (0, 0);
        }
        app.cull_view.board = r;
    }
}
pub(super) fn show(app: &mut LightcraftApp, ui: &mut Ui) {
    // Freeze a board page when opened; refresh only its bounded rows, not the library.
    let p = contextual(app, json!({}));
    if let Ok(r) = app.run("cull.board", p) {
        app.cull_view.board = r;
    }
    let rows = app.cull_view.board["rows"].as_array().cloned().unwrap_or_default();
    let page = app.cull_view.board["page"].as_u64().unwrap_or(0);
    let pages = app.cull_view.board["pages"].as_u64().unwrap_or(0);
    let t = Tokens::get(ui.ctx());
    let photo_count: usize = rows.iter().map(|r| ids(r).len()).sum();
    let hidden: u64 = rows.iter().map(|r| num(r, "hidden")).sum();
    let qualified = rows.iter().filter(|r| ready(app, r)).count();
    let selected: usize = rows.iter().map(|r| keep(r).len()).sum();
    let reviewed = rows.iter().filter(|r| r["onScreen"] == true && seen(app, r) == ids(r).len()).count();
    let mut turn = None;
    let mut committed = false;
    egui::Frame::NONE.fill(t.chrome).inner_margin(egui::Margin::symmetric(16, 12)).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        crate::widgets::announce_region(ui, egui::accesskit::Role::Toolbar, tr("Review board controls"));
        section(
            ui,
            "Review board",
            format!(
                "{} {}  ·  {} {}  ·  {} {}  ·  {} {}",
                rows.len(),
                tr("stacks"),
                photo_count,
                tr("shown"),
                hidden,
                tr("hidden by scope"),
                selected,
                tr("keeps")
            ),
        );
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            if control(ui, "cull:board:previous", "‹", "Previous review page", page > 0, false) {
                turn = Some(page.saturating_sub(1));
            }
            ui.label(RichText::new(format!("{} {} / {}", tr("Page"), (page + 1).min(pages), pages)).monospace().color(t.text_label));
            if control(ui, "cull:board:next", "›", "Next review page", page + 1 < pages, false) {
                turn = Some(page + 1);
            }
            ui.separator();
            ui.label(RichText::new(format!("{reviewed}/{} {}", rows.len(), tr("fully seen"))).color(t.text_dim));
            ui.label(RichText::new(format!("{qualified} {}", tr("ready to commit"))).color(t.accent).strong());
            if control(ui, "cull:board:commit", "Commit page", "Commit complete, fully seen rows with a keep (Return)", qualified > 0, true) {
                commit(app);
                committed = true;
            }
            if control(ui, "cull:board:back", "Back to stack", "Back to staged stack (Esc)", true, false) {
                app.cull_view.mode = Mode::Stage;
            }
        });
        ui.add_space(4.0);
        ui.label(
            RichText::new(tr("Space toggles a keep · Return commits fully seen, current rows with a keep · Hidden photos stay unchanged."))
                .size(12.0)
                .color(t.text_dim),
        );
        if let Some(msg) = app.cull_view.message.as_ref() {
            ui.label(RichText::new(msg).color(t.caution));
        }
    });
    if let Some(page) = turn {
        open(app, Some(page));
        ui.ctx().request_repaint();
        return;
    }
    if committed {
        ui.ctx().request_repaint();
        return;
    }
    if app.cull_view.mode != Mode::Board {
        return;
    }
    if rows.is_empty() {
        egui::Frame::NONE.fill(t.canvas).inner_margin(egui::Margin::same(24)).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.vertical_centered(|ui| {
                ui.add_space(28.0);
                ui.label(RichText::new(tr("No stacks to review")).size(20.0).strong());
                ui.label(
                    RichText::new(tr("This page has no undecided stacks. Return to the run for single photos; hidden photos have not changed."))
                        .color(t.text_dim),
                );
                ui.add_space(10.0);
                if control(ui, "cull:board:emptyBack", "Return to culling", "Back to staged stack (Esc)", true, true) {
                    app.cull_view.mode = Mode::Stage;
                }
            });
        });
        return;
    }
    // Six rows per page: retain exact row bounds while requesting decision
    // pixels only for intersecting tiles. Do not acknowledge a clipped card.
    let (row, frame) = app.cull_view.board_cursor;
    let row = row.min(rows.len() - 1);
    let cursor = (row, frame.min(ids(&rows[row]).len().saturating_sub(1)));
    app.cull_view.board_cursor = cursor;
    let cursor_key = egui::Id::unique(("cull-board-cursor", app.cull_view.generation, app.cull_view.serial, page));
    let prior = ui.ctx().data_mut(|d| d.get_temp::<(usize, usize)>(cursor_key));
    if !ui.ctx().will_discard() {
        ui.ctx().data_mut(|d| d.insert_temp(cursor_key, cursor));
    }
    egui::Frame::NONE.fill(t.canvas).inner_margin(egui::Margin::symmetric(14, 10)).show(ui, |ui| {
        egui::ScrollArea::vertical().id_salt(("cull-board", app.cull_view.generation, app.cull_view.serial, page)).auto_shrink([false, false]).show(
            ui,
            |ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                for (row_index, row) in rows.iter().enumerate() {
                    row_show(app, ui, row, row_index, prior.is_some_and(|old| old.0 != cursor.0) && cursor.0 == row_index);
                }
            },
        );
    });
}
fn row_show(app: &mut LightcraftApp, ui: &mut Ui, row: &Value, row_index: usize, scroll: bool) {
    let Some(stop) = row["stop"].as_u64() else {
        return;
    };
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
    let card = egui::Frame::NONE
        .fill(t.chrome)
        .stroke(Stroke::new(1.0, if active { t.ring_selected } else { t.divider }))
        .corner_radius(8.0)
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.push_id(("board-row", stop), |ui| {
                let wide = ui.available_width() >= 700.0;
                let info = |app: &mut LightcraftApp, ui: &mut Ui| {
                    ui.label(RichText::new(format!("{} {:02}", tr("Stack"), stop + 1)).size(16.0).strong().color(t.text));
                    if let (Some(first), Some(last)) = (names.first(), names.last()) {
                        let name = if first == last { first.clone() } else { format!("{first} – {last}") };
                        ui.add(egui::Label::new(RichText::new(&name).size(12.0).color(t.text_label)).truncate())
                            .on_hover_text(format!("{}: {name}", tr("Capture order")));
                    }
                    ui.label(RichText::new(format!("{} {}  ·  {} {}", ids.len(), tr("shown"), kept.len(), tr("keeps"))).size(13.0).color(t.text_dim));
                    let state = if ids.is_empty() {
                        tr("No shown frames")
                    } else if row["onScreen"] == true && seen_count == ids.len() {
                        if kept.is_empty() { tr("Seen · needs a keep") } else { tr("Ready to commit") }
                    } else {
                        tr("Needs full review")
                    };
                    ui.label(
                        RichText::new(state).size(13.0).strong().color(if row["onScreen"] == true && seen_count == ids.len() && !kept.is_empty() {
                            t.accent
                        } else {
                            t.text_label
                        }),
                    );
                    if seen_count < ids.len() {
                        ui.label(RichText::new(format!("{seen_count}/{} {}", ids.len(), tr("decision pictures seen"))).size(12.0).color(t.text_dim));
                    }
                    if hidden > 0 {
                        ui.label(RichText::new(format!("{hidden} {}", tr("hidden · left alone"))).size(12.0).color(t.caution));
                    }
                    if control(ui, &format!("cull:board:open:{stop}"), "Open stack", "Inspect the entire stack (G)", !ids.is_empty(), false) {
                        let at = if active { current.min(ids.len().saturating_sub(1)) } else { 0 };
                        if let Some(id) = ids.get(at) {
                            action(app, "cull.go", json!({"photo":id}));
                            app.cull_view.mode = Mode::Stage;
                        }
                    }
                };
                let mut pictures = |app: &mut LightcraftApp, ui: &mut Ui| {
                    let sheet = contact_sheet(&aspects, ui.available_width(), if active { current } else { 0 });
                    all = sheet.complete(ids.len());
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = GAP;
                        for (offset, &width) in sheet.widths.iter().enumerate() {
                            let f = sheet.start + offset;
                            let id = ids[f];
                            let selected = kept.contains(&id);
                            let focus = app.cull_view.board_cursor == (row_index, f);
                            let (rect, response) = ui.allocate_exact_size(vec2(width, sheet.height + 24.0), egui::Sense::click());
                            let image = Rect::from_min_max(rect.min + vec2(3.0, 3.0), rect.max - vec2(3.0, 23.0));
                            ui.painter().rect_filled(rect, 5.0, t.canvas);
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
                            let label = format!("{} · {}", f + 1, tr(caption));
                            let line = crate::widgets::one_line(ui.painter(), &label, FontId::proportional(12.0), color, rect.width() - 12.0);
                            ui.painter().galley(rect.left_bottom() + vec2(6.0, -20.0), line, color);
                            crate::widgets::announce_cell(&response, format!("{} {} · {} · {}", tr("Photo"), f + 1, names[f], tr(detail)), selected);
                            if ui.is_rect_visible(rect) {
                                crate::widgets::register_response(format!("cull:board:{stop}:{id}"), rect, &response);
                            }
                            let response = response.on_hover_text(format!("{} · {}", names[f], tr(detail)));
                            if super::release_pointer_focus(&response).clicked() && !ui.ctx().will_discard() {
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
                        ui.label(RichText::new(label).size(12.0).color(t.caution));
                    }
                };
                if wide {
                    // A normal vertical Separator fills the *available* cross
                    // axis of the ScrollArea, not the height of its neighbors.
                    // That used to enlarge every card to the entire viewport.
                    // Start both children at zero requested height and paint
                    // the divider only between their measured content bounds.
                    ui.allocate_ui_with_layout(vec2(ui.available_width(), 0.0), egui::Layout::left_to_right(egui::Align::Min), |ui| {
                        let metadata = ui
                            .allocate_ui_with_layout(vec2(158.0, 0.0), egui::Layout::top_down(egui::Align::LEFT), |ui| {
                                ui.set_width(158.0);
                                info(app, ui);
                            })
                            .response
                            .rect;
                        ui.add_space(8.0);
                        let strip = ui
                            .allocate_ui_with_layout(vec2(ui.available_width(), 0.0), egui::Layout::top_down(egui::Align::LEFT), |ui| {
                                pictures(app, ui);
                            })
                            .response
                            .rect;
                        let x = (metadata.right() + strip.left()) * 0.5;
                        let top = metadata.top().min(strip.top());
                        let bottom = metadata.bottom().max(strip.bottom());
                        if bottom > top {
                            ui.painter().vline(x, top..=bottom, Stroke::new(1.0, t.divider));
                        }
                    });
                } else {
                    info(app, ui);
                    ui.add_space(4.0);
                    pictures(app, ui);
                }
            });
        });
    if scroll {
        ui.scroll_to_rect(card.response.rect, None);
    }
    if all && ui.clip_rect().contains_rect(card.response.rect) && !ui.ctx().will_discard() && row["onScreen"] != true {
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
        app.cull_view.message = Some(tr("No undecided photos remain in this backlog").into());
        return;
    }
    if let Some(r) = command(app, "backlog.sitting", json!({"minutes":10,"observedOnly":true})) {
        adopt_run(app, r);
    }
}
fn adopt_run(app: &mut LightcraftApp, r: Value) {
    let hints = app.cull_view.hints;
    app.cull_view = State {
        mode: Mode::Start,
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
