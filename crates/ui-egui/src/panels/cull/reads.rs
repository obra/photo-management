//! Honest machine reads and face crops. Gaps remain visible, never good scores.
use super::{Snapshot, button};
use crate::{LightcraftApp, i18n::tr, theme::Tokens};
use egui::{Rect, RichText, Ui, pos2, vec2};
use lightcraft_catalog::PhotoId;
use lightcraft_reads::words::About;
use lightcraft_reads::{Cue, Level, Summary, words};
use serde_json::json;

fn cue(ui: &mut Ui, about: About, c: Cue) {
    let t = Tokens::get(ui.ctx());
    let (color, n) = match c.level {
        Some(Level::Good) => (t.pick, 3),
        Some(Level::Fair) => (t.caution, 2),
        Some(Level::Poor) => (t.reject, 1),
        None => (t.text_dim, 0),
    };
    let (rect, response) = ui.allocate_exact_size(vec2(18.0, 24.0), egui::Sense::hover());
    let center = rect.center();
    ui.painter().circle_stroke(center, 6.0, egui::Stroke::new(1.0, t.divider));
    if n > 0 {
        ui.painter().circle_stroke(center, 6.0, egui::Stroke::new(n as f32, color));
    }
    let text = tr(words::cue(about, c));
    response.on_hover_text(text);
}
pub(super) fn show(app: &mut LightcraftApp, ui: &mut Ui, s: &Snapshot) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(tr("Faces")).small().strong());
        if button(ui, if app.cull_view.background_faces { "Hide background" } else { "Show background" }, "Toggle background faces (F)") {
            app.cull_view.background_faces = !app.cull_view.background_faces;
        }
    });
    let id = PhotoId(s.target.photo);
    let read = app.run("reads.of", json!({"id":id.0})).unwrap_or_default();
    let summary = serde_json::from_value::<Summary>(read["summary"].clone()).ok();
    let verdict = app.cull_view.verdict.clone();
    let frame_index = s.frames.iter().find(|f| f.id == id.0).map(|f| f.index);
    let frame = verdict.as_ref().and_then(|v| frame_index.and_then(|i| v.frames.get(i)));
    if let Some(summary) = summary {
        let face_cards = frame.map(|f| f.faces.as_slice()).unwrap_or_default();
        let mut order: Vec<_> = (0..summary.faces().len()).collect();
        order.sort_by_key(|&i| (!face_cards.get(i).is_some_and(|f| f.prominent), i));
        let visible: Vec<_> =
            order.iter().copied().filter(|&i| app.cull_view.background_faces || face_cards.get(i).is_none_or(|f| f.prominent)).collect();
        if order.is_empty() {
            ui.label(if read["faces"] == "analyzed" { tr(words::NO_FACES) } else { tr("Face readings unavailable") });
        } else {
            let hidden = order.len().saturating_sub(visible.len());
            if hidden > 0 {
                ui.label(format!("{hidden} {}", tr("background faces")));
            }
            let height = (ui.available_height() - 145.0).max(80.0);
            egui::ScrollArea::vertical().id_salt("cull-faces").max_height(height).show_rows(ui, 73.0, visible.len(), |ui, range| {
                for &idx in &visible[range] {
                    let rect = summary.faces()[idx].rect();
                    let c = face_cards.get(idx);
                    ui.horizontal(|ui| {
                        let (crop, response) = ui.allocate_exact_size(vec2(60.0, 60.0), egui::Sense::click());
                        let uv = Rect::from_min_max(pos2(rect.x0, rect.y0), pos2(rect.x1, rect.y1));
                        super::pictures::face(app, ui, id, crop, uv);
                        if super::release_pointer_focus(&response).clicked() {
                            app.cull_view.center = uv.center();
                            app.cull_view.zoom = true;
                            app.cull_view.armed = None;
                        }
                        ui.vertical(|ui| {
                            ui.label(format!("{} {}", tr("Face"), idx + 1));
                            if let Some(c) = c {
                                ui.horizontal(|ui| {
                                    cue(ui, About::Eyes, c.eyes);
                                    cue(ui, About::FaceSharpness, c.sharpness);
                                    cue(ui, About::Facing, c.facing);
                                    cue(ui, About::FaceLight, c.light);
                                });
                            } else {
                                ui.label(tr("Not compared"));
                            }
                        });
                    });
                }
            });
        }
    } else {
        ui.label(if read["status"] == "unavailable" { tr("Readings unavailable") } else { tr("Not analyzed yet") });
    }
    ui.separator();
    ui.label(RichText::new(tr("Whole photo")).small().strong());
    if let Some(v) = verdict.as_ref() {
        let phrase = words::verdict(v);
        ui.label(phrase.fill(tr(phrase.text)));
        if v.early {
            ui.label(RichText::new(tr(words::EARLY)).small());
        }
        if let Some(f) = frame {
            ui.horizontal(|ui| {
                cue(ui, About::Focus, f.focus);
                cue(ui, About::Motion, f.motion);
                cue(ui, About::Light, f.light);
            });
            for issue in &f.issues {
                ui.label(tr(words::issue(*issue)));
            }
        }
    } else {
        ui.label(tr("Not analyzed yet"));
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
