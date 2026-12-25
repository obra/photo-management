use crate::tests::fixtures::SyntheticLibrary;
use crate::{LightcraftApp, Services, headless::Headless};
use serde_json::json;
use std::time::Duration;

#[test]
fn add_in_place_menu_routes_real_folder_import_without_copy_review() {
    let files = SyntheticLibrary::with_photos("shell-in-place", 3);
    let folder = files.paths()[0].parent().unwrap().to_str().unwrap().to_string();
    let mut h = Headless::new(LightcraftApp::new(lightcraft_engine::Session::new().with_fs(), Services::default()), [1100.0, 700.0], 1.0);
    h.app.run("file.addInPlaceFolder", json!({"path":folder})).unwrap();
    assert!(h.app.import_shell.open);
    assert!(h.app.scan.is_none(), "archive ingest is not the card-copy review");
    assert!(h.step_until(Duration::from_secs(30), |h| h.app.session.catalog.len() == 3));
    h.step();
    let state = h.app.session.execute("ingest.state", &json!({})).unwrap();
    assert_eq!(state["last"]["added"], 3);
    assert_eq!(state["last"]["found"], 3);
}

#[test]
fn import_activity_controls_are_real_and_cancel_leaves_arrivals() {
    let files = SyntheticLibrary::with_photos("shell-ingest-controls", 8);
    let folder = files.paths()[0].parent().unwrap().to_str().unwrap().to_string();
    let mut h = Headless::new(LightcraftApp::new(lightcraft_engine::Session::new().with_fs(), Services::default()), [1100.0, 700.0], 1.0);
    h.app.run("file.addInPlaceFolder", json!({"path":folder})).unwrap();
    h.app.run("ingest.pause", json!({})).unwrap();
    h.step();
    assert_eq!(h.app.session.execute("ingest.state", &json!({})).unwrap()["status"], "paused");
    assert!(h.app.widgets.iter().any(|(id, _)| id == "importShell:resume"));
    assert!(h.app.widgets.iter().any(|(id, _)| id == "importShell:cancel"));
    h.app.run("ingest.resume", json!({})).unwrap();
    h.app.run("ingest.cancel", json!({})).unwrap();
    assert_eq!(h.app.session.execute("ingest.state", &json!({})).unwrap()["last"]["status"], "cancelled");
}

#[test]
fn legacy_picker_without_path_never_uses_the_default_database() {
    let services = Services { pick_files: Some(Box::new(Vec::new)), ..Default::default() };
    let mut app = LightcraftApp::new(lightcraft_engine::Session::new(), services);
    let before = app.session.catalog.revision;
    app.run("file.importTeststrip", json!({})).unwrap();
    assert_eq!(app.session.catalog.revision, before);
    assert!(!app.import_shell.legacy_running());
}
