use crate::{LightcraftApp, Services, headless::Headless, state::ViewMode};
use serde_json::json;
#[test]
fn lens_switch_keeps_source_filter_and_selection() {
    let mut h = Headless::new(LightcraftApp::new(lightcraft_engine::Session::with_demo(), Services::default()), [1100.0, 700.0], 1.0);
    h.app.session.execute("library.filter", &json!({"rating":0})).unwrap();
    let before = (h.app.session.source, h.app.session.filter.clone(), h.app.session.selection.clone());
    h.app.run("lens.compare", json!({})).unwrap();
    assert_eq!(h.app.ui.view, ViewMode::Compare);
    assert_eq!((h.app.session.source, h.app.session.filter.clone(), h.app.session.selection.clone()), before);
    h.app.run("lens.grid", json!({})).unwrap();
    assert!(h.app.ui.view.is_grid());
    assert_eq!((h.app.session.source, h.app.session.filter.clone(), h.app.session.selection.clone()), before);
    h.step();
    assert!(h.app.widgets.iter().any(|(id, _)| id == "lens:grid"));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn source_account_key_tracks_survey_look_changes_without_catalog_edits() {
    let s = lightcraft_engine::Session::with_demo();
    let id = s.catalog.photos().next().unwrap().id;
    let revision = s.catalog.revision;
    let key = || super::source_account_key(&s, "2026-05-01T10:00:00");
    let before = key();
    s.catalog.add_look_hashes(&[(id, 23)]);
    assert_eq!(s.catalog.revision, revision);
    let after = key();
    assert_ne!(before, after, "an in-flight account from before the survey hash must be discarded");
    s.catalog.add_look_hashes(&[(id, 23)]);
    assert_eq!(after, key(), "a repeated identical survey input is not a new request");
    s.catalog.remove_look_hash(id);
    assert_ne!(after, key());
}
