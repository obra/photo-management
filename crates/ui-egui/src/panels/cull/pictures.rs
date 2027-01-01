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
    stage_serial: Option<u64>,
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
        self.get_for(ctx, id, pic, None)
    }

    fn get_for(&mut self, ctx: &egui::Context, id: PhotoId, pic: &CullPicture, stage_serial: Option<u64>) -> Option<Painted> {
        let image = &pic.image;
        let key = Key {
            id,
            stamp: pic.stamp,
            width: image.width,
            height: image.height,
            stage_serial,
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
            .filter(|(key, _)| key.id == id && key.stamp == stamp && key.quality > 0 && key.stage_serial.is_none())
            .max_by_key(|(key, _)| (key.quality, key.width.max(key.height)))?;
        self.used.insert(key);
        Some(Painted { key, tex: tex.clone() })
    }
}
pub(super) struct Painted {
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
// A speculative Stage texture lookup only polls an already-owned display
// request. Generic picture/Compare/rail lookups never call this method.
fn current_stage(app: &mut LightcraftApp, ctx: &egui::Context, id: PhotoId, target: usize, zoom: bool) -> Option<Painted> {
    let ordinary = current(app, ctx, id, target);
    if zoom || ordinary.as_ref().is_some_and(Painted::decision_ready) {
        return ordinary;
    }
    if let Some(owner) = super::stage_display_owner(app)
        && super::target(app).is_some_and(|t| t.photo == id.0)
        && let Some(stage) = app.session.stage_display_picture(&owner)
        && let Some(painted) = app.cull_view.textures.get_for(ctx, id, &stage.picture, Some(stage.serial))
    {
        return Some(painted);
    }
    ordinary
}

fn edge(app: &LightcraftApp, id: PhotoId, zoom: bool) -> usize {
    if zoom { app.session.catalog.photo(id).map_or(2048, |p| p.width.max(p.height).min(8192) as usize).max(2048) } else { 2048 }
}
pub(super) fn warm_stage_texture(app: &mut LightcraftApp, ctx: &egui::Context, id: PhotoId) -> Option<Painted> {
    let zoom = app.cull_view.zoom;
    let want = edge(app, id, zoom);
    if app.cull_view.mode == Mode::Stage { current_stage(app, ctx, id, want, zoom) } else { current(app, ctx, id, want) }
}
impl Painted {
    pub(super) fn fitted(&self, area: Rect) -> Rect {
        fit(area, self.key.width.max(1) as f32 / self.key.height.max(1) as f32)
    }
    pub(super) fn decision_ready(&self) -> bool {
        self.key.quality > 0
    }

    pub(super) fn ready_for(&self, id: PhotoId) -> bool {
        self.key.id == id && self.decision_ready()
    }
}

fn fit(area: Rect, aspect: f32) -> Rect {
    let w = area.width().min(area.height() * aspect).max(1.0);
    Rect::from_center_size(area.center(), vec2(w, w / aspect.max(0.001)))
}

/// Paint a photo from its current derived key. We never acknowledge a thumbnail
/// or request an original synchronously from a draw pass.
fn draw(app: &mut LightcraftApp, ui: &Ui, id: PhotoId, area: Rect, target_px: usize, zoom: bool) -> Option<Painted> {
    let picture = current(app, ui.ctx(), id, target_px);
    draw_picture(app, ui, DrawPlan { id, area, target_px, zoom, square: false }, picture)
}

struct DrawPlan {
    id: PhotoId,
    area: Rect,
    target_px: usize,
    zoom: bool,
    square: bool,
}

fn draw_picture(app: &mut LightcraftApp, ui: &Ui, plan: DrawPlan, picture: Option<Painted>) -> Option<Painted> {
    let DrawPlan { id, area, target_px, zoom, square } = plan;
    let t = Tokens::get(ui.ctx());
    let Some(pic) = picture else {
        ui.painter().rect_filled(area, if square { 0.0 } else { 6.0 }, t.skeleton);
        return None;
    };
    let fitted = pic.fitted(area);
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
    egui::Image::from_texture(&pic.tex).uv(uv).tint(tint).corner_radius(if square { 0.0 } else { 4.0 }).paint_at(ui, r);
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
    let p = crate::theme::ShellPalette::current(ui.ctx());
    if selected {
        ui.painter().rect_filled(area, 6.0, p.selected);
    }
    let image = Rect::from_min_size(area.left_top() + vec2(4.0, 4.0), vec2(area.width() - 8.0, 71.0));
    let id = PhotoId(frame.id);
    let pic = current(app, ui.ctx(), id, 256);
    let _ = draw_picture(app, ui, DrawPlan { id, area: image, target_px: 256, zoom: false, square: true }, pic);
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
        p.muted,
    );
    let (decision, color) = match frame.mark {
        Mark::Pick => (tr("Picked"), p.active),
        Mark::Reject => (tr("Rejected"), t.reject),
        Mark::None if frame.skipped => (tr("Skipped"), p.muted),
        Mark::None if selected => (tr("Selected"), p.active),
        Mark::None => (tr("Open"), p.muted),
    };
    // The spoken name/hover on the real card retains full decision and
    // rating even when long localized captions need a smaller text size.
    let caption = if frame.stars > 0 { format!("{decision} {}★", frame.stars) } else { decision.to_owned() };
    let max = image.width() - if frame.mark == Mark::Pick { 38.0 } else { 23.0 };
    let mut size = 10.0;
    let mut galley = ui.painter().layout_no_wrap(caption.clone(), egui::FontId::proportional(size), color);
    if galley.size().x > max {
        size = 9.0;
        galley = ui.painter().layout_no_wrap(caption, egui::FontId::proportional(size), color);
    }
    let galley_width = galley.size().x;
    let caption_rect = Rect::from_min_max(pos2(image.left() + 23.0, image.bottom() + 4.0), pos2(image.right(), baseline));
    ui.painter().with_clip_rect(caption_rect).galley(pos2(image.right() - galley.size().x, baseline - galley.size().y), galley, color);
    if frame.mark == Mark::Pick {
        let at = pos2(image.right() - galley_width - 10.0, baseline - 6.0);
        crate::icons::paint(ui.painter(), Rect::from_center_size(at, vec2(10.0, 10.0)), crate::icons::Icon::Check, p.active);
    }
    if selected {
        ui.painter().rect_stroke(area, 6.0, egui::Stroke::new(2.0, p.active), egui::StrokeKind::Inside);
    }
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
    if let Some(serial) = pic.key.stage_serial {
        let Some(owner) = super::stage_display_owner(app) else { return false };
        if !super::target(app).is_some_and(|t| t.photo == id.0) {
            return false;
        }
        app.cull_view.presentation.stage_display_receipt = Some((owner, serial));
        return true;
    }
    // Ordinary paint must use ordinary receipt, not a Stage-only acknowledgment.
    if app.session.cull_seen_stamp(id).is_none() {
        app.cull_view.presentation.shown.push((id, pic.key.stamp));
    }
    true
}

fn tile(app: &mut LightcraftApp, ui: &mut Ui, id: u64, area: Rect, zoom: bool) -> bool {
    let px = edge(app, PhotoId(id), zoom);
    let pic = draw(app, ui, PhotoId(id), area, px, zoom);
    finish_tile(app, ui, id, area, zoom, pic)
}
fn finish_tile(app: &mut LightcraftApp, ui: &Ui, id: u64, area: Rect, zoom: bool, pic: Option<Painted>) -> bool {
    let ready = pic.as_ref().is_some_and(|p| p.key.quality > 0);
    if !ready {
        label(ui, area.center(), tr("Rendering picture…"));
    } else if zoom && pic.as_ref().is_some_and(|p| p.key.quality < 2) {
        label(ui, area.left_bottom() - vec2(-85.0, 14.0), tr("Loading full detail…"));
    }
    // A clipped or discarded pass is not a board observation.
    ready
        && ui.clip_rect().contains_rect(area)
        && !ui.ctx().will_discard()
        && pic.as_ref().is_some_and(|p| (p.key.stage_serial.is_none() || area.is_positive()) && shown(app, PhotoId(id), p))
}
/// Exact rendered A/B pixels, not a placeholder or fabricated "100%".
/// Both panes are prepared before calculating the common normalized window,
/// so a retained decision pack and a newly finished detail pack never give
/// the two views different positions.
pub(super) fn comparison_prepare(app: &mut LightcraftApp, ui: &Ui, id: u64, zoom: bool) -> Option<Painted> {
    let target = edge(app, PhotoId(id), zoom);
    current(app, ui.ctx(), PhotoId(id), target)
}

fn region_at(center: Pos2, span: egui::Vec2) -> Rect {
    let center = pos2(center.x.clamp(span.x / 2.0, 1.0 - span.x / 2.0), center.y.clamp(span.y / 2.0, 1.0 - span.y / 2.0));
    Rect::from_center_size(center, span)
}

/// Shared UV coordinates mean the same fractional image position, not an
/// assertion of geometric registration or equal source resolution. Use the
/// larger required extent so neither decision picture is magnified beyond
/// its available preview pixels in Inspect Detail mode.
pub(super) fn comparison_window(ui: &Ui, pics: [Option<&Painted>; 2], area: Rect, zoom: bool, center: Pos2) -> Rect {
    let full = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
    if !zoom {
        return full;
    }
    let span = pics.into_iter().flatten().filter(|p| p.decision_ready()).fold(egui::Vec2::ZERO, |span, p| {
        let native = vec2(p.key.width.max(1) as f32, p.key.height.max(1) as f32) / ui.ctx().pixels_per_point();
        span.max(vec2((area.width() / native.x).min(1.0), (area.height() / native.y).min(1.0)))
    });
    if span.x <= 0.0 || span.y <= 0.0 { full } else { region_at(center, span) }
}

/// Same fractional region in each rendered photograph. Crop footage remains
/// at the original texture aspect, letterboxed for unlike source ratios.
pub(super) fn comparison_region(pics: [Option<&Painted>; 2], center: Pos2) -> Rect {
    let aspect = pics.into_iter().flatten().find(|p| p.decision_ready()).map_or(1.0, |p| p.key.width.max(1) as f32 / p.key.height.max(1) as f32);
    // A square crop on the first real image, and the same exact fractional
    // window (not a stretched square) in the other if its aspect differs.
    region_at(center, vec2(0.24_f32.min(0.24 / aspect), 0.24_f32.min(0.24 * aspect)))
}

pub(super) struct ComparisonPaint {
    pub(super) stamp: Option<Hash128>,
    pub(super) fitted: Rect,
    pub(super) uv: Rect,
}

fn comparison_fit(ui: &Ui, pic: &Painted, area: Rect, uv: Rect, limit_native: bool) -> Rect {
    let source = vec2(pic.key.width.max(1) as f32 * uv.width(), pic.key.height.max(1) as f32 * uv.height());
    let fitted = fit(area, source.x / source.y);
    let scale = if limit_native {
        let native = source / ui.ctx().pixels_per_point();
        (native.x / fitted.width()).min(native.y / fitted.height()).min(1.0)
    } else {
        1.0
    };
    Rect::from_center_size(area.center(), fitted.size() * scale)
}

pub(super) fn comparison_image(
    app: &mut LightcraftApp,
    ui: &mut Ui,
    id: u64,
    area: Rect,
    zoom: bool,
    uv: Rect,
    pic: Option<&Painted>,
) -> Option<ComparisonPaint> {
    let Some(pic) = pic else {
        ui.painter().rect_filled(area, 6.0, Tokens::get(ui.ctx()).skeleton);
        label(ui, area.center(), tr("Rendering picture…"));
        return None;
    };
    let fitted = comparison_fit(ui, pic, area, uv, zoom);
    let tint = if pic.decision_ready() { Color32::WHITE } else { Color32::from_gray(128) };
    ui.painter().image(pic.tex.id(), fitted, uv, tint);
    if !pic.decision_ready() {
        label(ui, area.center(), tr("Rendering picture…"));
    } else if zoom
        && pic.key.quality < 2
        && app.session.catalog.photo(PhotoId(id)).is_some_and(|p| p.width.max(p.height) as usize > pic.key.width.max(pic.key.height))
    {
        label(ui, area.left_bottom() - vec2(-85.0, 14.0), tr("Loading full detail…"));
    }
    let ready = pic.decision_ready() && ui.clip_rect().contains_rect(area) && !ui.ctx().will_discard() && shown(app, PhotoId(id), pic);
    if !ui.ctx().will_discard() && ui.clip_rect().contains_rect(fitted) {
        crate::widgets::register_geometry(ui.ctx(), format!("cull:ab-image:{id}"), fitted);
    }
    Some(ComparisonPaint { stamp: ready.then_some(pic.key.stamp), fitted, uv })
}

/// Reuse the exact decision-quality texture already painted in the pane;
/// never request a separate crop decode, mark a photo seen, or rank it.
pub(super) fn comparison_excerpt(ui: &Ui, id: u64, area: Rect, uv: Rect, pic: Option<&Painted>) {
    let Some(pic) = pic.filter(|p| p.decision_ready()) else { return };
    let fitted = comparison_fit(ui, pic, area, uv, false);
    ui.painter().image(pic.tex.id(), fitted, uv, Color32::WHITE);
    if !ui.ctx().will_discard() && ui.clip_rect().contains_rect(fitted) {
        crate::widgets::register_geometry(ui.ctx(), format!("cull:ab-region:{id}"), fitted);
    }
}
pub(super) fn board_image(app: &mut LightcraftApp, ui: &mut Ui, id: u64, area: Rect) -> bool {
    tile(app, ui, id, area, false)
}
pub(super) fn stage(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot) {
    // The stage is intentionally only photograph; decision controls are
    // in the dock below, outside this clipped photo region.
    let area = stage_area(ui.available_rect_before_wrap(), ui.ctx().content_rect().width());
    stage_in(app, ui, s, area);
}

pub(super) fn stage_area(outer: Rect, root_width: f32) -> Rect {
    let side = if outer.width() < 600.0 { 10.0 } else { 16.0 };
    let vertical = if root_width < 1200.0 { 8.0 } else { side };
    outer.shrink2(vec2(side, vertical))
}

/// The exact compact inner area and warm texture already determined the
/// fit. Keep ordinary Stage interaction and completion, with no second lookup.
pub(super) fn compact_grouped_stage(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot, area: Rect, picture: Painted) {
    stage_body(app, ui, s, StagePaint { area, hit: area, picture: Some(Some(picture)), wide: false, side: false });
}

pub(super) fn stage_in(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot, area: Rect) {
    stage_body(app, ui, s, StagePaint { area, hit: area, picture: None, wide: false, side: false });
}

struct StagePaint {
    area: Rect,
    hit: Rect,
    // Outer Some represents the pinned current-frame photo, including a
    // deliberate None when the decoder had no preview. Never fetch a second
    // differently shaped preview after side-control placement.
    picture: Option<Option<Painted>>,
    wide: bool,
    side: bool,
}

pub(super) fn wide_stage(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot, area: Rect, picture: Option<Painted>, side: bool) {
    let hit = if side { picture.as_ref().map_or(area, |p| p.fitted(area)) } else { area };
    stage_body(app, ui, s, StagePaint { area, hit, picture: Some(picture), wide: true, side });
}

fn stage_body(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot, paint: StagePaint) {
    let StagePaint { area, hit, picture, wide, side } = paint;
    let t = Tokens::get(ui.ctx());
    if s.target.photo == 0 {
        ui.centered_and_justified(|ui| ui.label(tr("No shown photo. Change what is shown.")));
        return;
    }
    let mode = app.cull_view.mode;
    let zoom = app.cull_view.zoom;
    let active_ready;
    if matches!(mode, Mode::Grid | Mode::Compare | Mode::AB) {
        // The canvas is the current contact area, not the previous Stage.
        app.canvas_rect = Some(area);
        active_ready = multi(app, ui, s, area, mode, zoom);
    } else {
        // The full matte is the actual canvas. When side controls exist,
        // only the true photograph owns stage drag/double-click/wheel input.
        // No side control can accidentally zoom or arm a review decision.
        let response = if side {
            ui.allocate_rect(area, egui::Sense::hover());
            ui.interact(hit, ui.scope_id().with("review-fitted-interaction"), egui::Sense::click_and_drag())
        } else {
            ui.allocate_rect(area, egui::Sense::click_and_drag())
        };
        super::release_pointer_focus(&response);
        app.canvas_rect = Some(area);
        crate::widgets::register(ui, "cull:stage", area);
        if response.double_clicked() {
            app.cull_view.armed = None;
            super::set_stage_zoom(app, !zoom);
        }
        if response.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll.abs() > 0.5 {
                app.cull_view.armed = None;
                super::set_stage_zoom(app, scroll > 0.0);
                if let Some(p) = response.hover_pos() {
                    app.cull_view.center =
                        pos2(((p.x - hit.left()) / hit.width()).clamp(0.0, 1.0), ((p.y - hit.top()) / hit.height()).clamp(0.0, 1.0));
                }
            }
        }
        if response.dragged() && zoom {
            let delta = ui.input(|i| i.pointer.delta());
            app.cull_view.armed = None;
            app.cull_view.center -= vec2(delta.x / area.width(), delta.y / area.height());
            app.cull_view.center = pos2(app.cull_view.center.x.clamp(0.0, 1.0), app.cull_view.center.y.clamp(0.0, 1.0));
        }
        active_ready = if let Some(picture) = picture {
            let id = PhotoId(s.target.photo);
            let plan = DrawPlan { id, area, target_px: edge(app, id, zoom), zoom, square: wide };
            let pic = draw_picture(app, ui, plan, picture);
            finish_tile(app, ui, s.target.photo, area, zoom, pic)
        } else {
            let id = PhotoId(s.target.photo);
            let target_px = edge(app, id, zoom);
            let pic = current_stage(app, ui.ctx(), id, target_px, zoom);
            let pic = draw_picture(app, ui, DrawPlan { id, area, target_px, zoom, square: false }, pic);
            finish_tile(app, ui, s.target.photo, area, zoom, pic)
        };
        // Only the accepted, fully visible Stage body may ask the engine to
        // load missing decision pixels. A clip/discard/zoom confers no intent.
        if mode == Mode::Stage
            && !zoom
            && !app.cull_view.zoom
            && area.is_positive()
            && ui.clip_rect().contains_rect(area)
            && !ui.ctx().will_discard()
            && (!active_ready || app.cull_view.presentation.stage_display_receipt.is_some())
        {
            app.cull_view.presentation.stage_display_request = super::stage_display_owner(app);
        }
        if app.cull_view.details
            && let Some(p) = app.session.catalog.photo(PhotoId(s.target.photo))
        {
            let text = format!("{} · {} × {} · {}", s.frame_name, p.width, p.height, p.format);
            ui.painter().text(hit.left_top() + vec2(8.0, 8.0), egui::Align2::LEFT_TOP, text, egui::FontId::monospace(12.0), t.photo_text);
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
        if a == b { vec![a] } else { vec![a, b] }
    } else {
        let start = s.frames.iter().position(|f| f.id == s.target.photo).unwrap_or_default().saturating_sub(3);
        s.frames.iter().skip(start).take(8).map(|f| f.id).collect()
    };
    let cols = if ids.len() <= 2 {
        ids.len().max(1)
    } else if ids.len() <= 4 {
        2
    } else if ids.len() <= 6 {
        // Five or six still need exactly two rows at three columns.
        // Four columns only shrink every fitted landscape and create gaps.
        3
    } else {
        4
    };
    let count = ids.len();
    let rows = count.max(1).div_ceil(cols);
    let size = vec2(area.width() / cols as f32, area.height() / rows as f32);
    let mut ready = false;
    for (i, id) in ids.into_iter().enumerate() {
        let row_start = i / cols * cols;
        // Only center the short five-frame row; retain other established
        // grid layouts and all frozen frame ordering.
        let missing = if count == 5 { cols - (count - row_start).min(cols) } else { 0 };
        let x = (i % cols) as f32 * size.x + missing as f32 * size.x * 0.5;
        let origin = area.left_top() + vec2(x, (i / cols) as f32 * size.y);
        let rect = Rect::from_min_size(origin, size).shrink(5.0);
        let resp = ui.allocate_rect(rect, egui::Sense::click());
        super::release_pointer_focus(&resp);
        let tile_zoom = zoom && mode != Mode::Grid;
        let px = edge(app, PhotoId(id), tile_zoom);
        let pic = draw(app, ui, PhotoId(id), rect, px, tile_zoom);
        if !tile_zoom
            && let Some(pic) = pic.as_ref().filter(|p| p.decision_ready())
            && !ui.ctx().will_discard()
            && ui.clip_rect().contains_rect(pic.fitted(rect))
        {
            crate::widgets::register_geometry(ui.ctx(), format!("cull:multi-image:{id}"), pic.fitted(rect));
        }
        let observed = finish_tile(app, ui, id, rect, tile_zoom, pic);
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
    if super::ab::original_choice_blocked(app, left) {
        super::original_choice_refusal(app);
        return;
    }
    let Some((id, plan)) = super::ab::keep_choice(app, left) else {
        app.cull_view.set_unowned_message(Some(tr("Wait for the exact comparison picture and group scope").into()));
        return;
    };
    let p = contextual(
        app,
        if left {
            json!({"left":id,"requireDecisionQuality":true,"expectedPlan":plan})
        } else {
            json!({"right":id,"requireDecisionQuality":true,"expectedPlan":plan})
        },
    );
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
