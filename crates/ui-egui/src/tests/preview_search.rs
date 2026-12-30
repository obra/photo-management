use crate::{LightcraftApp, Services, state::Dialog};
use serde_json::json;

#[test]
fn selected_preview_modal_refuses_unprepared_model() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("authored.jpg");
    let image = lightcraft_raster::Rgba8 { width: 224, height: 224, data: vec![[255, 0, 0, 255]; 224 * 224] };
    std::fs::write(&path, lightcraft_preview::encode_jpeg(&image).unwrap()).unwrap();
    let mut session = lightcraft_engine::Session::new().with_fs();
    session.open_library(temp.path().join("library"), false).unwrap();
    session.execute("library.import", &json!({"paths":[path],"mode":"add"})).unwrap();
    let id = session.catalog.photos().next().unwrap().id;
    session.execute("reads.scan", &json!({"ids":[id.0],"wait":true})).unwrap();
    let mut app = LightcraftApp::new(session, Services::default());
    app.session.set_async_views(false);
    app.session.visible();
    app.session.selection = lightcraft_engine::Selection::single(id);
    app.ui.view = app.ui.grid();
    app.run("dialog.semanticPreview", json!({})).unwrap();
    assert_eq!(app.ui.dialog, Some(Dialog::SemanticPreview));
    assert_eq!(app.session.selected_preview_coverage().unwrap(), (1, 1));
    app.preview_search.query = "red".into();
    crate::preview_search::submit(&mut app);
    assert_eq!(app.preview_search.error.as_deref(), Some("Local model not prepared."));
    assert!(app.preview_search.ticket.is_none());
    app.ui.dialog = None;
    crate::preview_search::reconcile(&mut app);
    assert!(app.preview_search.query.is_empty());
    assert!(app.preview_search.error.is_none());
}
