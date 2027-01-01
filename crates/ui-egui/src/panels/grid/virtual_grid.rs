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

const RAIL: f32 = 76.0;
const PREFETCH: f64 = 0.65;
const MAX_SECTIONS_PER_FRAME: usize = 8;
const RAIL_BINS: usize = 64;
const RAIL_SLICE: usize = 1024;

struct RailSummary {
    ids: Arc<[PhotoId]>,
    revision: u64,
    scanned: Vec<bool>,
    count: [usize; RAIL_BINS],
    undecided: [usize; RAIL_BINS],
}
impl RailSummary {
    fn new(ids: Arc<[PhotoId]>, revision: u64) -> Self {
        Self { ids, revision, scanned: Vec::new(), count: [0; RAIL_BINS], undecided: [0; RAIL_BINS] }
    }
    fn bin(&self, i: usize) -> usize {
        (i.saturating_mul(RAIL_BINS) / self.ids.len().max(1)).min(RAIL_BINS - 1)
    }
    fn update(&mut self, app: &mut LightcraftApp) {
        let revision = app.session.catalog.revision;
        if self.revision != revision {
            if let Some(changed) =
                app.session.catalog.photos_changed_since(self.revision, lightcraft_catalog::Aspects::FLAG.with(lightcraft_catalog::Aspects::PRESENCE))
            {
                if changed.len() > RAIL_SLICE {
                    *self = Self::new(self.ids.clone(), revision);
                } else if !changed.is_empty() {
                    let rank = app.session.visible_positions();
                    for id in changed {
                        if let Some(i) = rank.get(&id).copied().filter(|i| *i < self.scanned.len()) {
                            let now =
                                app.session.catalog.photo(id).is_some() && app.session.catalog.exposure_flag(id) == lightcraft_catalog::Flag::None;
                            if now != self.scanned[i] {
                                let bin = self.bin(i);
                                if now {
                                    self.undecided[bin] += 1;
                                } else {
                                    self.undecided[bin] = self.undecided[bin].saturating_sub(1);
                                }
                                self.scanned[i] = now;
                            }
                        }
                    }
                }
                self.revision = revision;
            } else {
                *self = Self::new(self.ids.clone(), revision);
            }
        }
        let end = (self.scanned.len() + RAIL_SLICE).min(self.ids.len());
        for i in self.scanned.len()..end {
            let no =
                app.session.catalog.photo(self.ids[i]).is_some() && app.session.catalog.exposure_flag(self.ids[i]) == lightcraft_catalog::Flag::None;
            let b = self.bin(i);
            self.count[b] += 1;
            self.undecided[b] += usize::from(no);
            self.scanned.push(no);
        }
    }
    fn complete_bin(&self, b: usize) -> bool {
        let n = self.ids.len();
        let end = ((b + 1) * n).div_ceil(RAIL_BINS);
        self.scanned.len() >= end
    }
}

#[derive(Default)]
pub(super) struct VirtualGrid {
    library: u64,
    sections: Option<Sections>,
    scroll: f64,
    // ID as well as previous index: after insertions/deletion/crop or thumbnail zoom,
    // retain the pictured photo and its offset instead of an absolute coordinate.
    anchor: Option<(PhotoId, usize, f64)>,
    active_seen: bool,
    marquee: Option<(egui::Pos2, u64)>,
    rail_summary: Option<RailSummary>,
}

fn rank(app: &mut LightcraftApp, ids: &[PhotoId], id: PhotoId, hint: usize) -> Option<usize> {
    // Typical resize and scroll anchors remain in the same or an adjacent section. The engine's
    // generation-keyed rank map handles an arbitrary jump without repeated full-list searches.
    let start = hint.saturating_sub(SECTION).min(ids.len());
    let end = hint.saturating_add(SECTION + 1).min(ids.len());
    ids.get(start..end).and_then(|r| r.iter().position(|x| *x == id)).map(|i| start + i).or_else(|| {
        // A header command can publish a different list in this pass. A
        // current rank is usable only if it still names this exact photo in
        // the borrowed layout, never a hidden exposure's neighboring card.
        app.session.visible_positions().get(&id).copied().filter(|at| ids.get(*at) == Some(&id))
    })
}

/// Geometry of the exact return card, in its measured section. Prefix
/// heights can change while neighboring sections are measured, so retain
/// the local top and calculate the f64 offset again afterward.
#[derive(Clone, Copy)]
struct ReturnPin {
    section: usize,
    top: f64,
    y: f64,
}

impl ReturnPin {
    fn scroll(self, sections: &Sections, h: f64) -> f64 {
        (sections.start(self.section) + self.top - self.y).clamp(0.0, (sections.total() - h).max(0.0))
    }
}

pub(super) struct GridFrame<'a> {
    pub(super) generation: u64,
    pub(super) ids: Arc<[PhotoId]>,
    pub(super) square: bool,
    pub(super) style: super::GalleryStyle,
    pub(super) target: f32,
    pub(super) date: Option<SortKey>,
    pub(super) by: GroupBy,
    pub(super) pages: &'a [f32],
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

    pub(super) fn show(&mut self, app: &mut LightcraftApp, ui: &mut egui::Ui, frame: GridFrame<'_>) {
        let GridFrame { generation, ids, square, style, target, date, by, pages } = frame;
        let library = app.session.library_generation();
        if self.library != library {
            *self = Self::default();
            self.library = library;
        }
        if self.marquee.is_some_and(|(_, g)| g != generation) || app.session.view_updating() {
            self.marquee = None;
        }
        let full = ui.available_rect_before_wrap();
        let rail = Rect::from_min_max(pos2((full.right() - RAIL).max(full.left()), full.top()), full.max);
        let area = Rect::from_min_max(full.min, pos2(rail.left(), full.bottom()));
        let h = f64::from(area.height().max(1.0));
        let inset = super::gallery_inset(ui.ctx(), square);
        let width = (area.width() - 2.0 * inset).max(1.0);
        let key = LayoutKey { generation, width: width.to_bits(), target: target.to_bits(), square, date, by, inset: inset.to_bits(), style };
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
        crate::widgets::register(ui, "grid:scroll", area);
        let wheel = wheel_step(ui, egui::Id::unique("grid-wheel"), area, area.height(), false);
        // The ordinary selection-follow still records Seen on every pass.
        // Override it only for this exact Review return, or when fresh input
        // has canceled that return and should own the retained viewport.
        let mut pin = None;
        let restore = crate::contact_sheet::restore_grid(app, ui, generation, &ids, wheel.y != 0.0 || !pages.is_empty());
        let follow = match restore {
            crate::contact_sheet::Restore::Anchor(anchor) => {
                pin = Self::return_pin(app, &mut sections, &ids, anchor);
                if let Some(p) = pin {
                    self.scroll = p.scroll(&sections, h);
                    Follow::Stay
                } else {
                    // A missing/hidden card is not an excuse to pick another
                    // exposure. Keep the existing follow behavior.
                    crate::contact_sheet::anchor_unavailable(app);
                    follow
                }
            }
            crate::contact_sheet::Restore::UserInput | crate::contact_sheet::Restore::Deferred => Follow::Stay,
            crate::contact_sheet::Restore::ExpandedAnchor(_) => {
                crate::contact_sheet::cancel_restore(app);
                follow
            }
            crate::contact_sheet::Restore::None => follow,
        };
        let may_build_rank =
            follow != Follow::Stay && wheel.y == 0.0 && pages.is_empty() && !ui.input(|i| i.pointer.any_down() || i.pointer.any_released());
        let active = super::grid_follow_photo(app, generation, &ids, may_build_rank);
        if pin.is_none() {
            self.follow_scroll(app, &mut sections, &ids, (rebuild, follow, active, h));
        }
        self.scroll -= f64::from(wheel.y);
        for step in pages {
            self.scroll += f64::from(*step) * h;
        }
        if self.rail_summary.as_ref().is_none_or(|r| !Arc::ptr_eq(&r.ids, &ids)) {
            self.rail_summary = Some(RailSummary::new(ids.clone(), app.session.catalog.revision));
        }
        if let Some(summary) = &mut self.rail_summary {
            summary.update(app);
            if summary.scanned.len() < ids.len() {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(16));
            }
        }
        let scrubbed = self.rail(app, ui, &sections, rail, h);
        if scrubbed {
            // A real rail press/drag/key wins over a returning anchor. In
            // particular, never correct back to it after the rail moved.
            crate::contact_sheet::cancel_restore(app);
            pin = None;
        }
        self.measure_viewport(app, &mut sections, h);
        if let Some(p) = pin {
            // measure_viewport pins the section at scroll, not necessarily
            // the anchor's section (a date header may precede the card).
            // Earlier prefix estimates may now be exact. Restore against
            // the new prefix; permit one more bounded measurement window.
            self.scroll = p.scroll(&sections, h);
            let first = sections.at(self.scroll);
            let last = sections.at(self.scroll + h).min(first + MAX_SECTIONS_PER_FRAME - 1);
            if (first..=last).any(|s| sections.cached(s).is_none()) {
                self.measure_viewport(app, &mut sections, h);
                self.scroll = p.scroll(&sections, h);
            }
        }

        let (_, _) = ui.allocate_exact_size(full.size(), Sense::hover());
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area));
        child.set_clip_rect(area.intersect(ui.clip_rect()));
        let t = Tokens::get(ui.ctx());
        let bg = child.interact(area, egui::Id::unique(("grid-marquee", library, generation)), Sense::drag());
        if bg.drag_started_by(egui::PointerButton::Primary) && !app.session.view_updating() {
            self.marquee = child.input(|i| i.pointer.press_origin()).map(|p| (p, generation));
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
                    let y = sections.start(s) + f64::from(rect.top()) - self.scroll;
                    if onscreen {
                        self.active_seen |= active == Some(id);
                        on_screen.push((id, r));
                        if self.anchor.is_none_or(|a| at < a.1) {
                            self.anchor = Some((id, at, y));
                        }
                    }
                    let painted = r.intersect(child.clip_rect()).is_positive() && app.session.catalog.photo(id).is_some();
                    crate::contact_sheet::record_cell(app, id, at, y, painted);
                    visible.insert(id);
                    let stack = app.session.catalog.stack_of(id).map(|st| (st.id, st.position(id).unwrap_or(0)));
                    cell(app, &mut child, id, r, CellView { square, style, onscreen, ppp, stack });
                }
            }
            for (run, rect) in m.runs.iter().zip(&m.layout.headers) {
                let r = sections.relative(s, *rect, self.scroll).translate(area.min.to_vec2());
                if r.intersects(area) {
                    let local_ids = &ids[s * SECTION..(s * SECTION + SECTION).min(ids.len())];
                    super::section_header(app, &mut child, run, local_ids, r, generation);
                }
            }
        }
        if let Some((from, g)) = self.marquee
            && g == generation
            && !app.session.view_updating()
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

    fn return_pin(app: &mut LightcraftApp, sections: &mut Sections, ids: &[PhotoId], anchor: crate::contact_sheet::Anchor) -> Option<ReturnPin> {
        let at = rank(app, ids, anchor.id, anchor.rank)?;
        // A generation-keyed rank map can name only the current visible
        // list. Never substitute a neighbor or reveal a hidden sibling.
        if ids.get(at) != Some(&anchor.id) || !anchor.y.is_finite() {
            return None;
        }
        let section = at / SECTION;
        let measured = sections.measure(section, &app.session.catalog, &mut app.caches.grid_stats)?;
        let top = f64::from(measured.layout.cells.get(at % SECTION)?.top());
        Some(ReturnPin { section, top, y: anchor.y })
    }

    fn follow_scroll(&mut self, app: &mut LightcraftApp, sections: &mut Sections, ids: &[PhotoId], state: (bool, Follow, Option<PhotoId>, f64)) {
        let (rebuild, follow, active, h) = state;
        if rebuild
            && follow != Follow::NewOrder
            && let Some((id, old, delta)) = self.anchor
            && let Some(at) = rank(app, ids, id, old).or_else(|| (!ids.is_empty()).then(|| old.min(ids.len() - 1)))
        {
            let s = at / SECTION;
            if let Some(m) = sections.measure(s, &app.session.catalog, &mut app.caches.grid_stats)
                && let Some(r) = m.layout.cells.get(at % SECTION)
            {
                self.scroll = sections.start(s) + f64::from(r.top()) - delta;
            }
        }
        if follow == Follow::Active || (follow == Follow::NewOrder && self.active_seen) {
            if let Some(at) = active.and_then(|id| rank(app, ids, id, self.anchor.map_or(0, |a| a.1))) {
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
    }

    fn measure_viewport(&mut self, app: &mut LightcraftApp, sections: &mut Sections, h: f64) {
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
    }

    fn rail(&mut self, app: &mut LightcraftApp, ui: &mut egui::Ui, sections: &Sections, rail: Rect, h: f64) -> bool {
        if rail.height() < 20.0 || rail.width() < 22.0 {
            return false;
        }
        let t = Tokens::get(ui.ctx());
        let p = ui.painter_at(rail);
        p.rect_filled(rail, 0.0, t.chrome);
        p.line_segment([rail.left_top(), rail.left_bottom()], Stroke::new(1.0, t.divider));
        let dated = matches!(sections.key.date, Some(SortKey::CaptureDate | SortKey::ImportDate | SortKey::EditDate));
        let caption = if dated { crate::i18n::tr("Date") } else { crate::i18n::tr("Position") };
        let font = Tokens::role(ui, craft::theme::TypeRole::Caption);
        p.text(pos2(rail.center().x, rail.top() + 11.0), Align2::CENTER_CENTER, caption, font.clone(), t.text_label);
        let track = Rect::from_min_max(rail.min + vec2(6.0, 24.0f32.min(rail.height() * 0.25)), rail.max - vec2(6.0, 4.0));
        let bar = Rect::from_min_max(pos2(track.right() - 7.0, track.top()), track.right_bottom());
        p.rect_filled(bar, 3.0, t.inset);
        let response = ui.interact(track, egui::Id::unique("grid-time-rail"), Sense::click_and_drag());
        crate::widgets::register_response("slider:grid-time-rail", track, &response);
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
            let step: Option<f64> = ui.input_mut(|i| {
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
                if dated && step.abs() < 1.0 {
                    let (at, _) = sections.index_at(self.scroll);
                    let by = if step.abs() > 0.05 { GroupBy::Year } else { GroupBy::Month };
                    if let Some(next) = date_jump(app, sections, at, by, step > 0.0) {
                        self.scroll = sections.offset_for_index(next).clamp(0.0, limit);
                    } else {
                        self.scroll = (self.scroll + limit * step).clamp(0.0, limit);
                    }
                } else {
                    self.scroll = (self.scroll + limit * step).clamp(0.0, limit);
                }
                changed = true;
            }
        }
        // Tint only bins whose actual shown cells have all been counted. Grey bins
        // are deliberately unknown until their bounded incremental scan completes.
        if let Some(summary) = &self.rail_summary {
            let n = summary.ids.len();
            for b in 0..RAIL_BINS {
                if summary.count[b] == 0 || !summary.complete_bin(b) {
                    continue;
                }
                let a = (b * n).div_ceil(RAIL_BINS);
                let end = ((b + 1) * n).div_ceil(RAIL_BINS);
                let y0 = track.top() + track.height() * (sections.offset_for_index(a) / sections.total().max(1.0)).clamp(0.0, 1.0) as f32;
                let y1 = if end >= n {
                    track.bottom()
                } else {
                    track.top() + track.height() * (sections.offset_for_index(end) / sections.total().max(1.0)).clamp(0.0, 1.0) as f32
                };
                let ratio = summary.undecided[b] as f32 / summary.count[b] as f32;
                p.rect_filled(
                    Rect::from_min_max(pos2(bar.left(), y0), pos2(bar.right(), y1.max(y0 + 1.0))),
                    1.0,
                    t.accent.gamma_multiply(0.12 + ratio * 0.62),
                );
            }
        }
        // Tick labels are actual sampled capture/import/edit dates; their position is ordinal
        // photo density, never a claim about unsampled decisions.
        if dated && let Some(sort) = sections.key.date {
            let n = (track.height() / 28.0).floor().clamp(1.0, 24.0) as usize;
            let mut previous = String::new();
            for i in 0..=n {
                let fraction = i as f64 / n as f64;
                let (at, _) = sections.index_at(sections.total() * fraction);
                let Some(id) = sections.ids.get(at) else { continue };
                let key = app.session.catalog.date_group(*id, sort, GroupBy::Month);
                if key == previous || key.is_empty() {
                    continue;
                }
                previous = key.clone();
                let y = (track.top() + track.height() * fraction as f32).clamp(track.top() + 5.0, (track.bottom() - 5.0).max(track.top() + 5.0));
                p.line_segment([pos2(bar.left() - 3.0, y), pos2(bar.left(), y)], Stroke::new(1.0, t.text_dim));
                p.with_clip_rect(Rect::from_min_max(track.min, pos2(bar.left() - 4.0, track.bottom()))).text(
                    pos2(track.left(), y),
                    Align2::LEFT_CENTER,
                    key,
                    font.clone(),
                    t.text_dim,
                );
            }
        }
        // A viewport grip shows the actual fraction of the estimated scroll
        // extent; minimum thickness keeps it legible at a million photos.
        let span = (track.height() * (h / sections.total().max(1.0)).clamp(0.0, 1.0) as f32).max(12.0).min(track.height());
        let position = if limit > 0.0 { (self.scroll / limit).clamp(0.0, 1.0) as f32 } else { 0.0 };
        let y = track.top() + (track.height() - span) * position;
        let grip = Rect::from_min_size(pos2(bar.left() - 2.0, y), vec2(bar.width() + 4.0, span));
        p.rect_filled(grip, 4.0, if response.hovered() || response.has_focus() { t.focus } else { t.ring_active });
        p.rect_stroke(grip, 4.0, Stroke::new(1.0, t.ring_inner), egui::StrokeKind::Inside);
        // Press ownership, not merely hover, also cancels a deferred
        // Review restoration even before the rail has changed position.
        let engaged = changed || response.clicked() || response.dragged() || response.is_pointer_button_down_on();
        if response.hovered()
            && let Some(q) = ui.ctx().pointer_hover_pos()
        {
            let f = fraction_at(q.y);
            let (at, exact) = sections.index_at(limit * f);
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
                    ui.label(if exact { label } else { format!("Near {label}") });
                    if let Some(summary) = &self.rail_summary {
                        let b = summary.bin(at);
                        if summary.complete_bin(b) {
                            ui.label(format!("{} of {} shown undecided", summary.undecided[b], summary.count[b]));
                        } else {
                            ui.label("Counting shown decisions…");
                        }
                    }
                    if let Some((id, [w, h])) = thumb {
                        let scale = 120.0 / (w.max(h).max(1) as f32);
                        ui.add(egui::Image::new((id, vec2(w as f32 * scale, h as f32 * scale))));
                    }
                });
            }
        }
        engaged
    }
}

// Date-sorted lists have contiguous date buckets. Use bounded binary search for the
// adjacent month/year; if an unusual order breaks contiguity, the caller falls back to a
// positional step instead of claiming an exact calendar jump.
fn date_jump(app: &LightcraftApp, sections: &Sections, at: usize, by: GroupBy, forward: bool) -> Option<usize> {
    let sort = sections.key.date?;
    let ids = &sections.ids;
    let at = at.min(ids.len().checked_sub(1)?);
    let date = |i: usize| app.session.catalog.date_group(ids[i], sort, by);
    let current = date(at);
    if current.is_empty() {
        return None;
    }
    if forward {
        let (mut lo, mut hi) = (at + 1, ids.len());
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if date(mid) == current { lo = mid + 1 } else { hi = mid }
        }
        (lo < ids.len() && date(lo) != current).then_some(lo)
    } else {
        let (mut lo, mut hi) = (0, at);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if date(mid) == current { hi = mid } else { lo = mid + 1 }
        }
        let prev = lo.checked_sub(1)?;
        (date(prev) != current).then_some(prev)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Services, headless::Headless, state::ViewMode};
    use lightcraft_catalog::{Op, Photo, Source};
    use std::time::Duration;

    fn fixture(n: u64) -> Headless {
        fixture_with_widths(n, [1200, 400, 3200])
    }

    fn fixture_with_widths(n: u64, widths: [u32; 3]) -> Headless {
        let mut s = lightcraft_engine::Session::new();
        let ops = (1..=n)
            .map(|i| {
                let name = format!("IMG_{i:07}.jpg");
                let mut p = Photo::new(
                    PhotoId(i),
                    Source::File { path: format!("/teststrip-synthetic-grid/{name}") },
                    &name,
                    "JPEG",
                    widths[i as usize % 3],
                    800,
                    "2026-01-01T00:00:00",
                );
                p.captured = Some(format!("20{:02}-{:02}-{:02}T10:00:00", 10 + (i / 24000) % 15, 1 + (i / 2000) % 12, 1 + (i / 100) % 28));
                p.file_size = 100_000 + i;
                Op::AddPhoto { photo: Box::new(p) }
            })
            .collect();
        s.commit("Synthetic grid", Op::Batch { ops }).unwrap();
        let mut app = LightcraftApp::new(s, Services { png: None, ..Default::default() });
        app.ui.view = ViewMode::PhotoGrid;
        app.ui.left_panel = false;
        app.ui.thumb_size = 180.0;
        let mut h = Headless::new(app, [1200.0, 800.0], 1.0);
        assert!(h.step_until(Duration::from_secs(30), |h| h.app.widgets.iter().any(|(id, _)| id == "slider:grid-time-rail")));
        h
    }

    fn cell(h: &Headless, id: PhotoId) -> Option<Rect> {
        h.app.widgets.iter().find(|(name, _)| *name == format!("thumb:{}", id.0)).map(|(_, r)| *r)
    }

    #[test]
    fn large_grid_and_filmstrip_follow_end_and_resize_without_full_layout() {
        let mut h = fixture(5000);
        let t = Duration::from_secs(15);
        let (generation, ids) = h.app.session.visible_shared();
        assert_eq!(ids.len(), 5000);
        let last = *ids.last().unwrap();
        assert!(h.app.caches.grid_stats.photos_read < 5000, "initial geometry must be sectioned");
        let r = h.request("ui.key", json!({"key":"End"}), t);
        assert_eq!(r["ok"], true, "{r}");
        assert!(h.step_until(t, |h| h.app.session.selection.active == Some(last) && cell(h, last).is_some()));
        let anchor = h.app.caches.grid.large.as_ref().unwrap().anchor.unwrap().0;
        let before = h.app.caches.grid_stats.photos_read;
        h.app.ui.thumb_size = 210.0;
        h.size = vec2(1050.0, 740.0);
        for _ in 0..3 {
            h.step();
        }
        assert!(cell(&h, anchor).is_some(), "resize/zoom must retain an anchored photo");
        assert!(h.app.caches.grid_stats.photos_read - before < 5000, "resize must not re-read every photo");
        assert_eq!(h.app.session.visible_shared().0, generation);
        let visits = h.app.caches.grid_stats.cells_visited;
        for _ in 0..3 {
            h.step();
        }
        assert!(h.app.caches.grid_stats.cells_visited - visits < 1500);
        let r = h.request("ui.set", json!({"view":"detail","filmstrip":true}), t);
        assert_eq!(r["ok"], true, "{r}");
        assert!(h.step_until(t, |h| h.app.widgets.iter().any(|(id, _)| id == &format!("film:{}", last.0))));
        let n = h.app.widgets.iter().filter(|(id, _)| id.strip_prefix("film:").is_some_and(|s| s.parse::<u64>().is_ok())).count();
        assert!(n < 100, "filmstrip visits only the viewport window, got {n}");
        let copies = h.app.session.visible_copies();
        for _ in 0..3 {
            h.step();
        }
        assert_eq!(h.app.session.visible_copies(), copies);
    }

    #[test]
    fn fresh_grid_reveals_the_folded_card_for_a_retained_physical_companion_selection() {
        use lightcraft_catalog::{CaptureProvenance, Flag, MediaKind};

        // Start the first actual Library paint with the retained physical selection,
        // exactly like cold reopening after inspecting the JPEG of a mixed pair.
        // Cover both the ordinary and sectioned grids, with the pair near the end.
        for (n, inspect_heif) in [(30_u64, true), (5000, false)] {
            let mut session = lightcraft_engine::Session::new();
            let raw = PhotoId(n + 1);
            let jpeg = PhotoId(n + 2);
            let heif = PhotoId(n + 3);
            let ops = (1..=n + 3)
                .map(|i| {
                    let (name, format, kind, captured) = if i >= raw.0 {
                        let (ext, format, kind) = if i == raw.0 {
                            ("DNG", "DNG", MediaKind::Raw)
                        } else if i == jpeg.0 {
                            ("JPG", "JPEG", MediaKind::Image)
                        } else {
                            ("HEIF", "HEIF", MediaKind::Image)
                        };
                        (format!("IMG_{:07}-PAIR.{ext}", n - 4), format, kind, "2026-01-01T11:00:00.123")
                    } else {
                        (format!("IMG_{i:07}.jpg"), "JPEG", MediaKind::Image, "2026-01-01T10:00:00")
                    };
                    let mut photo = Photo::new(
                        PhotoId(i),
                        Source::File { path: format!("/teststrip-synthetic-companion/{name}") },
                        &name,
                        format,
                        1200,
                        800,
                        captured,
                    );
                    photo.kind = kind;
                    photo.captured = Some(captured.into());
                    photo.capture_provenance = CaptureProvenance::RecordedMetadata;
                    if i == raw.0 {
                        photo.flag = Flag::Reject;
                        photo.rating = 4;
                    } else if i == jpeg.0 {
                        photo.flag = Flag::Pick;
                        photo.rating = 3;
                    } else if i == heif.0 {
                        photo.rating = 2;
                    } else if i == 1 {
                        photo.rating = 5;
                    }
                    Op::AddPhoto { photo: Box::new(photo) }
                })
                .collect();
            session.commit("Authored companion anchor fixture", Op::Batch { ops }).unwrap();
            assert_eq!(session.catalog.companion_of(jpeg), Some(raw));
            assert_eq!(session.catalog.companion_of(heif), Some(raw));
            session.execute("library.sort", &json!({"key":"fileName","ascending":true,"group":"none"})).unwrap();
            // This is input setup, not a change to the selection machinery:
            // the actual cold CLI already retains the exact companion.
            session.selection = lightcraft_engine::Selection::single(if inspect_heif { heif } else { jpeg });
            let selection = session.selection.clone();
            let mut app = LightcraftApp::new(session, Services { png: None, ..Default::default() });
            crate::panels::empty_library::open_fresh_library_workspace(&mut app);
            app.ui.settings.gpu = false;
            app.ui.thumb_size = 220.0;
            let mut h = Headless::new(app, [1025.0, 800.0], 1.0);
            assert!(h.step_until(Duration::from_secs(30), |h| h.app.widgets.iter().any(|(id, _)| id == "grid:scroll")));
            assert!(h.settle(Duration::from_secs(60)));
            for _ in 0..5 {
                h.step();
            }
            let (generation, ids) = h.app.session.visible_layout_shared();
            assert!(ids.contains(&raw) && !ids.contains(&jpeg) && !ids.contains(&heif));
            assert_eq!(ids.len(), n as usize + 1);
            let gallery = review_grid_clip(&h);
            assert!(
                cell(&h, raw).is_some_and(|r| gallery.contains(r.center())),
                "physical companion had no meaningful painted folded card, n={n}, generation={generation}"
            );
            assert!(cell(&h, jpeg).is_none() && cell(&h, heif).is_none(), "do not add separate companion cards");
            assert_eq!(h.app.session.selection, selection, "scroll geometry cannot retarget the physical selection");
            assert_eq!(h.app.session.catalog.photo(raw).unwrap().flag, Flag::Reject);
            assert_eq!(h.app.session.catalog.photo(raw).unwrap().rating, 4);
            assert_eq!(h.app.session.catalog.photo(jpeg).unwrap().flag, Flag::Pick);
            assert_eq!(h.app.session.catalog.photo(jpeg).unwrap().rating, 3);
            assert_eq!(h.app.session.catalog.photo(heif).unwrap().flag, Flag::None);
            assert_eq!(h.app.session.catalog.photo(heif).unwrap().rating, 2);
            if n > 4096 {
                assert_rank_refuses_other_publication(&mut h, &ids, raw);
            }
        }
    }

    #[test]
    fn fresh_manual_stack_member_selection_reveals_exact_representative() {
        use lightcraft_catalog::{Flag, Stack, StackId};
        // First Library presentation, small and sectioned. Retain the
        // physical nonlead exactly, rather than pretending the top is selected.
        for n in [30_u64, 5000] {
            let mut s = lightcraft_engine::Session::new();
            let lead = PhotoId(n - 3);
            let active = PhotoId(n - 1);
            let ops = (1..=n)
                .map(|i| {
                    let name = format!("IMG_{i:07}.jpg");
                    let mut p = Photo::new(
                        PhotoId(i),
                        Source::File { path: format!("/teststrip-manual-follow/{name}") },
                        &name,
                        "JPEG",
                        1200,
                        800,
                        "2026-01-01T10:00:00",
                    );
                    p.captured = Some("2026-01-01T10:00:00".into());
                    if i == lead.0 {
                        p.flag = Flag::Reject;
                        p.rating = 4;
                    }
                    if i == active.0 {
                        p.flag = Flag::Pick;
                        p.rating = 3;
                    }
                    Op::AddPhoto { photo: Box::new(p) }
                })
                .collect();
            s.commit("Synthetic manual stack follow", Op::Batch { ops }).unwrap();
            s.catalog.apply(Op::AddStack { stack: Stack { id: StackId(1), photos: (n - 3..=n).map(PhotoId).collect(), collapsed: true } }).unwrap();
            s.execute("library.sort", &json!({"key":"fileName","ascending":true,"group":"none"})).unwrap();
            s.selection = lightcraft_engine::Selection::single(active);
            let selection = s.selection.clone();
            let mut app = LightcraftApp::new(s, Services { png: None, ..Default::default() });
            crate::panels::empty_library::open_fresh_library_workspace(&mut app);
            app.ui.settings.gpu = false;
            app.ui.thumb_size = 220.0;
            let mut h = Headless::new(app, [1025.0, 700.0], 1.0);
            let t = Duration::from_secs(30);
            assert!(h.step_until(t, |h| h.app.widgets.iter().any(|(id, _)| id == "grid:scroll")));
            assert!(h.settle(Duration::from_secs(60)));
            for _ in 0..5 {
                h.step();
            }
            let (_, ids) = h.app.session.visible_layout_shared();
            assert!(ids.contains(&lead) && !ids.contains(&active));
            assert_eq!(ids.len(), n as usize - 3);
            assert!(cell(&h, lead).is_some_and(|r| review_grid_clip(&h).contains(r.center())), "representative not presented");
            assert!(cell(&h, active).is_none());
            assert_eq!(h.app.session.selection, selection);
            assert_eq!(h.app.session.stack_collapsed(StackId(1)), Some(true));
            assert_eq!(h.app.session.catalog.photo(lead).unwrap().flag, Flag::Reject);
            assert_eq!(h.app.session.catalog.photo(lead).unwrap().rating, 4);
            assert_eq!(h.app.session.catalog.photo(active).unwrap().flag, Flag::Pick);
            assert_eq!(h.app.session.catalog.photo(active).unwrap().rating, 3);
            let before = review_marks(&h);
            let p = review_grid_clip(&h).center();
            assert_eq!(h.request("ui.move", json!({"x":p.x,"y":p.y}), t)["ok"], true);
            assert_eq!(h.request("ui.scroll", json!({"dy":5000.0,"source":"trackpad","unit":"point"}), t)["ok"], true);
            assert!(h.settle(t));
            assert!(
                !cell(&h, lead).is_some_and(|r| review_grid_clip(&h).contains(r.center())),
                "idle must not refollow an offscreen selected representative"
            );
            assert_eq!(h.app.session.selection, selection);
            assert_eq!(review_marks(&h), before);
        }
    }

    #[test]
    fn collapsed_manual_stack_follow_refuses_hidden_active_stale_lists_and_idle_build() {
        use lightcraft_catalog::{Stack, StackId};
        let lib = crate::tests_fixtures::SyntheticLibrary::with_photos("manual-follow-authority", 5);
        let mut app = lib.app();
        let ordered = app.session.visible_cloned();
        let [top, alternate, active, _]: [PhotoId; 4] = ordered[..4].try_into().unwrap();
        app.session.catalog.apply(Op::AddStack { stack: Stack { id: StackId(1), photos: ordered[..4].to_vec(), collapsed: true } }).unwrap();
        let (generation, ids) = app.session.visible_layout_shared();
        assert!(app.session.cached_visible_positions_for(&ids).is_none());
        app.session.selection = lightcraft_engine::Selection::single(top);
        assert_eq!(super::super::grid_follow_photo(&mut app, generation, &ids, true), Some(top));
        assert!(app.session.cached_visible_positions_for(&ids).is_none(), "known top does not allocate rank");
        app.session.selection = lightcraft_engine::Selection::single(active);
        assert_eq!(super::super::grid_follow_photo(&mut app, generation, &ids, false), Some(active));
        assert!(app.session.cached_visible_positions_for(&ids).is_none(), "idle does not construct membership index");
        assert_eq!(super::super::grid_follow_photo(&mut app, generation, &ids, true), Some(top));
        assert!(app.session.cached_visible_positions_for(&ids).is_some());
        assert_eq!(super::super::grid_follow_photo(&mut app, generation, &ids, false), Some(top));
        // A stricter filter may display the first qualifying stack member,
        // not necessarily its saved top. The exact shown rank wins.
        app.run("photo.rate", json!({"ids":[alternate,active],"rating":1})).unwrap();
        app.run("library.filter", json!({"rating":1,"wait":true})).unwrap();
        app.session.selection = lightcraft_engine::Selection::single(active);
        let (new_generation, new_ids) = app.session.visible_layout_shared();
        assert!(new_ids.contains(&alternate) && !new_ids.contains(&top) && !new_ids.contains(&active));
        assert_eq!(
            super::super::grid_follow_photo(&mut app, generation, &ids, true),
            Some(active),
            "old publication cannot borrow a current representative"
        );
        assert_eq!(super::super::grid_follow_photo(&mut app, new_generation, &new_ids, true), Some(alternate));
        // A hidden/nonmatching active physical member must not select or
        // reveal an unrelated matching stack card.
        app.run("photo.rate", json!({"ids":[top],"rating":2})).unwrap();
        app.run("library.filter", json!({"rating":2,"wait":true})).unwrap();
        app.session.selection = lightcraft_engine::Selection::single(active);
        let (hidden_generation, visible) = app.session.visible_layout_shared();
        assert!(visible.contains(&top) && !app.session.view_matches(active));
        assert_eq!(super::super::grid_follow_photo(&mut app, hidden_generation, &visible, true), Some(active));
        assert_eq!(app.session.selection.active, Some(active));
    }

    #[test]
    fn collapsed_manual_stack_follow_budget_admits_512_not_513() {
        use lightcraft_catalog::{Stack, StackId};
        for n in [512_u64, 513] {
            let mut s = lightcraft_engine::Session::new();
            let ops = (1..=n)
                .map(|i| {
                    let name = format!("budget-{i:04}.jpg");
                    Op::AddPhoto {
                        photo: Box::new(Photo::new(
                            PhotoId(i),
                            Source::File { path: format!("/teststrip-manual-budget/{name}") },
                            &name,
                            "JPEG",
                            64,
                            48,
                            "2026-01-01T00:00:00",
                        )),
                    }
                })
                .collect();
            s.commit("manual stack budget fixture", Op::Batch { ops }).unwrap();
            s.catalog.apply(Op::AddStack { stack: Stack { id: StackId(1), photos: (1..=n).map(PhotoId).collect(), collapsed: true } }).unwrap();
            let mut app = LightcraftApp::new(s, Services { png: None, ..Default::default() });
            let (g, ids) = app.session.visible_layout_shared();
            assert_eq!(ids.as_ref(), &[PhotoId(1)]);
            app.session.selection = lightcraft_engine::Selection::single(PhotoId(n));
            assert!(app.session.cached_visible_positions_for(&ids).is_none());
            assert_eq!(super::super::grid_follow_photo(&mut app, g, &ids, true), Some(if n == 512 { PhotoId(1) } else { PhotoId(n) }));
            if n == 513 {
                assert!(app.session.cached_visible_positions_for(&ids).is_none());
            }
        }
    }

    #[test]
    fn actual_cold_album_manual_stack_member_selection_and_pointer_expand() {
        use lightcraft_catalog::Flag;
        let lib = crate::tests_fixtures::SyntheticLibrary::with_photos("manual-stack-cold", 20);
        let path = lib.paths()[0].parent().unwrap().join("lib");
        let mut app = lib.on_disk_app();
        app.run("library.sort", json!({"key":"fileName","ascending":true,"group":"none"})).unwrap();
        let ids = app.session.visible_cloned();
        assert_eq!(ids.len(), 20, "real cold fixture imported all ordinary photos");
        let group = ids[ids.len() - 4..].to_vec();
        let lead = group[0];
        let active = group[2];
        let album = app.run("album.create", json!({"name":"Contact studies","ids":ids})).unwrap()["id"].as_u64().unwrap();
        app.run("library.source", json!({"kind":"album","id":album,"wait":true})).unwrap();
        app.run("stack.group", json!({"ids":group,"top":lead,"collapsed":true})).unwrap();
        let stack = app.session.catalog.stack_of(lead).unwrap().id;
        assert_eq!(app.session.catalog.stack(stack).unwrap().photos, group, "exact fixture membership");
        app.run("photo.rate", json!({"ids":group,"rating":1})).unwrap();
        app.run("photo.flag", json!({"ids":[lead],"flag":"reject"})).unwrap();
        app.run("photo.flag", json!({"ids":[active],"flag":"pick"})).unwrap();
        // Selecting a physical member while the transient view is expanded
        // is a legitimate saved Library selection with a collapsed default.
        app.run("stack.toggle", json!({"ids":[lead],"collapsed":false})).unwrap();
        app.run("library.filter", json!({"rating":1,"wait":true})).unwrap();
        app.run("library.select", json!({"ids":[active],"active":active})).unwrap();
        assert_eq!(app.session.selection.active, Some(active));
        assert_eq!(app.session.stack_collapsed(stack), Some(false));
        app.session.close_library().unwrap();
        drop(app);
        let mut s = lightcraft_engine::Session::new().with_fs();
        s.open_library(path, false).unwrap();
        assert_eq!(s.selection.active, Some(active));
        assert_eq!(s.source, lightcraft_engine::LibrarySource::Album(lightcraft_catalog::AlbumId(album)));
        assert_eq!(s.filter, Default::default(), "transient filter is intentionally not restored");
        assert_eq!(s.stack_collapsed(stack), Some(true));
        let selection = s.selection.clone();
        let mut app = LightcraftApp::new(s, Services { png: None, ..Default::default() });
        crate::panels::empty_library::open_fresh_library_workspace(&mut app);
        app.ui.settings.gpu = false;
        let mut h = Headless::new(app, [1025.0, 700.0], 1.0);
        let t = Duration::from_secs(30);
        assert!(h.settle(t));
        for _ in 0..5 {
            h.step();
        }
        assert_eq!(h.app.session.selection, selection);
        assert!(h.app.grid_scroll.unwrap_or_default() > 0.0, "cold contact sheet must scroll beyond its initial top");
        assert!(cell(&h, lead).is_some_and(|r| review_grid_clip(&h).contains(r.center())));
        assert!(cell(&h, active).is_none());
        assert_eq!(h.app.session.catalog.photo(lead).unwrap().flag, Flag::Reject);
        assert_eq!(h.app.session.catalog.photo(active).unwrap().flag, Flag::Pick);
        let marks = review_marks(&h);
        let badge = format!("stack:{}", lead.0);
        let hit = crate::control::widget_hit(&h.app, &badge).expect("real manual stack badge");
        assert!(hit.enabled && review_grid_clip(&h).contains(hit.interact_rect.center()));
        assert_eq!(h.request("ui.clickWidget", json!({"id":badge}), t)["ok"], true);
        assert!(h.settle(t));
        assert_eq!(h.app.session.stack_collapsed(stack), Some(false));
        assert!(h.app.session.catalog.stack(stack).unwrap().collapsed);
        assert_eq!(h.app.session.selection, selection);
        assert_eq!(review_marks(&h), marks);
    }

    // Next-slice RED witness: same 3:2 geometry as the actual 24-photo
    // cold-album capture, with tiny authored PNGs to keep native tests cheap.
    // Keep this separate from the existing passing cold representative test.
    struct OwnStackExpansionFixture {
        h: Headless,
        _library: crate::tests_fixtures::SyntheticLibrary,
        lead: PhotoId,
        active: PhotoId,
        stack: lightcraft_catalog::StackId,
        unrelated: Option<(PhotoId, lightcraft_catalog::StackId)>,
    }

    fn own_stack_expansion_fixture(tag: &str, unrelated: bool) -> OwnStackExpansionFixture {
        use lightcraft_catalog::{AlbumId, Flag};
        let library = crate::tests_fixtures::SyntheticLibrary::with_dimensions(tag, 24, [96, 64]);
        let path = library.paths()[0].parent().unwrap().join("lib");
        let mut app = library.on_disk_app();
        app.run("library.sort", json!({"key":"fileName","ascending":true,"group":"none"})).unwrap();
        let ids = app.session.visible_cloned();
        assert_eq!(ids.len(), 24);
        let album_ids = &ids[..20];
        let group = &album_ids[16..20];
        let lead = group[0];
        let active = group[2];
        let album = app.run("album.create", json!({"name":"Contact studies","ids":album_ids})).unwrap()["id"].as_u64().unwrap();
        app.run("library.source", json!({"kind":"album","id":album,"wait":true})).unwrap();
        if unrelated {
            app.run("stack.group", json!({"ids":&album_ids[1..3],"top":album_ids[1],"collapsed":true})).unwrap();
        }
        let other = unrelated.then(|| (album_ids[1], app.session.catalog.stack_of(album_ids[1]).unwrap().id));
        app.run("stack.group", json!({"ids":group,"top":lead,"collapsed":true})).unwrap();
        let stack = app.session.catalog.stack_of(lead).unwrap().id;
        assert_eq!(app.session.catalog.stack(stack).unwrap().photos, group);
        app.run("photo.rate", json!({"ids":group,"rating":1})).unwrap();
        app.run("photo.flag", json!({"ids":[lead],"flag":"reject"})).unwrap();
        app.run("photo.flag", json!({"ids":[active],"flag":"pick"})).unwrap();
        app.run("stack.toggle", json!({"ids":[lead],"collapsed":false})).unwrap();
        app.run("library.filter", json!({"rating":1,"wait":true})).unwrap();
        app.run("library.select", json!({"ids":[active],"active":active})).unwrap();
        assert_eq!(app.session.selection.active, Some(active));
        assert_eq!(app.session.stack_collapsed(stack), Some(false));
        app.session.close_library().unwrap();
        drop(app);
        let mut s = lightcraft_engine::Session::new().with_fs();
        s.open_library(path, false).unwrap();
        assert_eq!(s.source, lightcraft_engine::LibrarySource::Album(AlbumId(album)));
        assert_eq!(s.selection.active, Some(active));
        assert_eq!(s.filter, Default::default());
        assert_eq!(s.stack_collapsed(stack), Some(true));
        assert_eq!(s.catalog.photo(lead).unwrap().flag, Flag::Reject);
        assert_eq!(s.catalog.photo(active).unwrap().flag, Flag::Pick);
        let mut app = LightcraftApp::new(s, Services { png: None, ..Default::default() });
        crate::panels::empty_library::open_fresh_library_workspace(&mut app);
        app.ui.settings.gpu = false;
        app.ui.thumb_size = 220.0;
        let mut h = Headless::new(app, [1025.0, 700.0], 1.0);
        settle_ordinary_expansion_grid(&mut h);
        let (_, ids) = h.app.session.visible_layout_shared();
        assert_eq!(ids.len(), if unrelated { 16 } else { 17 });
        assert!(h.app.grid_scroll.unwrap_or_default() > 0.0);
        assert!(full_expansion_card_visible(&h, lead), "cold representative needs real fully visible card before the badge click");
        assert!(cell(&h, active).is_none(), "physical active is hidden by actual collapsed view");
        OwnStackExpansionFixture { h, _library: library, lead, active, stack, unrelated: other }
    }

    fn settle_ordinary_expansion_grid(h: &mut Headless) {
        let t = Duration::from_secs(30);
        assert!(h.step_until(t, |h| h.app.ui.view == ViewMode::PhotoGrid && h.app.widgets.iter().any(|(id, _)| id == "grid:scroll")));
        assert!(h.settle(t));
        for _ in 0..5 {
            h.step();
        }
    }

    fn full_expansion_card_visible(h: &Headless, id: PhotoId) -> bool {
        let Some(r) = cell(h, id) else { return false };
        let clip = review_grid_clip(h);
        let Some(hit) = crate::control::widget_hit(&h.app, &format!("thumb:{}", id.0)) else { return false };
        // Fixture uses no date header. Card geometry must fully fit the actual
        // viewport, and its enabled clipped interaction must own a live point.
        r.is_positive()
            && clip.expand(0.5).contains_rect(r)
            && hit.enabled
            && hit.interact_rect.intersect(clip).contains(r.center())
            && crate::control::widget_target_visible(&h.view.ctx, Some(hit), r.center())
    }

    fn click_expansion_badge(h: &mut Headless, id: PhotoId) {
        let badge = format!("stack:{}", id.0);
        let hit = crate::control::widget_hit(&h.app, &badge).expect("actual visible manual badge");
        assert!(hit.enabled && review_grid_clip(h).contains(hit.interact_rect.center()));
        assert!(crate::control::widget_target_visible(&h.view.ctx, Some(hit), hit.interact_rect.center()));
        assert_eq!(h.request("ui.clickWidget", json!({"id":badge}), Duration::from_secs(30))["ok"], true);
        settle_ordinary_expansion_grid(h);
    }

    fn scroll_expansion_grid_to_top(h: &mut Headless) {
        let t = Duration::from_secs(30);
        let p = review_grid_clip(h).center();
        assert_eq!(h.request("ui.move", json!({"x":p.x,"y":p.y}), t)["ok"], true);
        assert_eq!(h.request("ui.scroll", json!({"dy":5000.0,"source":"trackpad","unit":"point"}), t)["ok"], true);
        settle_ordinary_expansion_grid(h);
        assert!(h.app.grid_scroll.unwrap_or_default() < 1.0, "actual user wheel scrolls all the way to the top");
    }

    #[test]
    fn own_manual_stack_badge_expansion_reveals_cold_selected_physical_member() {
        let mut f = own_stack_expansion_fixture("own-manual-member-expanded-card", false);
        let selection = f.h.app.session.selection.clone();
        let marks = review_marks(&f.h);
        let before = f.h.app.run("library.state", json!({})).unwrap();
        click_expansion_badge(&mut f.h, f.lead);
        assert_eq!(f.h.app.session.stack_collapsed(f.stack), Some(false));
        assert!(f.h.app.session.catalog.stack(f.stack).unwrap().collapsed, "no saved-default fold change");
        assert_eq!(f.h.app.session.visible_layout_shared().1.len(), 20);
        assert_eq!(f.h.app.session.selection, selection);
        assert_eq!(review_marks(&f.h), marks);
        let after = f.h.app.run("library.state", json!({})).unwrap();
        for key in ["source", "filter", "sort", "selection", "undo", "redo"] {
            assert_eq!(before[key], after[key], "explicit expansion changed {key}");
        }
        let clip = review_grid_clip(&f.h);
        let r = cell(&f.h, f.active).expect("actual expanded member registered");
        assert!(r.height() < clip.height(), "fixture target must fit the gallery");
        assert!(full_expansion_card_visible(&f.h, f.active), "actual expanded selected member is not fully visible: card {r:?}, gallery {clip:?}");
        // Once the explicit destination is fulfilled, the user's next scroll
        // owns the contact sheet. It is not a continuing selection follower.
        scroll_expansion_grid_to_top(&mut f.h);
        assert!(!review_grid_contains(&f.h, f.active));
        assert_eq!(f.h.app.session.selection, selection);
        assert_eq!(review_marks(&f.h), marks);
        assert_eq!(f.h.app.session.stack_collapsed(f.stack), Some(false));
    }

    #[test]
    fn expanding_unrelated_manual_badge_preserves_offscreen_selection_and_user_scroll() {
        let mut f = own_stack_expansion_fixture("unrelated-manual-member-badge", true);
        let (other, other_stack) = f.unrelated.unwrap();
        let selection = f.h.app.session.selection.clone();
        let marks = review_marks(&f.h);
        scroll_expansion_grid_to_top(&mut f.h);
        assert!(!review_grid_contains(&f.h, f.lead) && !review_grid_contains(&f.h, f.active));
        let before = f.h.app.grid_scroll.unwrap_or_default();
        click_expansion_badge(&mut f.h, other);
        assert_eq!(f.h.app.session.stack_collapsed(other_stack), Some(false));
        assert!(f.h.app.session.catalog.stack(other_stack).unwrap().collapsed);
        assert_eq!(f.h.app.session.stack_collapsed(f.stack), Some(true), "own group remains folded");
        assert_eq!(f.h.app.session.visible_layout_shared().1.len(), 17);
        assert_eq!(f.h.app.session.selection, selection);
        assert_eq!(review_marks(&f.h), marks);
        assert!((f.h.app.grid_scroll.unwrap_or_default() - before).abs() < 1.0, "unrelated expansion must not acquire the viewport");
        assert!(!review_grid_contains(&f.h, f.lead) && !review_grid_contains(&f.h, f.active));
    }

    #[test]
    fn command_origin_own_stack_expansion_does_not_override_manual_browsing() {
        let mut f = own_stack_expansion_fixture("non-badge-own-member-expand", false);
        let selection = f.h.app.session.selection.clone();
        let marks = review_marks(&f.h);
        scroll_expansion_grid_to_top(&mut f.h);
        assert!(!review_grid_contains(&f.h, f.lead) && !review_grid_contains(&f.h, f.active));
        let before = f.h.app.grid_scroll.unwrap_or_default();
        // This is deliberately not a Grid badge click. Another command,
        // external route or filmstrip must not acquire the new narrow policy.
        f.h.app.run("stack.toggle", json!({"ids":[f.lead],"collapsed":false})).unwrap();
        settle_ordinary_expansion_grid(&mut f.h);
        assert_eq!(f.h.app.session.stack_collapsed(f.stack), Some(false));
        assert!(f.h.app.session.catalog.stack(f.stack).unwrap().collapsed);
        assert_eq!(f.h.app.session.visible_layout_shared().1.len(), 20);
        assert_eq!(f.h.app.session.selection, selection);
        assert_eq!(review_marks(&f.h), marks);
        assert!((f.h.app.grid_scroll.unwrap_or_default() - before).abs() < 1.0, "non-badge route must not acquire the viewport");
        assert!(!review_grid_contains(&f.h, f.active));
    }

    #[test]
    fn ordinary_own_manual_badge_expansion_keeps_already_visible_selected_card_in_place() {
        let mut f = own_stack_expansion_fixture("own-manual-member-already-visible", false);
        // Leave a complete ordinary row before the second manual group.
        // At the explicit warm density below, its fourth member should fit
        // away from the top at scroll 0, whereas top alignment would move it.
        let ids = f.h.app.session.visible_cloned();
        let group = &ids[4..8];
        let lead = group[0];
        let active = group[3];
        f.h.app.run("stack.group", json!({"ids":group,"top":lead,"collapsed":true})).unwrap();
        let stack = f.h.app.session.catalog.stack_of(lead).unwrap().id;
        // Explicit collapse intentionally moves a hidden active member to
        // its representative. Select the exact catalog member only after
        // all organization, leaving the group genuinely collapsed.
        assert_eq!(f.h.app.session.stack_collapsed(stack), Some(true));
        assert!(!f.h.app.session.visible_cloned().contains(&active));
        f.h.app.run("library.select", json!({"ids":[active],"active":active})).unwrap();
        assert_eq!(f.h.app.session.selection.active, Some(active));
        f.h.app.ui.thumb_size = 160.0;
        settle_ordinary_expansion_grid(&mut f.h);
        scroll_expansion_grid_to_top(&mut f.h);
        assert_eq!(f.h.app.session.selection.active, Some(active));
        assert_eq!(f.h.app.session.stack_collapsed(stack), Some(true));
        assert!(full_expansion_card_visible(&f.h, lead));
        assert!(cell(&f.h, active).is_none());
        let before = f.h.app.grid_scroll.unwrap();
        let marks = review_marks(&f.h);
        let selection = f.h.app.session.selection.clone();
        click_expansion_badge(&mut f.h, lead);
        assert_eq!(f.h.app.session.stack_collapsed(stack), Some(false));
        assert!(f.h.app.session.catalog.stack(stack).unwrap().collapsed);
        assert_eq!(f.h.app.session.selection, selection);
        assert_eq!(review_marks(&f.h), marks);
        assert!(full_expansion_card_visible(&f.h, active));
        assert!(cell(&f.h, active).unwrap().top() > review_grid_clip(&f.h).top() + 40.0, "target already fits away from top alignment");
        assert!((f.h.app.grid_scroll.unwrap() - before).abs() < 1.0, "already-full selected member must not move the viewport");
    }

    #[test]
    fn ordinary_expansion_uses_full_live_clip_without_unnecessary_motion() {
        let clip = Rect::from_min_max(pos2(16.0, 100.0), pos2(700.0, 500.0));
        let visible = Rect::from_min_max(pos2(242.0, 250.0), pos2(572.0, 470.0));
        let clipped = visible.translate(vec2(0.0, 200.0));
        let above = visible.translate(vec2(0.0, -180.0));
        assert_eq!(super::super::expanded_member_scroll_delta(visible, clip, 100.0, 1000.0), 0.0);
        assert_eq!(super::super::expanded_member_scroll_delta(clipped, clip, 100.0, 1000.0), -170.0);
        assert_eq!(super::super::expanded_member_scroll_delta(above, clip, 100.0, 1000.0), 30.0);
        assert_eq!(super::super::expanded_member_scroll_delta(visible.translate(vec2(600.0, 0.0)), clip, 100.0, 1000.0), 0.0);
    }

    #[test]
    fn sectioned_manual_stack_badge_preserves_already_visible_expanded_member() {
        use lightcraft_catalog::{Flag, Stack, StackId};
        // Metadata-only authored large list: this tests sectioned gallery
        // scrolling and actual badge hit ownership, not photo decoding.
        let n = 5000_u64;
        let lead = PhotoId(n - 3);
        let active = PhotoId(n - 1);
        let stack = StackId(1);
        let mut s = lightcraft_engine::Session::new();
        let ops = (1..=n)
            .map(|i| {
                let name = format!("IMG_{i:07}.jpg");
                let mut p = Photo::new(
                    PhotoId(i),
                    Source::File { path: format!("/teststrip-sectioned-own-expand/{name}") },
                    &name,
                    "JPEG",
                    1200,
                    800,
                    "2026-01-01T10:00:00",
                );
                p.captured = Some("2026-01-01T10:00:00".into());
                if i == lead.0 {
                    p.flag = Flag::Reject;
                    p.rating = 4;
                }
                if i == active.0 {
                    p.flag = Flag::Pick;
                    p.rating = 3;
                }
                Op::AddPhoto { photo: Box::new(p) }
            })
            .collect();
        s.commit("sectioned manual expansion fixture", Op::Batch { ops }).unwrap();
        s.catalog.apply(Op::AddStack { stack: Stack { id: stack, photos: (n - 3..=n).map(PhotoId).collect(), collapsed: true } }).unwrap();
        s.execute("library.sort", &json!({"key":"fileName","ascending":true,"group":"none"})).unwrap();
        s.selection = lightcraft_engine::Selection::single(active);
        let selection = s.selection.clone();
        let mut app = LightcraftApp::new(s, Services { png: None, ..Default::default() });
        crate::panels::empty_library::open_fresh_library_workspace(&mut app);
        app.ui.settings.gpu = false;
        app.ui.thumb_size = 220.0;
        let mut h = Headless::new(app, [1025.0, 700.0], 1.0);
        settle_review_grid(&mut h, Duration::from_secs(30), ViewMode::PhotoGrid);
        assert_eq!(h.app.session.visible_layout_shared().1.len(), n as usize - 3);
        assert!(full_expansion_card_visible(&h, lead));
        assert!(cell(&h, active).is_none());
        let marks = review_marks(&h);
        let before_scroll = h.app.caches.grid.large.as_ref().unwrap().scroll;
        click_expansion_badge(&mut h, lead);
        assert_eq!(h.app.session.stack_collapsed(stack), Some(false));
        assert!(h.app.session.catalog.stack(stack).unwrap().collapsed);
        assert_eq!(h.app.session.visible_layout_shared().1.len(), n as usize);
        assert_eq!(h.app.session.selection, selection);
        assert_eq!(review_marks(&h), marks);
        assert!(full_expansion_card_visible(&h, active), "sectioned baseline already presents the expanded selected cell");
        let after_scroll = h.app.caches.grid.large.as_ref().unwrap().scroll;
        assert!((after_scroll - before_scroll).abs() < 1.0, "sectioned baseline already fits; no new expansion follow may move it");
    }

    fn queue_expanded_member_from_top(f: &mut OwnStackExpansionFixture) {
        scroll_expansion_grid_to_top(&mut f.h);
        f.h.app.run("stack.toggle", json!({"ids":[f.lead],"collapsed":false})).unwrap();
        settle_ordinary_expansion_grid(&mut f.h);
        assert!(!review_grid_contains(&f.h, f.active));
        let (generation, ids) = f.h.app.session.visible_layout_shared();
        let rank = ids.iter().position(|id| *id == f.active).unwrap();
        // Test seam for the geometry receipt after the actual badge path is
        // covered independently above. Deliver real wheel input before its
        // first attempted paint, rather than assuming a clickWidget reply
        // leaves that pending window open.
        let anchor = crate::contact_sheet::Anchor { id: f.active, rank, y: 0.0 };
        let lookalike: Arc<[PhotoId]> = Arc::from(ids.to_vec());
        assert!(
            !crate::contact_sheet::queue_expanded_member(&mut f.h.app, &f.h.view.ctx, generation, lookalike, f.stack, f.lead, anchor),
            "same members but different publication cannot own geometry"
        );
        assert!(
            !crate::contact_sheet::queue_expanded_member(
                &mut f.h.app,
                &f.h.view.ctx,
                generation.wrapping_add(1),
                ids.clone(),
                f.stack,
                f.lead,
                anchor
            ),
            "stale generation cannot own geometry"
        );
        assert!(
            crate::contact_sheet::queue_expanded_member(&mut f.h.app, &f.h.view.ctx, generation, ids, f.stack, f.lead, anchor),
            "exact expanded-member receipt must actually be queued"
        );
    }

    #[test]
    fn queued_expanded_member_destination_yields_to_real_wheel_before_paint() {
        let mut f = own_stack_expansion_fixture("queued-own-member-wheel-suppression", false);
        let selection = f.h.app.session.selection.clone();
        let marks = review_marks(&f.h);
        queue_expanded_member_from_top(&mut f);
        // The construction frame cannot scroll even when it is a
        // completed pass. Competing input arrives on the following frame.
        f.h.step();
        assert!(f.h.app.grid_scroll.unwrap_or_default() < 1.0);
        let p = review_grid_clip(&f.h).center();
        f.h.events.extend([
            egui::Event::PointerMoved(p),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -120.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        f.h.step();
        settle_ordinary_expansion_grid(&mut f.h);
        assert!(f.h.app.grid_scroll.unwrap_or_default() > 40.0, "real wheel must move the viewport");
        assert!(f.h.app.grid_scroll.unwrap_or_default() < 300.0, "pending destination must not replace manual scroll");
        assert!(!review_grid_contains(&f.h, f.active));
        assert_eq!(f.h.app.session.selection, selection);
        assert_eq!(review_marks(&f.h), marks);
    }

    #[test]
    fn own_manual_badge_late_discard_defers_until_after_release_host_frame() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, AtomicU64, Ordering},
        };
        let mut f = own_stack_expansion_fixture("late-discard-own-grid-badge", false);
        let old = f.h.app.grid_scroll.unwrap();
        let selection = f.h.app.session.selection.clone();
        let marks = review_marks(&f.h);
        let hit = crate::control::widget_hit(&f.h.app, &format!("stack:{}", f.lead.0)).unwrap();
        let p = hit.interact_rect.center();
        assert!(crate::control::widget_target_visible(&f.h.view.ctx, Some(hit), p));
        let armed = Arc::new(AtomicBool::new(false));
        let requested = armed.clone();
        let discarded_frame = Arc::new(AtomicU64::new(0));
        let witness = discarded_frame.clone();
        let replayed = Arc::new(AtomicBool::new(false));
        let its_replay = replayed.clone();
        f.h.view.ctx.options_mut(|o| o.max_passes = std::num::NonZeroUsize::new(4).unwrap());
        f.h.view.ctx.on_end_pass(
            "own grid badge late discard",
            Arc::new(move |ui| {
                let ctx = ui.ctx();
                let frame = ctx.cumulative_frame_nr() + 1;
                if witness.load(Ordering::SeqCst) == frame {
                    its_replay.store(true, Ordering::SeqCst);
                }
                if ctx.input(|i| i.pointer.any_released())
                    && !ctx.will_discard()
                    && ctx.current_pass_index() + 1 < ctx.options(|o| o.max_passes.get())
                    && requested.swap(false, Ordering::SeqCst)
                {
                    witness.store(frame, Ordering::SeqCst);
                    ctx.request_discard("actual Grid badge release late discard");
                }
            }),
        );
        let pointer =
            |pressed| egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        f.h.events.extend([egui::Event::PointerMoved(p), pointer(true)]);
        f.h.step();
        assert_eq!(f.h.app.session.stack_collapsed(f.stack), Some(true), "press alone cannot expand");
        armed.store(true, Ordering::SeqCst);
        f.h.events.extend([egui::Event::PointerMoved(p), pointer(false)]);
        f.h.step();
        assert!(!armed.load(Ordering::SeqCst) && replayed.load(Ordering::SeqCst), "genuine release and same-frame discarded retry must execute");
        assert_eq!(f.h.app.session.stack_collapsed(f.stack), Some(false), "actual badge release expanded");
        assert!((f.h.app.grid_scroll.unwrap() - old).abs() < 1.0, "originating release host frame must not scroll, even on replacement pass");
        assert_eq!(f.h.app.session.selection, selection);
        assert_eq!(review_marks(&f.h), marks);
        // Next host frame now owns the one-use destination, if no input.
        settle_ordinary_expansion_grid(&mut f.h);
        assert!(full_expansion_card_visible(&f.h, f.active), "later accepted frame must reveal the actual selected member");
        assert_eq!(f.h.app.session.selection, selection);
        assert_eq!(review_marks(&f.h), marks);
    }

    #[test]
    fn expanded_member_known_discard_wheel_is_not_lost_before_retry() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        let mut f = own_stack_expansion_fixture("discarded-own-member-wheel", false);
        let selection = f.h.app.session.selection.clone();
        let marks = review_marks(&f.h);
        queue_expanded_member_from_top(&mut f);
        f.h.step(); // creation frame: Deferred
        assert!(f.h.app.grid_scroll.unwrap_or_default() < 1.0);
        let armed = Arc::new(AtomicBool::new(true));
        let force = armed.clone();
        f.h.view.ctx.options_mut(|o| o.max_passes = std::num::NonZeroUsize::new(4).unwrap());
        f.h.view.ctx.on_begin_pass(
            "own expansion wheel discarded",
            Arc::new(move |ui| {
                if ui.ctx().current_pass_index() == 0 && force.swap(false, Ordering::SeqCst) {
                    ui.ctx().request_discard("actual later wheel input on first discarded pass");
                }
            }),
        );
        let p = review_grid_clip(&f.h).center();
        f.h.events.extend([
            egui::Event::PointerMoved(p),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -120.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        f.h.step();
        assert!(!armed.load(Ordering::SeqCst));
        settle_ordinary_expansion_grid(&mut f.h);
        // A discarded pass may apply the wheel's own movement differently
        // from a completed pass; it must never revive the distant reveal.
        assert!(f.h.app.grid_scroll.unwrap_or_default() < 300.0);
        assert!(!review_grid_contains(&f.h, f.active));
        assert_eq!(f.h.app.session.selection, selection);
        assert_eq!(review_marks(&f.h), marks);
    }

    type ExpansionPointerPass = (u64, usize, [bool; 5]);

    fn observe_expansion_pointer_frames(h: &Headless, first: u64, aggregate: bool) -> Arc<std::sync::Mutex<Vec<ExpansionPointerPass>>> {
        let observed = Arc::new(std::sync::Mutex::new(Vec::new()));
        let witness = observed.clone();
        h.view.ctx.options_mut(|o| o.max_passes = std::num::NonZeroUsize::new(4).unwrap());
        h.view.ctx.on_begin_pass(
            "expanded member later secondary press or release",
            Arc::new(move |ui| {
                let ctx = ui.ctx();
                let frame = ctx.cumulative_frame_nr();
                if ctx.viewport_id() != egui::ViewportId::ROOT || !(frame == first || (aggregate && frame == first + 1)) {
                    return;
                }
                let pass = ctx.current_pass_index();
                let bits = ui.input(|i| {
                    [
                        i.pointer.any_pressed(),
                        i.pointer.button_pressed(egui::PointerButton::Secondary),
                        i.pointer.any_released(),
                        i.pointer.button_released(egui::PointerButton::Secondary),
                        i.pointer.any_down(),
                    ]
                });
                witness.lock().unwrap().push((frame, pass, bits));
                if pass == 0 {
                    ctx.request_discard("actual later pointer input on first discarded pass");
                }
            }),
        );
        observed
    }

    fn assert_expansion_pointer_host(
        h: &mut Headless,
        observed: &std::sync::Mutex<Vec<ExpansionPointerPass>>,
        frame: u64,
        pressed: bool,
        released: bool,
        held: bool,
    ) {
        assert_eq!(h.view.ctx.cumulative_frame_nr(), frame);
        h.step();
        assert_eq!(h.view.ctx.cumulative_frame_nr(), frame + 1, "one later host frame completed");
        let passes: Vec<_> = observed.lock().unwrap().iter().filter(|(found, _, _)| *found == frame).copied().collect();
        assert!(passes.len() >= 2, "genuine input-owning pass and its discarded retry must both execute: {passes:?}");
        assert_eq!(passes[0], (frame, 0, [pressed, pressed, released, released, held]), "actual first-pass Secondary and any-button input");
        assert_eq!(passes[1].1, 1, "the next observation is the same host's retry");
        for &(_, _, bits) in &passes[1..] {
            assert_eq!(bits, [false, false, false, false, held], "retry must not replay pointer events or the carried release");
        }
        assert_eq!(h.view.ctx.input(|i| i.pointer.any_down()), held, "actual final held state");
        assert_eq!(crate::contact_sheet::pending_expanded_member_for_test(&h.app), None, "later competing input consumes the exact pending reveal");
    }

    #[test]
    fn expanded_member_later_release_or_aggregate_press_release_yields_viewport() {
        for aggregate in [false, true] {
            let tag = if aggregate { "aggregate-own-expansion-pointer" } else { "release-own-expansion-pointer" };
            let mut f = own_stack_expansion_fixture(tag, false);
            let selection = f.h.app.session.selection.clone();
            let marks = review_marks(&f.h);
            let preserve = |f: &OwnStackExpansionFixture| {
                assert!(f.h.app.grid_scroll.unwrap_or_default() < 1.0);
                assert!(!review_grid_contains(&f.h, f.active));
                assert_eq!(f.h.app.session.selection, selection);
                assert_eq!(review_marks(&f.h), marks);
            };
            queue_expanded_member_from_top(&mut f);
            // An outside held input is deliberately harmless to the catalog,
            // but the conservative viewport guard still respects it.
            let p = egui::pos2(-30.0, -30.0);
            let pointer =
                |pressed| egui::Event::PointerButton { pos: p, button: egui::PointerButton::Secondary, pressed, modifiers: egui::Modifiers::NONE };
            if !aggregate {
                f.h.events.extend([egui::Event::PointerMoved(p), pointer(true)]);
            }
            f.h.step(); // construction frame: no restore
            preserve(&f);
            assert_eq!(crate::contact_sheet::pending_expanded_member_for_test(&f.h.app), Some(f.active), "the same exact reveal remains pending");
            assert_eq!(f.h.view.ctx.input(|i| i.pointer.any_down()), !aggregate, "actual held press only in release-only construction");

            // The host really supplies the aggregate pair in one RawInput.
            // Craft's H0 hook ends that input at the first press and carries
            // the release into the next host frame, never a discard retry.
            let later_frame = f.h.view.ctx.cumulative_frame_nr();
            let observed = observe_expansion_pointer_frames(&f.h, later_frame, aggregate);
            f.h.events.push(egui::Event::PointerMoved(p));
            if aggregate {
                f.h.events.push(pointer(true));
            }
            f.h.events.push(pointer(false));
            assert_expansion_pointer_host(&mut f.h, &observed, later_frame, aggregate, !aggregate, aggregate);
            preserve(&f);
            if aggregate {
                // No test-injected release: only the framework's carried
                // input may clear the actual held button on this host frame.
                assert!(f.h.events.is_empty());
                assert_expansion_pointer_host(&mut f.h, &observed, later_frame + 1, false, true, false);
                preserve(&f);
            }
            settle_ordinary_expansion_grid(&mut f.h);
            preserve(&f);
        }
    }

    #[test]
    fn manual_stack_scroll_geometry_abstains_at_paired_endpoints_and_special_sources() {
        for link_actions in [false, true] {
            assert_manual_stack_scroll_geometry_abstains_at_paired_endpoints(link_actions);
        }
    }

    fn assert_manual_stack_scroll_geometry_abstains_at_paired_endpoints(link_actions: bool) {
        use lightcraft_catalog::{CaptureProvenance, Flag, MediaKind, Stack, StackId};
        let mut s = lightcraft_engine::Session::new();
        let raw = PhotoId(1);
        let jpg = PhotoId(2);
        let loose = PhotoId(3);
        let mut ops = Vec::new();
        for (id, name, format, kind) in
            [(raw, "pair.DNG", "DNG", MediaKind::Raw), (jpg, "pair.JPG", "JPEG", MediaKind::Image), (loose, "loose.JPG", "JPEG", MediaKind::Image)]
        {
            let time = "2026-01-01T11:00:00.123";
            let mut p = Photo::new(id, Source::File { path: format!("/teststrip-manual-pair/{name}") }, name, format, 1200, 800, time);
            p.kind = kind;
            p.captured = Some(time.into());
            p.capture_provenance = CaptureProvenance::RecordedMetadata;
            if id == raw {
                p.flag = Flag::Reject;
            }
            if id == jpg {
                p.flag = Flag::Pick;
            }
            ops.push(Op::AddPhoto { photo: Box::new(p) });
        }
        s.commit("paired endpoint fixture", Op::Batch { ops }).unwrap();
        s.execute("library.pairs", &json!({"on":link_actions})).unwrap();
        assert_eq!(s.catalog.settings().pairs, link_actions);
        assert_eq!(s.catalog.companion_of(jpg), Some(raw));
        assert_eq!(s.catalog.companions(raw), &[jpg]);
        s.catalog.apply(Op::AddStack { stack: Stack { id: StackId(1), photos: vec![raw, loose], collapsed: true } }).unwrap();
        let mut app = LightcraftApp::new(s, Services { png: None, ..Default::default() });
        let (g, ids) = app.session.visible_layout_shared();
        assert!(ids.contains(&raw) && !ids.contains(&loose));
        app.session.selection = lightcraft_engine::Selection::single(loose);
        assert_eq!(
            super::super::grid_follow_photo(&mut app, g, &ids, true),
            Some(loose),
            "paired RAW displayed lead cannot substitute for an ordinary physical member"
        );
        app.session.selection = lightcraft_engine::Selection::single(jpg);
        assert_eq!(super::super::grid_follow_photo(&mut app, g, &ids, true), Some(raw), "existing JPEG→RAW scroll mapping unchanged");
        // Now a collapsed ordinary lead with a paired RAW active; do not
        // acquire a new manual geometry proxy for that RAW.
        app.session.catalog.apply(Op::RemoveStack { id: StackId(1) }).unwrap();
        app.session.catalog.apply(Op::AddStack { stack: Stack { id: StackId(2), photos: vec![loose, raw], collapsed: true } }).unwrap();
        let (g, ids) = app.session.visible_layout_shared();
        assert!(ids.contains(&loose) && !ids.contains(&raw), "paired active is actually hidden behind the ordinary representative");
        app.session.selection = lightcraft_engine::Selection::single(raw);
        assert_eq!(super::super::grid_follow_photo(&mut app, g, &ids, true), Some(raw));
        assert_eq!(app.session.selection.active, Some(raw));
        assert_eq!(app.session.catalog.photo(raw).unwrap().flag, Flag::Reject);
        assert_eq!(app.session.catalog.photo(jpg).unwrap().flag, Flag::Pick);
        for source in [
            lightcraft_engine::LibrarySource::Picks,
            lightcraft_engine::LibrarySource::RecentlyDeleted,
            lightcraft_engine::LibrarySource::Missing,
            lightcraft_engine::LibrarySource::Folder,
        ] {
            app.session.source = source;
            assert!(!super::super::ordinary_manual_follow_scope(&app.session));
        }

        for (index, kind) in ["normal", "smart", "folder", "quick"].into_iter().enumerate() {
            use lightcraft_catalog::{Album, AlbumId};
            let id = AlbumId(100 + index as u64);
            let mut album = Album::new(id, kind);
            match kind {
                "smart" => album.smart = Some(Box::default()),
                "folder" => album.folder = true,
                "quick" => album.quick = true,
                _ => {}
            }
            app.session.catalog.apply(Op::AddAlbum { album }).unwrap();
            app.session.source = lightcraft_engine::LibrarySource::Album(id);
            assert_eq!(super::super::ordinary_manual_follow_scope(&app.session), kind == "normal");
        }
        // The helper is not an automatic-stop classifier. With no manual
        // stack, no member receives newly inferred scroll geometry.
        app.session.catalog.apply(Op::RemoveStack { id: StackId(2) }).unwrap();
        app.session.source = lightcraft_engine::LibrarySource::All;
        assert!(app.session.catalog.stack_of(loose).is_none());
        assert!(super::super::eligible_manual_follow_stack(&app.session, loose).is_none());
    }

    fn assert_rank_refuses_other_publication(h: &mut Headless, ids: &[PhotoId], raw: PhotoId) {
        let at = ids.iter().position(|id| *id == raw).expect("folded representative present");
        assert!(at > SECTION + 1 && at + 1 < ids.len(), "force the rank-map fallback outside the hint window");
        assert_eq!(rank(&mut h.app, ids, raw, 0), Some(at));

        // The header can publish another order in the same pass: the engine
        // map's rank is not evidence that the borrowed layout contains that
        // photo at that index. In particular, never scroll to its neighbor.
        let mut stale_order = ids.to_vec();
        stale_order.swap(at, at + 1);
        assert_eq!(rank(&mut h.app, &stale_order, raw, 0), None, "do not treat a different row as the requested exposure");

        // Borrow a real filtered publication excluding this mixed exposure,
        // then publish All before consulting the old filtered layout. The
        // current rank map sees the pair again, but the old list does not.
        h.app.run("library.filter", json!({"rating":5,"wait":true})).unwrap();
        let (_, filtered) = h.app.session.visible_layout_shared();
        assert!(!filtered.is_empty() && !filtered.contains(&raw));
        h.app.run("library.filter", json!({"rating":0,"wait":true})).unwrap();
        let (_, current) = h.app.session.visible_layout_shared();
        assert!(current.contains(&raw));
        assert_eq!(rank(&mut h.app, &filtered, raw, 0), None, "a hidden exposure cannot borrow a visible card");
    }

    // Registry includes prefetched cells. Only a cell with a positive painted
    // intersection with the actual virtual viewport can witness the anchor.
    fn review_grid_clip(h: &Headless) -> Rect {
        h.app.widgets.iter().find(|(id, _)| id == "grid:scroll").expect("virtual grid viewport drawn").1
    }

    fn painted_review_anchor(h: &Headless, ids: &[PhotoId]) -> (PhotoId, f32) {
        let clip = review_grid_clip(h);
        let (_, id, offset) = h
            .app
            .widgets
            .iter()
            .filter_map(|(name, rect)| {
                let id = PhotoId(name.strip_prefix("thumb:")?.parse::<u64>().ok()?);
                if !rect.intersect(clip).is_positive() {
                    return None;
                }
                Some((ids.iter().position(|p| *p == id)?, id, rect.top() - clip.top()))
            })
            .min_by_key(|(rank, _, _)| *rank)
            .expect("at least one painted, non-prefetch photo card");
        (id, offset)
    }

    fn review_grid_contains(h: &Headless, id: PhotoId) -> bool {
        cell(h, id).is_some_and(|r| r.intersect(review_grid_clip(h)).is_positive())
    }

    fn review_marks(h: &Headless) -> Vec<(PhotoId, lightcraft_catalog::Flag, u8, Option<lightcraft_catalog::ColorLabel>)> {
        let mut marks = h.app.session.catalog.photos().map(|p| (p.id, p.flag, p.rating, p.label)).collect::<Vec<_>>();
        marks.sort_unstable_by_key(|m| m.0);
        marks
    }

    fn settle_review_grid(h: &mut Headless, t: Duration, view: ViewMode) {
        // Wait for the actual visible route and virtual rail, not for the desired
        // anchor: a bad return must fail the geometry check, not time out.
        assert!(
            h.step_until(t, |h| h.app.ui.view == view && h.app.widgets.iter().any(|(id, _)| id == "slider:grid-time-rail")),
            "expected {view:?}, actual {:?}, last grid {:?}, cull mode {:?}",
            h.app.ui.view,
            h.app.ui.last_grid,
            h.app.cull_view.mode
        );
        assert!(h.settle(Duration::from_secs(120)), "virtual grid must settle before measuring painted cards");
        for _ in 0..4 {
            h.step();
        }
    }

    fn scroll_review_grid_away(h: &mut Headless, t: Duration, view: ViewMode, active: PhotoId) {
        let initial_y = h.app.grid_scroll.unwrap();
        let center = review_grid_clip(h).center();
        let r = h.request("ui.move", json!({"x":center.x,"y":center.y}), t);
        assert_eq!(r["ok"], true, "{r}");
        let r = h.request("ui.scroll", json!({"dy":-1800.0,"source":"trackpad","unit":"point"}), t);
        assert_eq!(r["ok"], true, "{r}");
        settle_review_grid(h, t, view);
        assert!(h.app.grid_scroll.unwrap() > initial_y + 700.0, "wheel must genuinely move well away from the selection");
        assert!(!review_grid_contains(h, active), "overscan is not onscreen; active must be offscreen");
    }

    fn enter_review_at(
        h: &mut Headless,
        t: Duration,
        expected_shown: usize,
        staged: PhotoId,
        selection: &lightcraft_engine::Selection,
    ) -> serde_json::Value {
        use crate::state::Workstation;
        let r = h.request("ui.clickWidget", json!({"id":"lens:cull"}), t);
        assert_eq!(r["ok"], true, "{r}");
        assert!(h.step_until(t, |h| h.app.ui.workstation() == Workstation::Review && h.app.session.cull_run.is_some()));
        let run = h.app.run("cull.state", json!({})).unwrap();
        assert_eq!(run["shown"], expected_shown, "Review must freeze the source, not narrow it to the two selected photos");
        assert_eq!(run["scope"], "all");
        let go = h.app.run("cull.go", json!({"photo":staged.0,"run":run["run"],"libraryGeneration":run["libraryGeneration"]})).unwrap();
        assert_eq!(go["photo"], staged.0);
        assert_eq!(go["moved"], "to");
        assert_eq!(&h.app.session.selection, selection, "review cursor is not the Library selection");
        // A few actual Review passes ensure the grid was absent for more than
        // one pass (the old Follow::Active on re-entry is the regression).
        for _ in 0..4 {
            h.step();
        }
        assert!(!h.app.widgets.iter().any(|(id, _)| id == "grid:scroll"), "actual Review pass does not draw the Library grid");
        go
    }

    fn return_review_to_grid(h: &mut Headless, t: Duration, return_by_escape: bool) {
        if return_by_escape {
            use crate::panels::cull::Mode;
            // An actual Stage Escape is part of the warm round trip. Start
            // through its real button, not a second Return that could decide.
            if h.app.cull_view.mode == Mode::Start {
                assert!(h.step_until(t, |h| h.app.widgets.iter().any(|(id, _)| id == "cull:start")));
                let r = h.request("ui.clickWidget", json!({"id":"cull:start"}), t);
                assert_eq!(r["ok"], true, "{r}");
            }
            assert!(
                h.step_until(t, |h| h.app.cull_view.mode == Mode::Stage && h.app.widgets.iter().any(|(id, _)| id == "cull:keep")),
                "actual Stage is painted"
            );
            let r = h.request("ui.key", json!({"key":"Escape"}), t);
            assert_eq!(r["ok"], true, "{r}");
        } else {
            let r = h.request("ui.clickWidget", json!({"id":"lens:grid"}), t);
            assert_eq!(r["ok"], true, "{r}");
        }
    }

    fn assert_review_run_and_library_state(h: &mut Headless, library: &serde_json::Value, go: &serde_json::Value) {
        let after_state = h.app.run("library.state", json!({})).unwrap();
        for key in ["source", "libraryFolder", "filter", "sort", "selection", "visibleCount", "undo", "redo"] {
            assert_eq!(after_state[key], library[key], "Review return changed {key}");
        }
        let after_run = h.app.run("cull.state", json!({})).unwrap();
        for key in ["run", "photo", "place", "scope", "shown"] {
            assert_eq!(after_run[key], go[key], "Review return changed frozen run {key}");
        }
        for key in ["picked", "rejected", "skipped"] {
            assert_eq!(after_run["counts"][key], go["counts"][key], "navigation changed decision count {key}");
        }
    }

    fn assert_review_anchor_stays_idle(h: &mut Headless, ids: &[PhotoId], before: (PhotoId, f32)) {
        let builds = h.app.caches.grid_stats.layout_builds;
        let visits = h.app.caches.grid_stats.cells_visited;
        for _ in 0..6 {
            h.step();
        }
        assert_eq!(h.app.caches.grid_stats.layout_builds, builds, "settled return must not rebuild the layout");
        assert!(h.app.caches.grid_stats.cells_visited - visits < 1500, "settled return visits only viewport sections");
        let idle = painted_review_anchor(h, ids);
        assert_eq!(idle.0, before.0, "anchor changed after the first returned paint");
        assert!((idle.1 - before.1).abs() <= 1.0, "anchor drifted on idle frames: {idle:?}");
    }

    fn assert_review_grid_geometry(h: &Headless, view: ViewMode, before: Rect) {
        let after = review_grid_clip(h);
        if view == ViewMode::PhotoGrid {
            // A compatible unfinished source Review now adds one real 82pt
            // Resume row plus normal item spacing before the gallery. It may
            // change only the top edge, not the width or bottom of the grid.
            let delta = after.top() - before.top();
            assert!((81.0..=88.0).contains(&delta), "one Resume row: {before:?} → {after:?}");
            assert!((after.left() - before.left()).abs() <= 1.0 && (after.max - before.max).length() <= 1.0);
            assert!(after.is_positive(), "the gallery must remain visible");
            let hit = crate::control::widget_hit(&h.app, "grid:resume").expect("genuine compatible source Resume");
            assert!(hit.enabled && hit.interact_rect.is_positive(), "Resume is a real enabled control");
            // The virtual scroll rect excludes its 76pt rail. Resume spans the
            // whole gallery body *above* both photos and rail.
            let card = crate::control::widget_rect(&h.app, "grid:resume-card").expect("painted Resume card");
            let inset = super::super::gallery_inset(&h.view.ctx, false);
            let row = card.expand2(vec2(inset, 4.0));
            assert!(
                (row.left() - before.left()).abs() <= 1.0
                    && (row.right() - (before.right() + RAIL)).abs() <= 1.0
                    && (row.height() - 82.0).abs() <= 1.0
                    && (row.top() - before.top()).abs() <= 1.0
                    && row.bottom() <= after.top() + 1.0,
                "Resume must occupy only the new row above photos and rail: before={before:?}, row={row:?}, after={after:?}"
            );
            let painted_button = crate::control::widget_rect(&h.app, "grid:resume").expect("painted Resume button");
            assert!(
                (painted_button.size() - vec2(158.0, 36.0)).length() <= 1.0
                    && card.contains_rect(painted_button)
                    && (painted_button.min - hit.interact_rect.min).length() <= 1.0
                    && (painted_button.max - hit.interact_rect.max).length() <= 1.0,
                "Resume must be wholly inside its card and unclipped: card={card:?}, button={painted_button:?}, hit={hit:?}"
            );
            assert!(crate::control::widget_target_visible(&h.view.ctx, Some(hit), hit.interact_rect.center()), "Resume is visible");
        } else {
            assert!(crate::control::widget_hit(&h.app, "grid:resume").is_none(), "SquareGrid has no Resume row");
            assert!((after.min - before.min).length() <= 1.0 && (after.max - before.max).length() <= 1.0, "same window and grid geometry");
        }
    }

    fn virtual_review_round_trip(view: ViewMode, return_by_escape: bool) {
        use crate::state::Workstation;
        use lightcraft_catalog::{ColorLabel, Flag};
        let mut h = fixture(5000);
        let t = Duration::from_secs(30);
        let command = if view == ViewMode::SquareGrid { "view.squareGrid" } else { "view.photoGrid" };
        let r = h.request("ui.set", json!({"thumbSize":480.0,"leftPanel":false,"right":"none"}), t);
        assert_eq!(r["ok"], true, "{r}");
        let r = h.request("engine.execute", json!({"command":command}), t);
        assert_eq!(r["ok"], true, "{r}");
        settle_review_grid(&mut h, t, view);
        assert_eq!(h.app.ui.last_grid, view, "the genuine grid route remembers the requested presentation");
        let (_, ids) = h.app.session.visible_shared();
        assert_eq!(ids.len(), 5000, "must exercise virtual, not ordinary, grid");
        let active = ids[ids.len() / 2];
        let staged = ids[ids.len() / 3];
        h.app
            .session
            .commit(
                "Preexisting review marks",
                Op::Batch {
                    ops: vec![
                        Op::SetFlag { id: ids[5], flag: Flag::Pick },
                        Op::SetFlag { id: active, flag: Flag::Reject },
                        Op::SetRating { id: active, rating: 3 },
                        Op::SetLabel { id: active, label: Some(ColorLabel::Blue) },
                    ],
                },
            )
            .unwrap();
        let r =
            h.request("engine.execute", json!({"command":"library.select","params":{"ids":[active.0,ids[ids.len()/2+1].0],"active":active.0}}), t);
        assert_eq!(r["ok"], true, "{r}");
        settle_review_grid(&mut h, t, view);
        assert_eq!(h.app.session.selection.active, Some(active));
        assert_eq!(h.app.session.selection.ids.as_slice(), &[active, ids[ids.len() / 2 + 1]]);
        let selection = h.app.session.selection.clone();
        assert!(review_grid_contains(&h, active), "the selected card must initially be genuinely painted");
        scroll_review_grid_away(&mut h, t, view, active);
        let before = painted_review_anchor(&h, &ids);
        let clip_before = review_grid_clip(&h);
        assert!(crate::control::widget_hit(&h.app, "grid:resume").is_none(), "no paused Review before the first entry");
        assert_eq!(h.app.session.selection, selection, "wheel must preserve the ordered selection and active ID");
        let marks = review_marks(&h);
        let library = h.app.run("library.state", json!({})).unwrap();

        let go = enter_review_at(&mut h, t, ids.len(), staged, &selection);
        return_review_to_grid(&mut h, t, return_by_escape);
        settle_review_grid(&mut h, t, view);
        assert_eq!(h.app.ui.workstation(), Workstation::Library);
        assert_eq!(h.app.session.selection, selection);
        assert_eq!(h.app.session.visible_shared().1.as_ref(), ids.as_ref());
        assert_review_run_and_library_state(&mut h, &library, &go);
        assert_eq!(review_marks(&h), marks, "navigation cannot change any physical flag, rating or label");
        assert_review_grid_geometry(&h, view, clip_before);
        let after = painted_review_anchor(&h, &ids);
        assert_eq!(after.0, before.0, "return jumped from {before:?} to {after:?}, active={active:?}, view={view:?}");
        assert!((after.1 - before.1).abs() <= 1.0, "return displaced anchor {before:?} → {after:?}");
        assert!(!review_grid_contains(&h, active), "return cannot follow the offscreen selection");
        assert_review_anchor_stays_idle(&mut h, &ids, before);
    }

    #[test]
    fn changing_the_real_framing_menu_keeps_the_exact_virtual_photo_anchor_and_selection() {
        let t = Duration::from_secs(30);
        let mut h = fixture_with_widths(5000, [1280, 1440, 3200]);
        h.size = vec2(1440.0, 900.0);
        let r = h.request("ui.set", json!({"thumbSize":480.0,"leftPanel":false,"right":"none"}), t);
        assert_eq!(r["ok"], true, "{r}");
        settle_review_grid(&mut h, t, ViewMode::PhotoGrid);
        let (_, ids) = h.app.session.visible_layout_shared();
        let active = ids[ids.len() / 2];
        let r = h.request("engine.execute", json!({"command":"library.select","params":{"ids":[active.0],"active":active.0}}), t);
        assert_eq!(r["ok"], true, "{r}");
        settle_review_grid(&mut h, t, ViewMode::PhotoGrid);
        scroll_review_grid_away(&mut h, t, ViewMode::PhotoGrid, active);
        let (generation, _) = h.app.session.visible_layout_shared();
        assert!(h.step_until(t, |h| crate::contact_sheet::presented_anchor(&h.app, generation).is_some()));
        let anchor = crate::contact_sheet::presented_anchor(&h.app, generation).unwrap();
        let prior = cell(&h, anchor.id).expect("actual painted anchor");
        assert!(prior.intersect(review_grid_clip(&h)).is_positive());
        let offset = prior.top() - review_grid_clip(&h).top();
        let selection = h.app.session.selection.clone();
        let marks = review_marks(&h);
        let r = h.request("ui.clickWidget", json!({"id":"icon:viewOptions"}), t);
        assert_eq!(r["ok"], true, "{r}");
        let r = h.request("ui.clickWidget", json!({"id":"grid:framing-fit"}), t);
        assert_eq!(r["ok"], true, "{r}");
        settle_review_grid(&mut h, t, ViewMode::PhotoGrid);
        let after = cell(&h, anchor.id).expect("fit retains the exact painted anchor, not offscreen active");
        assert!(after.intersect(review_grid_clip(&h)).is_positive());
        assert!((after.top() - review_grid_clip(&h).top() - offset).abs() <= 1.0);
        assert_eq!(h.app.session.selection, selection);
        assert_eq!(review_marks(&h), marks);
        assert!(!review_grid_contains(&h, active));
    }

    #[test]
    fn virtual_photo_grid_returns_to_painted_review_anchor() {
        virtual_review_round_trip(ViewMode::PhotoGrid, false);
    }

    #[test]
    fn virtual_square_grid_escape_returns_to_painted_review_anchor() {
        virtual_review_round_trip(ViewMode::SquareGrid, true);
    }

    fn date_click(h: &mut Headless, id: &str, t: Duration) {
        let hit = crate::control::widget_hit(&h.app, id).unwrap_or_else(|| panic!("missing real {id}"));
        assert!(hit.enabled && hit.interact_rect.is_positive(), "{id}: {hit:?}");
        assert!(crate::control::widget_target_visible(&h.view.ctx, Some(hit), hit.interact_rect.center()), "clipped or obstructed {id}");
        let response = h.request("ui.clickWidget", json!({"id":id}), t);
        assert_eq!(response["ok"], true, "{id}: {response}");
        settle_review_grid(h, t, ViewMode::PhotoGrid);
    }

    fn date_command(h: &mut Headless, command: &str, params: serde_json::Value, t: Duration) {
        let response = h.request("engine.execute", json!({"command":command,"params":params}), t);
        assert_eq!(response["ok"], true, "{command}: {response}");
        settle_review_grid(h, t, ViewMode::PhotoGrid);
    }

    fn date_scope(h: &mut Headless, before: &serde_json::Value, selection: &lightcraft_engine::Selection, ids: &[PhotoId]) {
        let after = h.app.run("library.state", json!({})).unwrap();
        for key in ["source", "libraryFolder", "filter", "sort", "selection", "visibleCount", "undo", "redo"] {
            assert_eq!(before[key], after[key], "date navigation changed {key}");
        }
        assert_eq!(&h.app.session.selection, selection);
        assert_eq!(h.app.session.visible_shared().1.as_ref(), ids);
    }

    fn date_wheel_and_stale_source(h: &mut Headless, t: Duration, ids: &[PhotoId], active: PhotoId) {
        let clip = review_grid_clip(h);
        let initial_scroll = h.app.grid_scroll.unwrap();
        let center = clip.center();
        let r = h.request("ui.move", json!({"x":center.x,"y":center.y}), t);
        assert_eq!(r["ok"], true, "{r}");
        let r = h.request("ui.scroll", json!({"dy":-1800.0,"source":"trackpad","unit":"point"}), t);
        assert_eq!(r["ok"], true, "{r}");
        settle_review_grid(h, t, ViewMode::PhotoGrid);
        assert!(h.app.grid_scroll.unwrap() > initial_scroll + 700.0, "fresh wheel owns the viewport after date jump");
        let wheel_anchor = painted_review_anchor(h, ids);
        assert!(!review_grid_contains(h, active));
        assert_review_anchor_stays_idle(h, ids, wheel_anchor);

        // Press a genuine month choice without releasing, then change the
        // source while held. The source still has >4096 visible records and
        // the old month still exists, so presence alone cannot authorize it.
        date_click(h, "grid:jump-date", t);
        let old = crate::control::widget_hit(&h.app, "grid:jump-date:2010-03").expect("actual stale month choice");
        let pos = old.interact_rect.center();
        assert!(crate::control::widget_target_visible(&h.view.ctx, Some(old), pos));
        let pointer = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        h.events.extend([egui::Event::PointerMoved(pos), pointer(true)]);
        h.step();
        h.app.run("library.source", json!({"kind":"notCulled"})).unwrap();
        settle_review_grid(h, t, ViewMode::PhotoGrid);
        assert!(crate::control::widget_hit(&h.app, "grid:jump-date:2010-03").is_none(), "source drift must dismiss old choices");
        let (_, current) = h.app.session.visible_shared();
        assert_eq!(current.len(), 4998);
        let before = h.app.run("library.state", json!({})).unwrap();
        let selection = h.app.session.selection.clone();
        let anchor = painted_review_anchor(h, &current);
        h.events.extend([egui::Event::PointerMoved(pos), pointer(false)]);
        h.step();
        settle_review_grid(h, t, ViewMode::PhotoGrid);
        date_scope(h, &before, &selection, &current);
        assert_review_anchor_stays_idle(h, &current, anchor);
    }

    #[test]
    fn virtual_date_destination_is_nonfiltering_and_survives_review() {
        use lightcraft_catalog::{ColorLabel, Flag};
        let mut h = fixture(5000);
        let t = Duration::from_secs(30);
        let r = h.request("ui.set", json!({"thumbSize":480.0,"leftPanel":false,"right":"none"}), t);
        assert_eq!(r["ok"], true, "{r}");
        date_command(&mut h, "view.photoGrid", json!({}), t);
        date_command(&mut h, "library.sort", json!({"key":"captureDate","ascending":false,"group":"month"}), t);
        let (_, ids) = h.app.session.visible_shared();
        assert_eq!(ids.len(), 5000);
        let active = ids[0];
        let target_rank = ids.iter().position(|&id| h.app.session.catalog.date_group(id, SortKey::CaptureDate, GroupBy::Month) == "2010-01").unwrap();
        let target = ids[target_rank];
        assert!(target_rank > 2500 && target_rank < 3500, "far virtual section: {target_rank}");
        h.app
            .session
            .commit(
                "Preexisting date navigation marks",
                Op::Batch {
                    ops: vec![
                        Op::SetFlag { id: ids[10], flag: Flag::Pick },
                        Op::SetFlag { id: active, flag: Flag::Reject },
                        Op::SetRating { id: active, rating: 3 },
                        Op::SetLabel { id: active, label: Some(ColorLabel::Blue) },
                    ],
                },
            )
            .unwrap();
        date_command(&mut h, "library.select", json!({"ids":[active.0,ids[1].0],"active":active.0}), t);
        let selection = h.app.session.selection.clone();
        let library = h.app.run("library.state", json!({})).unwrap();
        let marks = review_marks(&h);
        let clip = review_grid_clip(&h);
        assert!(review_grid_contains(&h, active));
        assert!(!review_grid_contains(&h, target));
        let old_scroll = h.app.grid_scroll.unwrap();
        let reads = h.app.caches.grid_stats.photos_read;
        date_click(&mut h, "grid:jump-date", t);
        date_click(&mut h, "grid:jump-date:2010-01", t);
        assert!(crate::control::widget_hit(&h.app, "grid:jump-date:2010-01").is_none());
        assert!(h.app.grid_scroll.unwrap() > old_scroll + 10_000.0);
        assert!(review_grid_contains(&h, target), "exact first ranked January card must intersect the painted viewport");
        assert!(!review_grid_contains(&h, active), "date navigation must not follow the selected card");
        let y = cell(&h, target).unwrap().top() - review_grid_clip(&h).top();
        assert!((-1.0..=100.0).contains(&y), "destination should begin near viewport top: {y}");
        assert!((review_grid_clip(&h).size() - clip.size()).length() <= 1.0);
        assert!(h.app.caches.grid_stats.photos_read - reads < 5000, "far jump must measure sections, not rebuild full layout");
        date_scope(&mut h, &library, &selection, &ids);
        assert_eq!(review_marks(&h), marks);

        let before = painted_review_anchor(&h, &ids);
        assert_review_anchor_stays_idle(&mut h, &ids, before);
        let go = enter_review_at(&mut h, t, ids.len(), ids[ids.len() / 3], &selection);
        return_review_to_grid(&mut h, t, false);
        settle_review_grid(&mut h, t, ViewMode::PhotoGrid);
        assert_review_run_and_library_state(&mut h, &library, &go);
        date_scope(&mut h, &library, &selection, &ids);
        assert!(review_grid_contains(&h, target));
        assert!(!review_grid_contains(&h, active));
        assert_review_anchor_stays_idle(&mut h, &ids, before);
        date_wheel_and_stale_source(&mut h, t, &ids, active);
        assert_eq!(review_marks(&h), marks, "neither jump, Review nor stale input changes physical marks");
    }

    /// Full real UI measurement, intentionally ignored for normal CI: this allocates one
    /// million synthetic catalog records and reports measured frame time, never a claimed budget.
    #[test]
    #[ignore]
    fn grid_frame_million() {
        let mut h = fixture(1_000_000);
        let t = Duration::from_secs(120);
        for _ in 0..8 {
            h.step();
        }
        let start = std::time::Instant::now();
        for _ in 0..30 {
            h.step();
        }
        eprintln!("1M grid at rest: {:.2} ms/frame", start.elapsed().as_secs_f64() * 1000.0 / 30.0);
        let start = std::time::Instant::now();
        let last = *h.app.session.visible_shared().1.last().unwrap();
        let r = h.request("ui.key", json!({"key":"End"}), t);
        assert_eq!(r["ok"], true, "{r}");
        h.step();
        assert_eq!(h.app.session.selection.active, Some(last));
        eprintln!("1M grid end jump: {:.2} ms", start.elapsed().as_secs_f64() * 1000.0);
        let start = std::time::Instant::now();
        h.app.ui.thumb_size = 230.0;
        h.size = vec2(1040.0, 720.0);
        h.step();
        eprintln!("1M grid resize+zoom: {:.2} ms", start.elapsed().as_secs_f64() * 1000.0);
        let start = std::time::Instant::now();
        let r = h.request("ui.key", json!({"key":"A","cmd":true}), t);
        assert_eq!(r["ok"], true, "{r}");
        h.step();
        assert_eq!(h.app.session.selection.ids.len(), 1_000_000);
        eprintln!("1M grid select all: {:.2} ms", start.elapsed().as_secs_f64() * 1000.0);
        let start = std::time::Instant::now();
        for _ in 0..10 {
            h.step();
        }
        eprintln!("1M grid all selected: {:.2} ms/frame", start.elapsed().as_secs_f64() * 1000.0 / 10.0);
        let id = h.app.session.selection.active.unwrap();
        let start = std::time::Instant::now();
        let r = h.request("engine.execute", json!({"command":"photo.flag","params":{"ids":[id.0],"flag":"pick"}}), t);
        assert_eq!(r["ok"], true, "{r}");
        h.step();
        assert_eq!(h.app.session.catalog.photo(id).unwrap().flag, lightcraft_catalog::Flag::Pick);
        eprintln!("1M grid flag one: {:.2} ms", start.elapsed().as_secs_f64() * 1000.0);
    }
}
