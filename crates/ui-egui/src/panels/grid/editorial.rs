//! Library editorial furniture. The card and ribbon are projections of the
//! current exact session; neither owns photos, decisions or a second filter.
use super::{CAPTION_H, HEADER_H, date_jump, gallery_inset, host};
use crate::{
    LightcraftApp,
    contact_sheet::{self, Anchor, Scope},
    state::{GridBadges, ViewMode},
    theme::{ShellPalette, Tokens, editorial_font},
    widgets,
};
use craft::theme::TypeRole;
use egui::{Align2, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use lightcraft_catalog::{Flag, GroupBy, Photo, PhotoId, SortKey};
use lightcraft_engine::Session;
use std::{collections::BTreeMap, sync::Arc};

pub(super) fn header(app: &LightcraftApp, ui: &mut egui::Ui, cnt: &str, jump_width: f32) -> (Rect, Rect) {
    let wide = ui.ctx().content_rect().width() >= 1240.0;
    let (hr, _) = ui.allocate_exact_size(vec2(ui.available_width(), if wide { 104.0 } else { 86.0 }), Sense::hover());
    let p = ShellPalette::current(ui.ctx());
    let inset = gallery_inset(ui.ctx(), false);
    ui.painter().rect_filled(hr, 0.0, p.background);
    let x = hr.left() + inset;
    let jump = Rect::from_min_size(pos2(hr.right() - inset - jump_width, hr.top() + 26.0), vec2(jump_width, 28.0));
    let right = if jump_width > 0.0 { jump.left() - 12.0 } else { hr.right() - inset };
    let room = (right - x).max(0.0);
    let full = crate::i18n::source_title(&app.session);
    let font = editorial_font(if wide { 40.0 } else { 32.0 });
    let title = widgets::elide_head(&full, room, |s| ui.painter().layout_no_wrap(s.to_owned(), font.clone(), p.text).size().x);
    let title_rect = ui.painter().with_clip_rect(hr.intersect(ui.clip_rect())).text(
        pos2(x, hr.top() + if wide { 8.0 } else { 5.0 }),
        Align2::LEFT_TOP,
        &title,
        font,
        p.text,
    );
    let heading = ui.interact(title_rect, ui.scope_id().with("collection-heading"), Sense::hover());
    heading.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &full));
    ui.ctx().accesskit_node_builder(heading.id, |node| {
        node.set_role(egui::accesskit::Role::Heading);
        node.set_level(1);
        node.clear_value();
        node.set_label(full.clone());
    });
    if title != full {
        craft::ui::contract::tooltip::attach(&heading, &full.into());
    }
    widgets::register_response("grid:title", title_rect, &heading);
    let count_box = Rect::from_min_max(pos2(x, hr.bottom() - 33.0), pos2(hr.right() - inset, hr.bottom() - 9.0));
    let label =
        egui::Label::new(egui::RichText::new(cnt).font(Tokens::role(ui, TypeRole::Label)).color(p.muted)).truncate().show_tooltip_when_elided(false);
    let count = ui
        .scope_builder(egui::UiBuilder::new().max_rect(count_box).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| ui.add(label))
        .inner;
    widgets::register(ui, "grid:count", count.rect);
    craft::ui::contract::tooltip::attach(&count, &cnt.to_owned().into());
    (hr, jump)
}

pub(super) fn caption_rect(photo: Rect) -> Rect {
    Rect::from_min_max(pos2(photo.left(), photo.bottom() + 2.0), pos2(photo.right(), photo.bottom() + CAPTION_H))
}
pub(super) fn paint_caption(app: &LightcraftApp, painter: &egui::Painter, photo: &Photo, r: Rect) {
    let palette = ShellPalette::current(painter.ctx());
    let rect = caption_rect(r);
    let p = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
    let name = if photo.meta.title.trim().is_empty() {
        photo.file_name.rsplit_once('.').map_or(photo.file_name.as_str(), |(stem, _)| stem)
    } else {
        photo.meta.title.as_str()
    };
    let font = Tokens::role_ctx(p.ctx(), TypeRole::Caption);
    let status = if app.ui.settings.grid_badges == GridBadges::Never {
        ""
    } else if super::exposure_mixed(&app.session.catalog, photo) {
        crate::i18n::tr("Mixed")
    } else {
        match app.session.catalog.exposure_flag(photo.id) {
            Flag::Pick => crate::i18n::tr("Pick"),
            Flag::Reject => crate::i18n::tr("Reject"),
            _ => "",
        }
    };
    let status_w = if status.is_empty() { 0.0 } else { p.layout_no_wrap(status.to_owned(), font.clone(), palette.muted).size().x + 8.0 };
    // At tiny zoom don't crowd out the filename: the existing image overlay
    // continues to represent the exact mixed/decision marks.
    let status_w = if status_w < rect.width() / 2.0 { status_w } else { 0.0 };
    let name = widgets::elide_head(name, (rect.width() - status_w).max(0.0), |s| p.layout_no_wrap(s.to_owned(), font.clone(), palette.text).size().x);
    p.text(rect.left_center(), Align2::LEFT_CENTER, name, font.clone(), palette.text);
    if status_w > 0.0 {
        p.text(rect.right_center(), Align2::RIGHT_CENTER, status, font, palette.muted);
    }
}

fn resumable(app: &LightcraftApp) -> Option<(u64, String, usize, usize)> {
    if app.ui.view != ViewMode::PhotoGrid
        || app.session.view_updating()
        || !contact_sheet::unobstructed(app)
        || crate::panels::cull::source_mismatch(app)
    {
        return None;
    }
    let run = app.session.cull_run.as_ref()?;
    let source: serde_json::Value = serde_json::from_str(run.source_key()).ok()?;
    // A named or selection run is not a source-lens resume.
    source.get("source")?;
    if !run.run().observed_only() {
        return None;
    }
    let staged = PhotoId(run.staged()?);
    app.session.catalog.photo(staged)?;
    let counts = run.run().counts();
    let to_go = counts.to_go();
    if to_go == 0 || counts.photos == 0 {
        return None;
    }
    Some((run.serial, run.name.clone(), counts.photos, to_go))
}

pub(super) fn resume(app: &mut LightcraftApp, ui: &mut egui::Ui) -> bool {
    if ui.available_width() < 640.0 || ui.available_height() < 350.0 {
        return false;
    }
    let Some((serial, name, total, to_go)) = resumable(app) else {
        return false;
    };
    let inset = gallery_inset(ui.ctx(), false);
    let (space, _) = ui.allocate_exact_size(vec2(ui.available_width(), 82.0), Sense::hover());
    let r = space.shrink2(vec2(inset, 4.0));
    let palette = ShellPalette::current(ui.ctx());
    let p = ui.painter().clone();
    p.rect_filled(r, 5.0, palette.selected);
    let progress = (total.saturating_sub(to_go)) as f32 / total as f32;
    let button = Rect::from_min_size(pos2(r.right() - 126.0, r.center().y - 18.0), vec2(110.0, 36.0));
    let x = r.left() + 16.0;
    let title = format!("{}: {name}", crate::i18n::tr("Resume Review"));
    let font = editorial_font(19.0);
    let name = widgets::elide_head(&title, button.left() - x - 24.0, |s| p.layout_no_wrap(s.to_owned(), font.clone(), palette.text).size().x);
    p.text(pos2(x, r.top() + 9.0), Align2::LEFT_TOP, name, font, palette.text);
    let detail =
        crate::i18n::tr_format!("{done} of {total} decided · {to_go} to go", done = total.saturating_sub(to_go), total = total, to_go = to_go);
    p.text(pos2(x, r.top() + 36.0), Align2::LEFT_TOP, detail, Tokens::role(ui, TypeRole::Caption), palette.muted);
    let track = Rect::from_min_size(pos2(x, r.bottom() - 11.0), vec2((button.left() - x - 22.0).clamp(10.0, 250.0), 3.0));
    p.rect_filled(track, 1.5, palette.divider);
    p.rect_filled(Rect::from_min_size(track.min, vec2(track.width() * progress, track.height())), 1.5, palette.accent);
    if !host::live(ui) {
        return false;
    }
    let response = host::target(
        ui,
        ("library-resume", app.session.library_generation(), app.ui.workstation_revision, serial),
        button,
        host::Target::new(crate::i18n::tr("Resume")),
    );
    let p = ui.painter().clone();
    p.rect_filled(button, 4.0, if response.hovered() { palette.active } else { palette.accent });
    if response.has_focus() {
        p.rect_stroke(button, 4.0, Stroke::new(2.0, palette.focus), StrokeKind::Outside);
    }
    p.text(button.center(), Align2::CENTER_CENTER, crate::i18n::tr("Resume"), Tokens::role(ui, TypeRole::Label), palette.on_accent);
    widgets::register_response("grid:resume", button, &response);
    response.clicked()
        && !ui.ctx().will_discard()
        && resumable(app).is_some_and(|(s, _, _, _)| s == serial)
        && crate::shell_nav::activate_task(app, "lens.cull").is_ok()
}

#[derive(Default)]
pub(super) struct Ribbon {
    index: Option<Index>,
}
#[derive(Clone, Copy)]
struct Bucket {
    count: usize,
    anchor: Anchor,
}
struct Index {
    generation: u64,
    scope: Scope,
    ids: Arc<[PhotoId]>,
    date: SortKey,
    scanned: usize,
    months: BTreeMap<String, Bucket>,
    years: BTreeMap<String, Bucket>,
}
impl Index {
    fn new(s: &Session, generation: u64, ids: Arc<[PhotoId]>, date: SortKey) -> Self {
        Self { generation, scope: Scope::new(s), ids, date, scanned: 0, months: BTreeMap::new(), years: BTreeMap::new() }
    }
    fn advance(&mut self, s: &Session) {
        let end = self.scanned.saturating_add(512).min(self.ids.len());
        for rank in self.scanned..end {
            let id = self.ids[rank];
            let month = s.catalog.date_group(id, self.date, GroupBy::Month);
            let Some(year) = month.get(..4) else {
                continue;
            };
            let anchor = Anchor { id, rank, y: f64::from(HEADER_H + 4.0) };
            for (map, key) in [(&mut self.years, year), (&mut self.months, month.as_str())] {
                map.entry(key.to_owned()).and_modify(|b| b.count += 1).or_insert(Bucket { count: 1, anchor });
            }
        }
        self.scanned = end;
    }
}

pub(super) fn ribbon(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 62.0), Sense::hover());
    let palette = ShellPalette::current(ui.ctx());
    ui.painter().rect_filled(r, 0.0, palette.background);
    ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0, palette.divider));
    let inset = gallery_inset(ui.ctx(), false);
    let area = r.shrink2(vec2(inset, 5.0));
    let Some(date) = date_jump::date_key(&app.session) else {
        app.caches.grid.editorial_ribbon.index = None;
        return;
    };
    if app.session.view_updating() || !contact_sheet::unobstructed(app) {
        return;
    }
    let (generation, ids) = app.session.visible_layout_shared();
    if ids.is_empty() {
        return;
    }
    let idx = &mut app.caches.grid.editorial_ribbon.index;
    if idx.as_ref().is_none_or(|i| i.generation != generation || !Arc::ptr_eq(&i.ids, &ids) || i.date != date || !i.scope.matches(&app.session)) {
        *idx = Some(Index::new(&app.session, generation, ids, date));
    }
    let Some(i) = idx.as_mut() else { return };
    if host::live(ui) && !ui.ctx().will_discard() {
        i.advance(&app.session);
    }
    let p = ui.painter().clone();
    if i.scanned < i.ids.len() {
        p.text(area.left_center(), Align2::LEFT_CENTER, crate::i18n::tr("Preparing dates…"), Tokens::role(ui, TypeRole::Caption), palette.muted);
        ui.ctx().request_repaint();
        return;
    }
    if i.months.is_empty() {
        return;
    }
    // The exact date popup is still available for periods too dense to
    // label at the current width. Never imply a synthetic month or count.
    let slots = (area.width() / 48.0).floor().max(1.0) as usize;
    let map = if i.months.len() <= slots { &i.months } else { &i.years };
    let stride = map.len().div_ceil(slots);
    let buckets: Vec<_> = map.iter().step_by(stride).collect();
    let width = area.width() / buckets.len() as f32;
    let max = map.values().map(|b| b.count).max().unwrap_or(1);
    let mut destination = None;
    for (n, (key, b)) in buckets.into_iter().enumerate() {
        let tick = Rect::from_min_size(pos2(area.left() + n as f32 * width, area.top()), vec2(width, area.height()));
        let h = ((b.count as f32 / max as f32).sqrt() * 28.0).max(2.0);
        let bar = Rect::from_min_size(pos2(tick.left() + 4.0, tick.top() + 30.0 - h), vec2((width - 8.0).max(1.0), h));
        let caption = key.as_str();
        p.rect_filled(bar, 1.0, palette.accent);
        p.text(pos2(tick.center().x, tick.bottom() - 2.0), Align2::CENTER_BOTTOM, caption, Tokens::role(ui, TypeRole::Caption), palette.muted);
        if host::live(ui) {
            let date = crate::i18n::date_group_label(key, false);
            let response = host::target(
                ui,
                ("library-ribbon", app.session.library_generation(), app.ui.workstation_revision, generation, key.as_str(), b.anchor.id),
                tick,
                host::Target::new(format!("{date}, {} visible cards", b.count)),
            );
            widgets::register_response(format!("grid:ribbon:{key}"), tick, &response);
            if response.hovered() || response.has_focus() {
                ui.painter().rect_stroke(tick, 2.0, Stroke::new(1.0, palette.focus), StrokeKind::Inside);
            }
            if response.clicked() && !ui.ctx().will_discard() {
                destination = Some(b.anchor);
            }
        }
    }
    if let Some(anchor) = destination {
        contact_sheet::queue_destination(app, generation, anchor);
    }
}
