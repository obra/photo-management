//! Library editorial furniture. The card and ribbon are projections of the
//! current exact session; neither owns photos, decisions or a second filter.
use super::{CAPTION_H, HEADER_H, date_jump, gallery_inset, host};
use crate::{
    LightcraftApp,
    contact_sheet::{self, Anchor, Scope},
    icons::{self, Icon},
    state::{GridBadges, ViewMode},
    theme::{ShellPalette, Tokens, editorial_font},
    widgets,
};
use craft::theme::TypeRole;
use egui::{Align2, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use lightcraft_catalog::{Flag, GroupBy, Photo, PhotoId, SortKey};
use lightcraft_engine::Session;
use std::{collections::BTreeMap, sync::Arc};

pub(super) fn header(app: &mut LightcraftApp, ui: &mut egui::Ui, cnt: &str, jump_width: f32) -> (Rect, Rect) {
    let wide = ui.ctx().content_rect().width() >= crate::panels::topbar::LIBRARY_REFERENCE_MIN_WIDTH;
    let quiet = crate::panels::topbar::library_reference(app, ui.ctx());
    // Compact quiet chrome now admits the 680–699pt band as well.
    // Trade added window height for header breathing room continuously,
    // without shrinking the gallery or any direct target. Preserve the
    // wide and fallback header geometries exactly.
    let room_fraction = if wide {
        1.0
    } else if quiet {
        use crate::panels::topbar::{LIBRARY_COMPACT_MIN_HEIGHT, LIBRARY_REFERENCE_MIN_HEIGHT};
        ((ui.ctx().content_rect().height() - LIBRARY_COMPACT_MIN_HEIGHT) / (LIBRARY_REFERENCE_MIN_HEIGHT - LIBRARY_COMPACT_MIN_HEIGHT))
            .clamp(0.0, 1.0)
    } else {
        0.0
    };
    let (hr, _) = ui.allocate_exact_size(vec2(ui.available_width(), 94.0 + 20.0 * room_fraction), Sense::hover());
    let p = ShellPalette::current(ui.ctx());
    let inset = gallery_inset(ui.ctx(), false);
    ui.painter().rect_filled(hr, 0.0, p.background);
    let x = hr.left() + inset;
    let full_controls = wide && hr.width() >= crate::panels::topbar::LIBRARY_BODY_CONTROLS_MIN_WIDTH;
    let controls = full_controls || quiet;
    let edge = hr.right() - inset;
    let y = hr.top() + 48.0 + 15.0 * room_fraction;
    // The compact set uses the same semantic buttons and their real input
    // owners. Filter fits as an icon; the two scope/review labels stay.
    let (scope_w, filter_w, review_w) = if full_controls { (136.0, 104.0, 204.0) } else { (136.0, 36.0, 160.0) };
    let review = Rect::from_min_size(pos2(edge - review_w, y), vec2(review_w, 36.0));
    let filters = Rect::from_min_size(pos2(review.left() - 10.0 - filter_w, y), vec2(filter_w, 36.0));
    let scope = Rect::from_min_size(pos2(filters.left() - 10.0 - scope_w, y), vec2(scope_w, 36.0));
    // Keep exact date navigation reachable, but let it sit above the action row
    // at wide sizes instead of competing for the collection title.
    let jump = Rect::from_min_size(pos2(edge - jump_width, hr.top() + 18.0), vec2(jump_width, 28.0));
    let right = if jump_width > 0.0 { jump.left() - 12.0 } else { edge };
    let right = if controls { right.min(scope.left() - 12.0) } else { right };
    let room = (right - x).max(0.0);
    let full = crate::i18n::source_title(&app.session);
    let collection = if matches!(app.session.source, lightcraft_engine::LibrarySource::Album(_)) { "COLLECTION" } else { "LIBRARY" };
    let eyebrow_y = hr.top() + 8.0 + 10.0 * room_fraction;
    ui.painter().text(pos2(x, eyebrow_y), Align2::LEFT_TOP, crate::i18n::tr(collection), Tokens::get(ui.ctx()).semibold(10.0), p.muted);
    let font = editorial_font(if wide { 49.0 } else { 39.0 });
    let title = widgets::elide_head(&full, room, |s| ui.painter().layout_no_wrap(s.to_owned(), font.clone(), p.text).size().x);
    let title_rect = ui.painter().with_clip_rect(hr.intersect(ui.clip_rect())).text(
        pos2(x, hr.top() + 20.0 + 12.0 * room_fraction),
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
    let account = if host::live(ui) && !ui.ctx().will_discard() { crate::shell_nav::account_for_header(app, ui.ctx()) } else { None };
    let source_count = account.as_ref().and_then(|a| {
        let photos = a.get("photos")?.as_u64()?;
        let physical = a.get("originalFiles")?.as_u64()?;
        let hidden = a.get("hiddenByFilters")?.as_u64()?;
        Some(if hidden == 0 {
            format!("{photos} photographs · {physical} original files")
        } else {
            format!("{} shown · {photos} photographs · {physical} original files in source", photos.saturating_sub(hidden))
        })
    });
    let source_count = source_count.unwrap_or_else(|| {
        if app.session.source == lightcraft_engine::LibrarySource::Missing {
            crate::i18n::tr("Missing originals").to_owned()
        } else {
            crate::i18n::tr("Counting this source…").to_owned()
        }
    });
    let count_right = if controls { scope.left() - 12.0 } else { edge };
    // Keep the taller editorial title's entire logical line separate from
    // the subtitle, without increasing the header or moving the contact sheet.
    let count_box = Rect::from_min_max(pos2(x, hr.bottom() - 26.0), pos2(count_right, hr.bottom() - 2.0));
    let label = egui::Label::new(egui::RichText::new(source_count.as_str()).font(Tokens::role(ui, TypeRole::Label)).color(p.muted))
        .truncate()
        .show_tooltip_when_elided(false);
    let count = ui
        .scope_builder(egui::UiBuilder::new().max_rect(count_box).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| ui.add(label))
        .inner;
    widgets::register(ui, "grid:count", count.rect);
    let mut count_tip = format!("{source_count}\n{cnt}");
    if let Some(details) = account.as_ref().and_then(|value| crate::shell_nav::account_detail_for_header(app, value)) {
        count_tip.push('\n');
        count_tip.push_str(&details);
        // The count is static text. Preserve its full accessible name and
        // expose the actual source details without adding visible prose.
        ui.ctx().accesskit_node_builder(count.id, |node| {
            node.set_label(source_count.clone());
            node.set_description(details);
        });
    }
    craft::ui::contract::tooltip::attach(&count, &count_tip.into());
    if controls && host::live(ui) && !ui.ctx().will_discard() && contact_sheet::unobstructed(app) {
        let filtered = app.session.filter != Default::default() || app.session.narrow().is_some();
        let scope_label = if filtered { "Filtered photos" } else { "All photographs" };
        let mut scope_ui = ui.new_child(egui::UiBuilder::new().id_salt("library-scope").max_rect(scope));
        // Keep the real native button response and its existing popup; the
        // matching editorial face is paint only, never a second hit target.
        let translated = crate::i18n::tr(scope_label);
        let scope_response = scope_ui.put(scope, egui::Button::new("").frame(false)).on_hover_text(translated);
        scope_response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, scope_response.enabled(), translated));
        widgets::screen_reader_name(ui.ctx(), scope_response.id, translated);
        paint_header_action(&scope_ui, scope, &scope_response, translated, Icon::ChevronDown, false);
        widgets::register_response("grid:scope", scope, &scope_response);
        let mut command = None;
        egui::Popup::menu(&scope_response).show(|ui| {
            let clear = ui.button(crate::i18n::tr("Clear filters"));
            widgets::register_response("grid:scope-clear", clear.rect, &clear);
            if clear.clicked() {
                command = Some("library.clearFilter");
            }
            let toggle = ui.button(crate::i18n::tr(if app.session.filters_off() { "Restore filters" } else { "Suspend filters" }));
            widgets::register_response("grid:scope-toggle", toggle.rect, &toggle);
            if toggle.clicked() {
                command = Some("library.toggleFilters");
            }
        });
        if let Some(command) = command
            && !crate::shell_nav::navigation_blocked(app, command)
        {
            let _ = app.run(command, serde_json::json!({}));
        }
        let filter_response = header_button(app, ui, filters, "grid:filters", "Filters", Icon::Sliders);
        if filter_response.clicked() && !crate::shell_nav::navigation_blocked(app, "view.filterBar") {
            let _ = app.run("view.filterBar", serde_json::json!({}));
        }
        let review_response = header_button(app, ui, review, "grid:review-collection", "Review collection", Icon::Check);
        if review_response.clicked() && !app.session.view_updating() {
            let _ = crate::shell_nav::activate_task(app, "lens.cull");
        }
    }
    (hr, jump)
}

fn header_button(app: &LightcraftApp, ui: &mut egui::Ui, rect: Rect, id: &str, label: &str, icon: Icon) -> host::HostOutput {
    let translated = crate::i18n::tr(label);
    let compact_filter = id == "grid:filters" && rect.width() <= 36.0;
    let filtering = compact_filter && (app.ui.filter_bar || app.session.filter != Default::default() || app.session.narrow().is_some());
    let response = host::target(
        ui,
        ("library-header", app.session.library_generation(), app.ui.workstation_revision, id),
        rect,
        host::Target::new(translated).tooltip(translated).selected(compact_filter && app.ui.filter_bar),
    );
    paint_header_action(ui, rect, &response.response, translated, icon, filtering);
    widgets::register_response(id, rect, &response);
    response
}

/// One painted face for all three real Library actions. The accessible name,
/// input owner and command remain the caller's existing response.
fn paint_header_action(ui: &egui::Ui, rect: Rect, response: &egui::Response, translated: &str, icon: Icon, active: bool) {
    let palette = ShellPalette::current(ui.ctx());
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let fill = if response.is_pointer_button_down_on() {
        palette.pressed
    } else if response.hovered() {
        palette.hover
    } else if active {
        palette.selected
    } else {
        palette.field
    };
    painter.rect_filled(rect, 5.0, fill);
    painter.rect_stroke(rect, 5.0, Stroke::new(1.0, if response.has_focus() { palette.focus } else { palette.divider }), StrokeKind::Inside);
    if rect.width() <= 36.0 {
        icons::paint(&painter, Rect::from_center_size(rect.center(), vec2(16.0, 16.0)), icon, if active { palette.active } else { palette.text });
        return;
    }
    let font = Tokens::role(ui, TypeRole::Label);
    let width = |s: &str| painter.layout_no_wrap(s.to_owned(), font.clone(), palette.text).size().x;
    // Give long translations the full text area before falling back to
    // elision. The full translated name is still exposed by the real control.
    let with_icon = width(translated) <= rect.width() - 34.0;
    if with_icon {
        let rtl = craft::ui::runtime::env::Env::of(ui).direction.is_rtl();
        let at = |offset| if rtl { rect.right() - offset } else { rect.left() + offset };
        let glyph = Rect::from_center_size(pos2(at(20.0), rect.center().y), vec2(16.0, 16.0));
        if icon == Icon::Check {
            painter.rect_stroke(glyph.shrink(2.0), 2.0, Stroke::new(1.0, palette.text), StrokeKind::Inside);
            icons::paint(&painter, glyph.shrink(2.5), icon, palette.text);
        } else {
            icons::paint(&painter, glyph, icon, palette.text);
        }
        let align = if rtl { Align2::RIGHT_CENTER } else { Align2::LEFT_CENTER };
        painter.text(pos2(at(32.0), rect.center().y), align, translated, font, palette.text);
    } else {
        let name = widgets::elide_head(translated, rect.width() - 12.0, width);
        painter.text(rect.center(), Align2::CENTER_CENTER, name, font, palette.text);
    }
}

fn normal_paper(ctx: &egui::Context) -> bool {
    crate::theme::current(ctx) == Some(crate::theme::ThemeKind::Paper)
        && !craft::ui::style::StyleCx::with_root(ctx, |cx| cx.contrast() == craft::theme::Contrast::High)
}

pub(super) fn date_heading(key: &str) -> String {
    if crate::i18n::language() == crate::i18n::Locale::En
        && key.len() == 10
        && lightcraft_catalog::dates::weekday(key).is_some()
        && let Some(day) = key.get(8..10).and_then(|s| s.parse::<u32>().ok())
        && let Some(month) = key.get(..7)
        && let Some((name, year)) = crate::i18n::date_group_label(month, false).rsplit_once(' ')
    {
        return format!("{name} {day}, {year}");
    }
    crate::i18n::date_group_label(key, false)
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
            Flag::Pick => crate::i18n::tr("Picked"),
            Flag::Reject => crate::i18n::tr("Rejected"),
            _ => "",
        }
    };
    let status_font = if app.session.catalog.exposure_flag(photo.id) == Flag::Pick { Tokens::get(p.ctx()).semibold(11.0) } else { font.clone() };
    let status_w = if status.is_empty() { 0.0 } else { p.layout_no_wrap(status.to_owned(), status_font.clone(), palette.muted).size().x + 8.0 };
    // At tiny zoom don't crowd out the filename: the existing image overlay
    // continues to represent the exact mixed/decision marks.
    let status_w = if status_w < rect.width() / 2.0 { status_w } else { 0.0 };
    let selected = app.selection_state(photo.id) == lightcraft_engine::SelectionState::Active;
    let chosen_font = if selected { Tokens::get(p.ctx()).semibold(11.0) } else { font.clone() };
    let name =
        widgets::elide_head(name, (rect.width() - status_w).max(0.0), |s| p.layout_no_wrap(s.to_owned(), chosen_font.clone(), palette.text).size().x);
    p.text(rect.left_center(), Align2::LEFT_CENTER, name, chosen_font, if selected { palette.accent } else { palette.text });
    if status_w > 0.0 {
        let color = if app.session.catalog.exposure_flag(photo.id) == Flag::Pick { palette.accent } else { palette.muted };
        p.text(rect.right_center(), Align2::RIGHT_CENTER, status, status_font, color);
    }
}

fn resumable(app: &LightcraftApp) -> Option<(u64, PhotoId, String, usize, usize)> {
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
    let name = crate::i18n::source_title(&app.session);
    Some((run.serial, staged, name, counts.photos, to_go))
}

pub(super) fn resume(app: &mut LightcraftApp, ui: &mut egui::Ui) -> bool {
    if ui.available_width() < 640.0 || ui.available_height() < 350.0 {
        return false;
    }
    let Some((serial, staged, name, total, to_go)) = resumable(app) else {
        return false;
    };
    let inset = gallery_inset(ui.ctx(), false);
    let (space, _) = ui.allocate_exact_size(vec2(ui.available_width(), 82.0), Sense::hover());
    let r = space.shrink2(vec2(inset, 4.0));
    let palette = ShellPalette::current(ui.ctx());
    let p = ui.painter().clone();
    let wide = r.width() >= 1000.0;
    let paper = wide && normal_paper(ui.ctx());
    let surface = if paper { egui::Color32::from_rgb(233, 236, 227) } else { palette.selected };
    p.rect_filled(r, 5.0, surface);
    if host::live(ui) && !ui.ctx().will_discard() {
        widgets::register_geometry(ui.ctx(), "grid:resume-card", r);
    }
    let progress = (total.saturating_sub(to_go)) as f32 / total as f32;
    let button = Rect::from_min_size(pos2(r.right() - 174.0, r.center().y - 18.0), vec2(158.0, 36.0));
    let preview = Rect::from_min_size(pos2(r.left() + 10.0, r.center().y - 30.0), vec2(90.0, 60.0));
    if host::live(ui) && !ui.ctx().will_discard() {
        super::request_thumb(app, staged, super::thumb_px(90.0, ui.ctx().pixels_per_point()), 10);
    }
    if let Some(tex) = app.renderer.thumb(staged) {
        let fit = super::super::detail::fit_texture_rect(preview, tex.size);
        p.image(tex.id(), fit, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), egui::Color32::WHITE);
        if host::live(ui) && !ui.ctx().will_discard() {
            widgets::register_geometry(ui.ctx(), format!("grid:resume-photo:{}", staged.0), fit);
        }
    } else {
        let aspect = super::photo_aspect(app.session.catalog.photo(staged).map(|p| p.as_ref()));
        crate::thumb::paint_placeholder(&p, crate::thumb::placeholder_rect(preview, aspect), &Tokens::get(ui.ctx()));
    }
    let x = preview.right() + 14.0;
    let clip = p.with_clip_rect(Rect::from_min_max(pos2(x, r.top()), pos2(button.left() - 12.0, r.bottom())));
    clip.text(
        pos2(x, r.top() + 8.0),
        Align2::LEFT_TOP,
        crate::i18n::tr("PICK UP WHERE YOU LEFT OFF"),
        Tokens::role(ui, TypeRole::Caption),
        if paper { egui::Color32::from_rgb(72, 109, 95) } else { palette.muted },
    );
    let font = Tokens::get(ui.ctx()).semibold(16.0);
    let title = widgets::elide_head(&name, button.left() - x - 12.0, |s| clip.layout_no_wrap(s.to_owned(), font.clone(), palette.text).size().x);
    clip.text(pos2(x, r.top() + 26.0), Align2::LEFT_TOP, title, font, palette.text);
    let detail = format!("{} of {total} photographs decided · {to_go} left", total.saturating_sub(to_go));
    let detail_font = Tokens::role(ui, TypeRole::Caption);
    let detail_w = clip.layout_no_wrap(detail.clone(), detail_font.clone(), palette.muted).size().x;
    clip.text(pos2(x, r.top() + 49.0), Align2::LEFT_TOP, detail, detail_font, palette.muted);
    // Wide reference only; keep the existing compact placement and retain
    // space for longer localized detail. The proportion is actual run counts.
    let track_x = if wide { (x + detail_w + 14.0).max(r.left() + 372.0) } else { x + detail_w + 14.0 };
    let track_width = (button.left() - track_x - 20.0).min(if wide { 150.0 } else { 200.0 });
    if track_width >= 24.0 {
        let track = Rect::from_min_size(pos2(track_x, r.top() + 55.0), vec2(track_width, 4.0));
        let (base, fill) = if paper {
            // A little darker than the illustrative green to ensure 3:1
            // contrast against the track; exact progress also remains text.
            (egui::Color32::from_rgb(208, 217, 207), egui::Color32::from_rgb(65, 129, 105))
        } else {
            (palette.divider, palette.accent)
        };
        p.rect_filled(track, 2.0, base);
        p.rect_filled(Rect::from_min_size(track.min, vec2(track.width() * progress, track.height())), 2.0, fill);
    }
    if !host::live(ui) {
        return false;
    }
    let response = host::target(
        ui,
        ("library-resume", app.session.library_generation(), app.ui.workstation_revision, serial),
        button,
        host::Target::new(crate::i18n::tr("Resume review")),
    );
    let p = ui.painter().clone();
    p.rect_filled(button, 4.0, if response.hovered() { palette.active } else { palette.accent });
    if response.has_focus() {
        p.rect_stroke(button, 4.0, Stroke::new(2.0, palette.focus), StrokeKind::Outside);
    }
    p.text(button.center(), Align2::CENTER_CENTER, crate::i18n::tr("Resume review"), Tokens::role(ui, TypeRole::Label), palette.on_accent);
    widgets::register_response("grid:resume", button, &response);
    response.clicked()
        && !ui.ctx().will_discard()
        && resumable(app).is_some_and(|(s, id, _, _, _)| s == serial && id == staged)
        && crate::shell_nav::activate_task(app, "lens.cull").is_ok()
}

#[derive(Default)]
pub(super) struct Ribbon {
    index: Option<Index>,
}
#[derive(Clone, Copy, Default)]
struct Bucket {
    count: usize,
    anchor: Option<Anchor>,
}
struct PlotBin {
    month: i32,
    count: usize,
    anchor: Option<Anchor>,
    key: String,
}
struct Plot {
    slots: usize,
    step: i32,
    start: i32,
    end: i32,
    bins: Vec<PlotBin>,
    max: usize,
}
struct Index {
    generation: u64,
    content_generation: u64,
    scope: Scope,
    ids: Arc<[PhotoId]>,
    date: SortKey,
    exposures: bool,
    scanned: usize,
    anchors_scanned: usize,
    months: BTreeMap<i32, Bucket>,
    plot: Option<Plot>,
}
fn month_number(s: &str) -> Option<i32> {
    if s.len() != 7 || s.as_bytes().get(4) != Some(&b'-') {
        return None;
    }
    let year = s.get(..4)?.parse::<i32>().ok()?;
    let month = s.get(5..)?.parse::<i32>().ok()?;
    (year > 0 && (1..=12).contains(&month)).then_some(year * 12 + month - 1)
}
fn month_key(n: i32) -> String {
    format!("{:04}-{:02}", n.div_euclid(12), n.rem_euclid(12) + 1)
}
impl Index {
    fn new(s: &Session, generation: u64, content_generation: u64, ids: Arc<[PhotoId]>, date: SortKey) -> Self {
        Self {
            generation,
            content_generation,
            scope: Scope::new(s),
            ids,
            date,
            exposures: s.published_ribbon_exposure_ids().is_some(),
            scanned: 0,
            anchors_scanned: 0,
            months: BTreeMap::new(),
            plot: None,
        }
    }
    fn count_ids<'a>(&'a self, s: &'a Session) -> &'a [PhotoId] {
        if self.exposures { s.published_ribbon_exposure_ids().unwrap_or_default() } else { &self.ids }
    }
    fn advance(&mut self, s: &Session) {
        let ids: &[PhotoId] = if self.exposures {
            let Some(ids) = s.published_ribbon_exposure_ids() else {
                return;
            };
            ids
        } else {
            &self.ids
        };
        if self.scanned > ids.len() {
            self.scanned = 0;
            self.anchors_scanned = 0;
            self.months.clear();
            self.plot = None;
        }
        let end = self.scanned.saturating_add(256).min(ids.len());
        for &id in ids.get(self.scanned..end).unwrap_or_default() {
            if let Some(n) = month_number(&s.catalog.date_group(id, self.date, GroupBy::Month)) {
                self.months.entry(n).or_default().count += 1;
            }
        }
        self.scanned = end;
        let end = self.anchors_scanned.saturating_add(256).min(self.ids.len());
        // Counts and anchors are separate: folded exposures can contribute to a
        // bin, but never become a hit target for a card not in the current grid.
        if self.scanned == ids.len() {
            for rank in self.anchors_scanned..end {
                let id = self.ids[rank];
                if let Some(n) = month_number(&s.catalog.date_group(id, self.date, GroupBy::Month))
                    && let Some(b) = self.months.get_mut(&n)
                {
                    b.anchor.get_or_insert(Anchor { id, rank, y: f64::from(HEADER_H + 4.0) });
                }
            }
            self.anchors_scanned = end;
        }
    }
    fn prepare_plot(&mut self, slots: usize) {
        if self.plot.as_ref().is_some_and(|p| p.slots == slots) {
            return;
        }
        let Some((&start, _)) = self.months.first_key_value() else {
            return;
        };
        let Some((&end, _)) = self.months.last_key_value() else {
            return;
        };
        let span = end - start + 1;
        let step = (span as usize).div_ceil(slots) as i32;
        let mut bins: Vec<PlotBin> = Vec::new();
        for (&month, b) in &self.months {
            let base = start + (month - start) / step * step;
            if let Some(last) = bins.last_mut().filter(|b| b.month == base) {
                last.count += b.count;
                if last.anchor.is_none() && b.anchor.is_some() {
                    last.anchor = b.anchor;
                    last.key = month_key(month);
                }
            } else {
                bins.push(PlotBin { month: base, count: b.count, anchor: b.anchor, key: month_key(month) });
            }
        }
        let max = bins.iter().map(|b| b.count).max().unwrap_or(1);
        self.plot = Some(Plot { slots, step, start, end, bins, max });
    }
}
pub(super) fn ribbon(app: &mut LightcraftApp, ui: &mut egui::Ui, ribbon_jump: bool) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 66.0), Sense::hover());
    let palette = ShellPalette::current(ui.ctx());
    // The timeline is footer chrome, not part of the photographic canvas.
    ui.painter().rect_filled(r, 0.0, palette.chrome);
    ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0, palette.divider));
    let inset = gallery_inset(ui.ctx(), false);
    let controls = Rect::from_min_max(pos2(r.right() - 184.0, r.top()), r.right_bottom());
    crate::panels::bottombar::library_ribbon_controls(app, ui, controls);
    let label_width = if ribbon_jump { 161.0 } else { 114.0 };
    let area = Rect::from_min_max(pos2(r.left() + inset + label_width, r.top() + 5.0), pos2(controls.left() - 10.0, r.bottom() - 5.0));
    if area.width() <= 4.0 || !area.is_positive() {
        return;
    }
    let Some(date) = date_jump::date_key(&app.session) else {
        app.caches.grid.editorial_ribbon.index = None;
        return;
    };
    let p = ui.painter().clone();
    let caption = Tokens::role(ui, TypeRole::Caption);
    let title = match date {
        SortKey::ImportDate => "Import timeline",
        SortKey::EditDate => "Edit timeline",
        _ => "Capture timeline",
    };
    let text_at = pos2(r.left() + inset, r.top() + if ribbon_jump { 14.0 } else { 19.0 });
    let title = crate::i18n::tr(title);
    let title = if ribbon_jump { title.to_uppercase() } else { title.to_owned() };
    p.text(text_at, Align2::LEFT_CENTER, title, if ribbon_jump { Tokens::get(ui.ctx()).semibold(10.0) } else { caption.clone() }, palette.text);
    if !contact_sheet::unobstructed(app) {
        return;
    }
    let (generation, ids) = app.session.visible_layout_shared();
    let (content_generation, _) = app.session.visible_content_shared();
    if app.session.view_updating() || ids.is_empty() {
        return;
    }
    if ribbon_jump {
        let jump = Rect::from_min_max(pos2(r.left() + inset, r.top() + 4.0), pos2(area.left() - 12.0, r.bottom() - 4.0));
        date_jump_button(app, ui, jump, generation, &ids, date);
    }
    let current =
        contact_sheet::presented_anchor(app, generation).and_then(|a| month_number(&app.session.catalog.date_group(a.id, date, GroupBy::Month)));
    let idx = &mut app.caches.grid.editorial_ribbon.index;
    if idx.as_ref().is_none_or(|i| {
        i.generation != generation
            || i.content_generation != content_generation
            || !Arc::ptr_eq(&i.ids, &ids)
            || i.date != date
            || !i.scope.matches(&app.session)
            || i.exposures != app.session.published_ribbon_exposure_ids().is_some()
    }) {
        *idx = Some(Index::new(&app.session, generation, content_generation, ids, date));
    }
    let Some(i) = idx.as_mut() else {
        return;
    };
    if host::live(ui) && !ui.ctx().will_discard() {
        i.advance(&app.session);
    }
    if i.scanned < i.count_ids(&app.session).len() || i.anchors_scanned < i.ids.len() {
        p.text(area.left_center(), Align2::LEFT_CENTER, crate::i18n::tr("Preparing dates…"), caption, palette.muted);
        ui.ctx().request_repaint();
        return;
    }
    i.prepare_plot((area.width() / 5.0).floor().max(1.0) as usize);
    let Some(plot) = &i.plot else {
        return;
    };
    let label = if i.exposures { "catalog photos" } else { "visible cards" };
    if ribbon_jump {
        let first = plot.start.div_euclid(12);
        let last = plot.end.div_euclid(12);
        let years = if first == last { first.to_string() } else { format!("{first}–{last}") };
        p.text(pos2(r.left() + inset, r.top() + 41.0), Align2::LEFT_CENTER, years, editorial_font(23.0), palette.text);
    }
    let span = plot.end - plot.start + 1;
    let px = area.width() / span as f32;
    let baseline = area.top() + 30.0;
    p.hline(area.x_range(), baseline, Stroke::new(1.0, palette.divider));
    let mut destination = None;
    for b in &plot.bins {
        let x = area.left() + (b.month - plot.start) as f32 * px;
        let w = (plot.step.min(plot.end - b.month + 1) as f32 * px).max(1.0);
        let tick = Rect::from_min_size(pos2(x, area.top()), vec2(w, area.height()));
        let h = ((b.count as f32 / plot.max as f32).sqrt() * 26.0).max(2.0);
        let bar_w = (w - 2.0).clamp(1.0, 8.0);
        let bar = Rect::from_center_size(pos2(tick.center().x, baseline - h / 2.0), vec2(bar_w, h));
        let active = current.is_some_and(|m| m >= b.month && m < b.month + plot.step);
        if active {
            p.rect_filled(tick.shrink2(vec2(0.0, 1.0)), 2.0, palette.selected);
        }
        p.rect_filled(bar, 1.0, if active { palette.accent } else { palette.muted.gamma_multiply(0.68) });
        if host::live(ui)
            && let Some(anchor) = b.anchor
        {
            let start = month_key(b.month);
            let end = month_key((b.month + plot.step - 1).min(plot.end));
            let period = if start == end { start } else { format!("{start} – {end}") };
            let response = host::target(
                ui,
                ("library-ribbon", app.session.library_generation(), app.ui.workstation_revision, generation, b.key.as_str(), anchor.id),
                tick,
                host::Target::new(format!("{period}, {} {label}", b.count)),
            );
            widgets::register_response(format!("grid:ribbon:{}", b.key), tick, &response);
            if response.hovered() || response.has_focus() {
                p.rect_stroke(tick, 2.0, Stroke::new(1.0, palette.focus), StrokeKind::Inside);
            }
            if response.clicked() && !ui.ctx().will_discard() {
                destination = Some(anchor);
            }
        }
    }
    // Calendar time, including real empty months. No compressed missing years.
    let years = (plot.end.div_euclid(12) - plot.start.div_euclid(12) + 1).max(1);
    let stride = (years as usize).div_ceil((area.width() / 64.0).floor().max(1.0) as usize) as i32;
    for year in (plot.start.div_euclid(12)..=plot.end.div_euclid(12)).step_by(stride as usize) {
        let month = (year * 12).max(plot.start);
        let x = (area.left() + (month - plot.start) as f32 * px + 2.0).min(area.right() - 30.0);
        p.text(pos2(x, area.bottom()), Align2::LEFT_BOTTOM, year.to_string(), caption.clone(), palette.muted);
    }
    if let Some(anchor) = destination {
        contact_sheet::queue_destination(app, generation, anchor);
    }
}

fn date_jump_button(app: &mut LightcraftApp, ui: &mut egui::Ui, jump: Rect, generation: u64, ids: &Arc<[PhotoId]>, date: SortKey) {
    if !host::live(ui) || ui.ctx().will_discard() {
        return;
    }
    let response = host::target(
        ui,
        ("timeline-date-jump", app.session.library_generation(), app.ui.workstation_revision, generation),
        jump,
        host::Target::new(crate::i18n::tr("Jump to date")),
    );
    widgets::register_response("grid:jump-date", jump, &response);
    if response.has_focus() || response.hovered() {
        let palette = ShellPalette::current(ui.ctx());
        ui.painter().rect_stroke(jump, 4.0, Stroke::new(1.0, if response.has_focus() { palette.focus } else { palette.divider }), StrokeKind::Inside);
    }
    let frame = date_jump::Frame { view: app.ui.view, revision: app.ui.workstation_revision, generation, ids, date };
    if let Some(anchor) = app.caches.grid.date_jump.show(ui, &response.response, &app.session, frame) {
        contact_sheet::queue_destination(app, generation, anchor);
    }
}
