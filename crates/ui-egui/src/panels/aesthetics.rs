//! Optional local aesthetic opinion; separate from technical quality and human marks.
//! No score inference, original read, persistence or decision logic in paint.
use crate::{
    LightcraftApp,
    i18n::tr,
    state::{ViewMode, Workstation},
    theme::Tokens,
};
use egui::{FontId, Rect, Stroke, Ui, pos2, vec2};
use lightcraft_catalog::PhotoId;
use lightcraft_engine::AestheticStatus;

/// A Library grid paints the visible exposure lead. Explicit physical Detail
/// in Library retains its own actual rendering member.
pub(crate) fn library_member(app: &LightcraftApp, id: PhotoId) -> Option<PhotoId> {
    match app.ui.view {
        ViewMode::PhotoGrid | ViewMode::SquareGrid => Some(app.session.catalog.shown_for(id)),
        ViewMode::Detail if app.ui.workstation() == Workstation::Library => Some(id),
        _ => None,
    }
}

/// One nonblocking explicit-member request from the host logic, never a
/// separate library scan. Review's staged member is distinct from selection.
pub(crate) fn update_request(app: &mut LightcraftApp, ctx: &egui::Context) {
    let member = if app.session.aesthetic_status() != AestheticStatus::Ready || app.defer_previews(ctx) || app.ui.quit {
        None
    } else if app.ui.view == ViewMode::Cull {
        use crate::panels::cull::Mode;
        if matches!(app.cull_view.mode, Mode::Stage | Mode::Grid | Mode::Compare | Mode::AB) && !crate::panels::cull::source_mismatch(app) {
            app.session.cull_run.as_ref().and_then(|run| run.staged()).map(PhotoId)
        } else {
            None
        }
    } else {
        app.session.active().and_then(|id| library_member(app, id))
    };
    if app.ui.view == ViewMode::Cull {
        app.session.aesthetic_request_review(member);
    } else {
        app.session.aesthetic_request_library(member, app.ui.view == ViewMode::Detail);
    }
}

pub(crate) fn poll(app: &mut LightcraftApp, ctx: &egui::Context) {
    update_request(app, ctx);
    if app.session.aesthetic_pump() {
        ctx.request_repaint_after(std::time::Duration::from_millis(40));
    }
}

/// No row at all when disabled or not a qualified build. An explicitly
/// enabled reading that is absent is a dash, never an asserted low value.
pub(crate) fn show(app: &LightcraftApp, ui: &mut Ui, id: PhotoId, widget: &str) {
    if matches!(app.session.aesthetic_status(), AestheticStatus::Off | AestheticStatus::Unavailable) {
        return;
    }
    let value = app.session.aesthetic_reading(id).map(|r| r.mean);
    meter(ui, widget, value);
}

/// The sole explicit source admission belongs in the Library inspector, not
/// in paint-only Review meters or automatic selection/hover logic.
pub(crate) fn show_library(app: &mut LightcraftApp, ui: &mut Ui, id: PhotoId) {
    show(app, ui, id, "library:meter:aesthetics");
    if app.session.aesthetic_status() != AestheticStatus::Ready || app.defer_previews(ui.ctx()) || app.ui.quit {
        return;
    }
    let Some(nonce) = app.session.aesthetic_analyze_nonce(id) else { return };
    let route = app.ui.workstation_revision;
    if app.session.aesthetic_analyze_busy(id) {
        ui.horizontal(|ui| {
            ui.spinner();
            let button = analyze_button(ui, id, nonce, route, true);
            crate::widgets::register_response("library:aesthetics:cancel", button.rect, &button);
            if analyze_clicked(ui, &button) && app.session.aesthetic_analyze_nonce(id) == Some(nonce) {
                app.session.aesthetic_cancel_fresh();
            }
        });
    } else if app.session.aesthetic_analyze_available(id) {
        let button = analyze_button(ui, id, nonce, route, false);
        crate::widgets::register_response("library:aesthetics:analyze", button.rect, &button);
        if analyze_clicked(ui, &button) && app.session.aesthetic_analyze_nonce(id) == Some(nonce) {
            app.session.aesthetic_analyze_fresh(id);
            ui.ctx().request_repaint();
        }
        let help = tr("Analyze this photo locally. May read the original.");
        crate::widgets::screen_reader_name(ui.ctx(), button.id, help);
        button.on_hover_text(help);
    }
}

fn analyze_button(ui: &mut Ui, member: PhotoId, nonce: u64, route: u64, cancel: bool) -> egui::Response {
    ui.push_id(("library-aesthetic-action", member, nonce, route, cancel), |ui| ui.small_button(tr(if cancel { "Cancel" } else { "Analyze" }))).inner
}

fn analyze_clicked(ui: &Ui, button: &egui::Response) -> bool {
    button.clicked()
        && !ui.is_sizing_pass()
        && !craft::ui::runtime::measure::active(ui.ctx())
        && !ui.ctx().will_discard()
        && crate::widgets::on_live_layer(button)
}

fn meter(ui: &mut Ui, widget: &str, mean: Option<f32>) {
    let t = Tokens::get(ui.ctx());
    let mean = mean.filter(|v| v.is_finite() && (1.0..=10.0).contains(v));
    let name = tr("Aesthetics");
    let value = mean.map_or_else(|| "—".to_owned(), |v| format!("{v:.1}"));
    let about = mean.map_or_else(|| tr("Reading unavailable").to_owned(), |v| format!("{}: {v:.1} of 10", tr("Estimated aesthetic appeal")));
    let full = format!("{name}: {about}. {} {}", tr("Independent of focus and your ratings."), tr("Does not know your intended subject."));
    let width = ui.available_width().min((ui.clip_rect().right() - ui.cursor().min.x).max(1.0)).max(1.0);
    let font = FontId::proportional(12.0);
    let (row, response) = ui.allocate_exact_size(vec2(width, 20.0), egui::Sense::hover());
    // A continuous neutral track, not the red/green ordinal decision bands.
    let value_galley = ui.painter().layout_no_wrap(value, font.clone(), t.text_label);
    let value_x = row.right() - value_galley.size().x;
    ui.painter().galley(pos2(value_x, row.center().y - value_galley.size().y * 0.5), value_galley, t.text_label);
    let label_width = if width >= 148.0 {
        let track = Rect::from_min_size(pos2(row.right() - 94.0, row.center().y - 4.0), vec2(54.0, 8.0));
        ui.painter().rect(track, 2.0, t.inset, Stroke::new(1.0, t.text_dim), egui::StrokeKind::Inside);
        if let Some(v) = mean {
            let fill = track.width() * (v - 1.0) / 9.0;
            if fill > 0.0 {
                ui.painter().rect_filled(Rect::from_min_size(track.min, vec2(fill, track.height())), 2.0, t.text_label);
            }
        }
        track.left() - row.left() - 4.0
    } else {
        value_x - row.left() - 4.0
    };
    let label = crate::widgets::one_line(ui.painter(), name, font, t.text_label, label_width.max(0.0));
    ui.painter().galley(pos2(row.left(), row.center().y - label.size().y * 0.5), label, t.text_label);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &full));
    crate::widgets::screen_reader_name(ui.ctx(), response.id, &full);
    crate::widgets::register_response(widget, row, &response);
    response.on_hover_text(&full);
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn settings_tab(app: &mut LightcraftApp, ui: &mut Ui, t: &Tokens) {
    use crate::panels::settings::{heading, hint};
    heading(ui, t, "Aesthetics");
    if !lightcraft_engine::embedded_aesthetic_available() {
        hint(ui, t, "No qualified local model is available in this build.");
        return;
    }
    let status = app.session.aesthetic_status();
    let measuring = ui.is_sizing_pass() || craft::ui::runtime::measure::active(ui.ctx());
    if status == AestheticStatus::Ready {
        ui.label(tr("Local model ready"));
    } else if status == AestheticStatus::Loading {
        ui.label(tr("Loading local model…"));
    } else {
        if status == AestheticStatus::Failed {
            hint(ui, t, "The local model did not pass its reference test.");
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("idealo NIMA · Apache-2.0"));
            if ui.link(tr("Licence")).clicked()
                && !measuring
                && let Some(open) = app.services.open_url.as_mut()
            {
                let _ = open("https://github.com/idealo/image-quality-assessment/blob/dceaf7c2d218bc6e80b21d6e147e3b56a21b7f31/LICENSE");
            }
        });
        hint(ui, t, "The author's model licence does not settle training-data rights. Inference is local.");
        let consent_id = ui.scope_id().with("embedded-aesthetic-consent-v1");
        let mut acknowledged = ui.data(|data| data.get_temp::<bool>(consent_id)).unwrap_or(false);
        let consent = ui.checkbox(&mut acknowledged, tr("I accept the model licence"));
        crate::widgets::register_response("settings:aestheticConsent", consent.rect, &consent);
        if consent.changed() && !measuring {
            ui.data_mut(|data| data.insert_temp(consent_id, acknowledged));
        }
        let response =
            ui.add_enabled(acknowledged, egui::Button::new(tr(if status == AestheticStatus::Failed { "Retry" } else { "Enable for this session" })));
        crate::widgets::register_response("settings:aestheticEnable", response.rect, &response);
        if response.clicked() && !measuring && acknowledged {
            ui.data_mut(|data| data.remove::<bool>(consent_id));
            app.session.set_aesthetic_enabled_with_consent(true, true);
            ui.ctx().request_repaint();
        }
    }
    if matches!(status, AestheticStatus::Ready | AestheticStatus::Failed | AestheticStatus::Loading) {
        let response = ui.button(tr("Disable"));
        crate::widgets::register_response("settings:aestheticDisable", response.rect, &response);
        if response.clicked() && !measuring {
            app.session.set_aesthetic_enabled(false);
            ui.ctx().request_repaint();
        }
    }
    hint(ui, t, "Local estimated appeal, separate from technical readings and your decisions.");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::headless::HeadlessView;
    use crate::theme::ThemeKind;
    use egui::Color32;

    fn paint(score: Option<f32>, theme: ThemeKind, width: f32) -> (Color32, Vec<String>) {
        let mut view = HeadlessView::new();
        crate::theme::apply_kind(&view.ctx, theme);
        view.ctx.enable_accesskit();
        let expected = match score {
            Some(v) if (1.0..=10.0).contains(&v) => format!("{v:.1} of 10"),
            _ => "Reading unavailable".to_owned(),
        };
        let mut row = Rect::NOTHING;
        let mut spoken = false;
        for i in 0..3 {
            view.run(HeadlessView::raw_input(vec2(width, 100.0), 1.0, i as f64 / 60.0, vec![]), |ui| {
                meter(ui, "test:aesthetic-meter", score);
            });
            if let Some((_, r)) = crate::widgets::take_registry(&view.ctx).into_iter().find(|(id, _)| id == "test:aesthetic-meter") {
                row = r;
            }
            if let Some(update) = &view.accesskit {
                spoken |= update.nodes.iter().any(|(_, n)| {
                    n.label().or(n.value()).is_some_and(|s| s.contains(&expected) && s.contains("Does not know your intended subject."))
                });
            }
        }
        assert!(spoken, "actual meter AX must convey {expected} and the intended-subject caveat");
        assert!(row.is_positive() && row.width() <= width);
        let image = view.paint(&std::collections::HashMap::new());
        let at = egui::pos2(row.right() - 82.0, row.center().y);
        let x = at.x.max(0.0) as usize;
        let y = at.y.max(0.0) as usize;
        (image.pixels[y * image.size[0] + x], view.painted_text())
    }

    fn native_action_frame(view: &mut HeadlessView, member: PhotoId, nonce: u64, cancel: bool, events: Vec<egui::Event>) -> (egui::Id, Rect, bool) {
        let mut result = (egui::Id::NULL, Rect::NOTHING, false);
        let time = view.frames() as f64 / 60.0;
        view.run(HeadlessView::raw_input(vec2(260.0, 100.0), 1.0, time, events), |ui| {
            let button = analyze_button(ui, member, nonce, 1, cancel);
            result.0 = button.id;
            result.1 = button.interact_rect;
            result.2 |= analyze_clicked(ui, &button);
        });
        result
    }

    fn pointer(at: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE }
    }

    fn ax_click(id: egui::Id) -> egui::Event {
        egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
            action: egui::accesskit::Action::Click,
            target_tree: egui::accesskit::TreeId::ROOT,
            target_node: id.accesskit_id(),
            data: None,
        })
    }

    #[test]
    fn library_analyze_retired_native_press_and_ax_do_not_activate_new_selection() {
        let mut view = HeadlessView::new();
        view.ctx.enable_accesskit();
        let (a, b) = (PhotoId(1), PhotoId(2));
        native_action_frame(&mut view, a, 1, false, vec![]);
        let (old, hit, _) = native_action_frame(&mut view, a, 1, false, vec![]);
        let at = hit.center();
        native_action_frame(&mut view, a, 1, false, vec![egui::Event::PointerMoved(at)]);
        assert!(!native_action_frame(&mut view, a, 1, false, vec![pointer(at, true)]).2);
        let (fresh, fresh_hit, clicked) = native_action_frame(&mut view, b, 2, false, vec![]);
        assert_ne!(old, fresh);
        assert_eq!(hit, fresh_hit, "same real button location");
        assert!(!clicked);
        assert!(!native_action_frame(&mut view, b, 2, false, vec![pointer(at, false)]).2);
        assert!(!native_action_frame(&mut view, b, 2, false, vec![ax_click(old)]).2);
        assert!(native_action_frame(&mut view, b, 2, false, vec![ax_click(fresh)]).2);
    }

    #[test]
    fn library_analyze_retired_same_photo_and_cancel_ax_are_distinct() {
        let mut view = HeadlessView::new();
        view.ctx.enable_accesskit();
        let id = PhotoId(1);
        native_action_frame(&mut view, id, 1, false, vec![]);
        let (old, _, _) = native_action_frame(&mut view, id, 1, false, vec![]);
        let (new, _, _) = native_action_frame(&mut view, id, 3, false, vec![]);
        assert_ne!(old, new, "return to same member with a fresh owner nonce");
        assert!(!native_action_frame(&mut view, id, 3, false, vec![ax_click(old)]).2);
        let (cancel, _, _) = native_action_frame(&mut view, id, 4, true, vec![]);
        assert_ne!(new, cancel);
        assert!(!native_action_frame(&mut view, id, 4, true, vec![ax_click(new)]).2);
        assert!(native_action_frame(&mut view, id, 4, true, vec![ax_click(cancel)]).2);
    }

    #[test]
    fn aesthetic_meter_is_read_only_numeric_and_unavailable_is_not_a_zero() {
        for theme in [ThemeKind::Charcoal, ThemeKind::Silver] {
            let (empty, text) = paint(None, theme, 260.0);
            assert!(text.iter().any(|s| s.contains("—")));
            assert!(!text.iter().any(|s| s.contains("0.0") || s.contains('%')));
            let (filled, text) = paint(Some(5.5), theme, 260.0);
            assert_ne!(filled, empty, "measured reading paints a real neutral fill");
            assert!(text.iter().any(|s| s.contains("5.5")));
            assert!(!text.iter().any(|s| s.contains('%')));
            for v in [f32::NAN, 0.0, 11.0] {
                let (invalid, text) = paint(Some(v), theme, 260.0);
                assert_eq!(invalid, empty);
                assert!(text.iter().any(|s| s.contains("—")));
            }
            let (_, compact) = paint(Some(5.5), theme, 120.0);
            assert!(compact.iter().any(|s| s.contains("5.5")), "compact row retains value");
        }
    }
}
