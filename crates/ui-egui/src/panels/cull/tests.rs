use super::{Mode, State};
use crate::headless::Headless;
use crate::tests::fixtures::SyntheticLibrary;
use lightcraft_catalog::Flag;
use serde_json::json;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(20);

fn key(h: &mut Headless, key: &str) {
    let r = h.request("ui.key", json!({"key":key}), TIMEOUT);
    assert_eq!(r["ok"], true, "{r}");
}

#[test]
fn entering_cull_does_not_decide_and_return_on_unread_only_arms() {
    // An absent original cannot acquire a decision-quality image, even if the
    // machine has had time to try. No shortcut must touch a flag here.
    let lib = SyntheticLibrary::with_photos("cull-arm", 2);
    let mut app = lib.app();
    let ids = app.session.visible_cloned();
    for path in lib.paths() {
        std::fs::remove_file(path).unwrap();
    }
    let mut h = Headless::new(app, [1100.0, 700.0], 1.0);
    h.app.run("view.cull", json!({})).unwrap();
    assert_eq!(h.app.cull_view.mode, Mode::Start);
    key(&mut h, "Enter");
    assert_eq!(h.app.cull_view.mode, Mode::Stage);
    key(&mut h, "Enter");
    assert!(h.app.cull_view.armed.is_some());
    assert!(ids.iter().all(|id| h.app.session.catalog.photo(*id).unwrap().flag == Flag::None));
    key(&mut h, "Right");
    assert!(crate::menubar::run_item(&mut h.app, "photo.pick", json!({})).is_err());
    assert!(h.app.cull_view.armed.is_none());
    assert!(ids.iter().all(|id| h.app.session.catalog.photo(*id).unwrap().flag == Flag::None));
}

#[test]
fn an_armed_return_belongs_to_the_exact_library_run_and_photo() {
    let mut state = State::default();
    let a = super::Target { generation: 1, run: 2, photo: 3 };
    state.armed = Some(a);
    assert!(!state.take_armed(super::Target { generation: 2, ..a }, true));
    assert!(state.armed.is_none());
    state.armed = Some(a);
    assert!(!state.take_armed(a, false));
    assert_eq!(state.armed, Some(a));
    assert!(state.take_armed(a, true));
    assert!(state.armed.is_none());
}

#[test]
fn virtual_strip_window_stays_bounded_at_a_million_stops() {
    let range = super::strip_window(300_000, 1_000_000, 850.0);
    assert!(range.contains(&300_000));
    assert!(range.len() <= 24, "{range:?}");
    let end = super::strip_window(999_999, 1_000_000, 850.0);
    assert_eq!(end.end, 1_000_000);
    assert!(end.contains(&999_999));
}

#[test]
fn a_real_rendered_photo_can_be_kept_and_the_decision_undone() {
    let lib = SyntheticLibrary::new("cull-rendered");
    let mut h = Headless::new(lib.on_disk_app(), [1100.0, 700.0], 1.0);
    h.app.run("view.cull", json!({})).unwrap();
    key(&mut h, "Enter");
    let id = h.app.session.cull_run.as_ref().unwrap().staged().unwrap();
    let start = std::time::Instant::now();
    while !h.app.session.cull_seen_decision(lightcraft_catalog::PhotoId(id)) && start.elapsed() < Duration::from_secs(30) {
        h.step();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(h.app.session.cull_seen_decision(lightcraft_catalog::PhotoId(id)));
    key(&mut h, "Enter");
    assert_eq!(h.app.session.catalog.photo(lightcraft_catalog::PhotoId(id)).unwrap().flag, Flag::Pick);
    key(&mut h, "Backspace");
    assert_eq!(h.app.session.catalog.photo(lightcraft_catalog::PhotoId(id)).unwrap().flag, Flag::None);
}

#[test]
fn cull_bindings_do_not_steal_library_shortcuts() {
    let mut map = crate::shortcuts::Keymap::default();
    assert_eq!(crate::shortcuts::shortcut_of(&map, "cullView.pick"), Some("P"));
    crate::shortcuts::assign(&mut map, "cullView.pick", Some("X")).unwrap();
    assert_eq!(crate::shortcuts::shortcut_of(&map, "photo.reject"), Some("X"));
    assert_eq!(crate::shortcuts::shortcut_of(&map, "cullView.reject"), None);
}

#[test]
fn changing_filter_does_not_decide_in_the_old_frozen_run() {
    let lib = SyntheticLibrary::new("cull-filter-guard");
    let mut app = lib.app();
    app.run("view.cull", json!({"sourceOnly":true})).unwrap();
    let id = app.session.cull_run.as_ref().unwrap().staged().unwrap();
    app.cull_view.mode = Mode::Stage;
    let target = super::target(&app).unwrap();
    app.cull_view.armed = Some(target);
    app.run("library.filter", json!({"rating":5})).unwrap();
    assert!(super::source_mismatch(&app));
    super::action(&mut app, "cull.reject", json!({}));
    assert!(app.cull_view.armed.is_none());
    assert_eq!(app.session.catalog.photo(lightcraft_catalog::PhotoId(id)).unwrap().flag, Flag::None);
}
