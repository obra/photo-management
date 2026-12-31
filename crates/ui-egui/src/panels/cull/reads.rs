//! Quiet, bounded evidence rail for the cull stage. Keep the photographer's picture dominant: three ordinal
//! bands for an actual reading, an empty meter for an abstention, full words on hover and in AX.
//! Never synthesize an aggregate quality score.
use super::Snapshot;
use crate::{
    LightcraftApp,
    i18n::tr,
    theme::{ShellPalette, Tokens},
};
use egui::{Color32, Rect, RichText, Stroke, Ui, pos2, vec2};
use lightcraft_catalog::{ColorLabel, Flag, PhotoId};
use lightcraft_reads::words::About;
use lightcraft_reads::{Best, Cue, FaceCard, FrameVerdict, Gap, Level, Reason, Summary, Verdict, words};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FaceState {
    Detected(usize),
    NoneDetected,
    TooUncertain,
    NotAnalyzed,
    Failed,
    Pending,
    Forgotten,
    Unavailable,
}

/// No successful detector result is not evidence of absence. A measured whole-photo
/// read can coexist with a missing detector, and a deliberate forget is not a pending read.
fn face_state(read: &Value, measured_faces: Option<usize>) -> FaceState {
    match (read["status"].as_str(), read["faces"].as_str(), measured_faces) {
        (Some("measured"), Some("analyzed"), Some(n)) if n > 0 => FaceState::Detected(n),
        (Some("measured"), Some("analyzed"), Some(0)) if read["boxes"].as_array().is_some_and(|b| !b.is_empty()) => FaceState::TooUncertain,
        (Some("measured"), Some("analyzed"), Some(0)) => FaceState::NoneDetected,
        (Some("measured"), Some("failed"), _) => FaceState::Failed,
        (Some("measured"), _, _) => FaceState::NotAnalyzed,
        (Some("forgotten"), _, _) => FaceState::Forgotten,
        (Some("unavailable" | "unsupported"), _, _) => FaceState::Unavailable,
        _ => FaceState::Pending,
    }
}

fn face_message(state: FaceState) -> &'static str {
    match state {
        FaceState::Detected(_) => "",
        FaceState::NoneDetected => "No faces detected",
        FaceState::TooUncertain => "Faces detected, but not read",
        FaceState::NotAnalyzed => "Face readings unavailable",
        FaceState::Failed => "Face detection failed",
        FaceState::Pending => "Not analyzed yet",
        FaceState::Forgotten => "Readings forgotten",
        FaceState::Unavailable => "Readings unavailable",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DetectorSetup {
    Download,
    Read,
}

/// Detection needs only YuNet, not an identity recognizer or recognition enabled.
fn detector_setup(list: &Value) -> Option<DetectorSetup> {
    if list["runtime"] != true || list["dir"].is_null() {
        return None;
    }
    let detector = list["models"].as_array()?.iter().find(|m| m["id"] == "yunet-2023mar" && m["role"] == "detector")?;
    Some(if detector["installed"] == true { DetectorSetup::Read } else { DetectorSetup::Download })
}

fn face_setup(app: &mut LightcraftApp, ui: &mut Ui) {
    let list = crate::dialogs::faces::models(app, ui.ctx());
    let Some(setup) = detector_setup(&list) else { return };
    let (detail, button, command, params) = match setup {
        DetectorSetup::Download => (
            "Face readings need a separate, optional detector. It runs locally and does not identify anyone.",
            "Set up face readings…",
            "app.settings",
            json!({"tab":"models","model":"yunet-2023mar"}),
        ),
        DetectorSetup::Read => (
            "The face detector is installed. Refresh the library readings locally; photos and decisions stay in place.",
            "Read faces in library",
            "reads.scan",
            json!({}),
        ),
    };
    // The action is enough on the surface; local-processing and refresh
    // semantics remain available on hover and to assistive technology.
    let spoken = format!("{}: {}", tr(button), tr(detail));
    let response = crate::widgets::named(ui.button(tr(button)), &spoken).on_hover_text(tr(detail));
    crate::widgets::register_response("cull:faceSetup", response.rect, &response);
    if super::release_pointer_focus(&response).clicked() {
        let _ = app.run(command, params);
    }
}

/// There may be an apparent first place in a tie; only a clear comparable
/// verdict earns the word Best. Never imply that a different staged photo won.
pub(super) fn clear_best(v: &Verdict) -> Option<usize> {
    match (&v.best, v.reason) {
        (Best::Clear(i), Reason::Sharper { .. } | Reason::OthersHaveIssues { .. }) if *i < v.frames.len() => Some(*i),
        _ => None,
    }
}

fn indicator(ui: &Ui, t: Tokens, cue: Cue) -> Color32 {
    match cue.level {
        // Technical evidence is not the user's Pick flag. Use the editorial
        // accent rather than the neutral human-mark token.
        Some(Level::Good) => ShellPalette::current(ui.ctx()).accent,
        Some(Level::Fair) => t.caution,
        Some(Level::Poor) => t.reject,
        None => t.text_dim,
    }
}

fn section(ui: &mut Ui, text: &str, right: Option<String>) {
    let t = Tokens::get(ui.ctx());
    // Keep both heading labels in a wrapping row, without a greedy nested
    // right-to-left layout that may enlarge the inspector's measured content.
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(tr(text)).small().strong().color(t.text_label));
        if let Some(right) = right {
            ui.label(RichText::new(format!("· {right}")).small().color(t.text_label));
        }
    });
}

fn boundary(ui: &mut Ui) {
    // One quiet hairline, not a series of nested filled rectangles.
    let (row, _) = ui.allocate_exact_size(vec2(rail_width(ui), 7.0), egui::Sense::hover());
    ui.painter().hline(row.x_range(), row.center().y, Stroke::new(1.0, ShellPalette::current(ui.ctx()).divider));
}

fn rail_width(ui: &Ui) -> f32 {
    (ui.available_width().min(ui.clip_rect().right() - ui.cursor().min.x) - 1.0).max(1.0)
}

/// Very narrow rails may not have room for three honest bands. Retain a short
/// reading in that fallback; the full conservative words are always available.
fn compact_cue(about: About, c: Cue) -> &'static str {
    match (about, c.level, c.gap) {
        (About::Eyes, Some(Level::Good), _) => "Looks open",
        (About::Eyes, Some(Level::Fair), _) => "Narrower",
        (About::Eyes, Some(Level::Poor), _) => "May be closed",
        (About::Focus | About::FaceSharpness, Some(Level::Good), _) => "As sharp as best",
        (About::Focus | About::FaceSharpness, Some(Level::Fair), _) => "A little soft",
        (About::Focus | About::FaceSharpness, Some(Level::Poor), _) => "Soft",
        (About::Facing, Some(Level::Good), _) => "Facing camera",
        (About::Facing, Some(Level::Fair), _) => "Turned a little",
        (About::Facing, Some(Level::Poor), _) => "Turned away",
        (About::Light, Some(Level::Good), _) => "No major issue",
        (About::FaceLight, Some(Level::Good), _) => "Fine",
        (About::FaceLight, Some(Level::Fair), _) => "A little off",
        (About::FaceLight, Some(Level::Poor), _) => "Dark or blown",
        (_, None, Some(Gap::NoLandmarks)) => "Eyes not found",
        (_, None, Some(Gap::TooSmall)) => "Too small to read",
        (_, None, Some(Gap::TooSoft)) => "Too soft to read",
        (_, None, Some(Gap::TooFewFrames)) => "Too few frames",
        (_, None, Some(Gap::SameInAll)) => "Looks the same",
        (_, None, Some(Gap::TurnedAway)) => "Turned away",
        (_, None, Some(Gap::Alone)) => "Not compared",
        (_, None, _) => "Not read",
        _ => words::cue(about, c),
    }
}

/// A measured Cue has only three ordinal levels. An abstention has no
/// filled bands at all, which is meaningfully different from Poor.
fn cue_bands(cue: Cue) -> usize {
    match (cue.level, cue.gap) {
        (Some(Level::Good), None) => 3,
        (Some(Level::Fair), None) => 2,
        (Some(Level::Poor), None) => 1,
        _ => 0,
    }
}

fn meter_track(ui: &Ui, row: Rect, cue: Cue, t: Tokens, font: egui::FontId) {
    let filled = cue_bands(cue);
    let step = 16.0;
    let start = row.right() - (3.0 * step - 3.0);
    for i in 0..3 {
        let rect = Rect::from_min_size(pos2(start + i as f32 * step, row.center().y - 3.0), vec2(13.0, 6.0));
        let fill = if i < filled { indicator(ui, t, cue) } else { t.inset };
        let edge = if i < filled { fill } else { t.text_dim };
        ui.painter().rect(rect, 1.5, fill, Stroke::new(1.0, edge), egui::StrokeKind::Inside);
    }
    if filled == 0 {
        // Keep this dash outside the track: empty bands never look like an
        // asserted low grade, and no information depends on color alone.
        ui.painter().text(pos2(start - 4.0, row.center().y), egui::Align2::RIGHT_CENTER, "—", font, t.text_dim);
    }
}

/// The actual response owns the visual row, tooltip and screen-reader
/// description. No slider semantics: a reading is not a preference/control.
fn cue_meter(ui: &mut Ui, id: &str, about: About, cue: Cue) {
    let t = Tokens::get(ui.ctx());
    let name = tr(words::name(about));
    let full = format!("{name}: {}", tr(words::cue(about, cue)));
    let width = rail_width(ui);
    let font = egui::FontId::proportional(12.0);
    let (row, response) = ui.allocate_exact_size(vec2(width, 17.0), egui::Sense::hover());
    // Compact labels use the remaining real clipped rail width; no content
    // measurement or localized text may push the inspector over the stage.
    let (text, text_width) = if width >= 112.0 {
        meter_track(ui, row, cue, t, font.clone());
        (name.to_owned(), width - 66.0)
    } else {
        (format!("{name} · {}", tr(compact_cue(about, cue))), width)
    };
    let galley = crate::widgets::one_line(ui.painter(), &text, font, t.text_label, text_width);
    ui.painter().galley(pos2(row.left(), row.center().y - galley.size().y * 0.5), galley, t.text_label);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &full));
    crate::widgets::screen_reader_name(ui.ctx(), response.id, &full);
    crate::widgets::register_response(id, row, &response);
    egui::Tooltip::for_enabled(&response).width(220.0).gap(8.0).show(|ui| ui.label(&full));
}

fn badge(ui: &mut Ui, face: usize, key: &str, about: About, cue: Cue) {
    cue_meter(ui, &format!("cull:face:{face}:cue:{key}"), about, cue);
}

fn detail_row(ui: &mut Ui, about: About, cue: Cue) {
    let key = match about {
        About::Focus => "focus",
        About::Motion => "motion",
        About::Light => "light",
        About::Eyes => "eyes",
        About::FaceSharpness => "sharpness",
        About::Facing => "facing",
        About::FaceLight => "face-light",
    };
    cue_meter(ui, &format!("cull:meter:{key}"), about, cue);
}

fn face_caption(reading: Option<&FaceCard>) -> (&'static str, String) {
    use lightcraft_reads::Version;
    let Some(c) = reading else { return ("Not compared", tr("Not compared").to_owned()) };
    if c.person.is_none() {
        return ("Not compared", tr("Not compared").to_owned());
    }
    let role = if c.prominent { "Main face" } else { "Background face" };
    let short = match c.version {
        Version::Best => "Best version",
        Version::Shared => "Among best",
        Version::Behind => "Another may be better",
        Version::Unknown => role,
    };
    let full = words::version(c.version).map_or_else(|| tr(role).to_owned(), |v| format!("{} · {}", tr(role), tr(v)));
    (short, full)
}

/// One actual clickable crop with a one-line comparative status. Long
/// conservative wording belongs to the tooltip and accessibility node;
/// four measured, independently scoped cues follow without another frame.
fn face_card(app: &mut LightcraftApp, ui: &mut Ui, id: PhotoId, idx: usize, summary: &Summary, reading: Option<&FaceCard>) {
    let t = Tokens::get(ui.ctx());
    let width = rail_width(ui);
    let (header, _) = ui.allocate_exact_size(vec2(width, 42.0), egui::Sense::hover());
    let crop = Rect::from_min_size(header.min, vec2(42.0_f32.min(width), 42.0));
    let response = ui.interact(crop, ui.scope_id().with(("cull-face-crop", id.0, idx)), egui::Sense::click());
    ui.painter().rect_filled(crop, 4.0, t.skeleton);
    let rect = summary.faces()[idx].rect();
    let uv = Rect::from_min_max(pos2(rect.x0, rect.y0), pos2(rect.x1, rect.y1));
    if ui.is_rect_visible(crop) {
        super::pictures::face(app, ui, id, crop, uv);
    }
    ui.painter().rect_stroke(
        crop,
        4.0,
        Stroke::new(1.0, if response.hovered() || response.has_focus() { t.focus } else { t.divider }),
        egui::StrokeKind::Inside,
    );
    let name = format!("{} {}", tr("Face"), idx + 1);
    let (caption, detail) = face_caption(reading);
    let spoken = format!("{}: {name} · {detail}", tr("Zoom to face"));
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &spoken));
    crate::widgets::screen_reader_name(ui.ctx(), response.id, &spoken);
    crate::widgets::register_response(format!("cull:face:{}", idx + 1), crop, &response);
    if super::release_pointer_focus(&response).clicked() {
        app.cull_view.center = uv.center();
        app.cull_view.zoom = true;
        app.cull_view.armed = None;
    }
    response.on_hover_text(&spoken);

    let text_rect = Rect::from_min_max(pos2((crop.right() + 8.0).min(header.right()), header.top()), header.right_bottom());
    if text_rect.width() > 2.0 {
        let painter = ui.painter().with_clip_rect(text_rect);
        let visual_name =
            if is_background(reading) && caption != "Background face" { format!("{name} · {}", tr("Background")) } else { name.clone() };
        let title = crate::widgets::one_line(&painter, &visual_name, egui::FontId::proportional(13.0), t.text, text_rect.width());
        painter.galley(text_rect.min + vec2(0.0, 3.0), title, t.text);
        let caption = crate::widgets::one_line(&painter, tr(caption), egui::FontId::proportional(11.0), t.text_label, text_rect.width());
        painter.galley(text_rect.min + vec2(0.0, 22.0), caption, t.text_label);
        let info = ui.interact(text_rect, ui.scope_id().with(("cull-face-caption", id.0, idx)), egui::Sense::hover());
        info.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, format!("{name}: {detail}")));
        crate::widgets::screen_reader_name(ui.ctx(), info.id, &format!("{name}: {detail}"));
        info.on_hover_text(detail);
    }

    if let Some(c) = reading.filter(|c| c.person.is_some()) {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing = vec2(4.0, 1.0);
            badge(ui, idx + 1, "eyes", About::Eyes, c.eyes);
            badge(ui, idx + 1, "sharpness", About::FaceSharpness, c.sharpness);
            badge(ui, idx + 1, "facing", About::Facing, c.facing);
            badge(ui, idx + 1, "light", About::FaceLight, c.light);
        });
        if c.bigger_smile {
            // Tentative, relative expression context, never a new score.
            let response = ui.add(egui::Label::new(RichText::new(tr("May be smiling more")).small().color(t.text_label)).truncate());
            crate::widgets::screen_reader_name(ui.ctx(), response.id, tr(words::BIGGER_SMILE));
            response.on_hover_text(tr(words::BIGGER_SMILE));
        }
    }
}

/// Only real comparisons can hide background faces. Untracked boxes or pending
/// comparisons are shown, never classified as background for convenient layout.
fn is_background(c: Option<&FaceCard>) -> bool {
    c.is_some_and(|c| c.person.is_some() && !c.prominent)
}

/// A single status line with a complete accessible/hover explanation.
fn reading_status(ui: &mut Ui, title: &str, detail: Option<&str>) {
    let t = Tokens::get(ui.ctx());
    let response = ui.label(RichText::new(tr(title)).small().strong().color(t.text));
    if let Some(detail) = detail {
        let full = format!("{}: {}", tr(title), tr(detail));
        crate::widgets::screen_reader_name(ui.ctx(), response.id, &full);
        response.on_hover_text(tr(detail));
    }
}

fn verdict_detail(v: &Verdict, frame: Option<&FrameVerdict>, index: Option<usize>) -> String {
    let phrase = words::verdict(v);
    let mut lines = vec![phrase.fill(tr(phrase.text))];
    if v.early {
        lines.push(tr(words::EARLY).to_owned());
    }
    if let Some(i) = index {
        lines.push(format!("{} {} · {}", tr("Frame"), i + 1, tr(words::standing(v, i))));
    }
    if let Some(f) = frame {
        if let Some(region) = f.region {
            lines.push(tr(words::region(region)).to_owned());
        }
        lines.extend(f.issues.iter().map(|issue| tr(words::issue(*issue)).to_owned()));
    }
    lines.join("\n")
}

fn verdict_heading(s: &Snapshot, v: &Verdict, best: Option<usize>) -> String {
    let mut title = if let Some(best) = best {
        if s.frames.iter().any(|f| f.index == best) {
            format!("{} · {} {}", tr("Best"), tr("Frame"), best + 1)
        } else {
            tr("Best frame hidden").to_owned()
        }
    } else {
        // Compact stack status, not a second description of each meter.
        // verdict_detail retains the entire reason and its exact parameters.
        match v.reason {
            Reason::NotAlike { tied: 0 } => tr("Not comparable").to_owned(),
            Reason::NotAlike { .. } => tr("Some not comparable").to_owned(),
            Reason::NoDetail => tr("No detail to compare").to_owned(),
            Reason::OnlyOneRead => tr("Not compared").to_owned(),
            Reason::Sharper { .. } | Reason::OthersHaveIssues { .. } => tr("No clear best").to_owned(),
            _ => {
                let phrase = words::verdict(v);
                phrase.fill(tr(phrase.text))
            }
        }
    };
    if v.early {
        title.push_str(&format!(" · {}", tr("Early")));
    }
    title
}

fn whole_photo(ui: &mut Ui, s: &Snapshot, read: &Value, verdict: Option<&Verdict>, frame: Option<&FrameVerdict>, index: Option<usize>) {
    let t = Tokens::get(ui.ctx());
    section(ui, "Whole photo", None);
    if let Some(v) = verdict {
        let variation = s.keep_scope.is_some_and(|plan| plan.exposure_variation);
        let best = if variation { None } else { clear_best(v) };
        // One truthful headline: tie, abstention, bracket or clear
        // recommendation. No filled card competes with the real photograph.
        let (title, detail) = if variation {
            (
                tr(if s.keep_scope.is_some_and(|p| p.exposure_protection_uncertain) { "Exposure evidence uncertain" } else { "Exposure variation" })
                    .to_owned(),
                tr("No bulk rejects; technical readings remain available.").to_owned(),
            )
        } else {
            (verdict_heading(s, v, best), verdict_detail(v, frame, index))
        };
        let color = if best.is_some() && best == index { ShellPalette::current(ui.ctx()).accent } else { t.text };
        // Keep the compact translated status visible; if a translation
        // needs a little more room, wrap rather than elide its meaning.
        let response = ui.add(egui::Label::new(RichText::new(&title).strong().color(color)).wrap());
        crate::widgets::screen_reader_name(ui.ctx(), response.id, &format!("{title}\n{detail}"));
        egui::Tooltip::for_enabled(&response).width(240.0).gap(8.0).show(|ui| ui.label(&detail));
        if let Some(f) = frame {
            for (about, cue) in [(About::Focus, f.focus), (About::Motion, f.motion), (About::Light, f.light)] {
                detail_row(ui, about, cue);
            }
            if let Some(issue) = f.issues.first() {
                let response = ui.add(egui::Label::new(RichText::new(tr(words::short(*issue))).small().color(t.caution)).truncate());
                crate::widgets::screen_reader_name(ui.ctx(), response.id, tr(words::issue(*issue)));
                response.on_hover_text(tr(words::issue(*issue)));
            }
        }
    } else {
        let (heading, detail) = match read["status"].as_str() {
            Some("measured") => ("Not compared", "Readings are available; no comparison yet."),
            Some("forgotten") => ("Readings forgotten", "No comparison is available."),
            Some("unavailable" | "unsupported") => ("Readings unavailable", "No comparison is available."),
            _ => ("Not analyzed yet", "Waiting for the photo readings."),
        };
        reading_status(ui, heading, Some(detail));
    }
}

/// The header or dock can change the route or stage after the parent's
/// snapshot, before this rail is painted. This is retirement evidence, not
/// authority to decide a physical original.
fn exposure_rows_current(app: &LightcraftApp, target: super::Target) -> bool {
    if app.ui.view != crate::state::ViewMode::Cull
        || super::target(app) != Some(target)
        || app.ui.dialog.is_some()
        || crate::panels::notices::blocks_input(app)
        || crate::panels::library_problem::blocks_dialog_input(app)
        || crate::library_open::blocks_input(app)
    {
        return false;
    }
    match app.cull_view.mode {
        super::Mode::Stage | super::Mode::Grid | super::Mode::Compare => app.cull_view.reads,
        super::Mode::AB => {
            // The AB body uses its own drawer if there is a second shown
            // frame (the same existence test as ab::pair). The singleton
            // fallback uses the ordinary Reads drawer, not the AB setting.
            let paired = target.photo != 0
                && app.session.cull_run.as_ref().is_some_and(|cull| {
                    let run = cull.run();
                    run.stops()
                        .frames(run.place().stop as usize)
                        .iter()
                        .any(|&key| key != target.photo && run.shows(key) && app.session.catalog.photo(PhotoId(key)).is_some())
                });
            if paired { app.cull_view.ab.reads } else { app.cull_view.reads }
        }
        _ => false,
    }
}

fn preview_owner_current(app: &LightcraftApp, target: super::Target, witness: &lightcraft_cull::run::NavigationWitness) -> bool {
    exposure_rows_current(app, target)
        && app.cull_view.mode == super::Mode::Stage
        && app.cull_view.reads
        && app.session.cull_run.as_ref().and_then(|r| r.run().navigation_witness()).as_ref() == Some(witness)
}

/// A small read-only view of this exact catalog member. Never acknowledge a
/// cull picture, borrow the lead's image, or imply full-resolution/decision
/// quality. Like the existing Library disclosure, only visible rows ask for
/// thumbnails, and Raw never forces a full decode merely for this strip.
fn exposure_file_preview(
    app: &mut LightcraftApp,
    ui: &mut Ui,
    target: super::Target,
    witness: &lightcraft_cull::run::NavigationWitness,
    photo: &std::sync::Arc<lightcraft_catalog::Photo>,
) {
    if !preview_owner_current(app, target, witness)
        || app.session.catalog.shown_for(photo.id) != PhotoId(target.photo)
        || !app.session.catalog.photo(photo.id).is_some_and(|current| std::sync::Arc::ptr_eq(current, photo))
    {
        return;
    }
    let (rect, response) = ui.allocate_exact_size(vec2(58.0, 39.0), egui::Sense::hover());
    let live = super::super::detail::host::live(ui)
        && ui.ctx().viewport_id() == egui::ViewportId::ROOT
        && !ui.ctx().will_discard()
        && ui.clip_rect().contains_rect(rect);
    if live {
        if photo.kind != lightcraft_catalog::MediaKind::Raw || app.session.embedded_thumb_is_final(photo) {
            super::super::grid::request_thumb_with(app, photo.id, 96, 10, false);
        } else if app.renderer.thumb_of_current(photo).is_some() || app.renderer.embedded_thumb_of_current(photo).is_some() {
            // Keep only this already exact, visible RAW thumbnail from trim.
            // Do not build a job or reserve room for a new RAW decode.
            app.renderer.thumb_asked(photo.id);
        }
    }
    if let Some(tex) = app.renderer.thumb_of_current(photo).or_else(|| app.renderer.embedded_thumb_of_current(photo)) {
        let shown = super::super::detail::fit_texture_rect(rect, tex.size);
        ui.painter().image(tex.id(), shown, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        if live && shown.is_positive() {
            crate::widgets::register_geometry(ui.ctx(), format!("exposure:preview:{}", photo.id.0), shown);
        }
        response.on_hover_text(tr("File preview; may be cached. Not a full-resolution or decision-quality view."));
    } else {
        crate::thumb::paint_placeholder(ui.painter(), rect, &Tokens::get(ui.ctx()));
        if live {
            crate::widgets::register_geometry(ui.ctx(), format!("exposure:preview-empty:{}", photo.id.0), rect);
        }
        response.on_hover_text(tr("No preview shown for this file."));
    }
}

fn exposure_files(app: &mut LightcraftApp, ui: &mut Ui, target: super::Target) {
    // Reconcile the frozen source once for this pass. Row rendering and
    // thumbnail requests do not run any command; a Detail link exits the
    // loop immediately. Avoid serializing a large filter for every member.
    if !exposure_rows_current(app, target) || super::source_mismatch(app) {
        return;
    }
    let id = PhotoId(target.photo);
    let catalog = &app.session.catalog;
    let companions = catalog.companions(id);
    if companions.is_empty() {
        return;
    }
    let Some(raw) = catalog.photo(id) else { return };
    let linked = catalog.settings().pairs;
    let photos = std::iter::once(raw).chain(companions.iter().filter_map(|id| catalog.photo(*id))).cloned().collect::<Vec<_>>();
    section(ui, "Exposure files", Some(format!("{}", photos.len())));
    let mixed = photos.iter().any(|p| (p.flag, p.rating, p.label) != (raw.flag, raw.rating, raw.label));
    // The existing text rows remain available for all exposures/modes.
    // Extra preview demand is limited to a complete small mixed Stage set.
    let preview_owner = app.session.cull_run.as_ref().and_then(|r| r.run().navigation_witness().zip(r.run().navigation_epoch()));
    let previews = linked
        && mixed
        && preview_owner.as_ref().is_some_and(|(witness, _)| preview_owner_current(app, target, witness))
        && photos.len() == companions.len() + 1
        && photos.len() <= 16
        && photos.iter().all(|p| p.in_library() && matches!(&p.source, lightcraft_catalog::Source::File { .. }));
    if mixed {
        reading_status(ui, "Different decisions on companion files", Some("Existing file decisions are protected when culling other frames."));
    }
    let policy = tr(if linked && mixed {
        "Linked decisions are blocked while original flags, ratings or color labels differ."
    } else if linked {
        "Explicit decisions apply to all files of this exposure."
    } else {
        "Decisions apply to the displayed RAW only. A picked companion keeps the exposure picked; unmarked companions keep it open until they are decided. Link actions in Settings to decide together."
    });
    let policy_short = tr(if linked { "Linked decisions" } else { "Separate file decisions" });
    let policy_response = ui.add(egui::Label::new(RichText::new(policy_short).small()).truncate());
    crate::widgets::screen_reader_name(ui.ctx(), policy_response.id, policy);
    policy_response.on_hover_text(policy);

    for photo in photos {
        let flag = tr(match photo.flag {
            Flag::Pick => "Picked",
            Flag::Reject => "Rejected",
            Flag::None => "Unflagged",
        });
        let label = tr(match photo.label {
            Some(ColorLabel::Red) => "Red",
            Some(ColorLabel::Yellow) => "Yellow",
            Some(ColorLabel::Green) => "Green",
            Some(ColorLabel::Blue) => "Blue",
            Some(ColorLabel::Purple) => "Purple",
            None => "No color label",
        });
        let status = format!("{flag} · {} ★ · {label}", photo.rating);
        let inspect = format!("{}: {} · {status}", tr("Inspect this original in Detail"), photo.file_name);
        // Retain egui's real link (keyboard activation, focus underline,
        // cursor and accessibility), but bound its filename to this rail.
        let link = |ui: &mut Ui| {
            ui.scope(|ui| {
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                ui.link(photo.file_name.as_str())
            })
            .inner
        };
        let preview_row =
            preview_owner.as_ref().filter(|(witness, _)| previews && rail_width(ui) >= 140.0 && preview_owner_current(app, target, witness));
        let response = if let Some((witness, epoch)) = preview_row {
            // The changed row's native hit cannot inherit another staged
            // target or the old navigation's focus/release/AX identity.
            let salt = (target.generation, target.run, target.photo, *epoch, app.ui.workstation_revision, photo.id.0);
            ui.push_id(salt, |ui| {
                ui.horizontal(|ui| {
                    exposure_file_preview(app, ui, target, witness, &photo);
                    link(ui)
                })
                .inner
            })
            .inner
        } else {
            link(ui)
        };
        crate::widgets::screen_reader_name(ui.ctx(), response.id, &inspect);
        let live = exposure_rows_current(app, target)
            && app.session.catalog.shown_for(photo.id) == id
            && app.session.catalog.photo(photo.id).is_some_and(|current| std::sync::Arc::ptr_eq(current, &photo))
            && preview_row.is_none_or(|(witness, _)| preview_owner_current(app, target, witness))
            && super::super::detail::host::live(ui)
            && ui.ctx().viewport_id() == egui::ViewportId::ROOT
            && !ui.ctx().will_discard()
            && response.enabled()
            && response.interact_rect.contains_rect(response.rect)
            && ui.clip_rect().contains_rect(response.rect);
        if live {
            crate::widgets::register_response(format!("exposure:inspect:{}", photo.id.0), response.rect, &response);
            if super::release_pointer_focus(&response).clicked() {
                super::super::grid::inspect_exposure_file(app, ui.ctx(), id, photo.id);
                break; // no later original-preview requests in a pass leaving Stage
            }
        }
        response.on_hover_text(&inspect);
        // Mixed independent physical decisions must stay visible. Suppress
        // only the redundant unflagged/zero/unlabeled boilerplate.
        if mixed || photo.flag != Flag::None || photo.rating > 0 || photo.label.is_some() {
            ui.add(egui::Label::new(RichText::new(&status).small()).truncate()).on_hover_text(status);
        }
    }
}

pub(super) fn show(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot) {
    // egui's exact-size right panel has already reserved the inspector width and
    // cross-axis height. A child layout may need more space (face cards, translated
    // labels, or scrollbars), but it must not inflate the parent's measured frame:
    // that would move the right panel's inner edge and let CentralPanel cover it.
    let bounds = ui.available_rect_before_wrap();
    let mut content =
        ui.new_child(egui::UiBuilder::new().id_salt("cull-reads-content").max_rect(bounds).layout(egui::Layout::top_down(egui::Align::Min)));
    content.shrink_clip_rect(bounds);
    content.spacing_mut().item_spacing = vec2(4.0, 2.0);
    // A floating scrollbar can cover right-aligned metric values. The
    // inspector alone reserves a narrow, non-overlaid scrollbar.
    let scroll = &mut content.spacing_mut().scroll;
    scroll.floating = false;
    scroll.bar_width = 5.0;
    scroll.bar_inner_margin = 4.0;
    scroll.bar_outer_margin = 1.0;
    show_content(app, &mut content, s);
}

fn show_content(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot) {
    let id = PhotoId(s.target.photo);
    let read = app.run("reads.of", json!({"id":id.0})).unwrap_or_default();
    let summary = serde_json::from_value::<Summary>(read["summary"].clone()).ok();
    let verdict = app.cull_view.verdict.clone();
    let frame_index = s.frames.iter().find(|f| f.id == id.0).map(|f| f.index);
    let frame = verdict.as_ref().and_then(|v| frame_index.and_then(|i| v.frames.get(i)));
    let state = face_state(&read, summary.as_ref().map(|s| s.faces().len()));
    let face_cards = frame.map(|f| f.faces.as_slice()).unwrap_or_default();
    // A single vertical scroll container owns the bounded inspection rail.
    // Whole-photo evidence stays reachable before a long face list; companion
    // decisions still come first, and no nested area widens the panel.
    let bounds = ui.available_rect_before_wrap();
    egui::ScrollArea::vertical()
        .id_salt("cull-reads-panel")
        .max_width(bounds.width().max(1.0))
        .max_height(bounds.height().max(1.0))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // The real inner horizontal width has already reserved the solid
            // bar. Keep a small rounding guard and don't let a long status push
            // the value or any hit target beyond that edge.
            let width = (rail_width(ui) - 2.0).max(1.0);
            ui.set_max_width(width);
            let mut clip = ui.clip_rect();
            clip.max.x = clip.max.x.min(ui.cursor().min.x + width);
            ui.shrink_clip_rect(clip);
            let has_companions = !app.session.catalog.companions(id).is_empty();
            exposure_files(app, ui, s.target);
            if has_companions {
                boundary(ui);
            }
            whole_photo(ui, s, &read, verdict.as_ref(), frame, frame_index);
            #[cfg(not(target_arch = "wasm32"))]
            crate::panels::aesthetics::show(app, ui, id, "cull:meter:aesthetics");
            boundary(ui);
            show_faces(app, ui, id, state, summary.as_ref(), face_cards);
        });
}

fn show_faces(app: &mut LightcraftApp, ui: &mut Ui, id: PhotoId, state: FaceState, summary: Option<&Summary>, face_cards: &[FaceCard]) {
    let n = match state {
        FaceState::Detected(n) => n,
        _ => 0,
    };
    let mut faces: Vec<_> = (0..n).collect();
    faces.sort_by_key(|&i| (is_background(face_cards.get(i)), i));
    let bg = faces.iter().filter(|&&i| is_background(face_cards.get(i))).count();
    let visible: Vec<_> = faces.into_iter().filter(|&i| app.cull_view.background_faces || !is_background(face_cards.get(i))).collect();

    section(ui, "Faces", (n > 0).then(|| n.to_string()));
    if n == 0 {
        let explanation = match state {
            FaceState::NotAnalyzed => Some("Whole-photo readings can still be available."),
            FaceState::Failed | FaceState::TooUncertain => Some("No face comparison is available."),
            FaceState::Pending => Some("Waiting for the photo readings."),
            _ => None,
        };
        reading_status(ui, face_message(state), explanation);
        if state == FaceState::NotAnalyzed {
            face_setup(app, ui);
        }
    } else {
        if bg > 0 || app.cull_view.background_faces {
            let label = if app.cull_view.background_faces { "Hide background" } else { "Show background" };
            let caption = format!("{} ({bg})", tr(label));
            let full = format!("{} · {bg} {} · {}", tr(label), tr("background faces"), tr("Toggle background faces (F)"));
            let response = crate::widgets::named(ui.add(egui::Button::new(caption).frame(false)), &full);
            crate::widgets::register_response("cull:backgroundFaces", response.rect, &response);
            if super::release_pointer_focus(&response).clicked() {
                app.cull_view.background_faces = !app.cull_view.background_faces;
            }
            response.on_hover_text(full);
        }
        if let Some(summary) = summary {
            // In a group portrait only the visible card crops request textures. The
            // stored face list is bounded by the survey record; no new read is triggered.
            for (i, &idx) in visible.iter().enumerate() {
                if i > 0 {
                    boundary(ui);
                }
                face_card(app, ui, id, idx, summary, face_cards.get(idx));
            }
        }
    }
}

pub(super) fn next_face(app: &mut LightcraftApp) {
    let Some(target) = super::target(app) else {
        return;
    };
    let read = app.run("reads.of", json!({"id":target.photo})).unwrap_or_default();
    if let Ok(summary) = serde_json::from_value::<Summary>(read["summary"].clone()) {
        let faces = summary.faces();
        if !faces.is_empty() {
            let face = app.cull_view.face % faces.len();
            let (x, y) = faces[face].rect().center();
            app.cull_view.center = pos2(x, y);
            app.cull_view.face = face + 1;
            app.cull_view.zoom = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Paint the real production reading widget in the same native headless
    /// theme and accessibility context as the app, not a test-only score model.
    fn paint_meter(about: About, cue: Cue, theme: crate::theme::ThemeKind, face: bool) -> [Color32; 3] {
        use crate::headless::HeadlessView;
        let mut view = HeadlessView::new();
        crate::theme::apply_kind(&view.ctx, theme);
        view.ctx.enable_accesskit();
        let id = if face { "cull:face:1:cue:eyes" } else { "cull:meter:focus" };
        let draw = |ui: &mut Ui| {
            if face {
                badge(ui, 1, "eyes", about, cue);
            } else {
                detail_row(ui, about, cue);
            }
        };
        let mut bound = None;
        let expected = format!("{}: {}", tr(words::name(about)), tr(words::cue(about, cue)));
        let mut spoken = false;
        for i in 0..3 {
            view.run(HeadlessView::raw_input(vec2(260.0, 140.0), 1.0, i as f64 / 60.0, vec![]), draw);
            bound = crate::widgets::take_registry(&view.ctx).into_iter().find(|(name, _)| name == id).map(|(_, r)| r);
            if let Some(update) = &view.accesskit {
                spoken |= update.nodes.iter().any(|(_, n)| n.label().or(n.value()).is_some_and(|s| s.contains(&expected)));
            }
        }
        let bound = bound.expect("a real meter response must be registered");
        assert!(spoken, "the meter must speak the full reading: {expected}");
        assert!(bound.is_positive());
        let colors = meter_colors(&view, bound);
        if cue == Cue::none(Gap::SmallPicture) || (face && cue == Cue::is(Level::Poor)) {
            assert_meter_hover(&mut view, bound.center(), draw, &expected);
        }
        colors
    }

    fn assert_meter_hover(view: &mut crate::headless::HeadlessView, point: egui::Pos2, mut draw: impl FnMut(&mut Ui), expected: &str) {
        use crate::headless::HeadlessView;
        let mut shown = false;
        for i in 0..10 {
            let events = if i == 0 { vec![egui::Event::PointerMoved(point)] } else { vec![] };
            view.run(HeadlessView::raw_input(vec2(260.0, 140.0), 1.0, 1.0 + i as f64 * 0.25, events), &mut draw);
            shown |= view.painted_text().iter().any(|s| s.contains(expected));
        }
        assert!(shown, "actual hover must disclose the full reading: {expected}");
    }

    #[test]
    fn positive_light_meter_discloses_preview_limit_without_idle_prose() {
        use crate::headless::HeadlessView;
        let mut view = HeadlessView::new();
        crate::theme::apply_kind(&view.ctx, crate::theme::ThemeKind::Silver);
        view.ctx.enable_accesskit();
        let cue = Cue::is(Level::Good);
        let expected = "Light: No major preview light problem detected; single-channel clipping not assessed";
        let draw = |ui: &mut Ui| detail_row(ui, About::Light, cue);
        let mut bound = None;
        let mut spoken = false;
        for i in 0..3 {
            view.run(HeadlessView::raw_input(vec2(260.0, 180.0), 1.0, i as f64 / 60.0, vec![]), draw);
            assert!(view.painted_text().iter().all(|s| !s.contains(expected)), "idle Light must remain a quiet meter");
            bound = crate::widgets::take_registry(&view.ctx).into_iter().find(|(id, _)| id == "cull:meter:light").map(|(_, r)| r);
            if let Some(update) = &view.accesskit {
                spoken |= update.nodes.iter().any(|(_, n)| n.label().or(n.value()).is_some_and(|s| s.contains(expected)));
            }
        }
        let bound = bound.expect("real Light meter");
        assert!(spoken, "the Light meter must speak its preview limitation");
        let colors = meter_colors(&view, bound);
        assert_eq!(colors[0], colors[1]);
        assert_eq!(colors[1], colors[2]);
        assert_meter_hover(&mut view, bound.center(), draw, expected);
        assert_eq!(compact_cue(About::Light, cue), "No major issue");
        assert_eq!(words::cue(About::Light, Cue::is(Level::Poor)), "Exposure is off");
        assert_eq!(words::cue(About::Light, Cue::none(Gap::NoRead)), words::gap(Gap::NoRead));
    }

    #[test]
    fn whole_photo_tooltips_are_hover_only_and_do_not_cover_other_rows() {
        use crate::headless::HeadlessView;
        let mut view = HeadlessView::new();
        crate::theme::apply_kind(&view.ctx, crate::theme::ThemeKind::Silver);
        let abouts = [About::Focus, About::Motion, About::Light];
        let cue = Cue::is(Level::Good);
        let expected = abouts.map(|about| format!("{}: {}", tr(words::name(about)), tr(words::cue(about, cue))));
        let draw = |ui: &mut Ui| {
            for about in abouts {
                detail_row(ui, about, cue);
            }
        };
        let mut motion = None;
        // Even after the tooltip delay, an untouched inspector must paint
        // only the quiet metric labels and meters, not its hover-only text.
        for i in 0..3 {
            view.run(HeadlessView::raw_input(vec2(260.0, 180.0), 1.0, i as f64, vec![]), draw);
            let painted = view.painted_text();
            assert!(expected.iter().all(|e| !painted.iter().any(|s| s.contains(e))), "idle tooltips: {painted:?}");
            motion = crate::widgets::take_registry(&view.ctx).into_iter().find(|(id, _)| id == "cull:meter:motion").map(|(_, r)| r);
        }
        let point = motion.expect("real Motion meter").center();
        let mut shown = false;
        for i in 0..10 {
            let events = if i == 0 { vec![egui::Event::PointerMoved(point)] } else { vec![] };
            view.run(HeadlessView::raw_input(vec2(260.0, 180.0), 1.0, 3.0 + i as f64 * 0.25, events), draw);
            let painted = view.painted_text();
            shown |= painted.iter().any(|s| s.contains(&expected[1]));
            assert!(!painted.iter().any(|s| s.contains(&expected[0]) || s.contains(&expected[2])), "unhovered tooltips: {painted:?}");
        }
        assert!(shown, "hovering Motion still discloses its full reading");
    }

    fn meter_colors(view: &crate::headless::HeadlessView, bound: Rect) -> [Color32; 3] {
        // Rectangular segment geometry must exist in actual painter output;
        // then read each segment's center from the CPU-rasterized frame. A
        // colored dot or a full-width tint cannot satisfy this contract.
        let mut segments = Vec::new();
        for shape in view.painted_shapes() {
            if let egui::Shape::Rect(s) = shape
                && bound.expand(1.0).contains_rect(s.rect)
                && s.rect.width() >= 4.0
                && s.rect.width() < bound.width() * 0.5
                && (4.0..=20.0).contains(&s.rect.height())
                && !segments.contains(&s.rect)
            {
                segments.push(s.rect);
            }
        }
        segments.sort_by(|a, b| a.left().total_cmp(&b.left()));
        let segments: [Rect; 3] = segments.try_into().expect("three actual distinct rectangular bands");
        assert!(
            segments.windows(2).all(|pair| {
                pair[0].right() <= pair[1].left()
                    && (pair[0].center().y - pair[1].center().y).abs() < 1.0
                    && (pair[0].width() - pair[1].width()).abs() < 1.0
            }),
            "{segments:?}"
        );
        let image = view.paint(&std::collections::HashMap::new());
        segments.map(|segment| {
            let p = segment.center();
            let (x, y) = (p.x.floor() as usize, p.y.floor() as usize);
            assert!(x < image.size[0] && y < image.size[1], "{segment:?}");
            image.pixels[y * image.size[0] + x]
        })
    }

    fn assert_meter_bands(about: About, theme: crate::theme::ThemeKind, face: bool) {
        let empty = paint_meter(about, Cue::none(Gap::NoRead), theme, face);
        assert!(empty.iter().all(|c| *c == empty[0]), "unread is not a poor grade");
        for gap in Gap::ALL {
            assert_eq!(paint_meter(about, Cue::none(gap), theme, face), empty, "{about:?} {gap:?}: abstention never fills a band");
        }
        for (level, filled) in [(Level::Poor, 1), (Level::Fair, 2), (Level::Good, 3)] {
            let colors = paint_meter(about, Cue::is(level), theme, face);
            for i in 0..3 {
                assert_eq!(colors[i] != empty[i], i < filled, "{about:?} {level:?}: three categorical bands, no score invented");
            }
        }
    }

    #[test]
    fn actual_whole_photo_meters_draw_three_ordinal_bands_and_abstain_without_filling() {
        use crate::theme::ThemeKind;
        for theme in [ThemeKind::Paper, ThemeKind::Charcoal] {
            assert_meter_bands(About::Focus, theme, false);
        }
    }

    #[test]
    fn actual_face_meter_keeps_tentative_wording_and_never_grades_unknown() {
        // The eyes' Poor reading is explicitly "Eyes may be closed", not
        // a blink classifier. All gap reasons must still be spoken verbatim.
        assert_meter_bands(About::Eyes, crate::theme::ThemeKind::Charcoal, true);
    }

    #[test]
    fn compare_status_is_short_unelided_and_full_reason_is_hover_and_accessible_only() {
        use crate::headless::HeadlessView;
        use crate::tests::fixtures::SyntheticLibrary;
        let lib = SyntheticLibrary::with_photos("compact-compare-status", 6);
        let mut app = lib.app();
        let ids = app.session.visible_cloned();
        app.run("stack.group", json!({"ids":ids,"top":ids[0],"collapsed":false})).unwrap();
        app.run("view.cull", json!({"ids":ids})).unwrap();
        let snap = super::super::snapshot(&app).expect("real frozen six-frame snapshot");
        assert_eq!(snap.frames.len(), 6);
        // Precisely the categorical reason from the actual compact Compare
        // witness; this is a renderer fixture, not a new quality inference.
        let frame = FrameVerdict {
            standing: None,
            issues: vec![],
            region: None,
            focus: Cue::none(Gap::Different),
            motion: Cue::none(Gap::Different),
            light: Cue::is(Level::Good),
            faces: vec![],
        };
        for width in [200.0, 244.0, 292.0] {
            for early in [false, true] {
                let verdict = Verdict {
                    best: Best::Tied(vec![0, 3]),
                    reason: Reason::NotAlike { tied: 2 },
                    frames: vec![frame.clone(); 6],
                    people: vec![],
                    early,
                };
                let read = json!({"status":"measured"});
                let mut view = HeadlessView::new();
                crate::theme::apply_kind(&view.ctx, crate::theme::ThemeKind::Charcoal);
                view.ctx.enable_accesskit();
                let title = if early { "Some not comparable · Early" } else { "Some not comparable" };
                let full = "Some are too different to compare";
                let draw = |ui: &mut Ui| whole_photo(ui, &snap, &read, Some(&verdict), Some(&frame), Some(0));
                let mut spoken = false;
                for i in 0..3 {
                    view.run(HeadlessView::raw_input(vec2(width, 220.0), 1.0, i as f64, vec![]), draw);
                    if let Some(update) = &view.accesskit {
                        spoken |= update
                            .nodes
                            .iter()
                            .any(|(_, n)| n.label().or(n.value()).is_some_and(|s| s.contains(full) && (!early || s.contains(words::EARLY))));
                    }
                    assert!(!view.painted_text().iter().any(|text| text.contains(full)), "idle long explanation");
                }
                assert!(spoken, "the full reason and early-read qualifier must remain accessible");
                let heading = view
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(t) if t.galley.job.text == title && !t.galley.elided => Some((t.visual_bounding_rect(), shape.clip_rect)),
                        _ => None,
                    })
                    .expect("short actual headline painted without elision");
                assert!(heading.1.contains_rect(heading.0) && heading.0.right() <= width, "{heading:?}");
                let targets = crate::widgets::take_registry(&view.ctx);
                let first = targets.iter().find(|(id, _)| id == "cull:meter:focus").unwrap().1;
                assert!(first.top() >= heading.0.bottom() && first.top() - heading.0.bottom() < 12.0, "no extra prose row");
                for id in ["focus", "motion", "light"] {
                    let row = targets.iter().find(|(key, _)| key == &format!("cull:meter:{id}")).unwrap().1;
                    assert!(row.is_positive() && row.right() <= width, "{row:?}");
                }
                let mut hover = false;
                for i in 0..10 {
                    let events = if i == 0 { vec![egui::Event::PointerMoved(heading.0.center())] } else { vec![] };
                    view.run(HeadlessView::raw_input(vec2(width, 220.0), 1.0, 3.0 + i as f64 * 0.25, events), draw);
                    hover |= view.painted_text().iter().any(|text| text.contains(full));
                }
                assert!(hover, "the actual status hover reveals the full reason");
            }
        }
    }

    #[test]
    fn compact_verdict_headlines_keep_distinct_abstention_and_pending_semantics() {
        use crate::tests::fixtures::SyntheticLibrary;
        let lib = SyntheticLibrary::with_photos("compact-verdict-cases", 3);
        let mut app = lib.app();
        let ids = app.session.visible_cloned();
        app.run("stack.group", json!({"ids":ids,"top":ids[0],"collapsed":false})).unwrap();
        app.run("view.cull", json!({"ids":ids})).unwrap();
        let snap = super::super::snapshot(&app).unwrap();
        let frame = FrameVerdict {
            standing: None,
            issues: vec![],
            region: None,
            focus: Cue::none(Gap::Different),
            motion: Cue::none(Gap::Different),
            light: Cue::none(Gap::NoRead),
            faces: vec![],
        };
        let cases = [
            (Reason::NotAlike { tied: 0 }, "Not comparable"),
            (Reason::NotAlike { tied: 2 }, "Some not comparable"),
            (Reason::NoDetail, "No detail to compare"),
            (Reason::OnlyOneRead, "Not compared"),
            (Reason::TooClose { tied: 2 }, "Too close to call"),
            (Reason::FocusMoved { tied: 2 }, "Sharp in different places"),
            (Reason::Bracket, "Exposure bracket"),
            (Reason::StillReading { read: 0, of: 3 }, "Not analyzed yet"),
            (Reason::StillReading { read: 2, of: 3 }, "2 of 3 read"),
            (Reason::OthersHaveIssues { issue: None, over: 1 }, "No clear best"),
        ];
        for (reason, title) in cases {
            let v = Verdict { best: Best::Unread, reason, frames: vec![frame.clone(); 3], people: vec![], early: false };
            assert_eq!(verdict_heading(&snap, &v, clear_best(&v)), title, "{reason:?}");
            assert!(verdict_detail(&v, Some(&frame), Some(0)).contains(&words::verdict(&v).to_string()));
        }
        let clear = Verdict {
            best: Best::Clear(0),
            reason: Reason::Sharper { percent: Some(20), over: 2 },
            frames: vec![frame; 3],
            people: vec![],
            early: true,
        };
        assert_eq!(verdict_heading(&snap, &clear, clear_best(&clear)), "Best · Frame 1 · Early");
        let mut hidden = snap.clone();
        hidden.frames.retain(|f| f.index != 0);
        assert_eq!(verdict_heading(&hidden, &clear, clear_best(&clear)), "Best frame hidden · Early");
    }

    #[test]
    fn paper_read_meter_uses_editorial_accent_for_positive_evidence() {
        // On Silver and Paper the old human Pick token is dark neutral,
        // making positive technical readings all read as black blocks.
        for theme in [crate::theme::ThemeKind::Paper, crate::theme::ThemeKind::Silver] {
            let actual = paint_meter(About::Focus, Cue::is(Level::Good), theme, false);
            let accent = crate::theme::ShellPalette::for_kind(theme).accent;
            assert_eq!(actual, [accent; 3], "positive technical evidence uses the restrained worktable accent");
        }
    }

    #[test]
    fn tracked_face_has_one_short_header_and_four_width_bounded_readings() {
        use crate::headless::HeadlessView;
        use crate::tests::fixtures::SyntheticLibrary;
        let dir = tempfile::tempdir().unwrap();
        let detector = dir.path().join(lightcraft_faces::known::YUNET_ID);
        std::fs::create_dir_all(&detector).unwrap();
        std::fs::write(detector.join("model.onnx"), lightcraft_faces::synthetic::tiny_face_detector_model()).unwrap();
        std::fs::write(detector.join("face-model.json"), b"{}").unwrap();
        let lib = SyntheticLibrary::with_dimensions("compact-face-inspector", 1, [384, 288]);
        let mut app = lib.app();
        app.session.face_models_dir = Some(dir.path().to_owned());
        let id = app.session.visible_cloned()[0];
        app.session.execute("reads.scan", &json!({"ids":[id],"wait":true})).unwrap();
        let read = app.session.execute("reads.of", &json!({"id":id})).unwrap();
        let summary: Summary = serde_json::from_value(read["summary"].clone()).unwrap();
        assert_eq!(summary.faces().len(), 1);
        // Inject only categorical comparative evidence into the real face
        // renderer. The crop itself comes from the authored synthetic photo.
        let measured = FaceCard {
            person: Some(0),
            prominent: true,
            version: lightcraft_reads::Version::Shared,
            eyes: Cue::none(Gap::NoLandmarks),
            sharpness: Cue::is(Level::Good),
            facing: Cue::is(Level::Fair),
            light: Cue::is(Level::Poor),
            bigger_smile: false,
        };
        for width in [200.0, 244.0, 292.0] {
            let mut view = HeadlessView::new();
            crate::theme::apply_kind(&view.ctx, crate::theme::ThemeKind::Silver);
            view.ctx.enable_accesskit();
            let mut spoken = false;
            let mut geometry = Vec::new();
            let mut clip = egui::Rect::NOTHING;
            let mut content = egui::Rect::NOTHING;
            for i in 0..3 {
                view.run(HeadlessView::raw_input(vec2(width, 260.0), 1.0, i as f64 / 60.0, vec![]), |ui| {
                    clip = ui.clip_rect();
                    content = ui.available_rect_before_wrap();
                    face_card(&mut app, ui, id, 0, &summary, Some(&measured));
                });
                geometry = crate::widgets::take_registry(&view.ctx);
                if let Some(update) = &view.accesskit {
                    spoken |= update.nodes.iter().any(|(_, n)| {
                        n.label().or(n.value()).is_some_and(|s| s.contains("Main face") && s.contains("One of the best versions of this face"))
                    });
                }
            }
            assert!(spoken, "full comparative role and version remain available to assistive technology");
            let crop = geometry.iter().find(|(name, _)| name == "cull:face:1").unwrap().1;
            let cues = ["eyes", "sharpness", "facing", "light"];
            for key in cues {
                let name = format!("cull:face:1:cue:{key}");
                let r = geometry.iter().find(|(id, _)| id == &name).unwrap().1;
                assert!(
                    r.is_positive() && r.right() <= width.min(content.right()).min(clip.right()) - 1.0,
                    "{name}: width {width}, cue {r:?}, content {content:?}, clip {clip:?}"
                );
                assert!(r.bottom() - crop.top() <= 132.0, "compact evidence block: {r:?} {crop:?}");
            }
            let painted = view.painted_text();
            assert!(painted.iter().any(|s| s == "Among best"), "{painted:?}");
            assert!(!painted.iter().any(|s| s == "Main face" || s.contains("One of the best versions")), "{painted:?}");
        }
    }

    #[test]
    fn face_setup_distinguishes_detector_from_recognition_and_unavailable_runtime() {
        assert_eq!(detector_setup(&json!({"runtime":false,"dir":"models"})), None);
        assert_eq!(detector_setup(&json!({"runtime":true,"dir":null})), None);
        assert_eq!(
            detector_setup(&json!({"runtime":true,"dir":"models","models":[
                {"id":"yunet-2023mar","role":"detector","installed":false},
                {"id":"sface-2021dec","role":"embedder","installed":true}
            ]})),
            Some(DetectorSetup::Download)
        );
        assert_eq!(
            detector_setup(&json!({"runtime":true,"dir":"models","enabled":false,"models":[
                {"id":"yunet-2023mar","role":"detector","installed":true}
            ]})),
            Some(DetectorSetup::Read)
        );
    }

    #[test]
    fn unavailable_cull_faces_offer_the_native_detector_setup_without_downloading() {
        use crate::headless::Headless;
        use crate::tests::fixtures::SyntheticLibrary;
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let lib = SyntheticLibrary::with_dimensions("cull-face-setup", 1, [256, 192]);
        let mut app = lib.app();
        app.session.face_models_dir = Some(dir.path().join("models"));
        let id = app.session.visible_cloned()[0];
        app.session.execute("reads.scan", &json!({"ids":[id],"wait":true})).unwrap();
        assert_eq!(app.session.execute("reads.of", &json!({"id":id})).unwrap()["faces"], "notAnalyzed");
        let mut h = Headless::new(app, [1400.0, 900.0], 1.0);
        let timeout = Duration::from_secs(20);
        h.app.run("view.cull", json!({})).unwrap();
        assert_eq!(h.request("ui.key", json!({"key":"Enter"}), timeout)["ok"], true);
        assert!(h.step_until(timeout, |h| h.app.widgets.iter().any(|(id, r)| id == "cull:faceSetup" && r.is_positive())));
        let painted = h.painted_text();
        assert!(!painted.iter().any(|s| s.contains("Whole-photo readings can still be available.")));
        assert!(!painted.iter().any(|s| s.contains("Face readings need a separate, optional detector.")));
        // The actionable setup remains real even when its explanatory prose
        // is moved to hover / Settings.
        assert_eq!(h.request("ui.clickWidget", json!({"id":"cull:faceSetup"}), timeout)["ok"], true);
        assert!(matches!(h.app.ui.dialog, Some(crate::state::Dialog::Settings { ref tab }) if tab == "models"));
        let list = h.app.session.execute("faces.models.list", &json!({})).unwrap();
        assert!(list["models"].as_array().unwrap().iter().all(|m| m["installed"] == false));
        assert_eq!(list["enabled"], false);
        assert_eq!(h.app.session.catalog.photo(id).unwrap().flag, lightcraft_catalog::Flag::None);
    }

    #[test]
    fn analyzed_face_cards_never_overlap_the_photo_stage() {
        use crate::headless::Headless;
        use crate::tests::fixtures::SyntheticLibrary;
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let models = dir.path().join("models");
        let detector = models.join(lightcraft_faces::known::YUNET_ID);
        std::fs::create_dir_all(&detector).unwrap();
        std::fs::write(detector.join("model.onnx"), lightcraft_faces::synthetic::tiny_face_detector_model()).unwrap();
        std::fs::write(detector.join("face-model.json"), b"{}").unwrap();
        let lib = SyntheticLibrary::with_dimensions("cull-face-rail", 1, [384, 288]);
        for [width, height] in [[1280.0, 850.0], [1600.0, 1000.0]] {
            let mut app = lib.app();
            app.session.face_models_dir = Some(models.clone());
            let id = app.session.visible_cloned()[0];
            app.session.execute("reads.scan", &json!({"ids":[id],"wait":true})).unwrap();
            let read = app.session.execute("reads.of", &json!({"id":id})).unwrap();
            assert_eq!(read["faces"], "analyzed");
            assert_eq!(read["summary"]["faces"].as_array().unwrap().len(), 1);
            let mut h = Headless::new(app, [width, height], 1.0);
            h.view.ctx.enable_accesskit();
            let timeout = Duration::from_secs(20);
            h.app.run("view.cull", json!({})).unwrap();
            assert_eq!(h.request("ui.key", json!({"key":"Enter"}), timeout)["ok"], true);
            assert!(h.step_until(timeout, |h| h.app.widgets.iter().any(|(id, r)| id == "cull:face:1" && r.is_positive())));
            let stage = h.app.widgets.iter().find(|(id, _)| id == "cull:stage").unwrap().1;
            let face = h.app.widgets.iter().find(|(id, _)| id == "cull:face:1").unwrap().1;
            assert!(stage.right() <= width - 292.0, "the full rail is reserved: {stage:?}");
            assert!(face.left() >= stage.right(), "face card overlapped by the stage: {face:?} {stage:?}");
            assert!(face.right() <= width && face.bottom() <= height, "face card outside the window: {face:?}");
            assert!(stage.width() >= width * 0.60, "the photo remains dominant: {stage:?}");
            // The intentional visual change is labels + meters instead of
            // sentence badges. Keep the old actual clipped-glyph witness, and
            // strengthen it with each meter's genuine visible hit and AX words.
            let cues = [("eyes", About::Eyes), ("sharpness", About::FaceSharpness), ("facing", About::Facing), ("light", About::FaceLight)];
            assert!(
                h.step_until(timeout, |h| cues
                    .iter()
                    .all(|(key, _)| { crate::control::widget_rect(&h.app, &format!("cull:face:1:cue:{key}")).is_some_and(|r| r.is_positive()) })),
                "four real face meters required"
            );
            for (key, about) in cues {
                assert_face_meter_in_rail(&h, stage, width, height, key, about);
            }
            assert_eq!(h.request("ui.clickWidget", json!({"id":"cull:face:1"}), timeout)["ok"], true);
            assert!(h.app.cull_view.zoom, "real face card click must zoom the photo");
        }
    }

    fn assert_face_meter_in_rail(h: &crate::headless::Headless, stage: Rect, width: f32, height: f32, key: &str, about: About) {
        let id = format!("cull:face:1:cue:{key}");
        let meter = crate::control::widget_rect(&h.app, &id).expect("actual meter rectangle");
        assert!(meter.is_positive() && meter.left() >= stage.right() && meter.right() <= width && meter.bottom() <= height, "{id}: {meter:?}");
        let hit = crate::control::widget_hit(&h.app, &id).expect("actual meter response");
        assert!(hit.interact_rect.expand(1.0).contains_rect(meter), "clipped {id}: {hit:?}");
        let text = tr(words::name(about));
        let painted = h
            .view
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(t) if t.galley.text() == text => {
                    let r = Rect::from_min_size(t.pos, t.galley.size());
                    (meter.expand(1.0).contains_rect(r)).then_some((r, shape.clip_rect))
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing painted, compact {text} label inside {meter:?}"));
        assert!(painted.1.expand(1.0).contains_rect(painted.0), "face cue clipped: {painted:?}");
        let tree = craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).unwrap();
        let node = &tree.update().nodes.iter().find(|(node_id, _)| *node_id == hit.id.accesskit_id()).expect("real meter AX node").1;
        assert!(node.label().or(node.value()).is_some_and(|s| s.starts_with(&format!("{text}: "))), "{node:?}");
    }

    // These are metadata-only originals: the passive preview slots must be
    // shown even while the exact physical thumbnails are unavailable. The
    // subsequent actual-package test supplies and checks distinct real pixels.
    #[test]
    fn mixed_stage_original_previews_are_passive_and_keep_review_context() {
        use crate::headless::Headless;
        use std::time::Duration;

        for [width, height] in [[1025.0, 800.0], [1600.0, 1000.0]] {
            let (mut h, ids) = mixed_preview_stage(width, height);
            let [raw, jpeg, heif, other] = ids;
            let timeout = Duration::from_secs(20);
            let marks = |h: &Headless| {
                ids.map(|id| {
                    let p = h.app.session.catalog.photo(id).unwrap();
                    (p.flag, p.rating, p.label, p.deleted)
                })
            };
            let facts = |h: &Headless| {
                let run = h.app.session.cull_run.as_ref().unwrap();
                (
                    run.serial,
                    run.run().save_position(),
                    run.run().navigation_witness(),
                    h.app.session.selection.clone(),
                    h.app.session.source,
                    h.app.session.filter.clone(),
                    h.app.session.catalog.settings().pairs,
                    marks(h),
                )
            };
            let before = facts(&h);
            let receipt = h.app.run("cull.undoLastInfo", json!({})).unwrap();
            assert_empty_stage_preview_slots(&mut h, [raw, jpeg, heif], width, height, timeout);
            let original_hit = crate::control::widget_hit(&h.app, &format!("exposure:inspect:{}", jpeg.0)).unwrap();
            // Probe the exact production entry on a root paint with unswapped
            // snapshot arguments, not just the next normal paint.
            let old_target = super::super::target(&h.app).unwrap();
            let current_rows = draw_mixed_preview_rows(&mut h, old_target);
            assert!(current_rows.iter().any(|(id, _)| id == &format!("exposure:preview-empty:{}", jpeg.0)), "direct probe positive control");

            assert_stale_stage_drawer_modes(&mut h, old_target, jpeg);
            assert_stale_stage_host_barriers(&mut h, old_target, jpeg);

            assert!(!h.app.widgets.iter().any(|(id, _)| id.starts_with("exposure:mark:") || id.starts_with("exposure:rate:")));
            assert_eq!(facts(&h), before);
            assert_eq!(h.app.run("cull.undoLastInfo", json!({})).unwrap(), receipt);

            assert_eq!(h.request("ui.clickWidget", json!({"id":"cull:reads-toggle"}), timeout)["ok"], true);
            h.step();
            assert!(!h.app.widgets.iter().any(|(id, _)| id.starts_with("exposure:preview")));
            assert!(
                !draw_mixed_preview_rows(&mut h, old_target).iter().any(|(id, _)| id.starts_with("exposure:")),
                "closed Reads cannot demand a preview or register a file link"
            );
            assert_eq!(facts(&h), before);
            assert_eq!(h.request("ui.clickWidget", json!({"id":"cull:reads-toggle"}), timeout)["ok"], true);
            assert!(h.step_until(timeout, |h| crate::control::widget_rect(&h.app, &format!("exposure:preview-empty:{}", jpeg.0)).is_some()));
            assert_eq!(facts(&h), before);

            navigate_mixed_stage_away_and_back(&mut h, [raw, jpeg, other], old_target, timeout);
            assert_eq!(marks(&h), before.7);
            assert!(h.app.session.catalog.settings().pairs);
            assert_eq!(h.app.ui.view, crate::state::ViewMode::Cull);
            assert_eq!(h.app.run("cull.undoLastInfo", json!({})).unwrap(), receipt);
            assert_prior_stage_row_identity_retired(&mut h, jpeg, original_hit.id);
            assert_eq!(marks(&h), before.7);

            assert_exact_mixed_stage_detail_link(&mut h, jpeg, old_target, timeout);
            assert_eq!(marks(&h), before.7);
            assert!(h.app.session.catalog.settings().pairs);
            assert_eq!(h.app.run("cull.undoLastInfo", json!({})).unwrap(), receipt);
        }
    }

    fn mixed_preview_stage(width: f32, height: f32) -> (crate::headless::Headless, [PhotoId; 4]) {
        use crate::headless::Headless;
        use lightcraft_catalog::{MediaKind, Op, Photo, Source};
        use std::time::Duration;

        let mut session = lightcraft_engine::Session::new();
        let ids = std::array::from_fn::<_, 4, _>(|_| session.catalog.alloc_photo_id());
        let [raw, jpeg, heif, other] = ids;
        let captured = "2026-01-01T10:00:00";
        for (id, name, format, kind, flag, rating, label) in [
            (raw, "PAIR.DNG", "DNG", MediaKind::Raw, Flag::Reject, 4, None),
            (jpeg, "PAIR.JPG", "JPEG", MediaKind::Image, Flag::Pick, 3, Some(ColorLabel::Blue)),
            (heif, "PAIR.HEIC", "HEIC", MediaKind::Image, Flag::None, 2, Some(ColorLabel::Red)),
            (other, "OTHER.JPG", "JPEG", MediaKind::Image, Flag::None, 1, None),
        ] {
            let mut photo = Photo::new(id, Source::File { path: format!("/synthetic-review-preview/{name}") }, name, format, 6000, 4000, captured);
            photo.kind = kind;
            photo.captured = Some(captured.into());
            photo.flag = flag;
            photo.rating = rating;
            photo.label = label;
            session.catalog.apply(Op::AddPhoto { photo: Box::new(photo) }).unwrap();
        }
        assert_eq!(session.catalog.shown_for(jpeg), raw);
        assert_eq!(session.catalog.shown_for(heif), raw);
        assert_eq!(session.catalog.companions(raw).len(), 2);
        let mut app = LightcraftApp::new(session, crate::Services { png: None, ..Default::default() });
        app.ui.settings.gpu = false;
        app.run("library.pairs", json!({"on":true})).unwrap();
        app.run("reads.pause", json!({"on":true})).unwrap();
        app.run("library.select", json!({"ids":[other.0],"active":other.0})).unwrap();
        let mut h = Headless::new(app, [width, height], 1.0);
        h.view.ctx.enable_accesskit();
        let timeout = Duration::from_secs(20);
        h.app.run("view.cull", json!({"ids":[raw.0,other.0],"name":"Mixed originals"})).unwrap();
        assert_eq!(h.request("ui.key", json!({"key":"Enter"}), timeout)["ok"], true);
        h.app.run("cull.scope", json!({"scope":"all"})).unwrap();
        h.app.run("cull.go", json!({"photo":raw.0})).unwrap();
        assert!(matches!(h.app.cull_view.mode, super::super::Mode::Stage));
        (h, ids)
    }

    fn assert_empty_stage_preview_slots(
        h: &mut crate::headless::Headless,
        members: [PhotoId; 3],
        width: f32,
        height: f32,
        timeout: std::time::Duration,
    ) {
        if !h.app.cull_view.reads {
            h.step();
            assert_eq!(h.request("ui.clickWidget", json!({"id":"cull:reads-toggle"}), timeout)["ok"], true);
        }
        for member in members {
            let id = format!("exposure:preview-empty:{}", member.0);
            assert!(h.step_until(timeout, |h| crate::control::widget_rect(&h.app, &id).is_some()), "{id}");
            let r = crate::control::widget_rect(&h.app, &id).unwrap();
            let stage = crate::control::widget_rect(&h.app, "cull:stage").unwrap();
            assert!(r.is_positive() && r.left() >= stage.right() && r.right() <= width && r.bottom() <= height, "{id}: {r:?}, stage {stage:?}");
            assert!(crate::control::widget_hit(&h.app, &id).is_none(), "a preview slot never owns a click");
            assert!(crate::control::widget_rect(&h.app, &format!("exposure:preview:{}", member.0)).is_none(), "no borrowed preview");
            assert!(
                crate::control::widget_hit(&h.app, &format!("exposure:inspect:{}", member.0)).is_some(),
                "existing Detail link remains available"
            );
        }
    }

    fn draw_mixed_preview_rows(h: &mut crate::headless::Headless, target: super::super::Target) -> Vec<(String, Rect)> {
        let mut view = crate::headless::HeadlessView::new();
        crate::theme::apply_kind(&view.ctx, crate::theme::ThemeKind::Silver);
        let mut geometry = Vec::new();
        for i in 0..3 {
            view.run(crate::headless::HeadlessView::raw_input(vec2(260.0, 380.0), 1.0, i as f64 / 60.0, vec![]), |ui| {
                exposure_files(&mut h.app, ui, target);
            });
            geometry = crate::widgets::take_registry(&view.ctx);
        }
        geometry
    }

    fn assert_stale_stage_drawer_modes(h: &mut crate::headless::Headless, old_target: super::super::Target, jpeg: PhotoId) {
        // Also exercise the real rows entry with a stale Stage paint
        // after local drawer/mode changes. Compare and the actual AB
        // pair/single fallback keep their existing read-only text links
        // only when their own drawer is open, without the new previews.
        let ab_reads = h.app.cull_view.ab.reads;
        let inspect = format!("exposure:inspect:{}", jpeg.0);
        h.app.cull_view.mode = super::super::Mode::Compare;
        h.app.cull_view.reads = true;
        let compare = draw_mixed_preview_rows(h, old_target);
        assert!(compare.iter().any(|(id, _)| id == &inspect));
        assert!(!compare.iter().any(|(id, _)| id.starts_with("exposure:preview")));
        h.app.cull_view.reads = false;
        assert!(!draw_mixed_preview_rows(h, old_target).iter().any(|(id, _)| id.starts_with("exposure:")), "closed Compare drawer");
        h.app.cull_view.mode = super::super::Mode::AB;
        let snapshot = super::super::snapshot(&h.app).unwrap();
        let paired = super::super::ab::pair(&h.app, &snapshot).is_some();
        h.app.cull_view.ab.reads = paired;
        h.app.cull_view.reads = !paired;
        let ab = draw_mixed_preview_rows(h, old_target);
        assert!(ab.iter().any(|(id, _)| id == &inspect), "the active AB drawer still has its file links");
        assert!(!ab.iter().any(|(id, _)| id.starts_with("exposure:preview")));
        h.app.cull_view.ab.reads = !paired;
        h.app.cull_view.reads = paired;
        assert!(
            !draw_mixed_preview_rows(h, old_target).iter().any(|(id, _)| id.starts_with("exposure:")),
            "the inactive AB drawer cannot own a stale row"
        );
        h.app.cull_view.mode = super::super::Mode::Board;
        h.app.cull_view.reads = true;
        assert!(
            !draw_mixed_preview_rows(h, old_target).iter().any(|(id, _)| id.starts_with("exposure:")),
            "Board has no Stage drawer even at the same target"
        );
        h.app.cull_view.mode = super::super::Mode::Stage;
        h.app.cull_view.ab.reads = ab_reads;
        h.app.cull_view.reads = true;
    }

    fn assert_stale_stage_host_barriers(h: &mut crate::headless::Headless, old_target: super::super::Target, jpeg: PhotoId) {
        let inspect = format!("exposure:inspect:{}", jpeg.0);
        // A host barrier can become visible after the parent snapshot.
        // Probe before that overlay is drawn, without actually opening a
        // library or executing any prompt action.
        h.app.ui.dialog = Some(crate::state::Dialog::Archive);
        assert!(!draw_mixed_preview_rows(h, old_target).iter().any(|(id, _)| id.starts_with("exposure:")), "covered dialog");
        h.app.ui.dialog = None;
        h.app.quit_prompt = Some(crate::QuitPrompt::Tasks("synthetic task prompt".into()));
        assert!(crate::panels::notices::blocks_input(&h.app));
        assert!(!draw_mixed_preview_rows(h, old_target).iter().any(|(id, _)| id.starts_with("exposure:")), "covered notices prompt");
        h.app.quit_prompt = None;
        h.app.library_problem = Some(crate::panels::library_problem::LibraryProblem::new("/synthetic-no-open", "synthetic problem"));
        assert!(crate::panels::library_problem::blocks_dialog_input(&h.app));
        assert!(!draw_mixed_preview_rows(h, old_target).iter().any(|(id, _)| id.starts_with("exposure:")), "covered library problem");
        h.app.library_problem = None;
        assert!(crate::library_open::later(&mut h.app, "app.openLibrary", &json!({"path":"/synthetic-no-open"})).is_some());
        assert!(crate::library_open::blocks_input(&h.app));
        assert!(!draw_mixed_preview_rows(h, old_target).iter().any(|(id, _)| id.starts_with("exposure:")), "covered pending library open");
        h.app.opening_library = None;
        assert!(
            draw_mixed_preview_rows(h, old_target).iter().any(|(id, _)| id == &inspect),
            "the current open Stage drawer still renders after an unexecuted blocker"
        );
    }

    fn navigate_mixed_stage_away_and_back(
        h: &mut crate::headless::Headless,
        [raw, jpeg, other]: [PhotoId; 3],
        old_target: super::super::Target,
        timeout: std::time::Duration,
    ) {
        // Moving deliberately to another exposure clears this rail's
        // member geometry; returning displays current exact membership.
        h.app.run("cull.go", json!({"photo":other.0})).unwrap();
        assert_ne!(super::super::target(&h.app), Some(old_target));
        let stale = draw_mixed_preview_rows(h, old_target);
        assert!(
            !stale.iter().any(|(id, _)| id.starts_with("exposure:preview") || id.starts_with("exposure:inspect")),
            "old snapshot after navigation"
        );
        h.step();
        assert!(!h.app.widgets.iter().any(|(id, _)| id.starts_with("exposure:preview")));
        h.app.run("cull.go", json!({"photo":raw.0})).unwrap();
        assert!(h.step_until(timeout, |h| crate::control::widget_rect(&h.app, &format!("exposure:preview-empty:{}", jpeg.0)).is_some()));
    }

    fn assert_prior_stage_row_identity_retired(h: &mut crate::headless::Headless, jpeg: PhotoId, original_hit_id: egui::Id) {
        let fresh_hit = crate::control::widget_hit(&h.app, &format!("exposure:inspect:{}", jpeg.0)).unwrap();
        assert_ne!(original_hit_id, fresh_hit.id, "stage ABA must retire the prior modified row's native identity");
        h.events.push(egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
            action: egui::accesskit::Action::Click,
            target_tree: egui::accesskit::TreeId::ROOT,
            target_node: original_hit_id.accesskit_id(),
            data: None,
        }));
        h.step();
        assert_eq!(h.app.ui.view, crate::state::ViewMode::Cull, "stale AX row must not switch to Detail");
    }

    fn assert_exact_mixed_stage_detail_link(
        h: &mut crate::headless::Headless,
        jpeg: PhotoId,
        old_target: super::super::Target,
        timeout: std::time::Duration,
    ) {
        // The old explicit link still leaves Review to inspect an exact
        // file. Unlike the passive thumbnail, this does change selection.
        let before_detail = h.app.session.cull_run.as_ref().unwrap().run().save_position();
        assert_eq!(h.request("ui.clickWidget", json!({"id":format!("exposure:inspect:{}",jpeg.0)}), timeout)["ok"], true);
        assert_eq!(h.app.ui.view, crate::state::ViewMode::Detail);
        let stale = draw_mixed_preview_rows(h, old_target);
        assert!(!stale.iter().any(|(id, _)| id.starts_with("exposure:preview") || id.starts_with("exposure:inspect")), "old snapshot after exit");
        assert_eq!(h.app.session.active(), Some(jpeg));
        assert_eq!(h.app.session.selection.ids.as_slice(), &[jpeg]);
        assert_eq!(h.app.session.cull_run.as_ref().unwrap().run().save_position(), before_detail);
    }

    /// Synthetic loader, real renderer/current texture and trim. A visible
    /// edited RAW already cached by an ordinary grid request must survive
    /// tight memory pressure without the passive rail requesting a decode.
    #[test]
    fn current_edited_raw_review_preview_survives_trim_without_a_new_job() {
        use lightcraft_catalog::{MediaKind, Op, Photo, Source};
        use std::sync::Arc;
        use std::time::{Duration, Instant};

        let mut session = lightcraft_engine::Session::new();
        session.media.file_loader = Some(Arc::new(|_, _, _| {
            let mut image = lightcraft_raster::Rgb32f::new(8, 8);
            image.data.fill([0.3, 0.2, 0.1]);
            Ok((image, Default::default()))
        }));
        session.media.reduced_loader = None;
        let raw = session.catalog.alloc_photo_id();
        let jpeg = session.catalog.alloc_photo_id();
        let captured = "2026-01-01T10:00:00";
        let mut p = Photo::new(raw, Source::File { path: "/synthetic-review-trim/PAIR.DNG".into() }, "PAIR.DNG", "DNG", 8, 8, captured);
        p.kind = MediaKind::Raw;
        p.flag = Flag::Reject;
        p.captured = Some(captured.into());
        let mut edit = p.camera_defaults();
        edit.light.exposure = 0.5;
        p.develop = Arc::new(edit);
        session.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
        let mut p = Photo::new(jpeg, Source::File { path: "/synthetic-review-trim/PAIR.JPG".into() }, "PAIR.JPG", "JPEG", 8, 8, captured);
        p.kind = MediaKind::Image;
        p.flag = Flag::Pick;
        p.captured = Some(captured.into());
        session.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
        assert_eq!(session.catalog.shown_for(jpeg), raw);
        let mut app = LightcraftApp::new(session, crate::Services { png: None, ..Default::default() });
        app.ui.settings.gpu = false;
        app.run("library.pairs", json!({"on":true})).unwrap();
        app.run("reads.pause", json!({"on":true})).unwrap();
        app.run("view.cull", json!({"ids":[raw.0]})).unwrap();
        // This direct widget/renderer test, unlike the full Headless test
        // above, bypasses the Stage's normal thumbnail warming requests.
        app.cull_view.mode = super::super::Mode::Stage;
        app.cull_view.reads = true;
        let target = super::super::target(&app).unwrap();
        let witness = app.session.cull_run.as_ref().unwrap().run().navigation_witness().unwrap();
        let p = app.session.catalog.photo(raw).unwrap().clone();
        assert!(!app.session.embedded_thumb_is_final(&p));
        let mut view = crate::headless::HeadlessView::new();
        crate::theme::apply_kind(&view.ctx, crate::theme::ThemeKind::Silver);
        // Seed the by-now-current edited RAW once via the ordinary grid.
        super::super::super::grid::request_thumb(&mut app, raw, 256, 10);
        let start = Instant::now();
        while app.renderer.thumb_of_current(&p).is_none() {
            assert!(start.elapsed() < Duration::from_secs(20), "exact edited RAW thumbnail never arrived");
            app.renderer.poll(&view.ctx, &mut app.session);
            std::thread::sleep(Duration::from_millis(5));
        }
        let made = app.renderer.thumb_jobs_built;
        assert!(made > 0);
        let name = format!("exposure:preview:{}", raw.0);
        for i in 0..5 {
            view.run(crate::headless::HeadlessView::raw_input(vec2(260.0, 120.0), 1.0, i as f64 / 60.0, vec![]), |ui| {
                exposure_file_preview(&mut app, ui, target, &witness, &p);
            });
            let drawn = crate::widgets::take_registry(&view.ctx);
            assert!(drawn.iter().any(|(id, r)| id == &name && r.is_positive()), "exact RAW preview vanished in frame {i}");
            app.renderer.frame_drawn();
            app.renderer.evict_thumbs_within(&Default::default(), 0);
            assert!(app.renderer.thumb_of_current(&p).is_some(), "visible exact RAW was evicted");
            assert_eq!(app.renderer.thumb_jobs_built, made, "passive preview must not start another RAW decode");
        }
        app.cull_view.reads = false;
        for i in 5..8 {
            view.run(crate::headless::HeadlessView::raw_input(vec2(260.0, 120.0), 1.0, i as f64 / 60.0, vec![]), |ui| {
                exposure_file_preview(&mut app, ui, target, &witness, &p);
            });
            assert!(!crate::widgets::take_registry(&view.ctx).iter().any(|(id, _)| id == &name));
            app.renderer.frame_drawn();
            app.renderer.evict_thumbs_within(&Default::default(), 0);
        }
        assert!(app.renderer.thumb_of_current(&p).is_none(), "closed Reads must not keep the RAW texture");
        assert_eq!(app.renderer.thumb_jobs_built, made);
    }

    #[test]
    fn only_a_completed_detector_may_say_no_faces() {
        assert_eq!(face_state(&json!({"status":"measured","faces":"analyzed"}), Some(0)), FaceState::NoneDetected);
        assert_eq!(face_state(&json!({"status":"measured","faces":"analyzed"}), Some(3)), FaceState::Detected(3));
        assert_eq!(face_state(&json!({"status":"measured","faces":"analyzed","boxes":[{}]}), Some(0)), FaceState::TooUncertain);
        assert_eq!(face_state(&json!({"status":"measured","faces":"analyzed"}), None), FaceState::NotAnalyzed);
        assert_eq!(face_state(&json!({"status":"measured","faces":"notAnalyzed"}), Some(0)), FaceState::NotAnalyzed);
        assert_eq!(face_state(&json!({"status":"measured","faces":"failed"}), Some(0)), FaceState::Failed);
        assert_eq!(face_state(&json!({"status":"notAnalyzed"}), None), FaceState::Pending);
        assert_eq!(face_state(&json!({"status":"forgotten"}), None), FaceState::Forgotten);
        assert_eq!(face_state(&json!({"status":"unavailable"}), None), FaceState::Unavailable);
    }

    #[test]
    fn only_a_clear_comparable_verdict_gets_a_best_badge() {
        let absent = Cue::none(Gap::NoRead);
        let frame = FrameVerdict { standing: None, issues: vec![], region: None, focus: absent, motion: absent, light: absent, faces: vec![] };
        let mut v = Verdict {
            best: Best::Clear(1),
            reason: Reason::Sharper { percent: None, over: 1 },
            frames: vec![frame.clone(), frame],
            people: vec![],
            early: true,
        };
        assert_eq!(clear_best(&v), Some(1));
        v.best = Best::Tied(vec![1, 0]);
        assert_eq!(clear_best(&v), None);
        v.best = Best::Clear(1);
        for reason in [
            Reason::Bracket,
            Reason::OnlyOneRead,
            Reason::NoDetail,
            Reason::TooClose { tied: 2 },
            Reason::NotAlike { tied: 0 },
            Reason::FocusMoved { tied: 2 },
        ] {
            v.reason = reason;
            assert_eq!(clear_best(&v), None);
        }
        v.reason = Reason::Sharper { percent: None, over: 1 };
        v.best = Best::Clear(2);
        assert_eq!(clear_best(&v), None);
    }

    #[test]
    fn compact_badges_do_not_turn_ambiguous_eyes_into_a_definite_claim() {
        assert_eq!(compact_cue(About::Eyes, Cue::is(Level::Poor)), "May be closed");
        assert_eq!(compact_cue(About::Eyes, Cue::none(Gap::SameInAll)), "Looks the same");
        assert_eq!(compact_cue(About::Eyes, Cue::none(Gap::TooSoft)), "Too soft to read");
    }

    #[test]
    fn untracked_face_is_not_assumed_background() {
        let mut face = FaceCard {
            person: None,
            prominent: false,
            version: lightcraft_reads::Version::Unknown,
            eyes: Cue::none(Gap::NoRead),
            sharpness: Cue::none(Gap::NoRead),
            facing: Cue::none(Gap::NoRead),
            light: Cue::none(Gap::NoRead),
            bigger_smile: false,
        };
        assert!(!is_background(None));
        assert!(!is_background(Some(&face)));
        face.person = Some(0);
        assert!(is_background(Some(&face)));
        face.prominent = true;
        assert!(!is_background(Some(&face)));
    }
}
