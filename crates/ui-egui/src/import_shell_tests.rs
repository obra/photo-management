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
    let more = SyntheticLibrary::with_dimensions("shell-ingest-controls-more", 8, [65, 49]);
    let folder = files.paths()[0].parent().unwrap().to_str().unwrap().to_string();
    let mut h = Headless::new(LightcraftApp::new(lightcraft_engine::Session::new().with_fs(), Services::default()), [1100.0, 700.0], 1.0);
    let deadline = Duration::from_secs(30);
    let enabled =
        |h: &Headless, wanted: &str| h.app.widget_hits.iter().any(|(id, hit)| id == wanted && hit.enabled && hit.interact_rect.is_positive());
    h.app.run("file.addInPlaceFolder", json!({"path":folder})).unwrap();
    h.app.run("ingest.pause", json!({})).unwrap();
    assert_eq!(h.app.import_shell.state["status"], "paused", "authoritative snapshot updated immediately");

    // The real worker may have finished its reads before the new egui window
    // has settled. Hold the *poll cadence* until the click, so the state being
    // tested is a real paused engine run, not a fabricated paused snapshot.
    // Each actual control command restores the normal cadence.
    h.app.caches.ingest_next_pump = f64::MAX;
    assert!(h.step_until(deadline, |h| enabled(h, "importShell:resume") && enabled(h, "importShell:cancel")));
    assert_eq!(h.app.session.execute("ingest.state", &json!({})).unwrap()["status"], "paused");
    let result = h.request("ui.clickWidget", json!({"id":"importShell:resume"}), deadline);
    assert_eq!(result["ok"], true, "{result}");
    assert_ne!(h.app.session.execute("ingest.state", &json!({})).unwrap()["status"], "paused", "actual Resume widget changed engine state");
    assert!(h.step_until(deadline, |h| h.app.import_shell.state["last"]["status"] == "finished" && h.app.session.catalog.len() == 8));

    let folder = more.paths()[0].parent().unwrap().to_str().unwrap().to_string();
    h.app.run("file.addInPlaceFolder", json!({"path":folder})).unwrap();
    h.app.run("ingest.pause", json!({})).unwrap();
    let id = h.app.import_shell.state["id"].clone();
    h.app.caches.ingest_next_pump = f64::MAX;
    assert!(h.step_until(deadline, |h| enabled(h, "importShell:resume") && enabled(h, "importShell:cancel")));
    let arrived = h.app.session.catalog.len();
    let result = h.request("ui.clickWidget", json!({"id":"importShell:cancel"}), deadline);
    assert_eq!(result["ok"], true, "{result}");
    let state = h.app.session.execute("ingest.state", &json!({})).unwrap();
    assert_eq!(state["last"]["id"], id);
    assert_eq!(state["last"]["status"], "cancelled");
    assert!(h.app.session.catalog.len() >= arrived && arrived >= 8, "cancel kept photos already in the catalog");
    assert_eq!(h.app.import_shell.state["last"]["status"], "cancelled", "shell does not show stale active controls");
    assert!(h.step_until(deadline, |h| enabled(h, "importShell:resumeLast")));
    let result = h.request("ui.clickWidget", json!({"id":"importShell:resumeLast"}), deadline);
    assert_eq!(result["ok"], true, "{result}");
    assert!(
        h.step_until(deadline, |h| h.app.import_shell.state["last"]["id"] == id && h.app.import_shell.state["last"]["status"] == "finished"),
        "resume of the explicit cancelled receipt completed the same import"
    );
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
