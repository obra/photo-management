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
    h.size = egui::vec2(1025.0, 700.0);
    let wait = std::time::Duration::from_secs(5);
    assert!(
        h.step_until(wait, |h| { h.app.widgets.iter().any(|(id, _)| id == "lens:grid") && h.app.widgets.iter().any(|(id, _)| id == "lens:compare") }),
        "real lens responses remain visible in a narrow shell"
    );
    let canvas = h.app.canvas_rect.expect("grid canvas");
    for id in ["lens:grid", "lens:compare"] {
        let rect = h.app.widgets.iter().find(|(name, _)| name == id).unwrap().1;
        assert!(rect.is_positive() && rect.bottom() <= canvas.top(), "{id} {rect:?} must not overlap grid {canvas:?}");
    }
    let result = h.request("ui.clickWidget", json!({"id":"lens:compare"}), wait);
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(h.app.ui.view, ViewMode::Compare);
    assert_eq!((h.app.session.source, h.app.session.filter.clone(), h.app.session.selection.clone()), before);
    let result = h.request("ui.key", json!({"key":"2","cmd":true}), wait);
    assert_eq!(result["ok"], true, "{result}");
    assert!(h.app.ui.view.is_grid());
    assert_eq!((h.app.session.source, h.app.session.filter.clone(), h.app.session.selection.clone()), before);
}

/// The actual frame, not just declared slot sizes: all six live lens controls
/// must fit above the grid and never cover one another at the supported widths.
#[test]
fn lens_group_stays_visible_and_clear_of_the_photo_canvas_at_desktop_widths() {
    let mut h = Headless::new(LightcraftApp::new(lightcraft_engine::Session::with_demo(), Services::default()), [1440.0, 900.0], 1.0);
    h.app.run("lens.grid", json!({})).unwrap();
    let names = ["lens:cull", "lens:grid", "lens:loupe", "lens:compare", "lens:map", "lens:people", "archive:open"];
    let wait = std::time::Duration::from_secs(5);
    for width in [1025.0, 1100.0, 1440.0] {
        h.size = egui::vec2(width, 700.0);
        assert!(h.step_until(wait, |h| names.iter().all(|name| h.app.widgets.iter().any(|(id, _)| id == *name))));
        for _ in 0..3 {
            h.step();
        }
        let canvas = h.app.canvas_rect.expect("actual grid canvas");
        let rects: Vec<_> = names
            .iter()
            .map(|name| {
                let r = h.app.widgets.iter().find(|(id, _)| id == *name).unwrap().1;
                assert!(
                    r.is_positive() && r.left() >= 0.0 && r.right() <= width && r.bottom() <= canvas.top(),
                    "{name}: {r:?}, canvas {canvas:?}, width {width}"
                );
                r
            })
            .collect();
        for (i, a) in rects.iter().enumerate() {
            for b in &rects[i + 1..] {
                assert!(!a.intersect(*b).is_positive(), "{a:?} overlaps {b:?} at width {width}");
            }
        }
    }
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

#[test]
fn settings_exposes_actual_pair_preference_and_click_changes_catalog() {
    let mut h = Headless::new(LightcraftApp::new(lightcraft_engine::Session::with_demo(), Services::default()), [1200.0, 950.0], 1.0);
    h.app.run("app.settings", json!({})).unwrap();
    h.app.ui.dialog = Some(crate::state::Dialog::Settings { tab: "general".into() });
    let found = h.step_until(std::time::Duration::from_secs(2), |h| h.app.widgets.iter().any(|(id, _)| id == "check:settings.rawCompanions"));
    assert!(found, "actual general settings checkbox is visible");
    let result = h.request("ui.clickWidget", json!({"id":"check:settings.rawCompanions"}), std::time::Duration::from_secs(2));
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(h.app.run("library.pairs", json!({})).unwrap()["on"], true);
    h.app.run("edit.undo", json!({})).unwrap();
    assert!(!h.app.session.catalog.settings().pairs);
}
