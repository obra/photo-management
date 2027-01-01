//! Wide Review's editorial worktable. The same real frozen-run commands,
//! photo presentation and inspection routes own all actions; the shell and
//! compact paths are independent. Measure visual roles against the delivered
//! Review design, not an unrelated photograph.
use super::{Mode, Snapshot, Why, action, back, commit_return, keys, mode, release_pointer_focus, shortcut, wide_child};
use crate::{
    LightcraftApp,
    i18n::tr,
    icons::{Icon, paint},
    theme::{ShellPalette, Tokens},
};
use egui::{Color32, Rect, RichText, Stroke, StrokeKind, Ui, pos2, vec2};
use serde_json::json;

#[derive(Clone, Copy)]
enum Face {
    Ghost,
    Title,
    Fill,
    Primary,
}

struct Control<'a> {
    id: &'a str,
    text: &'a str,
    spoken: &'a str,
    key: &'a str,
    icon: Option<Icon>,
    face: Face,
}

fn button(ui: &mut Ui, rect: Rect, spec: Control<'_>) -> egui::Response {
    let p = ShellPalette::current(ui.ctx());
    // A real egui Button owns pointer, tab/Enter, and accessibility. Paint
    // its editorial face rather than the platform's default button frame.
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(("review-control", spec.id))
            .max_rect(rect)
            .layout(egui::Layout::centered_and_justified(egui::Direction::TopDown)),
    );
    child.shrink_clip_rect(rect);
    let r = child.add(egui::Button::new("").frame(false).min_size(rect.size()));
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, r.enabled(), spec.spoken));
    crate::widgets::screen_reader_name(ui.ctx(), r.id, spec.spoken);
    let primary = matches!(spec.face, Face::Primary);
    let fill = if primary {
        p.accent
    } else if r.is_pointer_button_down_on() {
        p.pressed
    } else if r.hovered() {
        p.hover
    } else if matches!(spec.face, Face::Fill) {
        p.field
    } else {
        Color32::TRANSPARENT
    };
    let ink = if primary {
        p.on_accent
    } else if matches!(spec.face, Face::Ghost) {
        p.muted
    } else {
        p.text
    };
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(rect, 6.0, fill);
    if !matches!(spec.face, Face::Ghost | Face::Title) && !primary {
        painter.rect_stroke(rect, 6.0, Stroke::new(1.0, p.divider), StrokeKind::Inside);
    }
    if r.has_focus() {
        painter.rect_stroke(rect, 6.0, Stroke::new(2.0, p.focus), StrokeKind::Inside);
    }
    // Small text-only controls share a real hit with their actual keychip.
    // Reduce internal padding rather than clipping ordinary Keys/Scope text.
    let compact_text = matches!(spec.id, "scope" | "hints");
    let pad = if matches!(spec.face, Face::Ghost | Face::Title) {
        6.0
    } else if compact_text {
        8.0
    } else {
        12.0
    };
    let mut x = rect.left() + pad;
    if let Some(icon) = spec.icon {
        let icon_rect = Rect::from_center_size(pos2(if spec.text.is_empty() { rect.center().x } else { x + 7.0 }, rect.center().y), vec2(15.0, 15.0));
        paint_review_icon(&painter, icon_rect, icon, ink);
        x += 21.0;
    }
    let mut right = rect.right() - pad;
    if !spec.key.is_empty() {
        let font = Tokens::get(ui.ctx()).font(10.0);
        let key = painter.layout_no_wrap(spec.key.to_owned(), font, ink);
        let w = (key.size().x + 10.0).max(20.0);
        let chip = Rect::from_center_size(pos2(right - w * 0.5 + 3.0, rect.center().y), vec2(w, 20.0));
        painter.rect_filled(chip, 4.0, if primary { p.accent } else { p.control });
        painter.rect_stroke(chip, 4.0, Stroke::new(1.0, if primary { p.on_accent.gamma_multiply(0.55) } else { p.edge }), StrokeKind::Inside);
        painter.galley(chip.center() - key.size() * 0.5, key, ink);
        right = chip.left() - if compact_text { 4.0 } else { 7.0 };
    }
    if !spec.text.is_empty() {
        let t = Tokens::get(ui.ctx());
        let mut font = if primary || matches!(spec.face, Face::Title) || spec.id == "keep" { t.semibold(13.0) } else { t.font(13.0) };
        if compact_text && painter.layout_no_wrap(spec.text.to_owned(), font.clone(), ink).size().x > right - x {
            // Tight matte or a longer real scope label: keep the control
            // and binding, fitting the text before last-resort ellipsis.
            font.size = 11.5;
        }
        let galley = crate::widgets::one_line(&painter, spec.text, font, ink, right - x);
        painter.galley(pos2(x, rect.center().y - galley.size().y * 0.5), galley, ink);
    }
    let r = r.on_hover_text(spec.spoken);
    crate::widgets::register_response(format!("cull:{}", spec.id), r.rect, &r);
    r
}

fn route(app: &mut LightcraftApp, ui: &mut Ui, rect: Rect, id: &str, label: &str, icon: Option<Icon>, face: Face) {
    let full = format!("cullView.{id}");
    let key = shortcut(app, &full);
    let spoken = if key.is_empty() { tr(label).to_owned() } else { format!("{} ({key})", tr(label)) };
    if release_pointer_focus(&button(ui, rect, Control { id, text: tr(label), spoken: &spoken, key: "", icon, face })).clicked() {
        let _ = keys::run(app, &full);
    }
}

pub(super) fn header(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot) {
    let p = ShellPalette::current(ui.ctx());
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), egui::Sense::hover());
    let at = |x: f32, w: f32| Rect::from_min_size(pos2(x, row.top()), vec2(w, 30.0));
    let r = button(
        ui,
        at(row.left() + 18.0, 24.0),
        Control { id: "back", text: "", spoken: tr("Back to grid (Esc)"), key: "", icon: Some(Icon::ChevronLeft), face: Face::Ghost },
    );
    if release_pointer_focus(&r).clicked() {
        app.cull_view.mode = Mode::Stage;
        back(app);
    }
    // Only the source title may elide. The exact position in a long run
    // is essential, so size it from the actual font and keep its right
    // anchor beside the group provenance badge.
    let group_label = format!("{} {} {} {}", tr("Group"), s.pos.stop, tr("of"), s.pos.stops);
    let group_width =
        (ui.painter().layout_no_wrap(group_label.clone(), Tokens::get(ui.ctx()).semibold(13.0), p.text).size().x + 14.0).ceil().max(104.0);
    let group_rect = at(row.center().x - 4.0 - group_width, group_width);
    let source_width = (group_rect.left() - row.left() - 57.0).max(1.0).min(row.width() * 0.32);
    let companion = super::companion_decisions(app, lightcraft_catalog::PhotoId(s.target.photo));
    // Matching files get one quiet header label in *both* wide layouts;
    // the title alone may elide to reserve room. The separate dock warning
    // remains authoritative for different physical decisions.
    let pair_label = "RAW+JPEG/HEIF";
    let pair_width = if companion == Some(false) {
        (ui.painter().layout_no_wrap(pair_label.to_owned(), Tokens::get(ui.ctx()).font(11.0), p.muted).size().x + 8.0)
            .ceil()
            .min((source_width - 8.0).max(0.0))
    } else {
        0.0
    };
    let title_width = (source_width - pair_width - if pair_width > 0.0 { 7.0 } else { 0.0 }).max(1.0);
    let source_rect = at(row.left() + 45.0, title_width);
    let mut source = wide_child(ui, "review-source", source_rect, egui::Layout::left_to_right(egui::Align::Center));
    // Run-wide visibility and current-group scope are distinct. Keep the
    // complete run count on the real source label for assistive technology
    // even though the quiet header moves its visible duplicate into More.
    let account = format!("{} {} · {} {}", s.shown, tr("shown"), s.counts.photos.saturating_sub(s.shown), tr("hidden"));
    let mut source_label = format!("{} · {account}", s.name);
    if let Some(mixed) = companion {
        source_label.push_str(" · ");
        source_label.push_str(tr(if mixed { "RAW+JPEG/HEIF · Mixed decisions" } else { "RAW+JPEG/HEIF · One exposure" }));
    }
    let source_response =
        source.add(egui::Label::new(RichText::new(&s.name).size(13.0).strong().color(p.text)).truncate()).on_hover_text(&source_label);
    crate::widgets::screen_reader_name(source.ctx(), source_response.id, &source_label);
    if pair_width > 0.0 {
        let mut pairing =
            wide_child(ui, "review-paired-exposure", at(source_rect.right() + 7.0, pair_width), egui::Layout::left_to_right(egui::Align::Center));
        let spoken = tr("RAW+JPEG/HEIF · One exposure");
        let r = pairing
            .add(egui::Label::new(RichText::new(pair_label).font(Tokens::get(ui.ctx()).font(11.0)).color(p.muted)).truncate())
            .on_hover_text(format!(
                "{spoken}. {}",
                tr("Both originals are retained. Mixed file decisions are not changed automatically; inspect individual files in Reads.")
            ));
        crate::widgets::screen_reader_name(pairing.ctx(), r.id, spoken);
        crate::widgets::register_response("cull:companions", r.rect, &r);
    }
    let current = s.pos.stop.saturating_sub(1);
    let n = app.session.cull_run.as_ref().map_or(0, |c| c.run().stops().frames(current).len());
    let spoken = format!("{} {} · {n} {} · {group_label}", tr("Stop"), s.pos.stop, tr(if n == 1 { "photo" } else { "photos" }));
    let id = format!("stop:{}", s.pos.stop);
    let r = button(ui, group_rect, Control { id: &id, text: &group_label, spoken: &spoken, key: "", icon: None, face: Face::Title });
    crate::widgets::announce_cell(&r, &spoken, true);
    if release_pointer_focus(&r).clicked() {
        action(app, "cull.go", json!({"stop":current}));
    }
    let reason = match s.why {
        Why::Burst => "Inferred time group",
        Why::Bracket => "Exposure bracket",
        Why::LookAlike => "Look-alike group",
        Why::ByHand => "Manual group",
        Why::Single => "Single exposure",
    };
    let reason_rect = Rect::from_min_size(pos2(row.center().x + 7.0, row.top() + 3.0), vec2(146.0, 24.0));
    ui.painter().rect_filled(reason_rect, 4.0, p.field);
    let mut group = wide_child(ui, "review-reason", reason_rect, egui::Layout::centered_and_justified(egui::Direction::LeftToRight));
    let r = group.add(egui::Label::new(RichText::new(tr(reason)).size(11.0).color(p.muted)).truncate());
    if s.why == Why::Burst {
        let detail = tr("Inferred time group: grouped by capture timing, not a verified shutter burst");
        crate::widgets::screen_reader_name(group.ctx(), r.id, detail);
        r.on_hover_text(detail);
    }
    // A pending structural change is a single explicit action, not an
    // extra banner eating the photograph. Keep the actual refresh route.
    if s.stack_updates_ready {
        let refresh_name = format!("{} · {}", tr("Refresh stacks"), tr("Update discovered stacks, keeping decisions and your place"));
        let r = button(
            ui,
            at(reason_rect.right() + 8.0, 146.0),
            Control { id: "refresh-stacks", text: tr("Refresh stacks"), spoken: &refresh_name, key: "", icon: Some(Icon::Stack), face: Face::Fill },
        );
        if release_pointer_focus(&r).clicked() {
            action(app, "cull.refreshStacks", json!({}));
        }
    }
    let board_key = shortcut(app, "cullView.board");
    let board_name = if board_key.is_empty() { tr("Board").to_owned() } else { format!("{} ({board_key})", tr("Board")) };
    let board = button(
        ui,
        at(row.right() - 288.0, 80.0),
        Control { id: "board", text: tr("Board"), spoken: &board_name, key: "", icon: Some(Icon::Survey), face: Face::Ghost },
    );
    if release_pointer_focus(&board).clicked() {
        mode(app, Mode::Board);
    }
    route(app, ui, at(row.right() - 202.0, 94.0), "compare", "Compare", Some(Icon::Compare), Face::Ghost);
    let more = button(
        ui,
        at(row.right() - 100.0, 78.0),
        Control { id: "more", text: tr("More"), spoken: tr("More"), key: "", icon: Some(Icon::More), face: Face::Ghost },
    );
    release_pointer_focus(&more);
    egui::Popup::menu(&more).show(|ui| {
        let backlog = ui.button(tr("Backlog")).on_hover_text(tr("Open backlog"));
        crate::widgets::register_response("cull:backlog", backlog.rect, &backlog);
        if release_pointer_focus(&backlog).clicked() {
            mode(app, Mode::Backlog);
            ui.close();
        }
        ui.label(RichText::new(&account).small().color(p.muted));
        super::actions_menu_items(app, ui, s);
    });
}

/// Exact current-frame side context. The picture has already been pinned;
/// this badge says only that a real decision preview exists, never that the
/// original file is online or a full-resolution decode is ready.
pub(super) fn left_context(app: &LightcraftApp, ui: &mut Ui, s: &Snapshot, area: Rect, decision_preview: bool) {
    let p = ShellPalette::current(ui.ctx());
    let left = area.left() + 24.0;
    let line = |offset, height| Rect::from_min_size(pos2(left, area.top() + offset), vec2(205.0, height));
    let ordinal = s.frames.iter().position(|f| f.id == s.target.photo).map(|i| i + 1);
    let t = Tokens::get(ui.ctx());
    let mut context = wide_child(ui, "review-photo-context", line(27.0, 71.0), egui::Layout::top_down(egui::Align::Min));
    context.spacing_mut().item_spacing.y = 6.0;
    if let Some(n) = ordinal {
        let label = format!("{} {n} {} {} {}", tr("Frame").to_uppercase(), tr("of").to_uppercase(), s.frames.len(), tr("shown").to_uppercase());
        context.add(egui::Label::new(RichText::new(label).font(t.semibold(11.0)).color(p.muted)).truncate());
    }
    context.add(egui::Label::new(RichText::new(&s.frame_name).font(t.semibold(14.0)).color(p.text)).truncate()).on_hover_text(&s.frame_name);
    if let Some(photo) = app.session.catalog.photo(lightcraft_catalog::PhotoId(s.target.photo)) {
        let meta = if photo.width > 0 && photo.height > 0 {
            format!("{} · {} × {}", photo.format.to_uppercase(), photo.width, photo.height)
        } else {
            photo.format.to_uppercase()
        };
        context.add(egui::Label::new(RichText::new(meta).size(12.0).color(p.muted)).truncate());
    }
    let badge = Rect::from_min_size(line(100.0, 24.0).min, vec2(128.0, 24.0));
    ui.painter().rect_filled(badge, 4.0, p.field);
    ui.painter().rect_stroke(badge, 4.0, Stroke::new(1.0, p.divider), StrokeKind::Inside);
    let mut status = wide_child(ui, "review-preview-status", badge, egui::Layout::centered_and_justified(egui::Direction::LeftToRight));
    status.add(
        egui::Label::new(RichText::new(tr(if decision_preview { "Preview available" } else { "Preview loading" })).size(11.0).color(p.muted))
            .truncate(),
    );
}

pub(super) fn reads_and_zoom(app: &mut LightcraftApp, ui: &mut Ui, reads_rect: Rect, zoom_rect: Rect) {
    let spoken = format!("{} · {}", tr("Technical reads"), tr(if app.cull_view.reads { "Open" } else { "Closed" }));
    let r = button(
        ui,
        reads_rect,
        Control {
            id: "reads-toggle",
            text: tr(if reads_rect.width() < 120.0 { "Reads" } else { "Technical reads" }),
            spoken: &spoken,
            key: "",
            icon: Some(Icon::Sliders),
            face: Face::Fill,
        },
    );
    if release_pointer_focus(&r).clicked() {
        let _ = keys::run(app, "cullView.reads");
    }
    let label = tr(if app.cull_view.zoom { "Fit" } else { "100%" });
    let key = shortcut(app, "cullView.zoom");
    let r = button(ui, zoom_rect, Control { id: "zoom", text: label, spoken: label, key: &key, icon: Some(Icon::Search), face: Face::Fill });
    if release_pointer_focus(&r).clicked() {
        let _ = keys::run(app, "cullView.zoom");
    }
}

pub(super) fn right_context(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot, area: Rect) {
    let p = ShellPalette::current(ui.ctx());
    let right = area.right() - 24.0;
    let reads = Rect::from_min_size(pos2(right - 211.0, area.top() + 21.0), vec2(94.0, 35.0));
    let zoom = Rect::from_min_size(pos2(right - 111.0, area.top() + 21.0), vec2(111.0, 35.0));
    reads_and_zoom(app, ui, reads, zoom);
    let recommendation = app
        .cull_view
        .verdict
        .as_ref()
        .filter(|v| !v.early && !s.bracket && !s.implicit_protection)
        .and_then(super::reads::clear_best)
        .and_then(|i| s.frames.iter().find(|f| f.index == i))
        .map(|f| format!("{} {}", tr("Recommended frame"), f.index + 1));
    if let Some(recommendation) = recommendation {
        let rec = Rect::from_min_size(pos2(right - 205.0, reads.bottom() + 3.0), vec2(205.0, 20.0));
        let mut label = wide_child(ui, "review-recommendation", rec, egui::Layout::right_to_left(egui::Align::Center));
        label.add(egui::Label::new(RichText::new(&recommendation).size(11.0).color(p.muted)).truncate()).on_hover_text(recommendation);
    }
}

fn action_button(app: &mut LightcraftApp, ui: &mut Ui, rect: Rect, id: &str, text: &str, face: Face, icon: Option<Icon>) {
    let full = format!("cullView.{id}");
    let key = shortcut(app, &full);
    let spoken = if key.is_empty() { tr(text).to_owned() } else { format!("{} ({key})", tr(text)) };
    let r = button(ui, rect, Control { id, text: tr(text), spoken: &spoken, key: &key, icon, face });
    if release_pointer_focus(&r).clicked() {
        let _ = keys::run(app, &full);
    }
}

pub(super) fn dock(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot, area: Rect, side: bool) {
    let p = ShellPalette::current(ui.ctx());
    let y = area.bottom() - 56.0;
    let at = |x, w| Rect::from_min_size(pos2(x, y), vec2(w, 40.0));
    let keep_rect = at(area.left() + 24.0, 204.0);
    let (full_label, name) = super::keep_words(app, s);
    let blocked = super::requires_original_choice(app, s.target.photo);
    let key = if app.cull_view.armed == Some(s.target) { String::new() } else { shortcut(app, "cullView.start") };
    let suffix = format!("  {key}");
    let fallback = full_label.strip_suffix(&suffix).unwrap_or(&full_label);
    let label = match s.keep_scope {
        Some(plan) if !blocked && app.cull_view.armed != Some(s.target) && !s.bracket && plan.rejects > 0 => {
            format!("{} {}", tr("Keep this + reject"), plan.rejects)
        }
        _ => fallback.to_owned(),
    };
    let r = ui
        .push_id(super::keep_widget_key(app), |ui| {
            let face = if blocked { Face::Fill } else { Face::Primary };
            button(ui, keep_rect, Control { id: "keep", text: &label, spoken: &name, key: &key, icon: None, face })
        })
        .inner;
    if release_pointer_focus(&r).clicked() {
        commit_return(app);
    }

    let start = area.left() + 510.0 + (area.width() - 1440.0) * 0.70;
    let context = Rect::from_min_max(pos2(keep_rect.right() + 12.0, y + 1.0), pos2(start - 12.0, y + 40.0));
    keep_context(ui, s, context, side);
    action_button(app, ui, at(start, 110.0), "skip", "Skip", Face::Ghost, None);
    ui.painter().vline(start + 126.0, (y - 2.0)..=(y + 42.0), Stroke::new(1.0, p.divider));
    action_button(app, ui, at(start + 142.0, 88.0), "pick", "Pick", Face::Ghost, None);
    action_button(app, ui, at(start + 240.0, 98.0), "reject", "Reject", Face::Ghost, None);
    action_button(app, ui, at(start + 350.0, 88.0), "clear", "Clear", Face::Ghost, None);
    if !side {
        reads_and_zoom(app, ui, at(start + 448.0, 151.0), at(start + 606.0, 110.0));
    }
    // The adaptive fallback's controls need room. In a narrow wide layout
    // Keys remains the real More/keyboard route rather than overlapping Undo.
    let undo_width = 114.0;
    let undo_x = area.right() - if side { 226.0 } else { 140.0 };
    action_button(app, ui, at(undo_x, undo_width), "undo", "Undo", Face::Fill, Some(Icon::Back));
    if side {
        action_button(app, ui, at(area.right() - 98.0, 74.0), "hints", "Keys", Face::Fill, None);
    }
}

fn keep_context(ui: &mut Ui, s: &Snapshot, rect: Rect, side: bool) {
    let p = ShellPalette::current(ui.ctx());
    let mut context = wide_child(ui, "review-keep-context", rect, egui::Layout::top_down(egui::Align::Min));
    context.spacing_mut().item_spacing.y = 3.0;
    if let Some(plan) = s.keep_scope {
        let label = if let Some(reason) = plan.clock_protection {
            Some(tr(if plan.exposure_variation { "No bulk rejects" } else { super::clock_protection_context(reason) }).to_owned())
        } else if plan.exposure_variation {
            Some(
                tr(if plan.exposure_protection_uncertain {
                    "Exposure evidence uncertain · no bulk rejects"
                } else {
                    "Exposure variation · no bulk rejects"
                })
                .to_owned(),
            )
        } else {
            match (plan.also_kept, plan.left_out) {
                (0, 0) => None,
                (n, 0) => Some(format!("{n} {}", tr("Already picked"))),
                (0, n) => Some(format!("{n} {}", tr("Left out of Keep"))),
                (picked, out) => Some(format!("{picked} {} · {out} {}", tr("Already picked"), tr("Left out of Keep"))),
            }
        };
        if let Some(label) = label {
            let detail = match plan.clock_protection {
                Some(reason) if plan.exposure_variation => format!(
                    "{} {}",
                    tr(super::clock_protection_detail(reason)),
                    tr(if plan.exposure_protection_uncertain {
                        "Exposure evidence uncertain; other decisions stay unchanged."
                    } else {
                        "Exposure variation; other decisions stay unchanged."
                    })
                ),
                Some(reason) => tr(super::clock_protection_detail(reason)).to_owned(),
                None => label.clone(),
            };
            let response = context.add(egui::Label::new(RichText::new(&label).size(12.0).strong().color(p.text)).truncate()).on_hover_text(&detail);
            crate::widgets::screen_reader_name(context.ctx(), response.id, &detail);
        }
    }
    let words = tr("Reversible · no files moved or deleted");
    let second = if side { words.to_owned() } else { format!("{} · {words}", s.frame_name) };
    context.add(egui::Label::new(RichText::new(&second).size(11.0).color(p.muted)).truncate()).on_hover_text(second);
}

pub(super) fn navigation(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot, area: Rect) {
    let right = area.right() - 24.0;
    let at = |x, y, w, h| Rect::from_min_size(pos2(x, y), vec2(w, h));
    for (offset, id, icon, spoken, command) in [
        (103.0, "previous-stop", Icon::ChevronLeft, "Previous stop", "cull.previousStop"),
        (63.0, "next-stop", Icon::ChevronRight, "Next stop", "cull.nextStop"),
    ] {
        let r = button(
            ui,
            at(area.right() - offset, area.top() + 36.0, 34.0, 34.0),
            Control { id, text: "", spoken: tr(spoken), key: "", icon: Some(icon), face: Face::Fill },
        );
        if release_pointer_focus(&r).clicked() {
            action(app, command, json!({}));
        }
    }
    let key = shortcut(app, "cullView.auto");
    let r = button(
        ui,
        at(right - 100.0, area.top() + 76.0, 100.0, 30.0),
        Control {
            id: "auto",
            text: tr(if s.auto { "Auto on" } else { "Auto off" }),
            spoken: tr("Toggle auto-advance (A)"),
            key: &key,
            icon: None,
            face: Face::Fill,
        },
    );
    if release_pointer_focus(&r).clicked() {
        action(app, "cull.option", json!({"autoAdvance":!s.auto}));
    }
}
pub(super) fn scope(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot, rect: Rect) {
    let key = shortcut(app, "cullView.scope");
    let current = tr(super::scope_name(s.scope));
    let name = format!("{} · {current} · {} {} · {} {}", tr("Change what is shown"), s.frames.len(), tr("shown"), s.hidden, tr("hidden"));
    let spoken = if key.is_empty() { name } else { format!("{name} ({key})") };
    let r = button(ui, rect, Control { id: "scope", text: current, spoken: &spoken, key: &key, icon: None, face: Face::Fill });
    if release_pointer_focus(&r).clicked() {
        action(app, "cull.scope", json!({}));
    }
}

/// Editorial glyphs stay local to Review. Other application views keep their
/// established vector glyphs; every icon still belongs to a real control.
fn paint_review_icon(p: &egui::Painter, rect: Rect, icon: Icon, color: Color32) {
    let pt = |x: f32, y: f32| pos2(rect.left() + x * rect.width(), rect.top() + y * rect.height());
    let stroke = Stroke::new(1.15, color);
    match icon {
        Icon::Compare => {
            for (x0, x1) in [(0.08, 0.44), (0.56, 0.92)] {
                p.rect_stroke(Rect::from_min_max(pt(x0, 0.18), pt(x1, 0.82)), 1.0, stroke, StrokeKind::Inside);
            }
        }
        Icon::Back => {
            p.add(egui::Shape::line(vec![pt(0.14, 0.50), pt(0.38, 0.50), pt(0.62, 0.51), pt(0.80, 0.61), pt(0.88, 0.78)], stroke));
            p.add(egui::Shape::line(vec![pt(0.34, 0.28), pt(0.13, 0.50), pt(0.34, 0.72)], stroke));
        }
        _ => paint(p, rect, icon, color),
    }
}
pub(super) fn hidden_icon(p: &egui::Painter, rect: Rect, color: Color32) {
    let pt = |x: f32, y: f32| pos2(rect.left() + x * rect.width(), rect.top() + y * rect.height());
    let stroke = Stroke::new(1.2, color);
    p.add(egui::Shape::line(
        vec![
            pt(0.08, 0.50),
            pt(0.23, 0.32),
            pt(0.40, 0.22),
            pt(0.60, 0.22),
            pt(0.77, 0.32),
            pt(0.92, 0.50),
            pt(0.77, 0.68),
            pt(0.60, 0.78),
            pt(0.40, 0.78),
            pt(0.23, 0.68),
            pt(0.08, 0.50),
        ],
        stroke,
    ));
    p.circle_stroke(rect.center(), rect.width() * 0.19, stroke);
    p.line_segment([pt(0.18, 0.85), pt(0.85, 0.15)], stroke);
}

#[cfg(test)]
mod recommendation_tests {
    use super::*;
    use lightcraft_catalog::{CaptureProvenance, MediaKind, Op, Photo, Source};
    use lightcraft_reads::{Best, Cue, FrameVerdict, Gap, Reason, Verdict};

    #[test]
    fn right_context_never_recommends_a_protected_exposure_variant() {
        for (label, times, biases, protected, bracket, uncertain) in [
            ("protected", [0.2, 0.05, 0.8], [0., 0., 0.], true, false, false),
            ("uncertain", [0.2, 0.05, 0.8], [0., 0., 0.], true, false, true),
            ("ordinary", [0.2, 0.2, 0.2], [0., 0., 0.], false, false, false),
            ("bracket", [1. / 6400., 1. / 3200., 1. / 1600.], [-1.66, -0.66, 0.33], false, true, false),
        ] {
            let mut session = lightcraft_engine::Session::new();
            let ids: [_; 3] = std::array::from_fn(|i| {
                let id = session.catalog.alloc_photo_id();
                let name = format!("IMG_{:04}.CR3", 9814 + i);
                let when = ["2023-09-13T07:07:46.330-05:00", "2023-09-13T07:07:46.650-05:00", "2023-09-13T07:07:46.840-05:00"][i];
                let mut p = Photo::new(id, Source::File { path: format!("/nowhere/{name}") }, &name, "CR3", 4000, 6000, when);
                p.kind = MediaKind::Raw;
                p.captured = Some(when.into());
                p.capture_provenance = CaptureProvenance::RecordedMetadata;
                p.meta.make = "Camera".into();
                p.meta.camera = "Camera example".into();
                p.meta.serial_number = "fixture-body".into();
                p.meta.focal_mm = Some(33.);
                p.meta.flash = Some(false);
                p.meta.iso = Some(100);
                p.meta.aperture = Some(11.);
                p.meta.exposure_time = Some(times[i]);
                p.meta.shutter = lightcraft_meta::format_exposure_time(times[i]).unwrap();
                p.meta.exposure_bias = Some(biases[i]);
                session.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
                id
            });
            session.execute("cull.start", &json!({"ids":ids})).unwrap();
            // Establish the actual engine guard before the uncertain case
            // changes the authoritative display in this same frozen group.
            let mut app = LightcraftApp::new(session, crate::Services::default());
            let initial = super::super::snapshot(&app).unwrap();
            assert_eq!(initial.keep_scope.unwrap().exposure_variation, protected, "{label}");
            if uncertain {
                let mut meta = app.session.catalog.photo(ids[1]).unwrap().meta.clone();
                meta.shutter = "1/5".into();
                app.session.commit("fixture shutter edit", Op::SetMeta { id: ids[1], meta: Box::new(meta) }).unwrap();
            }
            let s = super::super::snapshot(&app).unwrap();
            assert_eq!(s.frames.len(), 3, "{label}");
            assert_eq!(s.bracket, bracket, "{label}");
            assert_eq!(s.keep_scope.unwrap().exposure_variation, protected, "{label}");
            assert_eq!(s.keep_scope.unwrap().exposure_protection_uncertain, uncertain, "{label}");
            // Inject a genuine clear raw technical verdict at the paint seam:
            // no pixels are required here, and the native renderer must not
            // turn such a technical ranking into a protected keeper claim.
            let absent = Cue::none(Gap::NoRead);
            let frame = FrameVerdict { standing: None, issues: vec![], region: None, focus: absent, motion: absent, light: absent, faces: vec![] };
            app.cull_view.verdict = Some(Verdict {
                best: Best::Clear(0),
                reason: Reason::Sharper { percent: None, over: 1 },
                frames: vec![frame; 3],
                people: vec![],
                early: false,
            });
            assert_eq!(super::super::reads::clear_best(app.cull_view.verdict.as_ref().unwrap()), Some(0));
            let ctx = egui::Context::default();
            crate::theme::install_fonts(&ctx);
            crate::theme::apply(&ctx);
            crate::app::install_runtime(&ctx).unwrap();
            for width in [1025.0, 1280.0, 1600.0] {
                let area = Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 700.0));
                let mut recommended = false;
                for _ in 0..3 {
                    let input = egui::RawInput { screen_rect: Some(area), ..Default::default() };
                    let mut out = ctx.run_ui(input, |ui| right_context(&mut app, ui, &s, area));
                    recommended =
                        out.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(t) if t.galley.text() == "Recommended frame 1"));
                    // This direct shape witness intentionally has no texture renderer.
                    out.textures_delta.clear();
                }
                assert_eq!(recommended, !protected && !bracket, "{label}, {width}");
            }
        }
    }
}
