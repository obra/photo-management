//! A bounded texture working set over survey's non-blocking preview API.
use egui::{Color32, Pos2, Rect, TextureHandle, Ui, pos2, vec2};
use lightcraft_catalog::PhotoId;
use lightcraft_cull::run::Mark;
use lightcraft_engine::survey::{CullPicture, Quality};
use lightcraft_preview::Hash128;
use std::collections::{HashMap, HashSet};

use super::{Frame, Mode, Snapshot, action, command, contextual};
use crate::{LightcraftApp, i18n::tr, theme::Tokens};
use serde_json::json;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Key {
    id: PhotoId,
    stamp: Hash128,
    width: usize,
    height: usize,
    quality: u8,
}
#[derive(Default)]
pub(super) struct Cache {
    textures: HashMap<Key, TextureHandle>,
    used: HashSet<Key>,
    large_uploads: usize,
    small_uploads: usize,
    pub(super) waiting: bool,
}
impl Cache {
    pub(super) fn begin(&mut self) {
        self.used.clear();
        self.large_uploads = 0;
        self.small_uploads = 0;
        self.waiting = false;
    }
    pub(super) fn clear(&mut self) {
        self.textures.clear();
        self.used.clear();
    }
    pub(super) fn finish(&mut self) {
        self.textures.retain(|key, _| self.used.contains(key));
    }
    fn get(&mut self, ctx: &egui::Context, id: PhotoId, pic: &CullPicture) -> Option<Painted> {
        let image = &pic.image;
        let key = Key {
            id,
            stamp: pic.stamp,
            width: image.width,
            height: image.height,
            quality: match pic.quality {
                Quality::StandIn => 0,
                Quality::Decision => 1,
                Quality::Full => 2,
            },
        };
        if let Some(tex) = self.textures.get(&key) {
            self.used.insert(key);
            return Some(Painted { key, tex: tex.clone() });
        }
        // Bound uploads in a frame: a page of newly decoded photos cannot
        // stop the event loop while all of their full textures are created.
        let large = image.width.max(image.height) > 512;
        if (large && self.large_uploads >= 1) || (!large && self.small_uploads >= 8) {
            self.waiting = true;
            ctx.request_repaint();
            return None;
        }
        if large {
            self.large_uploads += 1;
        } else {
            self.small_uploads += 1;
        }
        let tex = ctx.load_texture(format!("cull-picture-{}", id.0), crate::render::color_image(image), egui::TextureOptions::LINEAR);
        self.textures.insert(key, tex.clone());
        self.used.insert(key);
        Some(Painted { key, tex })
    }

    fn observed(&mut self, id: PhotoId, stamp: Hash128) -> Option<Painted> {
        let (&key, tex) = self
            .textures
            .iter()
            .filter(|(key, _)| key.id == id && key.stamp == stamp && key.quality > 0)
            .max_by_key(|(key, _)| (key.quality, key.width.max(key.height)))?;
        self.used.insert(key);
        Some(Painted { key, tex: tex.clone() })
    }
}
struct Painted {
    key: Key,
    tex: TextureHandle,
}

fn current(app: &mut LightcraftApp, ctx: &egui::Context, id: PhotoId, target: usize) -> Option<Painted> {
    let picture = app.session.cull_picture(id, target);
    if target > 256
        && picture.as_ref().is_none_or(|p| p.quality == Quality::StandIn)
        && let Some(stamp) = app.session.cull_seen_stamp(id)
        && let Some(painted) = app.cull_view.textures.observed(id, stamp)
    {
        return Some(painted);
    }
    if let Some(pic) = picture.as_ref()
        && let Some(painted) = app.cull_view.textures.get(ctx, id, pic)
    {
        return Some(painted);
    }
    // These exact pixels were already observed and remain current; the
    // worker's LRU may evict them while a page is being examined.
    let stamp = app.session.cull_seen_stamp(id)?;
    app.cull_view.textures.observed(id, stamp)
}
fn edge(app: &LightcraftApp, id: PhotoId, zoom: bool) -> usize {
    if zoom { app.session.catalog.photo(id).map_or(2048, |p| p.width.max(p.height).min(8192) as usize).max(2048) } else { 2048 }
}
pub(super) fn warm_stage_texture(app: &mut LightcraftApp, ctx: &egui::Context, id: PhotoId) {
    let want = edge(app, id, app.cull_view.zoom);
    let _ = current(app, ctx, id, want);
}

fn fit(area: Rect, aspect: f32) -> Rect {
    let w = area.width().min(area.height() * aspect).max(1.0);
    Rect::from_center_size(area.center(), vec2(w, w / aspect.max(0.001)))
}

/// Paint a photo from its current derived key. We never acknowledge a thumbnail
/// or request an original synchronously from a draw pass.
fn draw(app: &mut LightcraftApp, ui: &Ui, id: PhotoId, area: Rect, target_px: usize, zoom: bool) -> Option<Painted> {
    let t = Tokens::get(ui.ctx());
    // Letterboxing is the neutral photo canvas rather than a grey placeholder.
    let Some(pic) = current(app, ui.ctx(), id, target_px) else {
        ui.painter().rect_filled(area, 6.0, t.skeleton);
        return None;
    };
    let ratio = pic.key.width.max(1) as f32 / pic.key.height.max(1) as f32;
    let fitted = fit(area, ratio);
    let (r, uv) = if zoom {
        let ppp = ui.ctx().pixels_per_point();
        let native = vec2(pic.key.width as f32, pic.key.height as f32) / ppp;
        let visible = vec2((area.width() / native.x).min(1.0), (area.height() / native.y).min(1.0));
        let c = app.cull_view.center;
        let x = c.x.clamp(visible.x / 2.0, 1.0 - visible.x / 2.0);
        let y = c.y.clamp(visible.y / 2.0, 1.0 - visible.y / 2.0);
        (Rect::from_center_size(area.center(), native.min(area.size())), Rect::from_center_size(pos2(x, y), visible))
    } else {
        (fitted, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)))
    };
    let tint = if target_px > 256 && pic.key.quality == 0 { Color32::from_gray(128) } else { Color32::WHITE };
    egui::Image::from_texture(&pic.tex).uv(uv).tint(tint).corner_radius(4.0).paint_at(ui, r);
    if app.cull_view.mode == Mode::Stage && target_px > 256 && super::target(app).is_some_and(|target| target.photo == id.0) {
        app.image_rect = Some(r);
        app.loupe_shown = Some((id, "Cull"));
    }
    Some(pic)
}
/// Overlay badges sit on the photo plate so both bright and dark images
/// remain legible, without using the actual image as a contrast guess.
fn badge(ui: &Ui, point: Pos2, align: egui::Align2, text: &str, color: Color32) {
    let t = Tokens::get(ui.ctx());
    let galley = ui.painter().layout_no_wrap(text.to_owned(), egui::FontId::proportional(12.0), color);
    let rect = align.anchor_size(point, galley.size() + vec2(8.0, 4.0));
    ui.painter().rect_filled(rect, 4.0, t.photo_plate);
    ui.painter().galley(rect.min + vec2(4.0, 2.0), galley, color);
}
pub(super) fn rail_tile(app: &mut LightcraftApp, ui: &Ui, area: Rect, frame: &Frame, selected: bool, standing: Option<f32>) {
    let t = Tokens::get(ui.ctx());
    ui.painter().rect_filled(area, 6.0, t.canvas);
    let inner = area.shrink(3.0);
    let _ = draw(app, ui, PhotoId(frame.id), inner, 256, false);
    badge(ui, area.left_top() + vec2(6.0, 6.0), egui::Align2::LEFT_TOP, &(frame.index + 1).to_string(), t.photo_text);
    if frame.best {
        badge(ui, area.right_top() + vec2(-6.0, 6.0), egui::Align2::RIGHT_TOP, tr("Best"), t.photo_caution);
    }
    let (decision, color) = match frame.mark {
        Mark::Pick => ("P", t.photo_include),
        Mark::Reject => ("X", t.photo_reject),
        Mark::None if frame.skipped => ("–", t.photo_text_dim),
        Mark::None => ("", t.photo_text_dim),
    };
    let caption = if frame.stars > 0 { format!("{decision}  {}★", frame.stars) } else { decision.to_owned() };
    if !caption.is_empty() {
        badge(ui, area.right_bottom() - vec2(6.0, 9.0), egui::Align2::RIGHT_BOTTOM, &caption, color);
    }
    // Standing is only a measured, comparable score; flags are not scores.
    if let Some(score) = standing {
        let score = score.clamp(0.0, 1.0);
        let tint = if score >= 0.5 {
            t.photo_caution.lerp_to_gamma(t.photo_include, (score - 0.5) * 2.0)
        } else {
            t.photo_reject.lerp_to_gamma(t.photo_caution, score * 2.0)
        };
        ui.painter().rect_filled(Rect::from_min_max(inner.left_bottom() - vec2(0.0, 4.0), inner.right_bottom()), 2.0, tint);
    }
    ui.painter().rect_stroke(
        area,
        6.0,
        egui::Stroke::new(if selected { 2.5 } else { 1.0 }, if selected { super::selection_color(ui.ctx()) } else { t.divider }),
        egui::StrokeKind::Inside,
    );
}
/// The wide contact sheet keeps photons clear: the same genuine thumbnail is
/// fitted, with its exact ordinal and decision/rating on an external caption.
pub(super) fn worktable_tile(app: &mut LightcraftApp, ui: &Ui, area: Rect, frame: &Frame, selected: bool, standing: Option<f32>) {
    let t = Tokens::get(ui.ctx());
    ui.painter().rect_filled(area, 6.0, if selected { t.cell_selected } else { t.canvas });
    let image = Rect::from_min_size(area.left_top() + vec2(4.0, 4.0), vec2(area.width() - 8.0, 71.0));
    let _ = draw(app, ui, PhotoId(frame.id), image, 256, false);
    if let Some(score) = standing {
        // Measurements remain distinct from stored decisions. The band is
        // outside the picture; no unmeasured score is invented.
        let score = score.clamp(0.0, 1.0);
        let tint = if score >= 0.5 {
            t.photo_caution.lerp_to_gamma(t.photo_include, (score - 0.5) * 2.0)
        } else {
            t.photo_reject.lerp_to_gamma(t.photo_caution, score * 2.0)
        };
        let y = image.bottom() + 2.0;
        ui.painter().rect_filled(Rect::from_min_size(pos2(image.left(), y), vec2(image.width(), 2.0)), 1.0, tint);
    }
    let baseline = area.bottom() - 2.0;
    ui.painter().text(
        pos2(image.left(), baseline),
        egui::Align2::LEFT_BOTTOM,
        format!("{:02}", frame.index + 1),
        egui::FontId::proportional(11.0),
        t.text_label,
    );
    let (decision, color) = match frame.mark {
        Mark::Pick => (tr("Picked"), t.text),
        Mark::Reject => (tr("Rejected"), t.text),
        Mark::None if frame.skipped => (tr("Skipped"), t.text_label),
        Mark::None => (tr("Open"), t.text_label),
    };
    // The spoken name/hover on the real card retains full decision and
    // rating even when long localized captions need a smaller text size.
    let caption = if frame.stars > 0 { format!("{decision} {}★", frame.stars) } else { decision.to_owned() };
    let max = image.width() - 23.0;
    let mut size = 10.0;
    let mut galley = ui.painter().layout_no_wrap(caption.clone(), egui::FontId::proportional(size), color);
    if galley.size().x > max {
        size = 9.0;
        galley = ui.painter().layout_no_wrap(caption, egui::FontId::proportional(size), color);
    }
    let caption_rect = Rect::from_min_max(pos2(image.left() + 23.0, image.bottom() + 4.0), pos2(image.right(), baseline));
    ui.painter().with_clip_rect(caption_rect).galley(pos2(image.right() - galley.size().x, baseline - galley.size().y), galley, color);
    ui.painter().rect_stroke(
        area,
        6.0,
        egui::Stroke::new(if selected { 2.0 } else { 1.0 }, if selected { super::selection_color(ui.ctx()) } else { t.divider }),
        egui::StrokeKind::Inside,
    );
}
pub(super) fn stop_tile(app: &mut LightcraftApp, ui: &Ui, area: Rect, id: Option<PhotoId>, index: usize, n: usize, selected: bool) {
    let t = Tokens::get(ui.ctx());
    ui.painter().rect_filled(area, 9.0, if selected { t.cell_selected } else { t.cell });
    let thumb = Rect::from_min_size(area.left_top() + vec2(4.0, 4.0), vec2(42.0, 36.0));
    if let Some(id) = id {
        let _ = draw(app, ui, id, thumb, 256, false);
    } else {
        ui.painter().rect_filled(thumb, 4.0, t.skeleton);
    }
    let x = thumb.right() + 7.0;
    ui.painter().text(
        pos2(x, area.top() + 7.0),
        egui::Align2::LEFT_TOP,
        format!("#{index}"),
        egui::FontId::proportional(if index > 9999 { 10.0 } else { 12.0 }),
        t.text,
    );
    ui.painter().text(
        pos2(x, area.bottom() - 7.0),
        egui::Align2::LEFT_BOTTOM,
        format!("{n} {}", tr("fr")),
        egui::FontId::proportional(11.0),
        t.text_label,
    );
    ui.painter().rect_stroke(
        area,
        9.0,
        egui::Stroke::new(if selected { 2.0 } else { 1.0 }, if selected { super::selection_color(ui.ctx()) } else { t.divider }),
        egui::StrokeKind::Inside,
    );
}
fn label(ui: &Ui, at: Pos2, text: &str) {
    ui.painter().text(at, egui::Align2::CENTER_CENTER, text, egui::FontId::proportional(14.0), Tokens::get(ui.ctx()).text);
}
/// A visual decision-sized image, drawn on screen as the actual photo, is
/// acknowledged against its exact stamp. A load that finishes on another
/// frame/library cannot satisfy an armed Return.
fn shown(app: &mut LightcraftApp, id: PhotoId, pic: &Painted) -> bool {
    if pic.key.quality == 0 {
        return false;
    }
    if !app.session.cull_seen_decision(id) {
        app.cull_view.presentation.shown.push((id, pic.key.stamp));
    }
    true
}

fn tile(app: &mut LightcraftApp, ui: &mut Ui, id: u64, area: Rect, zoom: bool) -> bool {
    let px = edge(app, PhotoId(id), zoom);
    let pic = draw(app, ui, PhotoId(id), area, px, zoom);
    let ready = pic.as_ref().is_some_and(|p| p.key.quality > 0);
    if !ready {
        label(ui, area.center(), tr("Rendering picture…"));
    } else if zoom && pic.as_ref().is_some_and(|p| p.key.quality < 2) {
        label(ui, area.left_bottom() - vec2(-85.0, 14.0), tr("Loading full detail…"));
    }
    // A clipped or discarded pass is not a board observation.
    ready && ui.clip_rect().contains_rect(area) && !ui.ctx().will_discard() && pic.as_ref().is_some_and(|p| shown(app, PhotoId(id), p))
}
pub(super) fn board_image(app: &mut LightcraftApp, ui: &mut Ui, id: u64, area: Rect) -> bool {
    tile(app, ui, id, area, false)
}
pub(super) fn stage(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot) {
    // The stage is intentionally only photograph; decision controls are
    // in the dock below, outside this clipped photo region.
    let side = if ui.available_width() < 600.0 { 10.0 } else { 16.0 };
    let vertical = if ui.ctx().content_rect().width() < 1200.0 { 8.0 } else { side };
    let area = ui.available_rect_before_wrap().shrink2(vec2(side, vertical));
    stage_in(app, ui, s, area);
}

pub(super) fn stage_in(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot, area: Rect) {
    let t = Tokens::get(ui.ctx());
    if s.target.photo == 0 {
        ui.centered_and_justified(|ui| ui.label(tr("No shown photo. Change what is shown.")));
        return;
    }
    let mode = app.cull_view.mode;
    let zoom = app.cull_view.zoom;
    let active_ready;
    if matches!(mode, Mode::Grid | Mode::Compare | Mode::AB) {
        active_ready = multi(app, ui, s, area, mode, zoom);
    } else {
        let response = ui.allocate_rect(area, egui::Sense::click_and_drag());
        super::release_pointer_focus(&response);
        app.canvas_rect = Some(area);
        crate::widgets::register(ui, "cull:stage", area);
        if response.double_clicked() {
            app.cull_view.armed = None;
            app.cull_view.zoom = !zoom;
        }
        if response.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll.abs() > 0.5 {
                app.cull_view.armed = None;
                app.cull_view.zoom = scroll > 0.0;
                if let Some(p) = response.hover_pos() {
                    app.cull_view.center =
                        pos2(((p.x - area.left()) / area.width()).clamp(0.0, 1.0), ((p.y - area.top()) / area.height()).clamp(0.0, 1.0));
                }
            }
        }
        if response.dragged() && zoom {
            let delta = ui.input(|i| i.pointer.delta());
            app.cull_view.armed = None;
            app.cull_view.center -= vec2(delta.x / area.width(), delta.y / area.height());
            app.cull_view.center = pos2(app.cull_view.center.x.clamp(0.0, 1.0), app.cull_view.center.y.clamp(0.0, 1.0));
        }
        active_ready = tile(app, ui, s.target.photo, area, zoom);
        if app.cull_view.details
            && let Some(p) = app.session.catalog.photo(PhotoId(s.target.photo))
        {
            let text = format!("{} · {} × {} · {}", s.frame_name, p.width, p.height, p.format);
            ui.painter().text(area.left_top() + vec2(8.0, 8.0), egui::Align2::LEFT_TOP, text, egui::FontId::monospace(12.0), t.photo_text);
        }
    }
    // Do not acknowledge or commit from a paint attempt. The host's actual
    // nondiscarded presentation completion consumes this exact target.
    app.cull_view.presentation.stage = Some((s.target, active_ready));
}
fn multi(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot, area: Rect, mode: Mode, zoom: bool) -> bool {
    let ids: Vec<_> = if mode == Mode::AB {
        let a = app.cull_view.champion.unwrap_or(s.target.photo);
        let a = if s.frames.iter().any(|f| f.id == a) { a } else { s.target.photo };
        app.cull_view.champion = Some(a);
        let b = if s.target.photo != a { s.target.photo } else { s.frames.iter().find(|f| f.id != a).map_or(a, |f| f.id) };
        vec![a, b]
    } else {
        let start = s.frames.iter().position(|f| f.id == s.target.photo).unwrap_or_default().saturating_sub(3);
        s.frames.iter().skip(start).take(8).map(|f| f.id).collect()
    };
    let cols = if ids.len() <= 2 {
        ids.len().max(1)
    } else if ids.len() <= 4 {
        2
    } else {
        4
    };
    let rows = ids.len().max(1).div_ceil(cols);
    let size = vec2(area.width() / cols as f32, area.height() / rows as f32);
    let mut ready = false;
    for (i, id) in ids.into_iter().enumerate() {
        let origin = area.left_top() + vec2((i % cols) as f32 * size.x, (i / cols) as f32 * size.y);
        let rect = Rect::from_min_size(origin, size).shrink(5.0);
        let resp = ui.allocate_rect(rect, egui::Sense::click());
        super::release_pointer_focus(&resp);
        let observed = tile(app, ui, id, rect, zoom && mode != Mode::Grid);
        if id == s.target.photo {
            ready = observed;
            ui.painter().rect_stroke(rect, 3.0, egui::Stroke::new(2.0, super::selection_color(ui.ctx())), egui::StrokeKind::Inside);
        }
        crate::widgets::announce_cell(&resp, format!("{} {}", tr("Photo"), id), id == s.target.photo);
        if resp.clicked() {
            action(app, "cull.go", json!({"photo":id}));
        }
    }
    ready
}
pub(super) fn ab_keep(app: &mut LightcraftApp, left: bool) {
    let Some(s) = super::snapshot(app) else { return };
    let a = app.cull_view.champion.filter(|id| s.frames.iter().any(|f| f.id == *id)).unwrap_or(s.target.photo);
    let b = if s.target.photo != a { s.target.photo } else { s.frames.iter().find(|f| f.id != a).map_or(a, |f| f.id) };
    let id = if left { a } else { b };
    if app.cull_view.displayed != Some(s.target) || !app.cull_view.displayed_ready || !app.session.cull_seen_decision(PhotoId(id)) {
        app.cull_view.message = Some(tr("Wait for the comparison picture").into());
        return;
    }
    let p = contextual(app, if left { json!({"left":id,"requireDecisionQuality":true}) } else { json!({"right":id,"requireDecisionQuality":true}) });
    if command(app, "cull.keep", p).is_some() {
        app.cull_view.champion = Some(id);
    }
}
/// Reuse the stage texture with a face's normalized crop UVs.
pub(super) fn face(app: &mut LightcraftApp, ui: &Ui, id: PhotoId, rect: Rect, uv: Rect) {
    if let Some(pic) = current(app, ui.ctx(), id, 2048) {
        ui.painter().image(pic.tex.id(), rect, uv, Color32::WHITE);
    }
}
