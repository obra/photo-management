//! Transient selected-preview dialog. No query or result in persisted UiState,
//! no catalog mutation, and no action that opens an original.
use crate::{
    LightcraftApp,
    state::{Dialog, Workstation},
};
use lightcraft_engine::{SelectedPreviewStatus, SelectedPreviewTicket};

#[derive(Default)]
pub(crate) struct State {
    pub(crate) query: String,
    pub(crate) ticket: Option<SelectedPreviewTicket>,
    pub(crate) error: Option<String>,
}

pub(crate) fn retire(app: &mut LightcraftApp) {
    app.session.retire_selected_preview_search();
    app.preview_search = State::default();
}

pub(crate) fn open(app: &mut LightcraftApp) -> Result<serde_json::Value, String> {
    if app.ui.workstation() != Workstation::Library || app.ui.dialog.is_some() || app.session.selection.ids.is_empty() {
        return Err("Select visible exposures in Library.".into());
    }
    retire(app);
    app.ui.dialog = Some(Dialog::SemanticPreview);
    Ok(serde_json::Value::Null)
}

pub(crate) fn reconcile(app: &mut LightcraftApp) {
    if !matches!(app.ui.dialog, Some(Dialog::SemanticPreview)) || app.ui.workstation() != Workstation::Library {
        retire(app);
    }
}

pub(crate) fn submit(app: &mut LightcraftApp) {
    if !matches!(app.ui.dialog, Some(Dialog::SemanticPreview)) || app.ui.workstation() != Workstation::Library || app.preview_search.ticket.is_some()
    {
        return;
    }
    match app.session.start_selected_preview_search(&app.preview_search.query, true) {
        Ok(ticket) => {
            app.preview_search.ticket = Some(ticket);
            app.preview_search.error = None;
        }
        Err(message) => app.preview_search.error = Some(message),
    }
}

pub(crate) fn body(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    use crate::i18n::tr;
    ui.label(tr("Retained previews only — original availability not verified"));
    let coverage = app.session.selected_preview_coverage();
    let ready = coverage.as_ref().is_ok_and(|(eligible, covered)| eligible == covered && *eligible > 0);
    let status = app.preview_search.ticket.as_ref().map(|ticket| app.session.selected_preview_status(ticket));
    if !matches!(&status, Some(SelectedPreviewStatus::Ready { .. })) {
        if let Ok((eligible, covered)) = coverage {
            ui.label(format!("{covered}/{eligible} {}", tr("selected previews ready")));
        } else {
            ui.label(tr("Select one to eight visible exposures."));
        }
    }
    if let Some(status) = status {
        match status {
            SelectedPreviewStatus::Running => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    if ui.button(tr("Stop")).clicked() {
                        if let Some(ticket) = app.preview_search.ticket.take() {
                            app.session.cancel_selected_preview_search(&ticket);
                        }
                    }
                });
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
                return;
            }
            SelectedPreviewStatus::Ready { eligible, covered, hits } => {
                ui.label(format!("{covered}/{eligible} {}", tr("previews searched")));
                for (rank, hit) in hits.iter().enumerate() {
                    if let Some(photo) = app.session.catalog.photo(hit.member) {
                        ui.label(format!("{}. {}", rank + 1, photo.file_name));
                    }
                }
                if ui.button(tr("Search again")).clicked() {
                    if let Some(ticket) = app.preview_search.ticket.take() {
                        app.session.cancel_selected_preview_search(&ticket);
                    }
                }
                return;
            }
            SelectedPreviewStatus::Stopped => {
                app.preview_search.ticket = None;
                app.preview_search.error = Some("Search stopped.".into());
            }
            SelectedPreviewStatus::Failed(message) => {
                if let Some(ticket) = app.preview_search.ticket.take() {
                    app.session.cancel_selected_preview_search(&ticket);
                }
                app.preview_search.error = Some(message);
            }
        }
    }
    ui.add(egui::TextEdit::singleline(&mut app.preview_search.query).char_limit(2048).hint_text(tr("Describe the photo")));
    if ui.add_enabled(ready && !app.preview_search.query.trim().is_empty(), egui::Button::new(tr("Search"))).clicked() {
        submit(app);
    }
    if let Some(error) = &app.preview_search.error {
        ui.label(error);
    }
}
