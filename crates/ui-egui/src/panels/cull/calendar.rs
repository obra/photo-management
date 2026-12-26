//! One day per cell, grouped into ISO-week half-years. Only visible year bands
//! are laid out; changing the selected date does not rescan the catalog.
use crate::{LightcraftApp, i18n::tr, theme::Tokens};
use chrono::{Datelike, NaiveDate, Weekday};
use egui::{Align2, FontId, Rect, RichText, Stroke, StrokeKind, Ui, pos2, vec2};
use serde_json::Value;
use std::collections::BTreeMap;

const COLS: usize = 27;
#[derive(Clone, Debug)]
struct Day {
    date: NaiveDate,
    photos: u64,
    undecided: u64,
}
#[derive(Default)]
struct Band {
    year: i32,
    half: u32,
    cells: BTreeMap<(u32, u32), usize>,
    photos: u64,
    undecided: u64,
}
#[derive(Default)]
pub(super) struct Calendar {
    days: Vec<Day>,
    bands: Vec<Band>,
    selected: Option<usize>,
    undated: (u64, u64),
    known: bool,
    seek: bool,
}
impl Calendar {
    pub(super) fn from_json(value: &Value) -> Self {
        let mut out = Self { known: value.is_array(), seek: true, ..Default::default() };
        // A sparse archive still has its honest weekday position rather than
        // compacting unrelated dates into an unlabelled list of photographs.
        let mut groups: BTreeMap<(i32, u32), Band> = BTreeMap::new();
        let mut dated = BTreeMap::new();
        for row in value.as_array().into_iter().flatten() {
            let photos = row["photos"].as_u64().unwrap_or(0);
            let undecided = row["undecided"].as_u64().unwrap_or(0).min(photos);
            let Some(date) = row["day"].as_str().and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok()) else {
                out.undated.0 = out.undated.0.saturating_add(photos);
                out.undated.1 = out.undated.1.saturating_add(undecided);
                continue;
            };
            if photos > 0 {
                dated.insert(date, (photos, undecided));
            }
        }
        for (date, (photos, undecided)) in dated {
            let week = date.iso_week();
            let half = (week.week() - 1) / COLS as u32;
            let cell = ((week.week() - 1) % COLS as u32, date.weekday().num_days_from_monday());
            let band = groups.entry((week.year(), half)).or_insert_with(|| Band { year: week.year(), half, ..Default::default() });
            band.cells.insert(cell, out.days.len());
            band.photos = band.photos.saturating_add(photos);
            band.undecided = band.undecided.saturating_add(undecided);
            out.days.push(Day { date, photos, undecided });
        }
        out.bands = groups.into_values().collect();
        out
    }
    pub(super) fn chosen_day(&self) -> Option<String> {
        self.selected.and_then(|i| self.days.get(i)).map(|d| d.date.to_string())
    }
    fn step(&mut self, forward: bool) {
        if self.days.is_empty() {
            return;
        }
        self.selected = Some(match self.selected {
            Some(i) if forward => (i + 1).min(self.days.len() - 1),
            Some(i) => i.saturating_sub(1),
            None if forward => 0,
            None => self.days.len() - 1,
        });
        self.seek = true;
    }
}
pub(super) fn key(app: &mut LightcraftApp, key: egui::Key) -> bool {
    match key {
        egui::Key::ArrowRight | egui::Key::ArrowDown | egui::Key::L | egui::Key::J => app.cull_view.calendar.step(true),
        egui::Key::ArrowLeft | egui::Key::ArrowUp | egui::Key::H | egui::Key::K => app.cull_view.calendar.step(false),
        _ => return false,
    }
    true
}
pub(super) fn show(app: &mut LightcraftApp, ui: &mut Ui) {
    let mut cal = std::mem::take(&mut app.cull_view.calendar);
    let t = Tokens::get(ui.ctx());
    let mut open = None;
    ui.label(RichText::new(tr("Archive calendar")).size(18.0).strong().color(t.text));
    ui.label(RichText::new(tr("Each square is one capture day. Color shows the share of its photos still undecided.")).size(12.0).color(t.text_dim));
    ui.horizontal_wrapped(|ui| {
        for (fraction, label) in [(0.0, "Decided"), (0.5, "Partly undecided"), (1.0, "Undecided")] {
            legend(ui, t.cell.lerp_to_gamma(t.accent, 0.82 * fraction), label);
        }
        legend(ui, t.canvas, "No photos");
    });
    if cal.undated.0 > 0 {
        ui.label(
            RichText::new(format!("{} {} · {} {}", cal.undated.0, tr("undated photos"), cal.undated.1, tr("undecided; included in the backlog")))
                .size(12.0)
                .color(t.text_dim),
        );
    }
    if let Some(d) = cal.selected.and_then(|i| cal.days.get(i)) {
        egui::Frame::NONE.fill(t.chrome).stroke(Stroke::new(1.0, t.divider)).corner_radius(6.0).inner_margin(egui::Margin::symmetric(10, 7)).show(
            ui,
            |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(d.date.to_string()).strong().color(t.text));
                    ui.label(RichText::new(format!("{} {} · {} {}", d.photos, tr("photos"), d.undecided, tr("undecided"))).color(t.text_dim));
                    if super::board::control(ui, "cull:calendar:day", "Cull this day", "Start culling the selected day (Return)", true, true) {
                        open = Some(d.date.to_string());
                    }
                });
            },
        );
    } else {
        ui.label(RichText::new(tr("Select a day to inspect its counts; double-click or Return to cull it.")).size(12.0).color(t.text_dim));
    }
    if cal.bands.is_empty() {
        let (title, detail) = if !cal.known {
            (tr("Calendar unavailable"), tr("Refresh the backlog to try loading its dates again."))
        } else if cal.undated.0 > 0 {
            (tr("No dated photos"), tr("Undated photos are available in the next sitting."))
        } else {
            (tr("No capture days yet"), tr("Photos with a recorded capture date will appear here."))
        };
        egui::Frame::NONE.fill(t.chrome).stroke(Stroke::new(1.0, t.divider)).corner_radius(8.0).inner_margin(egui::Margin::same(18)).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(RichText::new(title).size(16.0).strong());
            ui.label(RichText::new(detail).color(t.text_dim));
        });
    } else {
        // Fit half a year in the available width; very narrow windows can
        // scroll horizontally without changing ISO-week positions.
        let gap = 3.0;
        let size = ((ui.available_width() - 54.0 - gap * (COLS - 1) as f32) / COLS as f32).floor().clamp(14.0, 25.0);
        let width = 54.0 + COLS as f32 * size + (COLS - 1) as f32 * gap;
        let height = 58.0 + 7.0 * size + 6.0 * gap;
        let mut area = egui::ScrollArea::both().id_salt("cull-calendar-weeks").auto_shrink([false, false]);
        if cal.seek {
            let band = cal
                .selected
                .and_then(|index| cal.bands.iter().position(|b| b.cells.values().any(|&i| i == index)))
                .or_else(|| cal.bands.iter().rposition(|b| b.undecided > 0))
                .unwrap_or(cal.bands.len() - 1);
            area = area.vertical_scroll_offset(band as f32 * (height + ui.spacing().item_spacing.y));
            if !ui.ctx().will_discard() {
                cal.seek = false;
            }
        }
        area.show_rows(ui, height, cal.bands.len(), |ui, range| {
            crate::widgets::announce_region(ui, egui::accesskit::Role::List, tr("Calendar days"));
            for i in range {
                let band = &cal.bands[i];
                let (card, _) = ui.allocate_exact_size(vec2(width, height), egui::Sense::hover());
                ui.painter().rect_filled(card, 7.0, t.chrome);
                ui.painter().rect_stroke(card, 7.0, Stroke::new(1.0, t.divider), StrokeKind::Inside);
                let origin = card.min + vec2(36.0, 45.0);
                let week_from = band.half * COLS as u32 + 1;
                let week_to = ((band.half + 1) * COLS as u32).min(NaiveDate::from_ymd_opt(band.year, 12, 28).map_or(52, |d| d.iso_week().week()));
                ui.painter().text(
                    card.min + vec2(12.0, 11.0),
                    Align2::LEFT_TOP,
                    format!("{}  ·  {} {:02}–{:02}", band.year, tr("Weeks"), week_from, week_to),
                    FontId::proportional(13.0),
                    t.text,
                );
                ui.painter().text(
                    card.right_top() + vec2(-12.0, 11.0),
                    Align2::RIGHT_TOP,
                    format!("{} {} · {} {}", band.photos, tr("photos"), band.undecided, tr("undecided")),
                    FontId::proportional(12.0),
                    t.text_dim,
                );
                let months = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
                let mut last_month = None;
                for col in 0..COLS as u32 {
                    if let Some(date) = NaiveDate::from_isoywd_opt(band.year, week_from + col, Weekday::Mon) {
                        let month = date.month0() as usize;
                        if last_month != Some(month) {
                            ui.painter().text(
                                pos2(origin.x + col as f32 * (size + gap), origin.y - 5.0),
                                Align2::LEFT_BOTTOM,
                                tr(months[month]),
                                FontId::proportional(10.0),
                                t.text_dim,
                            );
                            last_month = Some(month);
                        }
                    }
                }
                for weekday in 0..7u32 {
                    let lead = ["M", "T", "W", "T", "F", "S", "S"][weekday as usize];
                    ui.painter().text(
                        pos2(origin.x - 9.0, origin.y + weekday as f32 * (size + gap) + size * 0.5),
                        Align2::RIGHT_CENTER,
                        tr(lead),
                        FontId::monospace(11.0),
                        t.text_dim,
                    );
                    for week in 0..COLS as u32 {
                        let at = origin + vec2(week as f32 * (size + gap), weekday as f32 * (size + gap));
                        let rect = Rect::from_min_size(at, vec2(size, size));
                        if let Some(&index) = band.cells.get(&(week, weekday)) {
                            let d = &cal.days[index];
                            let fraction = (d.undecided as f32 / d.photos.max(1) as f32).clamp(0.0, 1.0);
                            let selected = cal.selected == Some(index);
                            let response = ui.interact(rect, ui.scope_id().with(("calendar-day", d.date)), egui::Sense::click());
                            let fill = t.cell.lerp_to_gamma(t.accent, 0.82 * fraction);
                            ui.painter().rect_filled(rect, 3.0, if response.hovered() { fill.lerp_to_gamma(t.text, 0.16) } else { fill });
                            if fraction == 0.0 {
                                ui.painter().circle_filled(rect.center(), 2.0, t.text_dim);
                            }
                            if selected || response.hovered() {
                                ui.painter().rect_stroke(
                                    rect.expand(1.0),
                                    4.0,
                                    Stroke::new(if selected { 2.0 } else { 1.0 }, if selected { t.focus } else { t.text_dim }),
                                    StrokeKind::Inside,
                                );
                            }
                            let tip = format!("{}: {} {} · {} {}", d.date, d.photos, tr("photos"), d.undecided, tr("undecided"));
                            crate::widgets::announce_cell(&response, &tip, selected);
                            if ui.is_rect_visible(rect) {
                                crate::widgets::register_response(format!("cull:calendar:{}", d.date), rect, &response);
                            }
                            let response = response.on_hover_text(tip);
                            if super::release_pointer_focus(&response).clicked() && !ui.ctx().will_discard() {
                                cal.selected = Some(index);
                                if response.double_clicked() {
                                    open = Some(d.date.to_string());
                                }
                            }
                        } else {
                            ui.painter().rect_filled(rect, 3.0, t.canvas);
                            ui.painter().rect_stroke(rect, 3.0, Stroke::new(1.0, t.divider), StrokeKind::Inside);
                        }
                    }
                }
            }
        });
    }
    if let Some(day) = open {
        super::board::day(app, &day);
    }
    if app.cull_view.mode == super::Mode::Backlog {
        app.cull_view.calendar = cal;
    }
}

fn legend(ui: &mut Ui, fill: egui::Color32, label: &str) {
    let t = Tokens::get(ui.ctx());
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let (rect, _) = ui.allocate_exact_size(vec2(12.0, 12.0), egui::Sense::hover());
        ui.painter().rect_filled(rect, 2.0, fill);
        ui.painter().rect_stroke(rect, 2.0, Stroke::new(1.0, t.divider), StrokeKind::Inside);
        if label == "Decided" {
            ui.painter().circle_filled(rect.center(), 2.0, t.text_dim);
        }
        ui.label(RichText::new(tr(label)).size(11.0).color(t.text_dim));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn sparse_days_keep_their_calendar_week_and_weekday() {
        let calendar = Calendar::from_json(
            &json!([{"day":"2026-01-01","photos":10,"undecided":5},{"day":"2026-01-08","photos":2,"undecided":0},{"day":"2026-12-31","photos":1,"undecided":1}]),
        );
        assert_eq!(calendar.bands.len(), 2);
        assert_eq!(calendar.bands[0].cells.get(&(0, 3)), Some(&0));
        assert_eq!(calendar.bands[0].cells.get(&(1, 3)), Some(&1));
        assert_eq!(calendar.bands[1].cells.get(&(25, 3)), Some(&2));
    }
    #[test]
    fn calendar_keeps_real_date_order_and_names_undated_work() {
        let mut calendar = Calendar::from_json(&json!([
            {"day":"2026-09-03","photos":8,"undecided":3},
            {"day":null,"photos":12,"undecided":7},
            {"day":"2026-01-01","photos":2,"undecided":0}
        ]));
        assert_eq!(calendar.undated, (12, 7));
        assert!(calendar.known);
        assert!(calendar.chosen_day().is_none());
        calendar.step(true);
        assert_eq!(calendar.chosen_day().as_deref(), Some("2026-01-01"));
        calendar.step(true);
        assert_eq!(calendar.chosen_day().as_deref(), Some("2026-09-03"));
        assert!(calendar.seek);
        assert!(!Calendar::from_json(&Value::Null).known);
        assert!(Calendar::from_json(&json!([])).known);
    }
}
