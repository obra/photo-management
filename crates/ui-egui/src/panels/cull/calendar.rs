//! One day per cell, grouped into ISO-week half-years. Only visible year bands
//! are laid out; changing the selected date does not rescan the catalog.
use crate::{LightcraftApp, i18n::tr, theme::Tokens};
use chrono::{Datelike, NaiveDate};
use egui::{RichText, Ui, vec2};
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
}
#[derive(Default)]
pub(super) struct Calendar {
    days: Vec<Day>,
    bands: Vec<Band>,
    selected: Option<usize>,
}
impl Calendar {
    pub(super) fn from_json(value: &Value) -> Self {
        let mut out = Self::default();
        // A sparse archive still has its honest weekday position rather than
        // compacting unrelated dates into an unlabelled list of photographs.
        let mut groups: BTreeMap<(i32, u32), Band> = BTreeMap::new();
        for row in value.as_array().into_iter().flatten() {
            let Some(date) = row["day"].as_str().and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok()) else {
                continue;
            };
            let week = date.iso_week();
            let half = (week.week() - 1) / COLS as u32;
            let cell = ((week.week() - 1) % COLS as u32, date.weekday().num_days_from_monday());
            let band = groups.entry((week.year(), half)).or_insert_with(|| Band { year: week.year(), half, cells: BTreeMap::new() });
            band.cells.insert(cell, out.days.len());
            out.days.push(Day { date, photos: row["photos"].as_u64().unwrap_or(0), undecided: row["undecided"].as_u64().unwrap_or(0) });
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
    let chosen = cal.chosen_day();
    ui.horizontal(|ui| {
        ui.label(tr("Days with photos · brighter means more undecided"));
        if let Some(day) = chosen.as_ref() {
            ui.monospace(day);
            if super::button(ui, "Cull this day", "Start culling the selected day (Return)") {
                super::board::day(app, day);
            }
        }
    });
    let t = Tokens::get(ui.ctx());
    let mut open = None;
    let size = 24.0;
    egui::ScrollArea::both().id_salt("cull-calendar-weeks").show_rows(ui, 212.0, cal.bands.len(), |ui, range| {
        for i in range {
            let band = &cal.bands[i];
            ui.heading(format!("{} · {} {}–{}", band.year, tr("Weeks"), band.half * COLS as u32 + 1, (band.half + 1) * COLS as u32));
            for weekday in 0..7 {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    let lead = ["M", "T", "W", "T", "F", "S", "S"][weekday as usize];
                    ui.add_sized([18.0, size], egui::Label::new(lead));
                    for week in 0..COLS as u32 {
                        if let Some(&index) = band.cells.get(&(week, weekday)) {
                            let d = &cal.days[index];
                            let fraction = if d.photos > 0 { d.undecided as f32 / d.photos as f32 } else { 0.0 };
                            let fill = t.cell.lerp_to_gamma(t.accent, 0.55 * fraction);
                            let text = RichText::new(d.date.day().to_string()).monospace().small().color(t.text);
                            let response = ui.add_sized([size, size], egui::Button::new(text).fill(fill).selected(cal.selected == Some(index)));
                            let tip = format!("{}: {} {} · {} {}", d.date, d.photos, tr("photos"), d.undecided, tr("undecided"));
                            crate::widgets::announce_cell(&response, &tip, cal.selected == Some(index));
                            if super::release_pointer_focus(&response.clone().on_hover_text(tip)).clicked() {
                                cal.selected = Some(index);
                                if response.double_clicked() {
                                    open = Some(d.date.to_string());
                                }
                            }
                        } else {
                            let (rect, _) = ui.allocate_exact_size(vec2(size, size), egui::Sense::hover());
                            ui.painter().rect_filled(rect, 2.0, t.chrome);
                        }
                    }
                });
            }
        }
    });
    if let Some(day) = open {
        super::board::day(app, &day);
    }
    if app.cull_view.mode == super::Mode::Backlog {
        app.cull_view.calendar = cal;
    }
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
}
