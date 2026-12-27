//! A failed save is visible: the command reports the error, a toast says the change is only in
//! memory, and the top bar shows a warning until a later save succeeds.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use lightcraft_catalog::{MemStore, Store};
use lightcraft_engine::library::LibraryStores;
use serde_json::json;

use crate::headless::Headless;
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(20);

/// Appends fail while `fail` is set.
#[derive(Clone, Default)]
pub(super) struct Flaky {
    files: MemStore,
    pub(super) fail: Arc<AtomicBool>,
}

impl Store for Flaky {
    fn read(&mut self, name: &str) -> std::io::Result<Option<Vec<u8>>> {
        self.files.read(name)
    }
    fn write_atomic(&mut self, name: &str, data: &[u8]) -> std::io::Result<()> {
        self.files.write_atomic(name, data)
    }
    fn append(&mut self, name: &str, data: &[u8]) -> std::io::Result<()> {
        if self.fail.load(Ordering::SeqCst) {
            return Err(std::io::Error::other("disk full"));
        }
        self.files.append(name, data)
    }
    fn truncate(&mut self, name: &str, len: u64) -> std::io::Result<()> {
        self.files.truncate(name, len)
    }
    fn describe(&self) -> String {
        "flaky".into()
    }
}

#[test]
fn failed_save_is_reported_and_shown_until_a_save_succeeds() {
    let store = Flaky::default();
    let mut s = lightcraft_engine::Session::new();
    let stores = LibraryStores { dir: "flaky".into(), catalog: Box::new(store.clone()), files: Box::new(MemStore::new()), on_disk: false };
    s.open_library_in(stores, false).unwrap();
    let app = LightcraftApp::new(s, Services { png: None, ..Default::default() });
    let mut h = Headless::new(app, [1200.0, 800.0], 1.0);
    h.step();
    let has_indicator = |h: &Headless| h.app.widgets.iter().any(|(w, _)| w == "indicator:unsaved");
    assert!(!has_indicator(&h));

    store.fail.store(true, Ordering::SeqCst);
    let r = h.request("engine.execute", json!({"command": "album.create", "params": {"name": "Kept"}}), T);
    assert_eq!(r["ok"], false, "{r}");
    assert!(
        r["error"].as_str().unwrap().contains("saved in memory but not written to disk: ") && r["error"].as_str().unwrap().contains("disk full"),
        "{r}"
    );
    assert_eq!(h.app.session.catalog.albums().count(), 1, "the change is applied");
    h.step();
    h.step();
    let toast = h.app.ui.toast.clone().map(|t| t.0).unwrap_or_default();
    assert!(toast.contains("not written to disk"), "{toast}");
    assert!(has_indicator(&h));
    let inspect = h.request("ui.inspect", json!({}), T);
    assert_eq!(inspect["result"]["unsaved"]["ops"], 1, "{inspect}");

    // the disk comes back: the next command writes the queue, the warning goes away
    store.fail.store(false, Ordering::SeqCst);
    let r = h.request("engine.execute", json!({"command": "library.info"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.step();
    h.step();
    assert!(!has_indicator(&h));
    assert_eq!(h.app.ui.toast.clone().map(|t| t.0).as_deref(), Some("Library saved"));
}

#[test]
fn review_finish_disables_while_a_real_catalog_save_is_refused() {
    use lightcraft_catalog::{Op, Photo, Source};
    let store = Flaky::default();
    let mut s = lightcraft_engine::Session::new();
    s.open_library_in(
        LibraryStores { dir: "flaky-review".into(), catalog: Box::new(store.clone()), files: Box::new(MemStore::new()), on_disk: false },
        false,
    )
    .unwrap();
    let id = s.catalog.alloc_photo_id();
    s.commit("Fixture", Op::AddPhoto { photo: Box::new(Photo::new(id, Source::Demo { scene: 0 }, "fixture", "PNG", 640, 480, "fixture")) }).unwrap();
    let mut app = LightcraftApp::new(s, Services { png: None, ..Default::default() });
    app.run("view.cull", json!({"ids":[id]})).unwrap();
    let mut h = Headless::new(app, [1440.0, 900.0], 1.0);
    h.step();
    h.step();
    assert!(crate::control::widget_hit(&h.app, "review:finish").unwrap().enabled);
    let before = h.app.run("cull.state", json!({})).unwrap();
    store.fail.store(true, Ordering::SeqCst);
    let result = h.request("engine.execute", json!({"command":"album.create","params":{"name":"Fixture"}}), T);
    assert_eq!(result["ok"], false);
    assert!(h.app.session.unsaved().is_some());
    h.step();
    h.step();
    assert!(crate::control::widget_rect(&h.app, "indicator:unsaved").is_some());
    assert!(!crate::control::widget_hit(&h.app, "review:finish").unwrap().enabled);
    let _ = h.request("ui.clickWidget", json!({"id":"review:finish"}), T);
    assert_eq!(h.app.ui.workstation(), crate::state::Workstation::Review);
    assert!(h.app.session.unsaved().is_some());
    assert_eq!(h.app.run("cull.state", json!({})).unwrap()["photo"], before["photo"]);
    store.fail.store(false, Ordering::SeqCst);
    assert_eq!(h.request("engine.execute", json!({"command":"library.info"}), T)["ok"], true);
    h.step();
    h.step();
    assert!(h.app.session.unsaved().is_none());
    assert!(crate::control::widget_rect(&h.app, "indicator:unsaved").is_none());
    assert!(crate::control::widget_hit(&h.app, "review:finish").unwrap().enabled);
    assert_eq!(h.request("ui.clickWidget", json!({"id":"review:finish"}), T)["ok"], true);
    assert_eq!(h.app.ui.workstation(), crate::state::Workstation::Library);
    assert_eq!(h.app.run("cull.state", json!({})).unwrap()["run"], before["run"]);
}
