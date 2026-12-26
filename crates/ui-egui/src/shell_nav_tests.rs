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
