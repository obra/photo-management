//! Transient selected-preview dialog. No query or result in persisted UiState,
//! no catalog mutation, and no action that opens an original.
use crate::{
    LightcraftApp,
    state::{Dialog, Workstation},
};
use lightcraft_engine::{ModelPreparationStatus,SelectedPreviewStatus, SelectedPreviewTicket};
use lightcraft_catalog::PhotoId;
use std::{collections::BTreeMap,sync::atomic::{AtomicU64,Ordering}};
static NEXT:AtomicU64=AtomicU64::new(1);

#[derive(Default)]
pub(crate) struct State {
    pub(crate) query: String,
    pub(crate) ticket: Option<SelectedPreviewTicket>,
    pub(crate) error: Option<String>,
    pub(crate) textures:BTreeMap<PhotoId,egui::TextureHandle>,
    presentation:u64,
}

pub(crate) fn retire(app: &mut LightcraftApp) {
    app.session.retire_selected_preview_search();
    app.session.cancel_selected_preview_preparation();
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
            app.preview_search.textures.clear();app.preview_search.presentation=NEXT.fetch_add(1,Ordering::Relaxed);
            app.preview_search.ticket = Some(ticket);
            app.preview_search.error = None;
        }
        Err(message) => app.preview_search.error = Some(message),
    }
}

pub(crate) fn select_hit(app:&mut LightcraftApp,id:PhotoId)->bool{
 if !matches!(app.ui.dialog,Some(Dialog::SemanticPreview))||app.ui.workstation()!=Workstation::Library{return false}
 let Some(ticket)=app.preview_search.ticket.clone()else{return false};
 match app.session.select_selected_preview_hit(&ticket,id){Ok(())=>{retire(app);crate::contact_sheet::cancel_restore(app);app.ui.view=app.ui.grid();true},Err(e)=>{app.preview_search.error=Some(e);false}}
}
pub(crate) fn body(app: &mut LightcraftApp, ui: &mut egui::Ui)->bool {
    use crate::i18n::tr;
    ui.label(tr("Retained previews only — original availability not verified"));
    match app.session.selected_preview_preparation_status(){
      ModelPreparationStatus::Ready=>{},
      ModelPreparationStatus::Downloading{bytes,total}=>{ui.add(egui::ProgressBar::new((bytes as f32/total as f32).clamp(0.,1.)).show_percentage());if ui.button(tr("Cancel download")).clicked(){app.session.cancel_selected_preview_preparation()}ui.ctx().request_repaint_after(std::time::Duration::from_millis(150));return false},
      ModelPreparationStatus::Stopping=>{ui.label(tr("Stopping download…"));ui.ctx().request_repaint_after(std::time::Duration::from_millis(150));return false},
      status=>{ui.label(tr("1.54 GB download for this session. Google SigLIP2 (Apache 2.0). Photos and queries stay on this computer."));if let ModelPreparationStatus::Failed(e)=status{ui.label(e);}if ui.button(tr("Download local model (1.54 GB)")).clicked(){match app.session.start_selected_preview_preparation(true){Ok(())=>app.preview_search.error=None,Err(e)=>app.preview_search.error=Some(e)}}if let Some(e)=&app.preview_search.error{ui.label(e);}return false}
    }
    let coverage = app.session.selected_preview_coverage();
    let ready = coverage.as_ref().is_ok_and(|(eligible, covered)| eligible == covered && *eligible > 0);
    let status = app.preview_search.ticket.as_ref().map(|ticket| app.session.selected_preview_status(ticket));
    if !matches!(&status, Some(SelectedPreviewStatus::Ready { .. })) {
        app.preview_search.textures.clear();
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
                return false;
            }
            SelectedPreviewStatus::Ready { eligible, covered, hits } => {
                ui.label(format!("{covered}/{eligible} {}", tr("previews searched")));
                let mut chosen=None;
                egui::ScrollArea::vertical().max_height(380.).show(ui,|ui|{
                  for(rank,hit)in hits.iter().enumerate(){
                    let Some(photo)=app.session.catalog.photo(hit.member)else{continue};
                    let name=format!("{}. {}",rank+1,photo.file_name);
                    let tex=app.preview_search.textures.entry(hit.member).or_insert_with(||ui.ctx().load_texture("retained-search-thumbnail",egui::ColorImage::from_rgb(hit.thumbnail_size(),hit.thumbnail_rgb()),egui::TextureOptions::LINEAR));
                    let intrinsic=tex.size_vec2();let size=intrinsic*(96./intrinsic.x).min(72./intrinsic.y).min(1.);
                    let image=egui::Image::new((tex.id(),size));
                    let response=ui.push_id((app.preview_search.presentation,hit.member),|ui|ui.add(egui::Button::new((image,name)).min_size(egui::vec2(250.,80.)))).inner.on_hover_text(tr("Select in Library"));
                    if !ui.is_sizing_pass()&&!craft::ui::runtime::measure::active(ui.ctx()){
                        crate::widgets::register_response(format!("semanticPreviewHit:{}",rank+1),response.rect,&response);
                        if response.clicked(){chosen=Some(hit.member)}
                    }
                  }
                });
                if let Some(id)=chosen{if select_hit(app,id){return true}}
                if let Some(e)=&app.preview_search.error{ui.label(e);}
                if ui.button(tr("Search again")).clicked() {
                    if let Some(ticket) = app.preview_search.ticket.take() {
                        app.session.cancel_selected_preview_search(&ticket);
                    }
                }
                return false;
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
    false
}
