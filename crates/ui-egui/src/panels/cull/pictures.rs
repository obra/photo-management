//! A bounded texture working set over survey's non-blocking preview API.
use egui::{Color32, Pos2, Rect, TextureHandle, Ui, pos2, vec2};
use lightcraft_catalog::PhotoId;
use lightcraft_cull::run::Mark;
use lightcraft_engine::survey::{CullPicture, Quality};
use lightcraft_preview::Hash128;
use std::collections::{HashMap, HashSet};

use super::{Mode, Snapshot, action, button, command, contextual, target};
use crate::{LightcraftApp, i18n::tr, theme::Tokens};
use serde_json::json;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Key {
    id: PhotoId,
    stamp: Hash128,
    width: usize,
    height: usize,
}
#[derive(Default)]
pub(super) struct Cache {
    textures: HashMap<Key, TextureHandle>,
    used: HashSet<Key>,
}
impl Cache {
    pub(super) fn begin(&mut self) {
        self.used.clear();
    }
    pub(super) fn clear(&mut self) {
        self.textures.clear();
        self.used.clear();
    }
    pub(super) fn finish(&mut self) {
        self.textures.retain(|key, _| self.used.contains(key));
    }
    fn get(&mut self, ctx: &egui::Context, id: PhotoId, pic: &CullPicture) -> TextureHandle {
        let image = &pic.image;
        let key = Key { id, stamp: pic.stamp, width: image.width, height: image.height };
        self.used.insert(key);
        self.textures
            .entry(key)
            .or_insert_with(|| {
                let pixels = egui::ColorImage::from_rgba_unmultiplied([image.width, image.height], &image.as_bytes());
                ctx.load_texture(format!("cull-picture-{}", id.0), pixels, egui::TextureOptions::LINEAR)
            })
            .clone()
    }
}
fn fit(area: Rect, aspect: f32) -> Rect {
    let w = area.width().min(area.height() * aspect).max(1.0);
    Rect::from_center_size(area.center(), vec2(w, w / aspect.max(0.001)))
}

/// Paint a photo from its current derived key. We never acknowledge a thumbnail
/// or request an original synchronously from a draw pass.
fn draw(app: &mut LightcraftApp, ui: &Ui, id: PhotoId, area: Rect, target_px: usize, zoom: bool) -> Option<CullPicture> {
    let t = Tokens::get(ui.ctx());
    ui.painter().rect_filled(area, 3.0, t.skeleton);
    let pic = app.session.cull_picture(id, target_px)?;
    let tex = app.cull_view.textures.get(ui.ctx(), id, &pic);
    let ratio = pic.image.width.max(1) as f32 / pic.image.height.max(1) as f32;
    let fitted = fit(area, ratio);
    let (r, uv) = if zoom {
        let ppp = ui.ctx().pixels_per_point();
        let native = vec2(pic.image.width as f32, pic.image.height as f32) / ppp;
        let visible = vec2((area.width() / native.x).min(1.0), (area.height() / native.y).min(1.0));
        let c = app.cull_view.center;
        let x = c.x.clamp(visible.x / 2.0, 1.0 - visible.x / 2.0);
        let y = c.y.clamp(visible.y / 2.0, 1.0 - visible.y / 2.0);
        (Rect::from_center_size(area.center(), native.min(area.size())), Rect::from_center_size(pos2(x, y), visible))
    } else {
        (fitted, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)))
    };
    let tint = if target_px > 256 && pic.quality == Quality::StandIn { Color32::from_gray(128) } else { Color32::WHITE };
    ui.painter().image(tex.id(), r, uv, tint);
    Some(pic)
}
pub(super) fn thumbnail(app: &mut LightcraftApp, ui: &Ui, id: PhotoId, area: Rect, selected: bool, mark: Mark) {
    let _ = draw(app, ui, id, area.shrink(2.0), 256, false);
    let t = Tokens::get(ui.ctx());
    let color = match mark {
        Mark::Pick => t.pick,
        Mark::Reject => t.reject,
        Mark::None => t.divider,
    };
    ui.painter().rect_filled(Rect::from_min_max(pos2(area.left(), area.bottom() - 3.0), area.right_bottom()), 0.0, color);
    if selected {
        ui.painter().rect_stroke(area, 3.0, egui::Stroke::new(2.0, t.accent), egui::StrokeKind::Inside);
    }
}
fn label(ui: &Ui, at: Pos2, text: &str) {
    ui.painter().text(at, egui::Align2::CENTER_CENTER, text, egui::FontId::proportional(14.0), Tokens::get(ui.ctx()).text);
}
/// A visual decision-sized image, drawn on screen as the actual photo, is
/// acknowledged against its exact stamp. A load that finishes on another
/// frame/library cannot satisfy an armed Return.
pub(super) fn presented(app: &mut LightcraftApp, id: PhotoId, pic: &CullPicture) -> bool {
    if pic.quality == Quality::StandIn {
        return false;
    }
    if app.session.cull_seen_decision(id) {
        return true;
    }
    let p = contextual(app, json!({"photo":id.0,"stamp":pic.stamp.to_string()}));
    app.run("cull.presented", p).is_ok()
}
fn tile(app: &mut LightcraftApp, ui: &mut Ui, id: u64, area: Rect, zoom: bool) -> bool {
    let px = if zoom { app.session.catalog.photo(PhotoId(id)).map_or(2048, |p| p.width.max(p.height).min(8192) as usize).max(2048) } else { 2048 };
    let pic = draw(app, ui, PhotoId(id), area, px, zoom);
    let ready = pic.as_ref().is_some_and(|p| p.quality != Quality::StandIn);
    if !ready {
        label(ui, area.center(), tr("Rendering picture…"));
    }
    // A clipped or discarded pass is not a board observation.
    ready && ui.clip_rect().contains_rect(area) && !ui.ctx().will_discard() && pic.as_ref().is_some_and(|p| presented(app, PhotoId(id), p))
}
pub(super) fn board_image(app: &mut LightcraftApp, ui: &mut Ui, id: u64, area: Rect) -> bool {
    tile(app, ui, id, area, false)
}
pub(super) fn stage(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot) {
    let t = Tokens::get(ui.ctx());
    if s.target.photo == 0 {
        ui.centered_and_justified(|ui| ui.label(tr("No shown photo. Change what is shown.")));
        return;
    }
    ui.horizontal(|ui| {
        if button(ui, "Pick", "Pick this photo (P)") {
            action(app, "cull.pick", json!({}));
        }
        if button(ui, "Reject", "Reject this photo (X)") {
            action(app, "cull.reject", json!({}));
        }
        if button(ui, "Clear", "Clear flag (U)") {
            action(app, "cull.clear", json!({}));
        }
        if button(ui, "Keep", "Keep this, reject undecided siblings (Return)") {
            super::commit_return(app);
        }
        if button(ui, "Skip", "Skip without deciding (Space)") {
            action(app, "cull.skip", json!({}));
        }
        if button(ui, if app.cull_view.zoom { "Fit" } else { "100%" }, "Toggle zoom (Z)") {
            app.cull_view.armed = None;
            app.cull_view.zoom = !app.cull_view.zoom;
        }
        if button(ui, "Compare", "Compare the stack (C)") {
            super::mode(app, Mode::Compare);
        }
    });
    let area = ui.available_rect_before_wrap().shrink(8.0);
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
            let delta = response.drag_delta();
            app.cull_view.armed = None;
            app.cull_view.center -= vec2(delta.x / area.width(), delta.y / area.height());
            app.cull_view.center = pos2(app.cull_view.center.x.clamp(0.0, 1.0), app.cull_view.center.y.clamp(0.0, 1.0));
        }
        active_ready = tile(app, ui, s.target.photo, area, zoom);
        if app.cull_view.details {
            if let Some(p) = app.session.catalog.photo(PhotoId(s.target.photo)) {
                let text = format!("{} · {} × {} · {}", s.frame_name, p.width, p.height, p.format);
                ui.painter().text(area.left_top() + vec2(8.0, 8.0), egui::Align2::LEFT_TOP, text, egui::FontId::monospace(12.0), t.photo_text);
            }
        }
        if app.cull_view.armed == Some(s.target) {
            label(ui, area.center() - vec2(0.0, 32.0), tr("Keep armed · waiting for the picture"));
        }
    }
    if let Some(now) = target(app) {
        // The staged target may have moved during this same pass. Do not let
        // a previously observed photo masquerade as the current painted one.
        app.cull_view.displayed = (now == s.target).then_some(now);
        app.cull_view.displayed_ready = active_ready && now == s.target;
        // The stage may have moved from a pointer action earlier in this pass.
        if app.cull_view.take_armed(now, active_ready && now == s.target) {
            command(app, "cull.commit", now.params());
            ui.ctx().request_repaint();
        }
    } else {
        app.cull_view.armed = None;
    }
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
            ui.painter().rect_stroke(rect, 3.0, egui::Stroke::new(2.0, Tokens::get(ui.ctx()).accent), egui::StrokeKind::Inside);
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
    if let Some(pic) = app.session.cull_picture(id, 2048) {
        let tex = app.cull_view.textures.get(ui.ctx(), id, &pic);
        ui.painter().image(tex.id(), rect, uv, Color32::WHITE);
    }
}
