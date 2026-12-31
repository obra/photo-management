//! The top bar: sidebar toggle, back/forward, search, filter, and the right-hand icons.

use egui::{Align2, Rect, pos2, vec2};
use serde_json::json;

use crate::LightcraftApp;
use crate::icons::{Icon, paint};
use crate::theme::{ShellPalette, Tokens};
use crate::widgets::{icon_button, register};
use craft::ui::contract::{Props as _, Show as _, ShowContainer as _};

/// The id the top bar's whole rectangle is registered under (`LightcraftApp::widgets`); the desktop
/// host reads it to size the macOS window buttons to the bar.
pub const TITLEBAR_REGION: &str = "region:titlebar";

/// The bar doubles as the window's title bar: dragging its empty space moves the window and a
/// double-click acts as the system setting says. Made before the bar's widgets so they win the click.
fn window_handle(ui: &mut egui::Ui, bar: Rect) {
    register(ui, TITLEBAR_REGION, bar);
    let resp = crate::title_bar::empty_area(ui, bar);
    crate::widgets::announce(&resp, crate::i18n::tr("Title bar"));
}

/// Draw the top bar: the titlebar drag area, the in-window menus when there is no native menu
/// bar, sidebar and back/forward buttons, the centred search field, the filter button with its
/// active count, and the right-side action icons.
pub fn show(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    show_title(app, ui);
    crate::search_assist::clear_idle(app, ui);
    if context_row_needed(app, ui) {
        egui::Panel::top("legacy-source-and-lens").frame(egui::Frame::NONE).show(ui, |ui| show_below_title(app, ui));
    }
}

/// Workstation and local search controls share the real native titlebar.
/// Plan widths from the actual translated labels. The same sizing decision
/// controls the supplementary row, so neither a late account nor a new
/// language can move one control over another.
#[derive(Clone, Copy, Debug)]
struct ToolbarLayout {
    modes: [f32; 4],
    add: f32,
    more: f32,
    menu: f32,
    menu_here: bool,
    aux_below: bool,
    back: bool,
    wordmark: f32,
    appearance: bool,
    warning: bool,
    search: f32,
}

const GAP: f32 = 8.0;
const HIT: f32 = 32.0;
const AUX_ROW: f32 = 34.0;

fn left_reserve(app: &LightcraftApp) -> i8 {
    match (app.integrated_titlebar, app.window_is_fullscreen) {
        (true, false) => 78,
        (true, true) => 16,
        (false, _) => 10,
    }
}

fn toolbar_layout(app: &LightcraftApp, ui: &egui::Ui) -> ToolbarLayout {
    let width = (ui.ctx().content_rect().width() - f32::from(left_reserve(app)) - 12.0).max(1.0);
    let t = Tokens::get(ui.ctx());
    let text = |label: &str, size: f32| ui.painter().layout_no_wrap(crate::i18n::tr(label).to_owned(), t.font(size), t.text).size().x;
    let mode_labels = ["Library", "Review", "Develop", "Archive"];
    let nominal = if width >= 1200.0 { [96.0, 96.0, 104.0, 84.0] } else { [64.0, 64.0, 72.0, 64.0] };
    let modes = std::array::from_fn(|i| (text(mode_labels[i], 14.0) + 22.0).max(nominal[i]));
    let add = (text("Add", 13.0) + 22.0).max(48.0);
    let more = (text("More", 13.0) + 22.0).max(52.0);
    let warning = app.session.unsaved().is_some();
    let menu = if app.native_menu { 0.0 } else { crate::menubar::bar_width(ui) + 4.0 };
    let base = HIT + GAP + modes.iter().map(|w| *w + GAP).sum::<f32>() + 4.0;
    let aux = HIT + GAP + add + GAP + more + GAP + if warning { HIT + GAP } else { 0.0 };
    let min_search = 128.0;
    let aux_below = width < base + aux + min_search + GAP;
    let essential = base + if aux_below { 0.0 } else { aux + min_search + GAP };
    let mut free = (width - essential).max(0.0);
    // Keep all native menu functions, even when their captions cannot coexist
    // with the primary tasks. Unlike a horizontally scrolling mode bar this
    // makes every workspace visible at the supported minimum window.
    let menu_here = menu > 0.0 && free >= menu + GAP;
    if menu_here {
        free -= menu + GAP;
    }
    let back = free >= HIT + GAP;
    if back {
        free -= HIT + GAP;
    }
    let wordmark_need = text(lightcraft_engine::product::NAME, 18.0) + 12.0;
    let wordmark = if width >= 1250.0 && free >= wordmark_need + GAP + 48.0 { wordmark_need } else { 0.0 };
    if wordmark > 0.0 {
        free -= wordmark + GAP;
    }
    let appearance = !aux_below && free >= HIT + GAP + 48.0;
    if appearance {
        free -= HIT + GAP;
    }
    let search = if aux_below { (width - aux - GAP).clamp(64.0, 280.0) } else { (min_search + free).min(280.0) };
    ToolbarLayout { modes, add, more, menu, menu_here, aux_below, back, wordmark, appearance, warning, search }
}

/// The title bar's physical macOS button reserve remains on the left; the
/// content reading order follows the host direction inside that safe room.
struct Row {
    room: Rect,
    cursor: f32,
    rtl: bool,
}
impl Row {
    fn new(ui: &egui::Ui, room: Rect) -> Self {
        Self { room, cursor: 0.0, rtl: craft::ui::runtime::env::Env::of(ui).direction.is_rtl() }
    }
    fn take(&mut self, w: f32, h: f32) -> Rect {
        let x = if self.rtl { self.room.right() - self.cursor - w } else { self.room.left() + self.cursor };
        self.cursor += w + GAP;
        Rect::from_min_size(pos2(x, self.room.center().y - h / 2.0), vec2(w, h))
    }
}

/// A floating dock can cover a native titlebar control even though egui's layer test does not see it.
/// Own only a pointer batch; a keyboard-only activation still has its usual focus target.
fn title_pointer_covered(ctx: &egui::Context, bar: Rect) -> bool {
    let positions = ctx.input(|i| {
        if !(i.pointer.any_down() || i.pointer.any_pressed() || i.pointer.any_released()) {
            return Vec::new();
        }
        i.events
            .iter()
            .filter_map(|event| match event {
                egui::Event::PointerButton { pos, .. } => Some(*pos),
                _ => None,
            })
            .chain(i.pointer.interact_pos())
            .chain(i.pointer.press_origin())
            .collect::<Vec<_>>()
    });
    positions.into_iter().any(|p| bar.contains(p) && crate::docking::floating_window_at(ctx, p))
}

fn scoped_title(ui: &mut egui::Ui, room: Rect, salt: &str, rounded: bool, mut draw: impl FnMut(&mut egui::Ui)) {
    use craft::ui::contract::Pad;
    use craft::ui::layout_components::Stack;
    let scope = ShellPalette::scope(ui.ctx(), rounded);
    Stack::new().id_salt(salt).pad(Pad::None).theme(scope).show_at_taking_room(ui, room, |ui, _| {
        if !ui.is_sizing_pass() && !craft::ui::runtime::measure::active(ui.ctx()) {
            draw(ui);
        }
    });
}

// The Review worktable has a distinct, quiet shell. Its 60pt title
// slot matches the reference; Library and Develop retain their current
// chrome and reserved native title dimensions.
pub(crate) const REVIEW_TITLE_HEIGHT: f32 = 60.0;

fn review(app: &LightcraftApp) -> bool {
    app.ui.workstation() == crate::state::Workstation::Review
}

/// The quiet titlebar makes the collection header's actual Filters button
/// the direct route. Share its minimum dimensions instead of hiding the old
/// toolbar's filter before the body can make room for its replacement.
pub(crate) const LIBRARY_REFERENCE_MIN_WIDTH: f32 = 1240.0;
pub(crate) const LIBRARY_BODY_CONTROLS_MIN_WIDTH: f32 = 1000.0;
pub(crate) const LIBRARY_COMPACT_MIN_WIDTH: f32 = 1024.0;
pub(crate) const LIBRARY_COMPACT_BODY_MIN_WIDTH: f32 = 760.0;
pub(crate) const LIBRARY_COMPACT_MIN_HEIGHT: f32 = 680.0;
pub(crate) const LIBRARY_REFERENCE_MIN_HEIGHT: f32 = 700.0;

/// A collection with sufficient body room uses calm single-row chrome.
/// The compact plan preserves the same body actions; genuinely narrow or
/// non-grid paths retain full controls, also available on demand.
pub(crate) fn library_reference(app: &LightcraftApp, ctx: &egui::Context) -> bool {
    // A browsed Local folder uses its own path/actions header instead of
    // the collection header. Keep the one direct toolbar Filter there.
    (library_reference_sidebar(app, ctx) || library_compact_reference(app, ctx))
        && !(app.session.source == lightcraft_engine::LibrarySource::Folder && app.session.browse.is_some())
}

/// Extend only the single-chrome collection shell to compact desktops.
/// Keep complex/native sidebar ownership unchanged at these widths.
fn library_compact_reference(app: &LightcraftApp, ctx: &egui::Context) -> bool {
    let width = ctx.content_rect().width();
    (LIBRARY_COMPACT_MIN_WIDTH..LIBRARY_REFERENCE_MIN_WIDTH).contains(&width)
        && library_editorial_room(app, ctx, LIBRARY_COMPACT_BODY_MIN_WIDTH, LIBRARY_COMPACT_MIN_HEIGHT)
}

/// Keep the same navigation input owner while selecting a Local folder.
/// Its different grid/header actions must not replace the sidebar list or
/// discard its keyboard focus midway through an ordinary source selection.
pub(crate) fn library_reference_sidebar(app: &LightcraftApp, ctx: &egui::Context) -> bool {
    ctx.content_rect().width() >= LIBRARY_REFERENCE_MIN_WIDTH
        && library_editorial_room(app, ctx, LIBRARY_BODY_CONTROLS_MIN_WIDTH, LIBRARY_REFERENCE_MIN_HEIGHT)
}

fn library_editorial_room(app: &LightcraftApp, ctx: &egui::Context, min_body: f32, min_height: f32) -> bool {
    // Conservatively reserve each visible dock's saved width and its divider.
    // A temporarily narrowed/iconic/floating dock may leave more body room,
    // but a full toolbar is always preferable to losing the only direct Filter.
    let left = if app.ui.left_panel { app.ui.left_width + 8.0 } else { 0.0 };
    let right = if app.ui.right != crate::state::RightPanel::None && !app.ui.right.is_edit_tool() { app.ui.right_width + 8.0 } else { 0.0 };
    let width = ctx.content_rect().width();
    app.ui.workstation() == crate::state::Workstation::Library
        && app.ui.view == crate::state::ViewMode::PhotoGrid
        && width - left - right >= min_body
        && ctx.content_rect().height() >= min_height
        && !app.session.catalog.is_empty()
        && !app.shell_nav.library_controls_open
}

pub(crate) fn title_height(app: &LightcraftApp, ctx: &egui::Context) -> f32 {
    if review(app) || library_reference(app, ctx) { REVIEW_TITLE_HEIGHT } else { crate::theme::SHELL_TITLE_HEIGHT }
}

fn review_search_active(app: &LightcraftApp, ctx: &egui::Context) -> bool {
    app.ui.focus_search
        || crate::text_field::focused(ctx, "field:search")
        || (app.shell_nav.review_search_open && ctx.input(|i| i.pointer.any_down() || i.pointer.any_pressed() || i.pointer.any_released()))
}

fn review_tab_look(tokens: &craft::theme::Tokens) -> craft::theme::VariantLook {
    craft::theme::Variant::GHOST.resolve(tokens).radius(craft::theme::RadiusStep::Control)
}

fn review_finish_look(tokens: &craft::theme::Tokens) -> craft::theme::VariantLook {
    use craft::theme::{RadiusStep, States, Variant};
    let c = &tokens.color;
    let mut look = Variant::SECONDARY.resolve(tokens).radius(RadiusStep::Control).edge(States::new(
        c.line.divider,
        c.line.control_edge,
        c.line.control_edge,
        c.line.divider,
    ));
    look.fill = States::new(c.surface.sunken, c.state.hover, c.state.pressed, c.state.disabled_fill);
    look
}

// Keep the actual SDK button focus/selection/pointer press and use its
// rectangular style variant rather than drawing a second interactive button.
const REVIEW_TAB_LOOK: craft::theme::Variant = craft::theme::Variant::Custom(craft::theme::CustomVariant::new::<
    craft::ui::buttons::button::ButtonStyleKey,
>("teststrip.review-tab", review_tab_look));
const REVIEW_FINISH_LOOK: craft::theme::Variant = craft::theme::Variant::Custom(craft::theme::CustomVariant::new::<
    craft::ui::buttons::button::ButtonStyleKey,
>("teststrip.review-finish", review_finish_look));

#[derive(Clone, Copy)]
enum ReviewControl {
    Task(crate::state::Workstation),
    Archive,
    Finish,
}

struct ReviewButton<'a> {
    id: &'static str,
    label: &'a str,
    tip: &'a str,
    kind: ReviewControl,
    archive_status: Option<&'a str>,
}

fn finish_save_problem(app: &LightcraftApp) -> Option<String> {
    app.session.unsaved().map(|(_, why)| why.to_owned()).or_else(|| app.session.cull_run.as_ref().and_then(|r| r.save_problem()))
}

fn review_button(app: &mut LightcraftApp, ui: &mut egui::Ui, rect: Rect, spec: ReviewButton<'_>) {
    use craft::ui::buttons::Button;
    let ReviewButton { id, label, tip, kind, archive_status } = spec;
    let shell = ShellPalette::current(ui.ctx());
    let t = Tokens::get(ui.ctx());
    let selected = matches!(kind, ReviewControl::Task(task) if task == app.ui.workstation());
    let finish = matches!(kind, ReviewControl::Finish);
    let route = if finish { "lens.grid" } else { id };
    let enabled = !crate::shell_nav::navigation_blocked(app, route)
        && (route != "workspace.develop" || crate::shell_nav::can_develop(app))
        && (!finish || finish_save_problem(app).is_none());
    let mut shortcut_tip = tip.to_owned();
    if let Some(sc) = crate::shortcuts::shortcut_of(&app.ui.settings.keymap, route) {
        shortcut_tip.push_str(&format!(" ({})", crate::menubar::shortcut_text(sc, ui.ctx().os() == egui::os::OperatingSystem::Mac)));
    }
    let mut b = Button::new(label.to_owned())
        .id(egui::Id::unique(("workspace-switcher", id)))
        .tooltip(shortcut_tip)
        .painted("")
        .enabled(enabled)
        .variant(if finish { REVIEW_FINISH_LOOK } else { REVIEW_TAB_LOOK })
        .size(craft::theme::ControlSize::Md);
    if matches!(kind, ReviewControl::Task(_)) {
        b = b.selected(selected);
        if selected && !craft::ui::style::StyleCx::with_root(ui.ctx(), |cx| cx.contrast() == craft::theme::Contrast::High) {
            b = b.tint(craft::theme::Rgba::from(shell.selected));
        }
    }
    if let Some(status) = archive_status {
        b = b.description(format!("{}: {status}", crate::i18n::tr("Last checked recorded drive roots")));
    }
    let shown = b.show_at(ui, rect);
    crate::widgets::register_response(id.replace('.', ":"), shown.response.rect, &shown.response);
    paint_review_button(ui, &shown.response, &spec, selected, finish, &shell, &t);
    if enabled && (shown.clicked() || crate::widgets::same_pass_click(&shown.response)) {
        // Finish is the same guarded Library route used by the actual task
        // switcher. It never clears the active sitting, starts a new one,
        // finalizes remaining photos, or changes the current source.
        if finish {
            // Re-read the catalog journal's known failure state just before
            // leaving; no new blocking disk probe or competing writer.
            app.session.refresh_unsaved();
            if let Some(why) = finish_save_problem(app) {
                app.toast_error(ui.ctx(), why);
                return;
            }
        }
        if let Err(e) = crate::shell_nav::activate_task(app, route) {
            app.toast_error(ui.ctx(), e);
        }
    }
}

/// Paint the content of the existing SDK response. This does not own an
/// interaction, a focus target, or any route/decision.
fn paint_review_button(
    ui: &egui::Ui,
    response: &egui::Response,
    spec: &ReviewButton<'_>,
    selected: bool,
    finish: bool,
    shell: &ShellPalette,
    t: &Tokens,
) {
    use crate::state::Workstation;
    let ReviewButton { label, kind, archive_status, .. } = *spec;
    let color = if !response.enabled() {
        craft::ui::style::StyleCx::with_root(ui.ctx(), |cx| {
            egui::Color32::from(craft::theme::Srgba::from(cx.tokens.color(craft::theme::ColorToken::TextDisabled)))
        })
    } else if selected {
        shell.active
    } else if finish {
        shell.text
    } else {
        shell.muted
    };
    let font = match kind {
        ReviewControl::Task(_) => t.semibold(14.0),
        ReviewControl::Archive => t.semibold(12.0),
        ReviewControl::Finish => t.font(13.0),
    };
    let painted = if let Some(status) = archive_status { format!("{label} · {status}") } else { label.to_owned() };
    let p = ui.painter();
    let r = response.rect;
    let has_glyph = !matches!(kind, ReviewControl::Archive) || archive_status.is_some();
    let galley = p.layout_no_wrap(painted, font.clone(), color);
    let base_label = p.layout_no_wrap(label.to_owned(), font, color);
    let (galley, glyph) = if r.width() >= galley.size().x + if has_glyph { 32.0 } else { 16.0 } {
        (Some(galley), has_glyph)
    } else if r.width() >= base_label.size().x + 32.0 {
        (Some(base_label), true)
    } else {
        (None, true)
    };
    let total = galley.as_ref().map_or(0.0, |g| g.size().x) + if glyph { if galley.is_some() { 23.0 } else { 16.0 } } else { 0.0 };
    let rtl = craft::ui::runtime::env::Env::of(ui).direction.is_rtl();
    let x = r.center().x - total / 2.0;
    let icon_x = if rtl { x + total - 8.0 } else { x + 8.0 };
    if glyph {
        let g = Rect::from_center_size(pos2(icon_x, r.center().y), vec2(16.0, 16.0));
        match kind {
            ReviewControl::Task(Workstation::Library) => paint(p, g, Icon::Survey, color),
            ReviewControl::Task(Workstation::Review) => {
                p.rect_stroke(g.shrink(2.0), 2.0, egui::Stroke::new(1.0, color), egui::StrokeKind::Inside);
                paint(p, g.shrink(2.5), Icon::Check, color);
            }
            ReviewControl::Task(Workstation::Develop) => crate::icons::paint_turned(p, g, Icon::Sliders, color, std::f32::consts::FRAC_PI_2),
            ReviewControl::Finish => paint(p, g, Icon::Check, color),
            ReviewControl::Archive if archive_status.is_some() => {
                p.circle_filled(g.center(), 3.5, t.caution);
            }
            ReviewControl::Archive => paint(p, g, Icon::Folder, color),
        }
    }
    if let Some(galley) = galley {
        p.galley(pos2(x + if glyph && !rtl { 23.0 } else { 0.0 }, r.center().y - galley.size().y / 2.0), galley, color);
    }
}

fn review_brand(ui: &egui::Ui, rect: Rect, wordmark: bool) {
    let p = ui.painter();
    let color = ShellPalette::current(ui.ctx()).text;
    let t = Tokens::get(ui.ctx());
    let rtl = craft::ui::runtime::env::Env::of(ui).direction.is_rtl();
    let center = pos2(if rtl { rect.right() - 16.0 } else { rect.left() + 16.0 }, rect.center().y);
    let point = |x: f32, y: f32| center + vec2(x * 0.9903 + y * 0.1392, -x * 0.1392 + y * 0.9903);
    // The reference's small tilted test-strip mark. Vector geometry at the
    // real display scale, not a screenshot or a clickable decorative control.
    let outline = [(-11.5, -14.0), (11.5, -14.0), (13.0, -12.5), (13.0, 12.5), (11.5, 14.0), (-11.5, 14.0), (-13.0, 12.5), (-13.0, -12.5)];
    p.add(egui::Shape::closed_line(outline.into_iter().map(|(x, y)| point(x, y)).collect(), egui::Stroke::new(1.4, color)));
    for (x, height) in [(-6.5, 14.0), (-2.0, 11.0), (2.5, 7.5), (7.0, 4.0)] {
        p.line_segment([point(x, 8.0), point(x, 8.0 - height)], egui::Stroke::new(2.15, color));
    }
    if wordmark {
        p.text(
            pos2(if rtl { rect.right() - 44.0 } else { rect.left() + 44.0 }, rect.center().y),
            if rtl { Align2::RIGHT_CENTER } else { Align2::LEFT_CENTER },
            "teststrip",
            t.semibold(18.0),
            color,
        );
    }
}

fn draw_review_title(app: &mut LightcraftApp, ui: &mut egui::Ui, room: Rect) {
    use crate::i18n::tr;
    let t = Tokens::get(ui.ctx());
    let full = room.width();
    let wide = full >= 1080.0;
    let measure = |label: &str, size: f32| ui.painter().layout_no_wrap(label.to_owned(), t.semibold(size), t.text).size().x;
    let archive_status = crate::archive_ui::toolbar_status(app);
    let archive_label = if let Some(s) = &archive_status { format!("{} · {s}", tr("Archive")) } else { tr("Archive").to_owned() };
    let mut brand = 44.0 + measure("teststrip", 18.0);
    let mut modes = std::array::from_fn::<_, 3, _>(|i| {
        (measure(tr(crate::shell_nav::TASKS[i].1), 14.0) + 32.0).max(if wide { if i == 2 { 116.0 } else { 108.0 } } else { 76.0 })
    });
    let mut archive = (measure(&archive_label, 12.0) + 32.0).max(if wide { 128.0 } else { 68.0 });
    let compare_return = crate::panels::cull::title_return_context(app, ui);
    // Reference right margin is 30pt; the actual title room ends at 24pt.
    // Reserve the six additional points in the same width calculation.
    let return_width = (measure(tr("Return to frame"), 13.0) + 28.0).max(169.0);
    let mut finish = if compare_return.is_some() {
        return_width + 6.0
    } else {
        (measure(tr("Finish for now"), 13.0) + 32.0).max(if wide { 166.0 } else { 124.0 })
    };
    let menu = if app.native_menu { 0.0 } else { 48.0 + GAP };
    let warning = if app.session.unsaved().is_some() { HIT + GAP } else { 0.0 };
    let tab_gap = if wide { 12.0 } else { GAP };
    let needed = |brand: f32, modes: [f32; 3], archive: f32, finish: f32| {
        brand + modes.iter().sum::<f32>() + archive + finish + menu + warning + 2.0 * GAP + 3.0 * tab_gap
    };
    if needed(brand, modes, archive, finish) > full {
        brand = 32.0;
    }
    if needed(brand, modes, archive, finish) > full {
        archive = (measure(tr("Archive"), 12.0) + 32.0).max(68.0);
    }
    if needed(brand, modes, archive, finish) > full {
        finish = 40.0;
    }
    if needed(brand, modes, archive, finish) > full {
        archive = 40.0;
    }
    if needed(brand, modes, archive, finish) > full {
        modes = [40.0; 3];
    }
    let rtl = craft::ui::runtime::env::Env::of(ui).direction.is_rtl();
    let at = |offset: f32, w: f32, h: f32| {
        Rect::from_min_size(pos2(if rtl { room.right() - offset - w } else { room.left() + offset }, room.center().y - h / 2.0), vec2(w, h))
    };
    review_brand(ui, at(0.0, brand, 38.0), brand > 32.0);
    let finish_start = full - finish;
    let menu_start = finish_start - menu;
    let warn_start = menu_start - warning;
    let max_archive_start = warn_start - GAP - archive;
    let tabs_width = modes.iter().sum::<f32>() + tab_gap * 2.0;
    let min_task_start = brand + GAP;
    let max_task_start = max_archive_start - tab_gap - tabs_width;
    let prefer_task = if wide { (245.0 - room.left()).max(min_task_start) } else { min_task_start };
    let mut cursor = prefer_task.min(max_task_start.max(min_task_start));
    for (i, (id, label, tip, task)) in crate::shell_nav::TASKS.into_iter().enumerate() {
        review_button(
            app,
            ui,
            at(cursor, modes[i], 38.0),
            ReviewButton { id, label: tr(label), tip: tr(tip), kind: ReviewControl::Task(task), archive_status: None },
        );
        cursor += modes[i] + tab_gap;
    }
    let prefer_archive = if wide { room.right() * 0.603 - archive / 2.0 - room.left() } else { cursor };
    let archive_start = prefer_archive.max(cursor).min(max_archive_start);
    let archive_tip = if archive_status.is_some() {
        tr("Last checked recorded drive roots. Open Archive to check again.")
    } else {
        tr(crate::shell_nav::ARCHIVE_TIP)
    };
    review_button(
        app,
        ui,
        at(archive_start, archive, 38.0),
        ReviewButton {
            id: "archive.open",
            label: tr("Archive"),
            tip: archive_tip,
            kind: ReviewControl::Archive,
            archive_status: archive_status.as_deref(),
        },
    );
    if let Some((n, e)) = app.session.unsaved() {
        let r = at(warn_start, HIT, HIT);
        let (_, live) = bar_icon(ui, r, ("top", "cloud"), "icon:cloud", Icon::Cloud, 18, t.caution, t.caution, &unsaved_tip(n, e));
        if live {
            let mark = r.right_top() + vec2(-5.0, 6.0);
            ui.painter().circle_filled(mark, 6.0, t.reject);
            ui.painter().text(mark, Align2::CENTER_CENTER, "!", t.semibold(9.5), t.canvas);
            register(ui, "indicator:unsaved", r);
        }
    }
    if !app.native_menu {
        crate::menubar::show_review_menu(app, ui, at(menu_start, 48.0, 38.0));
    }
    if let Some(pair) = compare_return
        && finish >= return_width + 6.0
    {
        crate::panels::cull::draw_title_return(app, ui, at(finish_start, return_width, 34.0), pair);
        return;
    }
    let finish_tip = if finish_save_problem(app).is_some() {
        tr("Resolve the unsaved changes before leaving Review.")
    } else {
        tr("Return to Library; resume this sitting from Review.")
    };
    review_button(
        app,
        ui,
        at(finish_start, finish, 38.0),
        ReviewButton { id: "review.finish", label: tr("Finish for now"), tip: finish_tip, kind: ReviewControl::Finish, archive_status: None },
    );
}

/// Library shares the Review workspaces, but the right-hand actions belong
/// to browsing: a real live Find field and the actual import route. Compute
/// all widths before showing anything so a fallback never duplicates hits.
fn draw_library_title(app: &mut LightcraftApp, ui: &mut egui::Ui, room: Rect) -> bool {
    use crate::i18n::tr;
    let t = Tokens::get(ui.ctx());
    let width = room.width();
    let measure = |label: &str, size: f32| ui.painter().layout_no_wrap(label.to_owned(), t.semibold(size), t.text).size().x;
    let mut brand = 44.0 + measure("teststrip", 18.0);
    let mut wordmark = true;
    // The mock's brand-to-task gutter has room for the same source-dock
    // toggle as the compact shell. Plan it explicitly for longer labels.
    let sidebar_room = HIT + GAP;
    let mut modes =
        std::array::from_fn::<_, 3, _>(|i| (measure(tr(crate::shell_nav::TASKS[i].1), 14.0) + 32.0).max(if i == 2 { 116.0 } else { 108.0 }));
    let status = crate::archive_ui::toolbar_status(app);
    let label = status.as_ref().map_or_else(|| tr("Archive").to_owned(), |s| format!("{} · {s}", tr("Archive")));
    let mut archive = (measure(&label, 12.0) + 32.0).max(128.0);
    let mut add = (measure(tr("Add photos"), 13.0) + 32.0).max(144.0);
    let warning = if app.session.unsaved().is_some() { HIT + GAP } else { 0.0 };
    let menu = if app.native_menu { 0.0 } else { 48.0 + GAP };
    let available = |brand: f32, modes: &[f32; 3], archive: f32, add: f32| {
        width - brand - sidebar_room - modes.iter().sum::<f32>() - archive - add - warning - menu - 8.0 * 12.0
    };
    if available(brand, &modes, archive, add) < 128.0 {
        modes = [80.0; 3];
        archive = 128.0;
        add = 44.0;
    }
    if available(brand, &modes, archive, add) < 128.0 {
        // Integrated native title buttons, long locale labels, or a visible
        // unsaved indicator can reduce the usable row. The same task and
        // Archive controls choose their existing icon-only paint at 44pt.
        brand = 32.0;
        wordmark = false;
        modes = [44.0; 3];
        archive = 44.0;
    }
    let search = available(brand, &modes, archive, add).clamp(128.0, 276.0);
    let rtl = craft::ui::runtime::env::Env::of(ui).direction.is_rtl();
    let at = |offset: f32, w: f32, h: f32| {
        Rect::from_min_size(pos2(if rtl { room.right() - offset - w } else { room.left() + offset }, room.center().y - h / 2.0), vec2(w, h))
    };
    review_brand(ui, at(0.0, brand, 38.0), wordmark);
    let sidebar = crate::docking::sidebar_visible_for_toggle(app);
    draw_icon_command(
        app,
        ui,
        at(brand + GAP, HIT, HIT),
        TitleIconCommand { id: "sidebar", icon: Icon::Sidebar, tip: "Show/hide My Photos panel", command: "view.leftPanel" },
        sidebar,
    );
    let add_start = width - add;
    let search_start = add_start - 14.0 - search;
    let menu_start = search_start - menu;
    let warn_start = menu_start - warning;
    let archive_limit = warn_start - 12.0 - archive;
    let tabs = modes.iter().sum::<f32>() + 24.0;
    let min_task = brand + sidebar_room + 12.0;
    let preferred_task = (245.0 - room.left()).max(min_task);
    let mut cursor = preferred_task.min((archive_limit - tabs - 12.0).max(min_task));
    for (i, (id, label, tip, task)) in crate::shell_nav::TASKS.into_iter().enumerate() {
        review_button(
            app,
            ui,
            at(cursor, modes[i], 38.0),
            ReviewButton { id, label: tr(label), tip: tr(tip), kind: ReviewControl::Task(task), archive_status: None },
        );
        cursor += modes[i] + 12.0;
    }
    let prefer_archive = room.right() * 0.603 - room.left() - archive / 2.0;
    let start = prefer_archive.max(cursor).min(archive_limit);
    review_button(
        app,
        ui,
        at(start, archive, 38.0),
        ReviewButton {
            id: "archive.open",
            label: tr("Archive"),
            tip: tr(crate::shell_nav::ARCHIVE_TIP),
            kind: ReviewControl::Archive,
            archive_status: status.as_deref(),
        },
    );
    library_action_side(
        app,
        ui,
        &t,
        LibraryActions {
            add: at(add_start, add, 36.0),
            search: at(search_start, search, 36.0),
            menu: at(menu_start, 48.0, 38.0),
            warning: at(warn_start, HIT, HIT),
        },
    );
    true
}

struct LibraryActions {
    add: Rect,
    search: Rect,
    menu: Rect,
    warning: Rect,
}

fn library_action_side(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, actions: LibraryActions) {
    use craft::ui::buttons::Button;
    if let Some((n, e)) = app.session.unsaved() {
        let r = actions.warning;
        let (_, live) = bar_icon(ui, r, ("top", "cloud"), "icon:cloud", Icon::Cloud, 18, t.caution, t.caution, &unsaved_tip(n, e));
        if live {
            let mark = r.right_top() + vec2(-5.0, 6.0);
            ui.painter().circle_filled(mark, 6.0, t.reject);
            ui.painter().text(mark, Align2::CENTER_CENTER, "!", t.semibold(9.5), t.canvas);
            register(ui, "indicator:unsaved", r);
        }
    }
    if !app.native_menu {
        crate::menubar::show_review_menu(app, ui, actions.menu);
    }
    search_field(app, ui, t, actions.search);
    let label = crate::i18n::tr("Add photos");
    let key = crate::shortcuts::shortcut_of(&app.ui.settings.keymap, "file.addPhotos")
        .map(|sc| crate::menubar::shortcut_text(sc, ui.ctx().os() == egui::os::OperatingSystem::Mac));
    let mut b = Button::new(label.to_owned())
        .painted(if actions.add.width() < 80.0 { "+".into() } else { format!("+ {label}") })
        .id(egui::Id::unique(("workspace-switcher", "library.add")))
        .enabled(app.ui.dialog.is_none() && crate::menus::ui_enabled(app, "file.addPhotos"))
        .variant(REVIEW_FINISH_LOOK)
        .size(craft::theme::ControlSize::Md);
    if let Some(hint) = key {
        b = b.description(hint);
    }
    let shown = b.show_at(ui, actions.add);
    crate::widgets::register_response("icon:import", shown.response.rect, &shown.response);
    if shown.clicked()
        && let Err(e) = app.run("file.addPhotos", json!({}))
    {
        app.toast_error(ui.ctx(), e);
    }
}

pub(crate) fn show_title(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    let t = Tokens::get(ui.ctx());
    let shell = ShellPalette::current(ui.ctx());
    let is_review = review(app);
    let quiet_library = library_reference(app, ui.ctx());
    let quiet = is_review || quiet_library;
    app.shell_nav.review_search_open = is_review && review_search_active(app, ui.ctx());
    let left = if quiet && !app.integrated_titlebar { 24 } else { left_reserve(app) };
    let right = if quiet { 24 } else { 12 };
    let sheet = app.integrated_titlebar && !app.window_is_fullscreen && app.ui.dialog.is_some();
    let slot = sheet.then(|| ui.ctx().layer_painter(ui.layer_id()).add(egui::Shape::Noop));
    let fill = if sheet { egui::Color32::TRANSPARENT } else { shell.chrome };
    let panel = egui::Panel::top("top_bar")
        .exact_size(title_height(app, ui.ctx()))
        .frame(egui::Frame::NONE.fill(fill).inner_margin(egui::Margin { left, right, top: 0, bottom: 0 }))
        .show(ui, |ui| {
            let full = ui.max_rect();
            let bar = Rect::from_min_max(pos2(full.left() - f32::from(left), full.top()), pos2(full.right() + f32::from(right), full.bottom()));
            if app.integrated_titlebar {
                window_handle(ui, bar);
            }
            scoped_title(ui, full, "unified-task-toolbar", quiet, |ui| {
                if app.integrated_titlebar && title_pointer_covered(ui.ctx(), bar) {
                    ui.disable();
                }
                crate::widgets::announce_region_at(ui, egui::accesskit::Role::Toolbar, crate::i18n::tr("Workspaces"), full);
                if is_review {
                    draw_review_title(app, ui, full);
                    return;
                }
                if quiet_library && draw_library_title(app, ui, full) {
                    return;
                }
                let plan = toolbar_layout(app, ui);
                let mut row = Row::new(ui, full);
                // These are the existing actual sidebar and Back commands,
                // not second task selectors. Forward was a disabled placeholder.
                let sidebar = crate::docking::sidebar_visible_for_toggle(app);
                draw_icon_command(
                    app,
                    ui,
                    row.take(HIT, HIT),
                    TitleIconCommand { id: "sidebar", icon: Icon::Sidebar, tip: "Show/hide My Photos panel", command: "view.leftPanel" },
                    sidebar,
                );
                if plan.back {
                    draw_icon_command(
                        app,
                        ui,
                        row.take(HIT, HIT),
                        TitleIconCommand { id: "back", icon: Icon::Back, tip: "Back", command: "view.back" },
                        false,
                    );
                }
                if plan.wordmark > 0.0 {
                    let r = row.take(plan.wordmark, 32.0);
                    ui.painter().text(r.center(), Align2::CENTER_CENTER, lightcraft_engine::product::NAME, t.semibold(18.0), shell.text);
                }
                for (i, (id, label, tip, task)) in crate::shell_nav::TASKS.into_iter().enumerate() {
                    crate::shell_nav::task_button(app, ui, row.take(plan.modes[i], 36.0), id, label, tip, Some(task));
                }
                crate::shell_nav::task_button(app, ui, row.take(plan.modes[3], 36.0), "archive.open", "Archive", crate::shell_nav::ARCHIVE_TIP, None);
                if plan.menu_here {
                    menu_in_rect(app, ui, row.take(plan.menu, 36.0));
                }
                if !plan.aux_below {
                    draw_aux(app, ui, &t, &plan, &mut row);
                }
            });
            if quiet {
                ui.ctx()
                    .layer_painter(ui.layer_id())
                    .line_segment([bar.left_bottom() - vec2(0.0, 0.5), bar.right_bottom() - vec2(0.0, 0.5)], egui::Stroke::new(1.0, shell.divider));
            }
        });
    if let Some(slot) = slot {
        ui.ctx().layer_painter(ui.layer_id()).set(slot, egui::Shape::rect_filled(panel.response.rect, 0.0, shell.chrome));
    }
}

fn menu_in_rect(app: &mut LightcraftApp, ui: &mut egui::Ui, room: Rect) {
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(room).layout(egui::Layout::left_to_right(egui::Align::Center)));
    child.set_clip_rect(ui.clip_rect().intersect(room));
    crate::menubar::show_in_window(app, &mut child, room.width());
}

struct TitleIconCommand {
    id: &'static str,
    icon: Icon,
    tip: &'static str,
    command: &'static str,
}

fn draw_icon_command(app: &mut LightcraftApp, ui: &mut egui::Ui, rect: Rect, spec: TitleIconCommand, selected: bool) {
    let TitleIconCommand { id, icon, tip, command } = spec;
    let mut child =
        ui.new_child(egui::UiBuilder::new().id_salt(("title-icon", id)).max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
    child.set_clip_rect(ui.clip_rect().intersect(rect));
    if icon_button(&mut child, id, icon, rect.size(), selected, true, tip).clicked()
        && let Err(e) = app.run(command, json!({}))
    {
        app.toast_error(ui.ctx(), e);
    }
}

fn draw_aux(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, plan: &ToolbarLayout, row: &mut Row) {
    use craft::ui::buttons::Button;
    use craft::ui::contract::Trigger;
    use craft::ui::menu::{Menu, MenuItem};
    let sr = row.take(plan.search, 32.0);
    search_field(app, ui, t, sr);
    filter_button(app, ui, t, row.take(HIT, HIT));
    let add_label = crate::i18n::tr("Import Photos…");
    let add_hint = crate::shortcuts::shortcut_of(&app.ui.settings.keymap, "file.addPhotos")
        .map(|sc| crate::menubar::shortcut_text(sc, ui.ctx().os() == egui::os::OperatingSystem::Mac));
    let add_tip = add_hint.as_ref().map_or_else(|| add_label.to_owned(), |key| format!("{add_label} ({key})"));
    let mut add_button = Button::new(add_label.to_owned())
        .painted(crate::i18n::tr("Add").to_owned())
        .tight()
        .id(egui::Id::unique(("top", "import")))
        .tooltip(add_tip)
        .variant(craft::theme::Variant::SECONDARY);
    if let Some(hint) = add_hint {
        add_button = add_button.description(hint);
    }
    let add = add_button.show_at(ui, row.take(plan.add, row.room.height().min(36.0)));
    crate::widgets::register_response("icon:import", add.response.rect, &add.response);
    if add.clicked()
        && let Err(e) = app.run("file.addPhotos", json!({}))
    {
        app.toast_error(ui.ctx(), e);
    }
    if plan.warning
        && let Some((n, e)) = app.session.unsaved()
    {
        let r = row.take(HIT, HIT);
        let (_, live) = bar_icon(ui, r, ("top", "cloud"), "icon:cloud", Icon::Cloud, 18, t.caution, t.caution, &unsaved_tip(n, e));
        if live {
            let at = r.right_top() + vec2(-5.0, 6.0);
            ui.painter().circle_filled(at, 6.0, t.reject);
            ui.painter().text(at, Align2::CENTER_CENTER, "!", t.semibold(9.5), t.canvas);
            register(ui, "indicator:unsaved", r);
        }
    }
    if plan.appearance {
        let r = row.take(HIT, HIT);
        appearance_button(app, ui, t, r, r.center().x);
    }
    let more = Button::new(crate::i18n::tr("More").to_owned())
        .tight()
        .id(egui::Id::unique(("top", "more-actions")))
        .description(crate::i18n::tr("Appearance, export, activity and help"))
        .variant(craft::theme::Variant::GHOST)
        .show_at(ui, row.take(plan.more, row.room.height().min(36.0)));
    crate::widgets::register_response("workspace:actions", more.response.rect, &more.response);
    let mut command = None;
    let mut hide_controls = false;
    Menu::new(crate::i18n::tr("More")).id_salt("shell-actions").opened_by(&more.response, Trigger::Click).show(ui, |ui, _| {
        if app.shell_nav.library_controls_open && app.ui.workstation() == crate::state::Workstation::Library {
            let row = MenuItem::new(crate::i18n::tr("Hide extra Library controls")).id_salt("hide-library-controls").show(ui);
            if !ui.is_sizing_pass() && !craft::ui::runtime::measure::active(ui.ctx()) {
                crate::widgets::register_response("shell-action:hide-library-controls", row.response.rect, &row.response);
                hide_controls = row.ran;
            }
        }
        for (id, label) in [
            ("view.appearance", "Appearance Mode"),
            ("app.settings", "Appearance Settings…"),
            ("dialog.export", "Export…"),
            ("panel.activity", "Activity"),
            ("app.shortcuts", "Keyboard Shortcuts"),
            ("view.back", "Back"),
        ] {
            let item = MenuItem::new(crate::i18n::tr(label).to_owned()).id_salt(id).enabled(crate::menus::ui_enabled(app, id)).show(ui);
            if !ui.is_sizing_pass() && !craft::ui::runtime::measure::active(ui.ctx()) {
                crate::widgets::register_response(format!("shell-action:{id}"), item.response.rect, &item.response);
                if item.ran {
                    command = Some(id);
                }
            }
        }
    });
    if hide_controls {
        app.shell_nav.library_controls_open = false;
        ui.ctx().request_repaint();
    }
    if let Some(id) = command {
        let params = if id == "app.settings" { json!({"tab":"interface"}) } else { json!({}) };
        if let Err(e) = crate::menubar::run_item(app, id, params) {
            app.toast_error(ui.ctx(), e);
        }
    }
}

/// When the host menu or search cannot fit, reserve an actual measured second
/// row rather than an overlapping absolute coordinate or a clipped task.
fn secondary_row(app: &mut LightcraftApp, ui: &mut egui::Ui, plan: &ToolbarLayout) {
    let menu = !app.native_menu && !plan.menu_here;
    if !menu && !plan.aux_below {
        return;
    }
    let height = if plan.aux_below { AUX_ROW } else { 26.0 };
    let (outer, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), egui::Sense::hover());
    ui.painter().rect_filled(outer, 0.0, ShellPalette::current(ui.ctx()).chrome);
    let room = outer.shrink2(vec2(10.0, 0.0));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(room).layout(egui::Layout::top_down(egui::Align::Min)));
    child.set_clip_rect(ui.clip_rect().intersect(room));
    scoped_title(&mut child, room, "supplemental-toolbar", false, |ui| {
        let mut row = Row::new(ui, room);
        if menu {
            let width = if plan.aux_below { 48.0 } else { plan.menu.min(room.width()) };
            menu_in_rect(app, ui, row.take(width, height));
        }
        if plan.aux_below {
            let mut inner = ToolbarLayout {
                search: plan
                    .search
                    .min((room.width() - row.cursor - HIT - plan.add - plan.more - GAP * 4.0 - if plan.warning { HIT + GAP } else { 0.0 }).max(64.0)),
                ..*plan
            };
            inner.appearance = false;
            draw_aux(app, ui, &Tokens::get(ui.ctx()), &inner, &mut row);
        }
    });
}

/// An empty SDK content slot retains its old measured height. Only reserve
/// Review context when it actually has supplemental controls, search or a warning.
pub(crate) fn context_row_needed(app: &LightcraftApp, ui: &egui::Ui) -> bool {
    if library_reference(app, ui.ctx()) {
        return crate::search_assist::visible_for_frame(app, ui.ctx())
            || !lightcraft_catalog::search::problems(&app.session.filter.text).is_empty()
            || app.library_problem.as_ref().is_some_and(|p| p.dismissed);
    }
    if !review(app) {
        return true;
    }
    review_search_active(app, ui.ctx())
        || !lightcraft_catalog::search::problems(&app.session.filter.text).is_empty()
        || app.library_problem.as_ref().is_some_and(|p| p.dismissed)
}

/// Full-width content-height source, search assistance and diagnostics;
/// the frozen Review owns its existing run header and does not get a
/// second generic source/count header.
pub(crate) fn show_below_title(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    let t = Tokens::get(ui.ctx());
    if review(app) {
        // Find remains available from the actual Edit menu and Cmd-F. It
        // reserves real space only for a live search interaction, then
        // leaves the stage quiet again.
        if review_search_active(app, ui.ctx()) {
            let (outer, _) = ui.allocate_exact_size(vec2(ui.available_width(), AUX_ROW), egui::Sense::hover());
            ui.painter().rect_filled(outer, 0.0, ShellPalette::current(ui.ctx()).chrome);
            let room = outer.shrink2(vec2(24.0, 0.0));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(room).layout(egui::Layout::top_down(egui::Align::Min)));
            child.set_clip_rect(ui.clip_rect().intersect(room));
            scoped_title(&mut child, room, "review-find-row", true, |ui| {
                let mut row = Row::new(ui, room);
                search_field(app, ui, &t, row.take((room.width() - HIT - GAP).clamp(64.0, 340.0), 32.0));
                filter_button(app, ui, &t, row.take(HIT, HIT));
            });
            crate::search_assist::show(app, ui);
        }
    } else if library_reference(app, ui.ctx()) {
        crate::search_assist::show(app, ui);
    } else {
        let plan = toolbar_layout(app, ui);
        secondary_row(app, ui, &plan);
        crate::shell_nav::show(app, ui);
        crate::search_assist::show(app, ui);
    }

    if let Some(problem) = lightcraft_catalog::search::problems(&app.session.filter.text).first() {
        let problem = search_problem_in_words(problem);
        let message = crate::i18n::tr_format!("Search problem: {problem}", problem = problem);
        egui::Frame::NONE
            .fill(t.chrome)
            .inner_margin(egui::Margin::symmetric(craft::theme::Space::S12.px() as i8, craft::theme::Space::S4.px() as i8))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                let r = ui.add(
                    egui::Label::new(egui::RichText::new(message).font(Tokens::role(ui, craft::theme::TypeRole::Caption)).color(t.text))
                        .wrap()
                        .selectable(false),
                );
                register(ui, "label:searchProblem", r.rect);
                crate::widgets::announce_live(&r);
            });
    }
}

/// Translate the structured diagnostic at the UI boundary, rather than just its prefix.
fn search_problem_in_words(problem: &lightcraft_catalog::search::Problem) -> String {
    use lightcraft_catalog::search::What;
    match &problem.what {
        What::UnknownField { name, closest: Some(closest) } => crate::i18n::tr_format!(
            "There is no search field called “{name}”. Did you mean “{closest}:”? To search for the text itself, put it in quotes.",
            name = name,
            closest = closest
        ),
        What::UnknownField { name, closest: None } => {
            crate::i18n::tr_format!("There is no search field called “{name}”. To search for the text itself, put it in quotes.", name = name)
        }
        What::BadValue { field, value, expected } => crate::i18n::tr_format!(
            "“{field}:” can't be “{value}”. Use {expected}.",
            field = field,
            value = value,
            expected = crate::i18n::tr(expected)
        ),
        What::NoValue { field, expected } => {
            crate::i18n::tr_format!("“{field}:” needs a value: {expected}.", field = field, expected = crate::i18n::tr(expected))
        }
    }
}

/// The centred search field: the framework's search field (glyph, placeholder, clear part, focus ring).
/// The library filters as the text changes.
fn search_field(app: &mut LightcraftApp, ui: &mut egui::Ui, _t: &Tokens, sr: Rect) {
    use craft::ui::contract::{Bind, Props as _, Show as _};
    if std::mem::take(&mut app.ui.focus_search) {
        crate::text_field::focus(ui.ctx(), "field:search");
    }
    let before = app.ui.search.clone();
    let carrying = app.ui.dragging_photos.is_some() && ui.input(|i| i.pointer.primary_down());
    let label = if library_reference(app, ui.ctx()) { "Find photographs" } else { "Search Photos" };
    let placeholder = if library_reference(app, ui.ctx()) { "Find photographs…" } else { label };
    let (shown, record) = craft::ui::runtime::inspect::record(ui, crate::text_field::id("field:search").with("inspect"), |ui| {
        let mut field = craft::ui::text::TextField::search(crate::i18n::tr(label), Bind::bound(&mut app.ui.search))
            .id(crate::text_field::id("field:search"))
            .placeholder(crate::i18n::tr(placeholder))
            .tooltip(crate::i18n::tr("Use keyword:Travel to find Travel and its subkeywords, or -keyword:Travel to exclude them.").to_owned())
            .limit(None);
        // A right-click while photos are carried (the primary button held) opens no Cut / Copy / Paste menu: the
        // field's own menu is asked for and none is given.
        if carrying {
            field = field.own_context_menu();
        }
        field.show_at(ui, sr)
    });
    crate::text_field::register_field(ui, "field:search", &shown.response, record.as_deref());
    // Escape (which clears the text) and Return leave the field, so the next key is a shortcut again. An Escape in the
    // empty field is one the field leaves untaken (it goes on to the host): it lets go of the field too, and does
    // nothing else.
    let field = crate::text_field::id("field:search");
    let left_escape = !shown.escaped && crate::shortcuts::take_focused_cancel(ui.ctx(), |rec| rec.stop.id == field || rec.stop.root == field);
    if shown.submitted {
        crate::search_assist::remember(app);
    }
    if shown.escaped || shown.submitted || left_escape {
        crate::text_field::blur(ui.ctx(), "field:search");
    }
    if app.ui.search != before {
        let q = app.ui.search.clone();
        let _ = app.run("library.filter", json!({"text": q}));
    }
}

/// The filter icon beside the search field, with the active-filter badge.
fn filter_button(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, fr: Rect) {
    let filtering = app.session.filter != Default::default() || app.ui.filter_bar;
    // badge: how many filters are on, even with the filter bar closed
    let active = lightcraft_engine::filter_chips(&app.session.filter, &app.session.catalog).len();
    let tip = if active > 0 {
        crate::i18n::tr_format!("Filter bar — {active} active filter{}", if active == 1 { "" } else { "s" }, active = active)
    } else {
        crate::i18n::tr("Filter bar").into()
    };
    let accent = if filtering { Some(t.accent) } else { None };
    let (fresp, live) =
        bar_icon(ui, fr, ("top", "filter"), "icon:filter", Icon::Filter, 16, accent.unwrap_or(t.icon), accent.unwrap_or(t.text), &tip);
    if live && active > 0 {
        let c = fr.right_top() + vec2(-3.0, 8.0);
        ui.painter().circle_filled(c, 7.0, t.accent);
        // drawn inside a 14 pt badge: an exact size, not a type role
        ui.painter().text(c, Align2::CENTER_CENTER, active.to_string(), t.semibold(9.5), t.canvas);
    }
    if fresp.is_some_and(|r| craft::ui::contract::clicked(&r)) && !crate::shell_nav::navigation_blocked(app, "view.filterBar") {
        let _ = app.run("view.filterBar", json!({}));
    }
}

/// A top-bar icon on the framework's icon button: LightCraft's own vector artwork inside the SDK's face, so sensing,
/// keyboard activation, focus ring and accessibility come from the framework. `rest` and `hover` are the ink colours.
/// Returns the response (`None` while only measuring) and whether the pass is a live one.
#[allow(clippy::too_many_arguments)]
fn bar_icon(
    ui: &mut egui::Ui,
    rect: Rect,
    id: (&str, &str),
    automation: &str,
    icon: Icon,
    side: u8,
    rest: egui::Color32,
    hover: egui::Color32,
    tip: &str,
) -> (Option<egui::Response>, bool) {
    use craft::ui::buttons::IconButton;
    use craft::ui::contract::{Props as _, Show as _};
    use craft::ui::primitives::IconSpec;

    let id = egui::Id::unique(id);
    let tip = crate::i18n::tr(tip);
    let (label, hint) = split_key_hint(tip);
    // egui resolves hover from the prior pass's geometry before drawing this pass.
    let hovered = ui.ctx().read_response(id).is_some_and(|r| r.hovered());
    let glyph = BarGlyph { icon, ink: if hovered { hover } else { rest }, side };
    let mut button = IconButton::new(IconSpec::glyph(&glyph)).id(id).label(label.to_owned());
    if !tip.is_empty() {
        button = button.tooltip(tip.to_owned());
    }
    if let Some(hint) = hint {
        button = button.description(hint.to_owned());
    }
    let shown = button.show_at(ui, rect);
    if ui.is_sizing_pass() || craft::ui::runtime::measure::active(ui.ctx()) {
        return (None, false);
    }
    crate::widgets::register_response(automation, rect, &shown.response);
    (Some(shown.response), true)
}

/// A tooltip that ends in its key hint ("Import Photos… (⌘⇧I)") is a label and a hint; the label is the accessible
/// name and the hint its description. The Japanese and Traditional Chinese catalogs use full-width brackets.
fn split_key_hint(tip: &str) -> (&str, Option<&str>) {
    let split =
        tip.strip_suffix(')').and_then(|body| body.rsplit_once(" (")).or_else(|| tip.strip_suffix('）').and_then(|body| body.rsplit_once('（')));
    let Some((label, hint)) = split else { return (tip, None) };
    let label = label.trim_end();
    if label.is_empty() || hint.is_empty() { (tip, None) } else { (label, Some(hint)) }
}

/// LightCraft's original vector artwork at its own point size; the SDK owns the button and its focus ring.
#[derive(craft::ui::contract::MemoProps)]
struct BarGlyph {
    icon: Icon,
    ink: egui::Color32,
    side: u8,
}

impl craft::ui::primitives::Glyph for BarGlyph {
    fn paint(&self, painter: &egui::Painter, _: &craft::ui::style::UiTokens, rect: Rect, _: egui::Color32, _: bool) {
        paint(painter, Rect::from_center_size(rect.center(), vec2(f32::from(self.side), f32::from(self.side))), self.icon, self.ink);
    }
}

/// The appearance icon at `x`, with its theme-favourites menu.
fn appearance_button(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens, full: Rect, x: f32) {
    use craft::ui::buttons::IconButton;
    use craft::ui::contract::{Bind, Props as _, Show as _, ShowContainer as _};
    use craft::ui::menu::{Menu, MenuItem};
    use craft::ui::primitives::IconSpec;

    let (icon, mode) = appearance_icon(app.ui.settings.appearance_mode);
    let r = Rect::from_center_size(pos2(x, full.center().y), vec2(28.0, 28.0));
    let id = egui::Id::unique(("top", "appearance"));
    let tip = format!("{}: {}", crate::i18n::tr("Appearance Mode"), crate::i18n::tr(mode));
    // egui resolves hover from the prior pass's geometry before drawing this pass.
    let hovered = ui.ctx().read_response(id).is_some_and(|r| r.hovered());
    let glyph = BarGlyph { icon, ink: if hovered { t.text } else { t.icon }, side: 18 };
    let anchor = IconButton::new(IconSpec::glyph(&glyph)).id(id).label(tip.clone()).tooltip(tip).show_at(ui, r);
    if ui.is_sizing_pass() || craft::ui::runtime::measure::active(ui.ctx()) {
        return;
    }
    let resp = &anchor.response;
    crate::widgets::register_response("icon:appearance", r, resp);
    // SDK primary activation includes keyboard and accessibility. Its rewritten CLICKED flag
    // is not egui's secondary-click flag. Read the *same* registered widget for that verdict;
    // this does not create another hit target or consume/replay an event.
    let secondary = ui.ctx().read_response(id).is_some_and(|raw| raw.enabled() && raw.secondary_clicked());
    let primary = anchor.clicked();
    if primary {
        let _ = app.run("view.appearance", json!({}));
    }
    let enabled = ui.is_enabled();
    let key = resp.id.with("appearance-menu-open");
    let mut open = ui.ctx().data(|data| data.get_temp::<bool>(key)).unwrap_or(false);
    // Only a click won by the icon may open the menu, not an arbitrary release over it.
    // The menu and its opener now share the SDK focus registry.
    if secondary && crate::widgets::carrying(ui.ctx()) {
        return;
    }
    if secondary && enabled {
        open = true;
    } else if primary {
        open = false;
    }
    let shown = Menu::context(crate::i18n::tr("Appearance Mode").to_owned(), resp).id_salt("appearance-context").open(Bind::bound(&mut open)).show(
        ui,
        |ui, _| {
            let live = !ui.is_sizing_pass() && !craft::ui::runtime::measure::active(ui.ctx());
            let row = MenuItem::new(crate::i18n::tr("Appearance Settings…").to_owned()).id_salt("menu:appearanceSettings").enabled(enabled).show(ui);
            if live {
                crate::widgets::register_response("menu:appearanceSettings", row.response.rect, &row.response);
                if row.ran {
                    let _ = app.run("app.settings", json!({"tab": "interface"}));
                }
            }
            let favorites = &app.ui.settings.favorite_themes;
            let selected = app.ui.settings.theme(app.system_theme(ui.ctx()));
            let mut choice = None;
            for dark in [false, true] {
                let mut first = true;
                for kind in crate::theme::ThemeKind::ALL.iter().filter(|kind| kind.is_dark() == dark && favorites.iter().any(|id| id == kind.id())) {
                    if first {
                        craft::ui::display::Divider::horizontal().show(ui);
                        first = false;
                    }
                    let id = format!("menu:themeFavorite-{}", kind.id());
                    let row =
                        MenuItem::new(crate::i18n::tr(kind.label()).to_owned()).id_salt(kind.id()).check(selected == *kind).enabled(enabled).show(ui);
                    if live {
                        crate::widgets::register_response(id, row.response.rect, &row.response);
                        if row.ran {
                            choice = Some(kind.id());
                        }
                    }
                }
            }
            if let Some(theme) = choice {
                let _ = app.run("view.theme", json!({"theme": theme}));
            }
        },
    );
    ui.ctx().data_mut(|data| {
        if open && shown.output.closed.is_none() {
            data.insert_temp(key, true);
        } else {
            data.remove::<bool>(key);
        }
    });
}

/// The appearance button's icon and the mode's name for its tooltip.
pub fn appearance_icon(mode: crate::state::AppearanceMode) -> (Icon, &'static str) {
    use crate::state::AppearanceMode;
    match mode {
        AppearanceMode::Auto => (Icon::Monitor, "Sync with System"),
        AppearanceMode::Light => (Icon::Sun, "Light Mode"),
        AppearanceMode::Dark => (Icon::Moon, "Dark Mode"),
    }
}

/// Tooltip for the warning cloud icon: `n` changes held in memory because saving failed with `e`.
fn unsaved_tip(n: usize, e: &str) -> String {
    let s = crate::i18n::plural_s(n);
    let it = if n == 1 { "it" } else { "them" };
    crate::i18n::tr_format!(
        "{n} change{} saved in memory but not written to disk: {e}\nLightCraft retries automatically; quitting now would lose {}.",
        s,
        it,
        e = e,
        n = n
    )
}

#[cfg(test)]
#[path = "appearance_settings_menu_port_tests.rs"]
mod appearance_settings_menu_port_tests;
