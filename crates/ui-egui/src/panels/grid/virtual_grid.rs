//! Large collection grid. A viewport is always a normal-sized egui rectangle. Scroll coordinates
//! and section prefix heights are f64, so a 1-point wheel event still works at the end of 1M photos.

use super::virtual_layout::{LayoutKey, SECTION, Sections};
use super::{CellView, Follow, Seen, cell, follow_active, rows_between, wheel_step};
use crate::{LightcraftApp, theme::Tokens};
use egui::{Align2, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use lightcraft_catalog::{GroupBy, PhotoId, SortKey};
use serde_json::json;
use std::collections::HashSet;
use std::sync::Arc;

const RAIL: f32 = 52.0;
const PREFETCH: f64 = 0.65;
const MAX_SECTIONS_PER_FRAME: usize = 8;

#[derive(Default)]
pub(super) struct VirtualGrid {
    sections: Option<Sections>,
    scroll: f64,
    // ID as well as previous index: after insertions/deletion/crop or thumbnail zoom,
    // retain the pictured photo and its offset instead of an absolute coordinate.
    anchor: Option<(PhotoId, usize, f64)>,
    active_seen: bool,
    marquee: Option<egui::Pos2>,
}

fn rank(app: &mut LightcraftApp, ids: &[PhotoId], id: PhotoId, hint: usize) -> Option<usize> {
    // Typical resize and scroll anchors remain in the same or an adjacent section. The engine's
    // generation-keyed rank map handles an arbitrary jump without repeated full-list searches.
    let start = hint.saturating_sub(SECTION).min(ids.len());
    let end = hint.saturating_add(SECTION + 1).min(ids.len());
    ids.get(start..end).and_then(|r| r.iter().position(|x| *x == id)).map(|i| start + i).or_else(|| app.session.visible_positions().get(&id).copied())
}

impl VirtualGrid {
    pub(super) fn row_distance(&self, generation: u64, index: usize, down: bool) -> Option<u64> {
        let sections = self.sections.as_ref().filter(|s| s.key.generation == generation)?;
        let sec = index / SECTION;
        let local = index % SECTION;
        let measured = sections.cached(sec)?;
        if let Some(j) = super::vertical_neighbor(&measured.layout, local, down) {
            return Some(local.abs_diff(j) as u64);
        }
        let next = if down { sec.checked_add(1)? } else { sec.checked_sub(1)? };
        if next >= sections.len() {
            return Some(0);
        }
        let other = sections.cached(next)?;
        let row = if down { other.layout.rows.first()? } else { other.layout.rows.last()? };
        let x = measured.layout.cells.get(local)?.center().x;
        let j = (row.start..row.end).min_by(|a, b| {
            let dist = |i: usize| (other.layout.cells[i].center().x - x).abs();
            dist(*a).total_cmp(&dist(*b))
        })?;
        Some(index.abs_diff(next * SECTION + j) as u64)
    }

    pub(super) fn show(
        &mut self,
        app: &mut LightcraftApp,
        ui: &mut egui::Ui,
        generation: u64,
        ids: Arc<[PhotoId]>,
        square: bool,
        target: f32,
        date: Option<SortKey>,
        by: GroupBy,
        pages: &[f32],
    ) {
        let full = ui.available_rect_before_wrap();
        let rail = Rect::from_min_max(pos2((full.right() - RAIL).max(full.left()), full.top()), full.max);
        let area = Rect::from_min_max(full.min, pos2(rail.left(), full.bottom()));
        let h = f64::from(area.height().max(1.0));
        let width = (area.width() - 8.0).max(1.0);
        let key = LayoutKey { generation, width: width.to_bits(), target: target.to_bits(), square, date, by };
        let follow = follow_active(ui.ctx(), egui::Id::unique("grid-follow-active"), Seen::grid(app));
        let rebuild = self.sections.as_ref().is_none_or(|s| s.key != key);
        let mut sections = if rebuild {
            app.caches.grid_stats.layout_builds += 1;
            app.caches.grid_stats.view_builds += 1;
            Sections::new(key, ids.clone())
        } else {
            self.sections.take().unwrap_or_else(|| Sections::new(key, ids.clone()))
        };
        if sections.len() == 0 {
            self.sections = Some(sections);
            return;
        }
        let active = app.session.selection.active;
        if rebuild && follow != Follow::NewOrder {
            if let Some((id, old, delta)) = self.anchor {
                if let Some(at) = rank(app, &ids, id, old).or_else(|| (!ids.is_empty()).then(|| old.min(ids.len() - 1))) {
                    let s = at / SECTION;
                    if let Some(m) = sections.measure(s, &app.session.catalog, &mut app.caches.grid_stats)
                        && let Some(r) = m.layout.cells.get(at % SECTION)
                    {
                        self.scroll = sections.start(s) + f64::from(r.top()) - delta;
                    }
                }
            }
        }
        if follow == Follow::Active || (follow == Follow::NewOrder && self.active_seen) {
            if let Some(at) = active.and_then(|id| rank(app, &ids, id, self.anchor.map_or(0, |a| a.1))) {
                let s = at / SECTION;
                let m = sections.measure(s, &app.session.catalog, &mut app.caches.grid_stats);
                if let Some(r) = m.as_ref().and_then(|m| m.layout.cells.get(at % SECTION)) {
                    let t = sections.start(s) + f64::from(r.top());
                    let b = sections.start(s) + f64::from(r.bottom());
                    if t < self.scroll {
                        self.scroll = t;
                    } else if b > self.scroll + h {
                        self.scroll = b - h;
                    }
                }
            }
        } else if follow == Follow::NewOrder {
            self.scroll = 0.0;
        }

        crate::widgets::register(ui, "grid:scroll", area);
        let wheel = wheel_step(ui, egui::Id::unique("grid-wheel"), area, area.height(), false);
        self.scroll -= f64::from(wheel.y);
        for step in pages {
            self.scroll += f64::from(*step) * h;
        }
        let scrubbed = self.rail(app, ui, &sections, rail, h);
        let limit = (sections.total() - h).max(0.0);
        self.scroll = self.scroll.clamp(0.0, limit);
        let bottom = limit > 0.0 && limit - self.scroll < 0.5;
        // Fix the section/inside offset, then measure the nearby sections. Prefix changes
        // above it are cancelled before painting, including while scrubbing the time rail.
        let pin = sections.at(self.scroll);
        let old_top = sections.start(pin);
        let old_height = sections.start(pin + 1) - old_top;
        let was_measured = sections.cached(pin).is_some();
        let local = self.scroll - old_top;
        sections.measure(pin, &app.session.catalog, &mut app.caches.grid_stats);
        let mut inside = local;
        if !was_measured && old_height > 0.0 {
            inside = local / old_height * (sections.start(pin + 1) - sections.start(pin));
        }
        self.scroll = sections.start(pin) + inside;
        let first = sections.at((self.scroll - h * PREFETCH).max(0.0));
        let mut last = sections.at(self.scroll + h * (1.0 + PREFETCH));
        last = last.min(first + MAX_SECTIONS_PER_FRAME - 1);
        for s in first..=last {
            sections.measure(s, &app.session.catalog, &mut app.caches.grid_stats);
        }
        self.scroll = sections.start(pin) + inside;
        if bottom {
            self.scroll = (sections.total() - h).max(0.0);
        }
        self.scroll = self.scroll.clamp(0.0, (sections.total() - h).max(0.0));
        // A scrub may land just beyond the measured windows after correction. At most one
        // additional bounded window is measured here; no loop over the library.
        let first = sections.at((self.scroll - h * PREFETCH).max(0.0));
        let last = sections.at(self.scroll + h * (1.0 + PREFETCH)).min(first + MAX_SECTIONS_PER_FRAME - 1);
        let pin = sections.at(self.scroll);
        let base = sections.start(pin);
        for s in first..=last {
            sections.measure(s, &app.session.catalog, &mut app.caches.grid_stats);
        }
        self.scroll += sections.start(pin) - base;
        if bottom {
            self.scroll = (sections.total() - h).max(0.0);
        }
        self.scroll = self.scroll.clamp(0.0, (sections.total() - h).max(0.0));

        let (_, _) = ui.allocate_exact_size(full.size(), Sense::hover());
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area));
        child.set_clip_rect(area.intersect(ui.clip_rect()));
        let t = Tokens::get(ui.ctx());
        let bg = child.interact(area, egui::Id::unique("grid-marquee"), Sense::drag());
        if bg.drag_started_by(egui::PointerButton::Primary) {
            self.marquee = child.input(|i| i.pointer.press_origin());
        }
        let ppp = ui.ctx().pixels_per_point();
        let mut visible = HashSet::new();
        let mut on_screen = Vec::new();
        let mut visited = 0u64;
        self.anchor = None;
        self.active_seen = false;
        let first = sections.at((self.scroll - h * PREFETCH).max(0.0));
        let last = sections.at(self.scroll + h * (1.0 + PREFETCH)).min(first + MAX_SECTIONS_PER_FRAME - 1);
        let mut paint_order: Vec<_> = (first..=last).collect();
        // Visible sections first; overscan with scroll direction favoured.
        paint_order.sort_by_key(|s| {
            let top = sections.start(*s);
            let end = sections.start(*s + 1);
            if end >= self.scroll && top <= self.scroll + h {
                0
            } else if (wheel.y < 0.0 && top > self.scroll) || (wheel.y > 0.0 && end < self.scroll) {
                1
            } else {
                2
            }
        });
        for s in paint_order {
            let Some(m) = sections.cached(s) else { continue };
            let offset = sections.start(s) - self.scroll;
            let min = (-h * PREFETCH - offset) as f32;
            let max = (h * (1.0 + PREFETCH) - offset) as f32;
            for row in rows_between(&m.layout.rows, min, max) {
                for i in row.start..row.end {
                    let at = s * SECTION + i;
                    let (Some(id), Some(rect)) = (ids.get(at).copied(), m.layout.cells.get(i).copied()) else { continue };
                    visited += 1;
                    let relative = sections.relative(s, rect, self.scroll);
                    let r = relative.translate(area.min.to_vec2());
                    let onscreen = r.intersects(area);
                    if onscreen {
                        self.active_seen |= active == Some(id);
                        on_screen.push((id, r));
                        if self.anchor.is_none_or(|a| at < a.1) {
                            self.anchor = Some((id, at, f64::from(relative.top())));
                        }
                    }
                    visible.insert(id);
                    let stack = app.session.catalog.stack_of(id).map(|st| (st.id, st.position(id).unwrap_or(0)));
                    cell(app, &mut child, id, r, CellView { square, onscreen, ppp, stack });
                }
            }
            for (run, rect) in m.runs.iter().zip(&m.layout.headers) {
                let r = sections.relative(s, *rect, self.scroll).translate(area.min.to_vec2());
                if r.intersects(area) {
                    let local_ids = &ids[s * SECTION..(s * SECTION + SECTION).min(ids.len())];
                    super::section_header(app, &mut child, run, local_ids, r);
                }
            }
        }
        if let Some(from) = self.marquee
            && let Some(to) = child.input(|i| i.pointer.latest_pos())
        {
            let selection = Rect::from_two_pos(from, to).intersect(area);
            child.painter().rect_filled(selection, 0.0, t.accent.gamma_multiply(0.15));
            child.painter().rect_stroke(selection, 0.0, Stroke::new(1.0, t.accent), StrokeKind::Inside);
            if bg.drag_stopped_by(egui::PointerButton::Primary) {
                let selected: Vec<u64> = on_screen.iter().filter(|(_, r)| r.intersects(selection)).map(|(id, _)| id.0).collect();
                if !selected.is_empty() {
                    let mode = if child.input(|i| i.modifiers.shift || i.modifiers.command) { "add" } else { "replace" };
                    let _ = app.run("library.select", json!({"ids":selected,"mode":mode}));
                }
                self.marquee = None;
            }
        }
        if !child.input(|i| i.pointer.primary_down()) {
            self.marquee = None;
        }
        app.grid_scroll = Some(self.scroll as f32); // legacy screen inspection only; geometry stays f64
        app.caches.grid_stats.cells_visited += visited;
        app.renderer.evict_thumbs(&visible);
        sections.trim(first, last);
        let needs_geometry = (sections.at(self.scroll)..=sections.at(self.scroll + h)).any(|s| sections.cached(s).is_none());
        self.sections = Some(sections);
        if scrubbed || wheel.y != 0.0 || needs_geometry {
            ui.ctx().request_repaint();
        }
    }

    fn rail(&mut self, app: &mut LightcraftApp, ui: &mut egui::Ui, sections: &Sections, rail: Rect, h: f64) -> bool {
        let t = Tokens::get(ui.ctx());
        let p = ui.painter_at(rail);
        p.rect_filled(rail, 0.0, t.canvas);
        let track = rail.shrink2(vec2(4.0, 2.0));
        let response = ui.interact(track, egui::Id::unique("grid-time-rail"), Sense::click_and_drag());
        crate::widgets::register(ui, "slider:grid-time-rail", track);
        let dated = matches!(sections.key.date, Some(SortKey::CaptureDate | SortKey::ImportDate | SortKey::EditDate));
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Slider, true, if dated { "Photo time rail" } else { "Photo position" }));
        let mut changed = false;
        let limit = (sections.total() - h).max(0.0);
        let fraction_at = |y: f32| f64::from(((y - track.top()) / track.height().max(1.0)).clamp(0.0, 1.0));
        if response.clicked() || response.dragged() {
            response.request_focus();
            if let Some(q) = response.interact_pointer_pos() {
                self.scroll = limit * fraction_at(q.y);
                changed = true;
            }
        }
        if response.has_focus() {
            let step = ui.input_mut(|i| {
                if i.consume_key(egui::Modifiers::NONE, egui::Key::Home) {
                    Some(-1.0)
                } else if i.consume_key(egui::Modifiers::NONE, egui::Key::End) {
                    Some(1.0)
                } else if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) {
                    Some(-0.025)
                } else if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) {
                    Some(0.025)
                } else if i.consume_key(egui::Modifiers::SHIFT, egui::Key::ArrowUp) {
                    Some(-0.1)
                } else if i.consume_key(egui::Modifiers::SHIFT, egui::Key::ArrowDown) {
                    Some(0.1)
                } else {
                    None
                }
            });
            if let Some(step) = step {
                self.scroll = (self.scroll + limit * step).clamp(0.0, limit);
                changed = true;
            }
        }
        // Tick labels are actual sampled capture/import/edit dates; their position is ordinal
        // photo density, never a claim about unsampled decisions.
        let font = Tokens::role(ui, craft::theme::TypeRole::Caption);
        if dated && let Some(sort) = sections.key.date {
            let n = (track.height() / 28.0).floor().clamp(1.0, 24.0) as usize;
            let mut previous = String::new();
            for i in 0..=n {
                let fraction = i as f64 / n as f64;
                let at = ((sections.ids.len().saturating_sub(1)) as f64 * fraction) as usize;
                let Some(id) = sections.ids.get(at) else { continue };
                let key = app.session.catalog.date_group(*id, sort, GroupBy::Month);
                if key == previous || key.is_empty() {
                    continue;
                }
                previous = key.clone();
                let y = track.top() + track.height() * fraction as f32;
                p.text(pos2(track.left(), y), Align2::LEFT_CENTER, key, font.clone(), t.text_dim);
            }
        }
        let y = track.top() + track.height() * (if limit > 0.0 { (self.scroll / limit).clamp(0.0, 1.0) as f32 } else { 0.0 });
        p.line_segment([pos2(track.left(), y), pos2(track.right(), y)], Stroke::new(2.0, t.accent));
        if response.hovered()
            && let Some(q) = ui.ctx().pointer_hover_pos()
        {
            let f = fraction_at(q.y);
            let at = (sections.ids.len().saturating_sub(1) as f64 * f) as usize;
            if let Some(id) = sections.ids.get(at).copied() {
                let label = sections
                    .key
                    .date
                    .map(|sort| app.session.catalog.date_group(id, sort, GroupBy::Day))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| format!("Photo {} of {}", at + 1, sections.ids.len()));
                super::request_thumb(app, id, 256, 4);
                let thumb = app.renderer.thumb(id).map(|tex| (tex.id(), tex.size));
                response.on_hover_ui(|ui| {
                    ui.label(label);
                    if let Some((id, [w, h])) = thumb {
                        let scale = 120.0 / (w.max(h).max(1) as f32);
                        ui.add(egui::Image::new((id, vec2(w as f32 * scale, h as f32 * scale))));
                    }
                });
            }
        }
        changed
    }
}
