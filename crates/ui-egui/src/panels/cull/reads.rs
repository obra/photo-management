//! Reading cards for the cull stage. Keep the photographer's picture dominant: three ordinal
//! bands for an actual reading, an empty meter for an abstention, full words on hover and in AX.
//! Never synthesize an aggregate quality score.
use super::Snapshot;
use crate::{LightcraftApp, i18n::tr, theme::Tokens};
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
            json!({"tab":"faces"}),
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

fn indicator(t: Tokens, cue: Cue) -> Color32 {
    match cue.level {
        Some(Level::Good) => t.pick,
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

fn card(ui: &mut Ui, highlight: bool, add: impl FnOnce(&mut Ui)) {
    let t = Tokens::get(ui.ctx());
    egui::Frame::new()
        .fill(t.field)
        .stroke(Stroke::new(1.0, if highlight { t.focus } else { t.divider }))
        .corner_radius(5.0)
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            add(ui);
        });
}

fn note(ui: &mut Ui, text: &str, explanation: Option<&str>) {
    let t = Tokens::get(ui.ctx());
    card(ui, false, |ui| {
        ui.label(RichText::new(tr(text)).color(t.text).strong());
        if let Some(explanation) = explanation {
            ui.label(RichText::new(tr(explanation)).small().color(t.text_label));
        }
    });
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
    let step = 18.0;
    let start = row.right() - (3.0 * step - 3.0);
    for i in 0..3 {
        let rect = Rect::from_min_size(pos2(start + i as f32 * step, row.center().y - 4.5), vec2(15.0, 9.0));
        let fill = if i < filled { indicator(t, cue) } else { t.inset };
        ui.painter().rect(rect, 2.0, fill, Stroke::new(1.0, t.text_dim), egui::StrokeKind::Inside);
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
    let width = ui.available_width().min((ui.clip_rect().right() - ui.cursor().min.x).max(1.0)).max(1.0);
    let font = egui::FontId::proportional(12.0);
    let (row, response) = ui.allocate_exact_size(vec2(width, 20.0), egui::Sense::hover());
    // Compact labels use the remaining real clipped rail width; no content
    // measurement or localized text may push the inspector over the stage.
    let (text, text_width) = if width >= 112.0 {
        meter_track(ui, row, cue, t, font.clone());
        (name.to_owned(), width - 73.0)
    } else {
        (format!("{name} · {}", tr(compact_cue(about, cue))), width)
    };
    let galley = crate::widgets::one_line(ui.painter(), &text, font, t.text_label, text_width);
    ui.painter().galley(pos2(row.left(), row.center().y - galley.size().y * 0.5), galley, t.text_label);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &full));
    crate::widgets::screen_reader_name(ui.ctx(), response.id, &full);
    crate::widgets::register_response(id, row, &response);
    response.on_hover_text(&full);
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

fn face_card(app: &mut LightcraftApp, ui: &mut Ui, id: PhotoId, idx: usize, summary: &Summary, reading: Option<&FaceCard>) {
    let t = Tokens::get(ui.ctx());
    card(ui, false, |ui| {
        ui.horizontal_top(|ui| {
            let (crop, response) = ui.allocate_exact_size(vec2(50.0, 50.0), egui::Sense::click());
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
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{}: {name}", tr("Zoom to face"))));
            crate::widgets::register(ui, format!("cull:face:{}", idx + 1), crop);
            if super::release_pointer_focus(&response).clicked() {
                app.cull_view.center = uv.center();
                app.cull_view.zoom = true;
                app.cull_view.armed = None;
            }
            response.on_hover_text(tr("Zoom to face"));
            ui.vertical(|ui| {
                ui.label(RichText::new(name).strong().color(t.text));
                if let Some(c) = reading {
                    // Prominence is a measured property of the comparison, not a guess from
                    // a rectangle. An untracked face does not get called background.
                    if c.person.is_some() {
                        ui.label(RichText::new(tr(if c.prominent { "Main face" } else { "Background face" })).small().color(t.text_label));
                    }
                    if let Some(version) = words::version(c.version) {
                        ui.label(RichText::new(tr(version)).small().color(t.text_label));
                    } else if c.person.is_none() {
                        ui.label(RichText::new(tr("Not compared")).small().color(t.text_label));
                    }
                } else {
                    ui.label(RichText::new(tr("Not compared")).small().color(t.text_label));
                }
            });
        });
        if let Some(c) = reading.filter(|c| c.person.is_some()) {
            // Compact bounded rows retain the actual face crop and exact
            // spoken reading without four individually framed sentences.
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing = vec2(4.0, 1.0);
                badge(ui, idx + 1, "eyes", About::Eyes, c.eyes);
                badge(ui, idx + 1, "sharpness", About::FaceSharpness, c.sharpness);
                badge(ui, idx + 1, "facing", About::Facing, c.facing);
                badge(ui, idx + 1, "light", About::FaceLight, c.light);
            });
            if c.bigger_smile {
                ui.label(RichText::new(tr(words::BIGGER_SMILE)).small().color(t.text_label));
            }
        }
    });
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
        let phrase = words::verdict(v);
        phrase.fill(tr(phrase.text))
    };
    if v.early {
        title.push_str(&format!(" · {}", tr(words::EARLY)));
    }
    title
}

fn whole_photo(ui: &mut Ui, s: &Snapshot, read: &Value, verdict: Option<&Verdict>, frame: Option<&FrameVerdict>, index: Option<usize>) {
    let t = Tokens::get(ui.ctx());
    section(ui, "Whole photo", None);
    if let Some(v) = verdict {
        let best = clear_best(v);
        let current_best = best.is_some() && best == index;
        card(ui, current_best, |ui| {
            // One truthful headline: tie, abstention, bracket or clear
            // recommendation. Retain comparison reasons/region/issues on
            // hover/AX rather than repeat a sentence beside every meter.
            let title = verdict_heading(s, v, best);
            let detail = verdict_detail(v, frame, index);
            let response = ui.label(RichText::new(&title).strong().color(t.text));
            crate::widgets::screen_reader_name(ui.ctx(), response.id, &format!("{title}\n{detail}"));
            response.on_hover_text(detail);
            if let Some(f) = frame {
                for (about, cue) in [(About::Focus, f.focus), (About::Motion, f.motion), (About::Light, f.light)] {
                    detail_row(ui, about, cue);
                }
                // A present issue (especially tentative eyes or a blown face)
                // is useful decision context. Show one concise warning rather
                // than bury it; the full list remains in the headline details.
                if let Some(issue) = f.issues.first() {
                    let response = ui.label(RichText::new(tr(words::short(*issue))).small().color(t.caution));
                    crate::widgets::screen_reader_name(ui.ctx(), response.id, tr(words::issue(*issue)));
                    response.on_hover_text(tr(words::issue(*issue)));
                }
            }
        });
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

fn exposure_files(app: &mut LightcraftApp, ui: &mut Ui, id: PhotoId) {
    let catalog = &app.session.catalog;
    let companions = catalog.companions(id);
    if companions.is_empty() {
        return;
    }
    let Some(raw) = catalog.photo(id) else { return };
    let linked = catalog.settings().pairs;
    let photos = std::iter::once(raw).chain(companions.iter().filter_map(|id| catalog.photo(*id))).cloned().collect::<Vec<_>>();
    section(ui, "Exposure files", Some(format!("{}", photos.len())));
    if photos.iter().any(|p| (p.flag, p.rating, p.label) != (raw.flag, raw.rating, raw.label)) {
        note(ui, "Different decisions on companion files", Some("Existing file decisions are protected when culling other frames."));
    }
    ui.small(tr(if linked {
        "Explicit decisions apply to all files of this exposure."
    } else {
        "Decisions apply to the displayed RAW only. A picked companion keeps the exposure picked; unmarked companions keep it open until they are decided. Link actions in Settings to decide together."
    }));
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
        let response = ui.link(photo.file_name.as_str()).on_hover_text(tr("Inspect this original in Detail"));
        crate::widgets::register_response(format!("exposure:inspect:{}", photo.id.0), response.rect, &response);
        if response.clicked() {
            super::super::grid::inspect_exposure_file(app, ui.ctx(), id, photo.id);
        }
        ui.small(format!("{flag} · {} ★ · {label}", photo.rating));
    }
}

pub(super) fn show(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot) {
    // egui's exact-size right panel has already reserved the inspector width and
    // cross-axis height. A child layout may need more space (face cards, translated
    // labels, or scrollbars), but it must not inflate the parent's measured frame:
    // that would move the right panel's inner edge and let CentralPanel cover it.
    let bounds = ui.available_rect_before_wrap();
    let mut content = ui.new_child(egui::UiBuilder::new().id_salt("cull-reads-content").max_rect(bounds));
    content.shrink_clip_rect(bounds);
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
    let n = match state {
        FaceState::Detected(n) => n,
        _ => 0,
    };
    let mut faces: Vec<_> = (0..n).collect();
    faces.sort_by_key(|&i| (is_background(face_cards.get(i)), i));
    let bg = faces.iter().filter(|&&i| is_background(face_cards.get(i))).count();
    let visible: Vec<_> = faces.into_iter().filter(|&i| app.cull_view.background_faces || !is_background(face_cards.get(i))).collect();

    // A single vertical scroll container owns the bounded inspection rail.
    // Whole-photo evidence stays reachable before a long face list; companion
    // decisions still come first, and no nested area widens the panel.
    egui::ScrollArea::vertical().id_salt("cull-reads-panel").auto_shrink([false, false]).show(ui, |ui| {
        exposure_files(app, ui, id);
        whole_photo(ui, s, &read, verdict.as_ref(), frame, frame_index);
        #[cfg(not(target_arch = "wasm32"))]
        crate::panels::aesthetics::show(app, ui, id, "cull:meter:aesthetics");
        ui.add_space(8.0);
        section(ui, "Faces", (n > 0).then(|| format!("{n} {}", tr("faces"))));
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
                let response = ui.button(tr(label));
                crate::widgets::register(ui, "cull:backgroundFaces", response.rect);
                if super::release_pointer_focus(&response).clicked() {
                    app.cull_view.background_faces = !app.cull_view.background_faces;
                }
                response.on_hover_text(tr("Toggle background faces (F)"));
            }
            if !app.cull_view.background_faces && bg > 0 {
                ui.label(RichText::new(format!("{bg} {}", tr("background faces"))).small().color(Tokens::get(ui.ctx()).text_label));
            }
            if let Some(summary) = summary.as_ref() {
                // In a group portrait only the visible card crops request textures. The
                // stored face list is bounded by the survey record; no new read is triggered.
                for &idx in &visible {
                    face_card(app, ui, id, idx, summary, face_cards.get(idx));
                    ui.add_space(4.0);
                }
            }
        }
    });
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
        assert!(matches!(h.app.ui.dialog, Some(crate::state::Dialog::Settings { ref tab }) if tab == "faces"));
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
