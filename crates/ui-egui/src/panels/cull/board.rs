//! Board and backlog. A page commits only fully presented and current rows.
use super::{Mode, State, action, button, command, contextual};
use crate::{LightcraftApp, i18n::tr, theme::Tokens};
use egui::{RichText, Ui, vec2};
use serde_json::{Value, json};
use std::collections::BTreeSet;

const ROWS: usize = 6;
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
        .filter(|r| r["onScreen"] == true)
        .filter_map(|r| {
            let ks = keep(r);
            (!ks.is_empty()).then(|| json!({"stop":r["stop"],"keep":ks}))
        })
        .collect();
    if chosen.is_empty() {
        app.cull_view.message = Some(tr("No fully seen row with a keep; nothing changed").into());
        return;
    }
    let p = contextual(app, json!({"rows":chosen,"requireDecisionQuality":true}));
    if let Some(r) = command(app, "cull.boardCommit", p) {
        app.cull_view.message = Some(format!("{} {} · {} {}", r["changed"], tr("changes"), r["leftAlone"], tr("left alone")));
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
    ui.horizontal(|ui| {
        if button(ui, "Previous page", "Previous review page") {
            open(app, Some(page.saturating_sub(1)));
        }
        ui.heading(format!("{} · {} / {}", tr("Review board"), (page + 1).min(pages), pages));
        if button(ui, "Next page", "Next review page") {
            open(app, Some((page + 1).min(pages.saturating_sub(1))));
        }
        if button(ui, "Commit page", "Commit fully seen rows (Return)") {
            commit(app);
        }
        if button(ui, "Back to stack", "Back to staged stack (Esc)") {
            app.cull_view.mode = Mode::Stage;
        }
    });
    ui.label(tr("Choose keeps. Only complete, seen rows with a keep will change."));
    if let Some(msg) = app.cull_view.message.as_ref() {
        ui.label(msg);
    }
    if rows.is_empty() {
        ui.label(tr("No stacks remain on this page."));
        return;
    }
    egui::ScrollArea::vertical().id_salt("cull-board").show_rows(ui, 132.0, rows.len(), |ui, range| {
        for row_index in range {
            let row = &rows[row_index];
            row_show(app, ui, row, row_index);
        }
    });
}
fn row_show(app: &mut LightcraftApp, ui: &mut Ui, row: &Value, row_index: usize) {
    let Some(stop) = row["stop"].as_u64() else {
        return;
    };
    let ids = ids(row);
    let kept = keep(row);
    let t = Tokens::get(ui.ctx());
    ui.horizontal(|ui| {
        ui.monospace(format!("{} {} · {} {} · {} {}", tr("Stop"), stop + 1, ids.len(), tr("photos"), row["hidden"], tr("hidden")));
        ui.label(if row["onScreen"] == true { tr("Seen") } else { tr("Not fully seen") });
        if button(ui, "Open stack", "Open stack for a closer look") {
            if let Some(id) = ids.first() {
                action(app, "cull.go", json!({"photo":id}));
                app.cull_view.mode = Mode::Stage;
            }
        }
    });
    let width = ui.available_width();
    // Under 96 points a photo is not a reviewable picture; open the stack
    // instead. No row with clipped or unpainted members is acknowledged.
    let max = (width / 100.0).floor().max(1.0) as usize;
    let count = ids.len().min(max);
    let mut all = ids.len() == count && !ids.is_empty();
    let size = vec2((width / count.max(1) as f32 - 8.0).clamp(90.0, 240.0), 89.0);
    ui.horizontal(|ui| {
        for (f, &id) in ids.iter().take(count).enumerate() {
            let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
            all &= super::pictures::board_image(app, ui, id, rect.shrink(2.0));
            let selected = kept.contains(&id);
            let cursor = app.cull_view.board_cursor == (row_index, f);
            if selected || cursor {
                ui.painter().rect_stroke(rect, 4.0, egui::Stroke::new(2.0, if selected { t.star } else { t.accent }), egui::StrokeKind::Inside);
            }
            if selected {
                ui.painter().text(rect.left_top() + vec2(8.0, 8.0), egui::Align2::LEFT_TOP, "P", egui::FontId::monospace(16.0), t.star);
            }
            crate::widgets::announce_cell(
                &response,
                format!("{} {} · {}", tr("Photo"), id, if selected { tr("Keep") } else { tr("Not selected") }),
                selected,
            );
            crate::widgets::register(ui, format!("cull:board:{stop}:{id}"), rect);
            if super::release_pointer_focus(&response).clicked() {
                app.cull_view.board_cursor = (row_index, f);
                choose(app, id, false);
            }
        }
        if count < ids.len() {
            ui.label(format!("+{} {}", ids.len() - count, tr("more; open stack")));
        }
    });
    if all && row["onScreen"] != true {
        app.cull_view.presentation.board_rows.push((stop as u32, ids));
    }
}
pub(super) fn backlog(app: &mut LightcraftApp) {
    let summary = app.run("backlog.summary", json!({})).unwrap_or_default();
    let days = app.run("backlog.days", json!({})).unwrap_or_default();
    let shoots = app.run("backlog.shoots", json!({})).unwrap_or_default();
    app.cull_view.backlog = json!({"summary":summary,"days":days["days"],"shoots":shoots["shoots"]});
}
pub(super) fn start_sitting(app: &mut LightcraftApp) {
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
fn day(app: &mut LightcraftApp, day: &str) {
    if let Some(r) = command(app, "backlog.day", json!({"day":day,"observedOnly":true})) {
        adopt_run(app, r);
    }
}
pub(super) fn show_backlog(app: &mut LightcraftApp, ui: &mut Ui) {
    let data = std::mem::take(&mut app.cull_view.backlog);
    let t = Tokens::get(ui.ctx());
    let undone = data["summary"]["undecided"].as_u64().unwrap_or(0);
    let rejected = data["summary"]["total"]["rejectedBytes"].as_u64().unwrap_or(0);
    ui.heading(tr("Not culled yet"));
    ui.label(format!("{undone} {} · {:.1} GB {}", tr("undecided"), rejected as f64 / 1e9, tr("in rejects")));
    let time = &data["summary"]["time"];
    if time["guess"] == false {
        ui.label(format!("{:.1} {}", time["seconds"].as_f64().unwrap_or(0.0) / 3600.0, tr("hours at your pace")));
    } else {
        ui.label(tr("Your pace will appear after more culling."));
    }
    ui.horizontal(|ui| {
        if button(ui, "Cull for 10 minutes", "Start the next sitting (Return)") {
            start_sitting(app);
        }
        if button(ui, "Refresh", "Refresh backlog counts") {
            backlog(app);
        }
        if button(ui, "Back to run", "Return to culling") {
            app.cull_view.mode = Mode::Stage;
        }
    });
    ui.label(tr("Days with photos · brighter means more undecided"));
    let days = data["days"].as_array().map(Vec::as_slice).unwrap_or_default();
    let cols = ((ui.available_width() / 86.0).floor() as usize).clamp(3, 16);
    egui::ScrollArea::vertical().id_salt("cull-calendar").show_rows(ui, 52.0, days.len().div_ceil(cols), |ui, range| {
        for r in range {
            ui.horizontal(|ui| {
                for entry in days.iter().skip(r * cols).take(cols) {
                    let Some(date) = entry["day"].as_str() else {
                        continue;
                    };
                    let count = entry["photos"].as_u64().unwrap_or(0);
                    let undecided = entry["undecided"].as_u64().unwrap_or(0);
                    let fraction = if count > 0 { undecided as f32 / count as f32 } else { 0.0 };
                    let fill = t.cell.lerp_to_gamma(t.accent, fraction * 0.35);
                    let text = format!("{date}\n{undecided}/{count}");
                    let resp = ui.add_sized([82.0, 44.0], egui::Button::new(RichText::new(text).monospace().small()).fill(fill));
                    if super::release_pointer_focus(&resp.on_hover_text(format!(
                        "{date}: {count} {} · {undecided} {}",
                        tr("photos"),
                        tr("undecided")
                    )))
                    .clicked()
                    {
                        day(app, date);
                    }
                }
            });
        }
    });
    if app.cull_view.mode == Mode::Backlog && app.cull_view.backlog.is_null() {
        app.cull_view.backlog = data;
    }
}
