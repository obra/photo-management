//! Reviewed catalog-only relink of a bounded exact missing-path group.

use crate::{
    LightcraftApp,
    i18n::tr,
    pick::{PickRequest, Picked},
    state::Dialog,
};
use lightcraft_catalog::PhotoId;
use serde_json::{Value, json};

/// Pin the actual record and old path before opening the asynchronous native picker.
pub(crate) fn choose(app: &mut LightcraftApp, params: &Value) -> Result<Value, String> {
    if cfg!(target_arch = "wasm32") {
        return Err(tr("Shared missing-file review requires a native filesystem.").into());
    }
    if app.ui.dialog.is_some() {
        return Err(tr("Close the current review or dialog first.").into());
    }
    let id = match params.get("id") {
        None | Some(Value::Null) => app.session.active().ok_or_else(|| tr("Select a missing photo first.").to_string())?,
        Some(v) => PhotoId(v.as_u64().ok_or_else(|| tr("Select a valid photo.").to_string())?),
    };
    let old =
        app.session.catalog.photo(id).and_then(|p| p.library_file()).ok_or_else(|| tr("This record has no library file.").to_string())?.to_owned();
    if params.get("oldPath").is_some_and(|v| v.as_str() != Some(old.as_str())) {
        return Err(tr("The record's path changed while choosing the file. Start a fresh review.").into());
    }
    let path = match params.get("path").and_then(Value::as_str) {
        Some(path) => Some(path.to_owned()),
        None => {
            if crate::pick::pending_for_another_photo(app, "photo.locateGroup", id.0) {
                return Err(tr("Close the file picker for the other photo first.").into());
            }
            let request = PickRequest::file(tr("Choose Replacement File…"), tr("Photos"), lightcraft_engine::import::EXTENSIONS);
            match crate::pick::ask(app, "photo.locateGroup", &json!({"id":id.0,"oldPath":old}), "path", request, |s| {
                s.pick_files.as_mut().map(|f| f())
            }) {
                Picked::Now(paths) => paths.into_iter().next(),
                Picked::Later => None,
                Picked::Unavailable => return Err(tr("No native file picker is available.").into()),
                Picked::Failed(e) => return Err(e),
            }
        }
    };
    let Some(path) = path else { return Ok(Value::Null) };
    let review = app.run("library.previewRelinkGroup", json!({"oldPath":old,"path":path}))?;
    app.ui.dialog = Some(Dialog::RelinkGroup { library: app.session.library_generation(), review, selected: Vec::new(), error: None });
    Ok(Value::Null)
}

fn rows(review: &Value) -> impl Iterator<Item = &Value> {
    review["records"].as_array().into_iter().flatten()
}

pub(crate) fn can_apply(app: &LightcraftApp, dialog: &Dialog) -> bool {
    let Dialog::RelinkGroup { library, review, selected, error } = dialog else { return false };
    *library == app.session.library_generation()
        && error.is_none()
        && !selected.is_empty()
        && selected.iter().all(|id| {
            rows(review)
                .any(|r| r["id"].as_u64() == Some(*id) && r["xmpPending"].is_null() && app.session.catalog.xmp_pending(PhotoId(*id)).is_none())
        })
}

pub(crate) fn apply(app: &mut LightcraftApp, dialog: &Dialog) -> Result<Value, String> {
    if !can_apply(app, dialog) {
        return Err(tr("Select eligible records from a current review.").into());
    }
    let Dialog::RelinkGroup { review, selected, .. } = dialog else { return Err(tr("No review is open.").into()) };
    app.run("library.applyRelinkGroup", json!({"plan":review["plan"],"ids":selected,"confirm":true}))
}

pub(crate) fn body(app: &LightcraftApp, ui: &mut egui::Ui, dialog: &mut Dialog, body_max: f32) {
    let Dialog::RelinkGroup { library, review, selected, error } = dialog else { return };
    ui.label(tr("Missing path"));
    ui.add(egui::Label::new(review["oldPath"].as_str().unwrap_or_default()).wrap().selectable(true));
    ui.label(tr("Replacement file"));
    ui.add(egui::Label::new(review["path"].as_str().unwrap_or_default()).wrap().selectable(true));
    ui.label(tr("Identity was not verified. Choose only the records that should point to this file."));
    ui.label(tr("Only catalog links change. Files and sidecars stay in place. Edit → Undo restores the old links."));
    let current = *library == app.session.library_generation();
    if let Some(e) = error.as_ref() {
        ui.label(e.as_str());
        ui.label(tr("Start a fresh review: close this dialog and choose the replacement file again."));
    } else if !current {
        ui.label(tr("The library changed. Start a fresh review."));
    }
    let count = selected.len();
    ui.label(crate::i18n::tr_format!("{count} record{} selected", crate::i18n::plural_s(count), count = count));
    use craft::ui::choice::Checkbox;
    use craft::ui::contract::{Bind, Props as _, Show as _};
    let real = !ui.is_sizing_pass() && !craft::ui::runtime::measure::active(ui.ctx());
    egui::ScrollArea::vertical().id_salt("relinkGroupRows").max_height((body_max * 0.45).max(80.0)).show(ui, |ui| {
        for record in rows(review) {
            let Some(id) = record["id"].as_u64() else { continue };
            let name = record["fileName"].as_str().unwrap_or_default();
            let copy = record["copyName"].as_str().unwrap_or_default();
            let pending = !record["xmpPending"].is_null() || app.session.catalog.xmp_pending(PhotoId(id)).is_some();
            let mut checked = selected.contains(&id);
            let label = if copy.is_empty() { format!("{name} · #{id}") } else { format!("{name} · {copy} · #{id}") };
            let shown = ui
                .add_enabled_ui(current && error.is_none() && !pending, |ui| {
                    Checkbox::new(Bind::bound(&mut checked))
                        .id_salt(("relinkGroup", id))
                        .label(label)
                        .enabled(current && error.is_none() && !pending)
                        .show(ui)
                })
                .inner;
            if real && ui.is_enabled() && current && error.is_none() && !pending {
                if checked && !selected.contains(&id) {
                    selected.push(id);
                }
                if !checked {
                    selected.retain(|s| *s != id);
                }
            }
            if real {
                crate::widgets::register_response(format!("check:relinkGroup:{id}"), shown.response.interact_rect, &shown.response);
            }
            if pending {
                ui.label(tr("Pending XMP write — cannot relink this record."));
            }
        }
    });
}
