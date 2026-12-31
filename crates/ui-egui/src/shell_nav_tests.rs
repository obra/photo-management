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
    assert!(h.step_until(wait, |h| h.app.widgets.iter().any(|(id, _)| id == "lens:grid")));
    let canvas = h.app.canvas_rect.expect("grid canvas");
    let rect = crate::control::widget_rect(&h.app, "lens:grid").unwrap();
    assert!(rect.is_positive() && rect.bottom() <= canvas.top());
    assert!(crate::control::widget_rect(&h.app, "lens:compare").is_none(), "Compare is not a task");
    // Use the compatible explicit route, which unlike the older view.compare
    // command does not choose a different active photo/selection.
    h.app.run("lens.compare", json!({})).unwrap();
    assert_eq!(h.app.ui.view, ViewMode::Compare);
    assert_eq!((h.app.session.source, h.app.session.filter.clone(), h.app.session.selection.clone()), before);
    let result = h.request("ui.key", json!({"key":"2","cmd":true}), wait);
    assert_eq!(result["ok"], true, "{result}");
    assert!(h.app.ui.view.is_grid());
    assert_eq!((h.app.session.source, h.app.session.filter.clone(), h.app.session.selection.clone()), before);
}

/// The actual frame and platform accessibility tree, not declared slot sizes.
#[test]
fn workspace_switcher_actual_geometry_and_accesskit() {
    use egui::accesskit::{Role, Toggled};
    let mut h = Headless::new(LightcraftApp::new(lightcraft_engine::Session::with_demo(), Services::default()), [1440.0, 900.0], 1.0);
    h.view.ctx.enable_accesskit();
    h.app.run("lens.grid", json!({})).unwrap();
    let names = [("lens:grid", "Library"), ("lens:cull", "Review"), ("workspace:develop", "Develop"), ("archive:open", "Archive")];
    let wait = std::time::Duration::from_secs(10);
    for (width, height, theme) in [(1440.0, 900.0, "paper"), (1100.0, 700.0, "charcoal"), (1025.0, 700.0, "paper"), (1600.0, 1000.0, "charcoal")] {
        h.size = egui::vec2(width, height);
        h.app.run("view.theme", json!({"theme":theme})).unwrap();
        for _ in 0..4 {
            h.step();
        }
        let canvas = h.app.canvas_rect.expect("actual grid canvas");
        let access = craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).expect("AccessKit enabled");
        let tree = access.update();
        let bars: Vec<_> = tree.nodes.iter().filter(|(_, node)| node.role() == Role::Toolbar && node.label() == Some("Workspaces")).collect();
        assert_eq!(bars.len(), 1, "one real Workspaces toolbar");
        let bar = bars[0].1.bounds().expect("workspace toolbar bounds");
        let rects: Vec<_> = names
            .iter()
            .enumerate()
            .map(|(i, (name, label))| {
                assert_eq!(h.app.widgets.iter().filter(|(id, _)| id == *name).count(), 1, "{name}");
                let rect = crate::control::widget_rect(&h.app, name).unwrap();
                assert!(
                    bar.x0 <= f64::from(rect.left())
                        && bar.x1 >= f64::from(rect.right())
                        && bar.y0 <= f64::from(rect.top())
                        && bar.y1 >= f64::from(rect.bottom()),
                    "{name} {rect:?} outside real toolbar {bar:?}"
                );
                let hit = crate::control::widget_hit(&h.app, name).unwrap();
                let node = &tree.nodes.iter().find(|(id, _)| *id == hit.id.accesskit_id()).expect("native access node").1;
                assert_eq!(node.role(), Role::Button);
                assert_eq!(node.label(), Some(*label));
                if i < 3 {
                    assert_eq!(node.toggled(), Some(if i == 0 { Toggled::True } else { Toggled::False }));
                }
                assert!(hit.interact_rect.width() >= 32.0 && hit.interact_rect.height() >= 32.0, "{name} {:?}", hit.interact_rect);
                assert!(
                    rect.left() >= 0.0 && rect.right() <= width && rect.top() >= 0.0 && rect.bottom() <= canvas.top(),
                    "{name}: {rect:?} canvas {canvas:?}"
                );
                rect
            })
            .collect();
        for (i, a) in rects.iter().enumerate() {
            for b in &rects[i + 1..] {
                assert!(!a.intersect(*b).is_positive());
            }
        }
        for id in ["lens:loupe", "lens:compare", "lens:map", "lens:people", "icon:cull"] {
            assert!(crate::control::widget_rect(&h.app, id).is_none(), "retired global duplicate {id}");
        }
        assert!(crate::control::widget_rect(&h.app, "field:search").is_some());
        let quiet = crate::panels::topbar::library_reference(&h.app, &h.view.ctx);
        if quiet {
            assert!(crate::control::widget_rect(&h.app, "icon:filter").is_none());
            review_source_action(&mut h, "ui.clickWidget", json!({"id":"icon:libraryControls"}));
        }
        for id in ["icon:filter", "icon:sidebar"] {
            assert!(crate::control::widget_rect(&h.app, id).is_some(), "essential {id} remains reachable");
        }
        if quiet {
            review_source_action(&mut h, "ui.clickWidget", json!({"id":"workspace:actions"}));
            review_source_action(&mut h, "ui.clickWidget", json!({"id":"shell-action:hide-library-controls"}));
        }
    }
    assert_eq!(h.request("ui.clickWidget", json!({"id":"workspace:develop"}), wait)["ok"], true);
    assert_eq!(h.app.ui.workstation(), crate::state::Workstation::Develop);
    assert_eq!(h.request("ui.clickWidget", json!({"id":"archive:open"}), wait)["ok"], true);
    assert!(matches!(h.app.ui.dialog, Some(crate::state::Dialog::Archive)));
    assert_eq!(crate::menubar::native_command_policy(&h.app, "lens.grid"), crate::menubar::NativeCommand::Blocked);
    assert!(crate::menubar::run_item(&mut h.app, "lens.cull", json!({})).is_err());
    assert_eq!(h.app.ui.workstation(), crate::state::Workstation::Develop);
    // Actual modal close route, not a synthetic state replacement.
    h.app.run("view.back", json!({})).unwrap();
    h.step();
    assert!(h.app.ui.dialog.is_none());
    assert_eq!(h.app.ui.workstation(), crate::state::Workstation::Develop);
}

#[test]
fn workspace_actual_keyboard_route_no_change() {
    let mut h = Headless::new(LightcraftApp::new(lightcraft_engine::Session::with_demo(), Services::default()), [1440.0, 900.0], 1.0);
    h.app.run("lens.grid", json!({})).unwrap();
    let before = (h.app.session.source, h.app.session.filter.clone(), h.app.session.selection.clone());
    let wait = std::time::Duration::from_secs(10);
    for _ in 0..4 {
        h.step();
    }
    let mut focused = false;
    for _ in 0..80 {
        assert_eq!(h.request("ui.key", json!({"key":"Tab"}), wait)["ok"], true);
        let hit = crate::control::widget_hit(&h.app, "workspace:develop").expect("Develop is visible");
        if h.view.ctx.memory(|m| m.has_focus(hit.id)) {
            focused = true;
            break;
        }
    }
    assert!(focused, "real Tab navigation reaches Develop");
    assert_eq!(h.request("ui.key", json!({"key":"Space"}), wait)["ok"], true);
    assert_eq!(h.app.ui.workstation(), crate::state::Workstation::Develop);
    assert_eq!((h.app.session.source, h.app.session.filter.clone(), h.app.session.selection.clone()), before);
    assert_eq!(h.request("ui.key", json!({"key":"2","cmd":true}), wait)["ok"], true);
    assert_eq!(h.app.ui.workstation(), crate::state::Workstation::Library);
    assert_eq!((h.app.session.source, h.app.session.filter.clone(), h.app.session.selection.clone()), before);
}

#[test]
fn local_presentation_routes_preserve_existing_menu_and_shortcuts() {
    let mut h = Headless::new(LightcraftApp::new(lightcraft_engine::Session::with_demo(), Services::default()), [1600.0, 1000.0], 1.0);
    let wait = std::time::Duration::from_secs(10);
    h.app.run("lens.grid", json!({})).unwrap();
    for _ in 0..4 {
        h.step();
    }
    review_source_action(&mut h, "ui.clickWidget", json!({"id":"icon:libraryControls"}));
    assert!(crate::control::widget_rect(&h.app, "icon:exploreSource").is_some());
    assert!(crate::control::widget_rect(&h.app, "icon:cull").is_none());
    assert!(crate::control::widget_rect(&h.app, "icon:people").is_none());
    assert!(crate::control::widget_rect(&h.app, "icon:map").is_none());
    for id in ["workspace:info", "workspace:keywords"] {
        assert!(crate::control::widget_rect(&h.app, id).is_some());
        assert_eq!(h.request("ui.clickWidget", json!({"id":id}), wait)["ok"], true);
    }
    assert_eq!(h.app.ui.right, crate::state::RightPanel::Keywords);
    assert_eq!(h.app.ui.workstation(), crate::state::Workstation::Library);
    for (key, mode) in [("3", ViewMode::Detail), ("4", ViewMode::Compare), ("5", ViewMode::Map), ("6", ViewMode::People), ("2", ViewMode::PhotoGrid)]
    {
        assert_eq!(h.request("ui.key", json!({"key":key,"cmd":true}), wait)["ok"], true);
        assert_eq!(h.app.ui.view, mode);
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

#[test]
fn workspace_legacy_view_and_serialization_contract() {
    use crate::UiState;
    use crate::state::{RightPanel, Workstation};

    let mut ui = UiState::default();
    for (view, workspace) in [
        (ViewMode::PhotoGrid, Workstation::Library),
        (ViewMode::SquareGrid, Workstation::Library),
        (ViewMode::People, Workstation::Library),
        (ViewMode::Map, Workstation::Library),
        (ViewMode::Detail, Workstation::Develop),
        (ViewMode::Cull, Workstation::Review),
        (ViewMode::Compare, Workstation::Library),
        (ViewMode::Survey, Workstation::Library),
        (ViewMode::Reference, Workstation::Develop),
    ] {
        for panel in [RightPanel::None, RightPanel::Edit, RightPanel::Info] {
            ui.view = view;
            ui.right = panel;
            assert_eq!(ui.workstation(), workspace, "{view:?}, {panel:?}");
        }
    }
    for view in [ViewMode::Detail, ViewMode::Compare, ViewMode::Survey] {
        ui.view = view;
        for workspace in [Workstation::Library, Workstation::Develop] {
            ui.workstation_intent = Some(workspace);
            assert_eq!(ui.workstation(), workspace);
        }
    }
    for (view, expected) in [
        (ViewMode::PhotoGrid, Workstation::Library),
        (ViewMode::SquareGrid, Workstation::Library),
        (ViewMode::People, Workstation::Library),
        (ViewMode::Map, Workstation::Library),
        (ViewMode::Cull, Workstation::Review),
        (ViewMode::Reference, Workstation::Develop),
    ] {
        ui.view = view;
        ui.workstation_intent = Some(Workstation::Develop);
        assert_eq!(ui.workstation(), expected);
    }
    for (view, expected) in [("detail", Workstation::Develop), ("squareGrid", Workstation::Library)] {
        let mut old: UiState =
            serde_json::from_value(json!({"view":view,"lastGrid":"squareGrid","right":"edit","settings":{"startupView":"last"}})).unwrap();
        assert_eq!(old.workstation(), expected);
        old.workstation_intent = Some(Workstation::Library);
        let serialized = serde_json::to_value(&old).unwrap();
        assert_eq!(serialized["view"], view);
        assert_eq!(serialized["lastGrid"], "squareGrid");
        assert_eq!(serialized["right"], "edit");
        assert!(serialized.get("workstationIntent").is_none());
        let reopened: UiState = serde_json::from_value(serialized).unwrap();
        assert_eq!(reopened.workstation_intent, None);
        assert_eq!(reopened.workstation(), expected, "a cold Detail reopen follows the legacy mapping");
    }

    let mut h = Headless::new(LightcraftApp::new(lightcraft_engine::Session::with_demo(), Services::default()), [1100.0, 700.0], 1.0);
    h.app.run("lens.loupe", json!({})).unwrap();
    assert_eq!(h.app.ui.workstation(), Workstation::Library);
    let wait = std::time::Duration::from_secs(10);
    assert_eq!(h.request("ui.set", json!({"thumbSize":256}), wait)["ok"], true);
    assert_eq!(h.app.ui.workstation(), Workstation::Library);
    assert_eq!(h.request("ui.set", json!({"view":"detail"}), wait)["ok"], true);
    assert_eq!(h.app.ui.workstation(), Workstation::Develop, "explicit legacy view replacement does not copy transient intent");
}

#[test]
fn workspace_library_develop_preserves_collection_and_active() {
    use crate::state::{RightPanel, Workstation};
    let mut app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), Services::default());
    let ids = app.session.visible_cloned();
    let selected = &ids[..3];
    app.run("library.select", json!({"ids":selected,"active":selected[0]})).unwrap();
    let album = app.run("album.create", json!({"name":"Workstation test","addSelected":true})).unwrap()["id"].as_u64().unwrap();
    app.run("library.source", json!({"kind":"album","id":album})).unwrap();
    app.run("library.sort", json!({"key":"fileName","ascending":false})).unwrap();
    app.run("library.filter", json!({"rating":0})).unwrap();
    app.run("library.select", json!({"ids":selected,"active":selected[0]})).unwrap();

    let collection = |a: &LightcraftApp| {
        let s = &a.session;
        json!({"source":s.source,"filter":s.filter,"browse":s.browse,"narrow":s.narrow(),"folder":s.library_folder,"sort":s.sort})
    };
    let marks = |a: &LightcraftApp| {
        ids.iter()
            .map(|id| {
                let p = a.session.catalog.photo(*id).unwrap();
                (p.flag, p.rating, p.label)
            })
            .collect::<Vec<_>>()
    };
    let before = (collection(&app), app.session.selection.clone(), marks(&app));
    let unchanged = |a: &LightcraftApp| assert_eq!((collection(a), a.session.selection.clone(), marks(a)), before);

    app.run("lens.grid", json!({})).unwrap();
    assert_eq!(app.ui.workstation(), Workstation::Library);
    let response = app.run("workspace.develop", json!({})).unwrap();
    assert_eq!(response, json!({"view":"detail","workspace":"develop"}));
    assert_eq!(app.ui.workstation(), Workstation::Develop);
    assert_eq!(app.ui.right, RightPanel::Edit);
    unchanged(&app);

    app.run("lens.loupe", json!({})).unwrap();
    assert_eq!(app.ui.view, ViewMode::Detail);
    assert_eq!(app.ui.workstation(), Workstation::Library);
    assert_eq!(app.ui.right, RightPanel::Edit, "parked editor remains a saved preference");
    unchanged(&app);

    // An explicit editor key from Library Detail enters Develop rather than
    // toggling the parked Edit panel off. The next toggle may close it.
    app.run("panel.edit", json!({})).unwrap();
    assert_eq!(app.ui.workstation(), Workstation::Develop);
    assert_eq!(app.ui.right, RightPanel::Edit);
    app.run("panel.edit", json!({})).unwrap();
    assert_eq!(app.ui.workstation(), Workstation::Develop);
    assert_eq!(app.ui.right, RightPanel::None);
    unchanged(&app);

    app.run("lens.grid", json!({})).unwrap();
    app.run("view.detail", json!({})).unwrap();
    assert_eq!(app.ui.workstation(), Workstation::Library);
    let pair = app.run("lens.compare", json!({})).unwrap();
    assert_eq!(app.ui.workstation(), Workstation::Library);
    unchanged(&app);
    app.run("view.survey", json!({})).unwrap();
    assert_eq!(app.ui.workstation(), Workstation::Library);
    unchanged(&app);
    app.run("view.back", json!({})).unwrap();
    assert_eq!(app.ui.view, ViewMode::Detail);
    assert_eq!(app.ui.workstation(), Workstation::Library);
    app.run("workspace.develop", json!({})).unwrap();
    app.run("view.compare", json!({})).unwrap();
    assert_eq!(app.ui.workstation(), Workstation::Develop);
    assert_eq!(app.session.selection.ids.len(), 2, "legacy Compare selects a pair, unlike lens.compare");
    assert_eq!(app.session.active().map(|id| id.0), pair["candidate"].as_u64());
    assert_eq!(collection(&app), before.0);
    assert_eq!(marks(&app), before.2);
    app.run("view.survey", json!({})).unwrap();
    assert_eq!(app.ui.workstation(), Workstation::Develop);
    app.run("view.reference", json!({})).unwrap();
    assert_eq!(app.ui.workstation(), Workstation::Develop);
    for lens in ["lens.map", "lens.people"] {
        app.run(lens, json!({})).unwrap();
        assert_eq!(app.ui.workstation(), Workstation::Library);
        app.run("view.detail", json!({})).unwrap();
        assert_eq!(app.ui.workstation(), Workstation::Library);
        assert_eq!(collection(&app), before.0);
    }
    assert_eq!(marks(&app), before.2);
}

#[test]
fn workspace_develop_refuses_empty_or_modal() {
    use crate::state::{Dialog, Workstation};
    let mut empty = LightcraftApp::new(lightcraft_engine::Session::new(), Services::default());
    empty.run("lens.grid", json!({})).unwrap();
    let before = (empty.ui.view, empty.session.source, empty.session.selection.clone());
    assert!(!crate::menus::ui_enabled(&empty, "workspace.develop"));
    assert!(empty.run("workspace.develop", json!({})).is_err());
    assert_eq!((empty.ui.view, empty.session.source, empty.session.selection.clone()), before);

    let mut h = Headless::new(LightcraftApp::new(lightcraft_engine::Session::with_demo(), Services::default()), [1100.0, 750.0], 1.0);
    h.app.run("lens.loupe", json!({})).unwrap();
    assert!(crate::menus::ui_enabled(&h.app, "workspace.develop"));
    let before = (h.app.ui.view, h.app.session.source, h.app.session.selection.clone());
    h.app.run("archive.open", json!({})).unwrap();
    assert!(matches!(h.app.ui.dialog, Some(Dialog::Archive)));
    assert!(!crate::menus::ui_enabled(&h.app, "workspace.develop"));
    let refused = h.app.run("workspace.develop", json!({}));
    assert!(refused.is_err());
    assert_eq!((h.app.ui.view, h.app.session.source, h.app.session.selection.clone()), before);
    assert_eq!(h.app.ui.workstation(), Workstation::Library);
    assert!(matches!(h.app.ui.dialog, Some(Dialog::Archive)));
    // Exercise the real modal close pathway, not replacing its state.
    h.app.run("view.back", json!({})).unwrap();
    assert_eq!(h.app.ui.workstation(), Workstation::Library);
    assert!(crate::menus::ui_enabled(&h.app, "workspace.develop"));
}

#[test]
fn workspace_library_back_does_not_activate_or_close_parked_crop() {
    use crate::state::{RightPanel, Workstation};
    let mut app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), Services::default());
    app.run("panel.crop", json!({})).unwrap();
    assert_eq!(app.ui.right, RightPanel::Crop);
    app.run("lens.loupe", json!({})).unwrap();
    assert_eq!(app.ui.workstation(), Workstation::Library);
    app.run("view.back", json!({})).unwrap();
    assert!(app.ui.view.is_grid(), "Escape from a Library loupe returns to the grid");
    assert_eq!(app.ui.right, RightPanel::Crop, "the parked crop preference is not a visible back-stack entry");
    app.run("workspace.develop", json!({})).unwrap();
    assert_eq!(app.ui.workstation(), Workstation::Develop);
    assert_eq!(app.ui.right, RightPanel::Crop);
}

#[test]
fn same_detail_workstation_invalidates_pending_control() {
    use crate::state::{RightPanel, Workstation};
    use std::sync::mpsc::channel;

    let lib = crate::tests::fixtures::SyntheticLibrary::new("workstation-gesture");
    let mut h = Headless::new(lib.app(), [1100.0, 700.0], 1.0);
    h.app.run("lens.loupe", json!({})).unwrap();
    assert_eq!(h.app.ui.right, RightPanel::Edit);
    let active = h.app.session.active().unwrap();
    let flags = |a: &LightcraftApp| a.session.catalog.photo(active).unwrap().flag;
    let old = flags(&h.app);
    let wait = std::time::Duration::from_secs(10);
    for (command, target) in [("workspace.develop", Workstation::Develop), ("lens.loupe", Workstation::Library)] {
        assert!(h.step_until(wait, |h| h.app.widgets.iter().any(|(id, _)| id == "lens:grid")));
        let (tx, rx) = channel();
        h.app.admit_gesture(&h.view.ctx.clone(), "ui.clickWidget".into(), json!({"id":"lens:grid"}), tx).unwrap();
        h.app.run(command, json!({})).unwrap();
        assert_eq!(h.app.ui.view, ViewMode::Detail);
        assert_eq!(h.app.ui.right, RightPanel::Edit);
        assert_eq!(h.app.ui.workstation(), target);
        assert!(h.step_until(wait, |h| h.app.pending_gestures.is_empty()));
        let response = rx.try_recv().expect("stale request answered");
        assert_eq!(response["ok"], false, "{response}");
        assert!(response["error"].as_str().unwrap_or_default().contains("canceled"), "{response}");
        assert_eq!(h.app.ui.view, ViewMode::Detail);
        assert_eq!(h.app.session.active(), Some(active));
        assert_eq!(flags(&h.app), old);
        assert!(h.app.synthetic.is_empty());
    }

    // A round trip before layout must also invalidate the old request.
    let (tx, rx) = channel();
    h.app.admit_gesture(&h.view.ctx.clone(), "ui.clickWidget".into(), json!({"id":"lens:grid"}), tx).unwrap();
    h.app.run("workspace.develop", json!({})).unwrap();
    h.app.run("lens.loupe", json!({})).unwrap();
    assert!(h.step_until(wait, |h| h.app.pending_gestures.is_empty()));
    let response = rx.try_recv().expect("stale round-trip request answered");
    assert_eq!(response["ok"], false, "{response}");
    assert_eq!(h.app.ui.workstation(), Workstation::Library);

    // Like the existing queued-widget regressions: a move followed by a
    // delivered press, then a change before its release is injected.
    let (tx, rx) = channel();
    h.app.admit_gesture(&h.view.ctx.clone(), "ui.clickWidget".into(), json!({"id":"lens:grid"}), tx).unwrap();
    h.step();
    h.step();
    h.step();
    assert!(h.view.ctx.input(|i| i.pointer.any_down()), "the press reached the previous Library Detail layout");
    h.app.run("workspace.develop", json!({})).unwrap();
    assert!(h.step_until(wait, |h| h.app.pending_gestures.is_empty()));
    h.step();
    let response = rx.try_recv().expect("stale held press answered");
    assert_eq!(response["ok"], false, "{response}");
    assert!(!h.view.ctx.input(|i| i.pointer.any_down()), "canceled press released safely");
    assert_eq!(h.app.ui.view, ViewMode::Detail);
    assert_eq!(h.app.ui.workstation(), Workstation::Develop);
    assert_eq!(h.app.session.active(), Some(active));
    assert_eq!(flags(&h.app), old);

    assert_native_detail_press_fenced(&mut h, active, old);
}

fn assert_native_detail_press_fenced(h: &mut Headless, active: lightcraft_catalog::PhotoId, old: lightcraft_catalog::Flag) {
    use crate::state::Workstation;
    // The real host's raw pointer path has no PendingGesture record.
    // A task transition while that press is held must still revoke the
    // previous ownership rather than deliver a late click to the new task.
    h.app.run("lens.loupe", json!({})).unwrap();
    h.step();
    let rect = h.app.widgets.iter().find(|(id, _)| id == "lens:grid").unwrap().1;
    let at = rect.center();
    h.events.push(egui::Event::PointerMoved(at));
    h.step();
    h.events.push(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
    h.step();
    assert!(h.view.ctx.input(|i| i.pointer.any_down()));
    h.app.run("workspace.develop", json!({})).unwrap();
    h.events.push(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
    h.step();
    assert!(!h.view.ctx.input(|i| i.pointer.any_down()));
    assert_eq!(h.app.ui.view, ViewMode::Detail, "native release did not activate the previous Library control");
    assert_eq!(h.app.ui.workstation(), Workstation::Develop);
    assert_eq!(h.app.session.active(), Some(active));
    assert_eq!(h.app.session.catalog.photo(active).unwrap().flag, old);
}

#[test]
fn library_projection_parked_tools_cannot_edit_from_pointer_or_delete() {
    use crate::{
        control::widget_rect,
        state::{RightPanel, Workstation, Zoom},
    };
    let lib = crate::tests::fixtures::SyntheticLibrary::with_dimensions("quiet-library-tools", 2, [512, 384]);
    let mut h = Headless::new(lib.app(), [1200.0, 900.0], 1.0);
    let id = h.app.session.active().unwrap();
    let wait = std::time::Duration::from_secs(20);
    h.app.run("mask.add", json!({"kind":"linear","start":[0.4,0.25],"end":[0.6,0.75]})).unwrap();
    let initial = h.app.session.develop_of(id).unwrap();
    for (right, tool) in [
        (RightPanel::Crop, ""),
        (RightPanel::Masking, "brush"),
        (RightPanel::Remove, "remove"),
        (RightPanel::Edit, "wbPicker"),
        (RightPanel::Edit, "tat:hue"),
        (RightPanel::Edit, "colorRange"),
    ] {
        h.app.ui.view = ViewMode::Detail;
        h.app.ui.workstation_intent = Some(Workstation::Develop);
        h.app.ui.right = right;
        h.app.ui.tool = tool.into();
        h.app.ui.zoom = Zoom::Fit;
        h.app.ui.zoom_anim = false;
        h.app.run("lens.loupe", json!({})).unwrap();
        assert_eq!(h.app.ui.workstation(), Workstation::Library);
        assert!(h.step_until(wait, |h| widget_rect(&h.app, "canvas:image").is_some_and(|r| r.width() > 100.0)));
        for _ in 0..3 {
            h.step();
        }
        let r = widget_rect(&h.app, "canvas:image").unwrap();
        let at = r.center();
        let before = h.app.session.develop_of(id).unwrap();
        assert_eq!(before, initial);
        let reply = h.request("ui.drag", json!({"x":at.x-30.0,"y":at.y,"toX":at.x+30.0,"toY":at.y+40.0,"steps":8}), wait);
        assert_eq!(reply["ok"], true, "{reply}");
        let reply = h.request("ui.click", json!({"x":at.x,"y":at.y}), wait);
        assert_eq!(reply["ok"], true, "{reply}");
        h.step();
        assert_eq!(h.app.session.develop_of(id).unwrap(), before, "parked {right:?}/{tool} does not handle canvas input");
        assert_eq!(h.app.ui.right, right);
        assert_ne!(h.app.ui.zoom, Zoom::Fit, "a Library click uses ordinary zoom, not the hidden tool");
        assert_eq!(h.app.session.active(), Some(id));
        assert!(!h.app.session.catalog.photo(id).unwrap().deleted);
        let reply = h.request("ui.key", json!({"key":"Enter"}), wait);
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(h.app.session.develop_of(id).unwrap(), before, "Enter cannot finish a parked tool");
        assert_eq!(h.app.ui.right, right);
        assert_eq!(h.app.ui.workstation(), Workstation::Library);
    }
    assert_parked_library_delete_and_editor_restore(&mut h, id, initial, wait);
}

fn assert_parked_library_delete_and_editor_restore(
    h: &mut Headless,
    id: lightcraft_catalog::PhotoId,
    initial: std::sync::Arc<lightcraft_develop::DevelopSettings>,
    wait: std::time::Duration,
) {
    use crate::{
        control::widget_rect,
        state::{Dialog, RightPanel, Workstation},
    };
    h.app.ui.right = RightPanel::Masking;
    h.app.ui.tool = "brush".into();
    h.step();
    let reply = h.request("ui.key", json!({"key":"Delete"}), wait);
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(matches!(h.app.ui.dialog, Some(Dialog::ConfirmDelete { .. })), "Delete is the photo's confirmation, not the parked mask's delete");
    assert_eq!(h.app.session.develop_of(id).unwrap(), initial);
    assert!(!h.app.session.catalog.photo(id).unwrap().deleted);
    h.app.run("view.back", json!({})).unwrap();
    h.app.ui.right = RightPanel::Crop;
    h.app.ui.tool.clear();
    h.step();
    let reply = h.request("ui.key", json!({"key":"X"}), wait);
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(h.app.session.catalog.photo(id).unwrap().flag, lightcraft_catalog::Flag::Reject);
    assert_eq!(h.app.session.develop_of(id).unwrap(), initial);
    h.app.run("workspace.develop", json!({})).unwrap();
    assert_eq!(h.app.ui.workstation(), Workstation::Develop);
    assert_eq!(h.app.ui.right, RightPanel::Crop);
    for _ in 0..3 {
        h.step();
    }
    assert!(widget_rect(&h.app, "panel:right_panel").is_some(), "Develop restores the editor");
    h.app.run("view.rightPanel", json!({})).unwrap();
    assert_eq!(h.app.ui.right, RightPanel::None);
    h.app.run("lens.loupe", json!({})).unwrap();
    assert!(h.app.run("view.waveform", json!({"show":true,"selectArea":true})).is_err());
    assert!(!h.app.ui.scope_region.selecting);
    h.app.run("view.rightPanel", json!({})).unwrap();
    assert_eq!(h.app.ui.workstation(), Workstation::Develop);
    assert_eq!(h.app.ui.right, RightPanel::Crop, "F8 restores the exact hidden tool");
}

#[test]
fn workspace_shell_palette_contrast() {
    use crate::theme::{ShellPalette, ThemeKind};
    use craft::theme::{Rgba, contrast_ratio};
    let contrast = |ink: egui::Color32, bg: egui::Color32| contrast_ratio(Rgba::from(ink), Rgba::from(bg));
    for kind in ThemeKind::ALL {
        let p = ShellPalette::for_kind(kind);
        for bg in [p.background, p.chrome, p.field, p.control, p.hover, p.pressed, p.selected] {
            assert!(contrast(p.text, bg) >= 4.5, "{kind:?} text against {bg:?}");
            assert!(contrast(p.muted, bg) >= 4.5, "{kind:?} muted against {bg:?}");
            assert!(contrast(p.focus, bg) >= 3.0, "{kind:?} focus against {bg:?}");
            assert!(contrast(p.edge, bg) >= 3.0, "{kind:?} edge against {bg:?}");
        }
        assert!(contrast(p.active, p.selected) >= 4.5);
        assert!(contrast(p.on_accent, p.accent) >= 4.5);
    }
}

#[test]
fn workspace_archive_roundtrip_fences_prior_native_and_pending_task_press() {
    use crate::state::Workstation;
    let lib = crate::tests::fixtures::SyntheticLibrary::new("workspace-archive-fence");
    let mut h = Headless::new(lib.app(), [1100.0, 700.0], 1.0);
    h.app.run("lens.grid", json!({})).unwrap();
    let selected = h.app.session.selection.clone();
    let wait = std::time::Duration::from_secs(10);
    assert!(h.step_until(wait, |h| crate::control::widget_rect(&h.app, "workspace:develop").is_some()));
    let (tx, rx) = std::sync::mpsc::channel();
    h.app.admit_gesture(&h.view.ctx.clone(), "ui.clickWidget".into(), json!({"id":"workspace:develop"}), tx).unwrap();
    h.app.run("archive.open", json!({})).unwrap();
    h.app.run("view.back", json!({})).unwrap();
    assert!(h.step_until(wait, |h| h.app.pending_gestures.is_empty()));
    assert_eq!(rx.try_recv().unwrap()["ok"], false);
    assert_eq!(h.app.ui.workstation(), Workstation::Library);
    let at = crate::control::widget_rect(&h.app, "workspace:develop").unwrap().center();
    h.events.push(egui::Event::PointerMoved(at));
    h.step();
    h.events.push(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
    h.step();
    assert!(h.view.ctx.input(|i| i.pointer.any_down()));
    h.app.run("archive.open", json!({})).unwrap();
    h.app.run("view.back", json!({})).unwrap();
    h.events.push(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
    h.step();
    assert_eq!(h.app.ui.workstation(), Workstation::Library, "old raw press is fenced");
    assert_eq!(h.app.session.selection, selected);
    assert_eq!(h.request("ui.clickWidget", json!({"id":"workspace:develop"}), wait)["ok"], true);
    assert_eq!(h.app.ui.workstation(), Workstation::Develop, "a fresh deliberate click still works");
}

#[test]
fn workspace_review_selected_task_has_no_restart_and_search_return_is_not_keep() {
    use crate::state::Workstation;
    use lightcraft_catalog::Flag;
    let lib = crate::tests::fixtures::SyntheticLibrary::with_dimensions("shell-review-fit", 6, [640, 480]);
    let mut app = lib.app();
    let ids = app.session.visible_cloned();
    app.run("stack.group", json!({"ids":ids,"top":ids[0],"collapsed":false})).unwrap();
    let mut h = Headless::new(app, [1440.0, 900.0], 1.0);
    let wait = std::time::Duration::from_secs(20);
    h.app.run("view.cull", json!({"ids":ids,"name":"Shell review fixture"})).unwrap();
    assert_eq!(h.request("ui.key", json!({"key":"Enter"}), wait)["ok"], true);
    for (width, height, old_w, old_h) in [(1440.0, 900.0, 776.0, 582.0), (1100.0, 700.0, 509.33, 382.0), (1025.0, 700.0, 509.33, 382.0)] {
        h.size = egui::vec2(width, height);
        assert!(h.step_until(wait, |h| h.app.image_rect.is_some_and(|r| r.width() > 100.0)));
        for _ in 0..4 {
            h.step();
        }
        let image = h.app.image_rect.unwrap();
        // Baseline is exact published eeeb's real authored six-frame 4:3
        // stage with identical viewport and no dialog. This synthetic
        // fixture is also six frames and 4:3. No unlike-aspect comparison.
        assert!(image.width() >= old_w - (old_w * 0.02_f32).max(4.0), "{width}: {image:?}");
        assert!(image.height() >= old_h - (old_h * 0.02_f32).max(4.0), "{height}: {image:?}");
        let before = h.app.run("cull.state", json!({})).unwrap();
        assert_eq!(h.request("ui.clickWidget", json!({"id":"lens:cull"}), wait)["ok"], true);
        let after = h.app.run("cull.state", json!({})).unwrap();
        for key in ["run", "photo", "place", "plan", "scope"] {
            assert_eq!(before[key], after[key], "selected Review must not restart run");
        }
    }
    assert!(crate::control::widget_rect(&h.app, "field:search").is_none(), "idle Review has no search chrome");
    assert_eq!(h.request("ui.key", json!({"key":"F","cmd":true}), wait)["ok"], true);
    assert!(h.step_until(wait, |h| crate::control::widget_rect(&h.app, "field:search").is_some()));
    assert!(crate::text_field::focused(&h.view.ctx, "field:search"), "search owns Return before it is pressed");
    assert_eq!(h.request("ui.key", json!({"key":"Enter"}), wait)["ok"], true);
    assert_eq!(h.app.ui.workstation(), Workstation::Review);
    assert!(h.app.cull_view.armed.is_none());
    assert!(ids.iter().all(|id| h.app.session.catalog.photo(*id).unwrap().flag == Flag::None));
}

#[test]
fn review_only_reserves_context_for_actual_search_or_temporary_banner() {
    let lib = crate::tests::fixtures::SyntheticLibrary::with_dimensions("shell-review-context", 6, [640, 480]);
    let mut app = lib.app();
    let ids = app.session.visible_cloned();
    app.run("stack.group", json!({"ids":ids,"top":ids[0],"collapsed":false})).unwrap();
    let mut h = Headless::new(app, [1440.0, 900.0], 1.0);
    let wait = std::time::Duration::from_secs(20);
    h.app.run("view.cull", json!({"ids":ids,"name":"Shell review fixture"})).unwrap();
    assert_eq!(h.request("ui.key", json!({"key":"Enter"}), wait)["ok"], true);
    h.settle(wait);
    let idle = h.app.canvas_rect.unwrap().top();
    let before = h.app.run("cull.state", json!({})).unwrap();
    assert!(idle <= 128.0, "idle Review must not reserve a blank 42pt context row: {idle}");
    assert!(crate::control::widget_rect(&h.app, "field:search").is_none(), "idle Review has no search chrome");
    assert_eq!(h.request("ui.key", json!({"key":"F","cmd":true}), wait)["ok"], true);
    assert!(h.step_until(wait, |h| crate::control::widget_rect(&h.app, "field:search").is_some()));
    assert!(crate::text_field::focused(&h.view.ctx, "field:search"));
    h.settle(wait);
    assert!(h.app.canvas_rect.unwrap().top() > idle + 20.0, "focused search still gets a real assistance row");
    assert_eq!(h.request("ui.key", json!({"key":"Escape"}), wait)["ok"], true);
    h.settle(wait);
    assert!((h.app.canvas_rect.unwrap().top() - idle).abs() <= 1.0, "idle space must be reclaimed again");
    assert_eq!(h.app.ui.workstation(), crate::state::Workstation::Review);
    let after = h.app.run("cull.state", json!({})).unwrap();
    for key in ["run", "photo", "place", "scope", "counts"] {
        assert_eq!(before[key], after[key], "search must not change the review");
    }
    // A native menu can deliver Find before the transient field has even
    // painted. A Return in the same upcoming frame must not be interpreted
    // as "start / keep" on the underlying photograph.
    crate::menubar::run_item(&mut h.app, "view.focusSearch", json!({})).unwrap();
    assert_eq!(h.request("ui.key", json!({"key":"Enter"}), wait)["ok"], true);
    assert!(h.app.cull_view.armed.is_none());
    assert_eq!(h.app.run("cull.state", json!({})).unwrap()["counts"], before["counts"]);
    if crate::text_field::focused(&h.view.ctx, "field:search") {
        assert_eq!(h.request("ui.key", json!({"key":"Escape"}), wait)["ok"], true);
        h.settle(wait);
    }
    let mut problem = crate::panels::library_problem::LibraryProblem::new("missing", "test");
    problem.dismissed = true;
    h.app.library_problem = Some(problem);
    h.settle(wait);
    assert!(crate::control::widget_rect(&h.app, "indicator:temporarySession").is_some(), "temporary-session warning must remain visible");
    assert!(h.app.canvas_rect.unwrap().top() > idle + 10.0);
    h.app.library_problem = None;
    h.settle(wait);
    assert!((h.app.canvas_rect.unwrap().top() - idle).abs() <= 1.0);
}

fn review_partition(app: &LightcraftApp) -> Vec<Vec<u64>> {
    let run = app.session.cull_run.as_ref().unwrap().run();
    (0..run.stops().len()).map(|i| run.stops().frames(i).to_vec()).collect()
}

fn review_physical_marks(
    app: &LightcraftApp,
) -> Vec<(lightcraft_catalog::PhotoId, lightcraft_catalog::Flag, u8, Option<lightcraft_catalog::ColorLabel>)> {
    let mut marks = app.session.catalog.photos().map(|p| (p.id, p.flag, p.rating, p.label)).collect::<Vec<_>>();
    marks.sort_unstable_by_key(|m| m.0);
    marks
}

fn review_source_action(h: &mut Headless, method: &str, params: serde_json::Value) {
    let wait = std::time::Duration::from_secs(20);
    let r = h.request(method, params, wait);
    assert_eq!(r["ok"], true, "{method}: {r}");
    assert!(h.settle(wait), "{method} did not settle");
}

fn assert_review_resume_preserved(h: &mut Headless, original: &serde_json::Value, partition: &[Vec<u64>]) {
    let state = h.app.run("cull.state", json!({})).unwrap();
    for key in ["run", "photo", "place", "scope", "shown", "hidden"] {
        assert_eq!(state[key], original[key], "a mismatched source silently changed {key}");
    }
    assert_eq!(review_partition(&h.app), partition, "the old frozen partition remains intact");
}

fn review_mismatch_requires_explicit_restart(use_filter: bool) {
    use crate::state::Workstation;
    let tag = if use_filter { "review-mismatch-filter" } else { "review-mismatch-source" };
    let lib = crate::tests::fixtures::SyntheticLibrary::with_dimensions(tag, 6, [640, 480]);
    let mut app = lib.app();
    let ids = app.session.visible_cloned();
    for id in &ids[..2] {
        app.run("photo.flag", json!({"id":id.0,"flag":"pick"})).unwrap();
        app.run("photo.rate", json!({"id":id.0,"rating":3})).unwrap();
    }
    app.run("photo.label", json!({"id":ids[2].0,"label":"blue"})).unwrap();
    app.run("photo.flag", json!({"id":ids[2].0,"flag":"reject"})).unwrap();
    let marks = review_physical_marks(&app);
    let mut h = Headless::new(app, [1440.0, 900.0], 1.0);
    review_source_action(&mut h, "engine.execute", json!({"command":"view.photoGrid"}));
    review_source_action(&mut h, "ui.clickWidget", json!({"id":"lens:cull"}));
    let started = h.app.run("cull.state", json!({})).unwrap();
    assert_eq!(started["shown"], 6);
    let original = h.app.run("cull.go", json!({"photo":ids[2].0,"run":started["run"],"libraryGeneration":started["libraryGeneration"]})).unwrap();
    assert_eq!(original["photo"], ids[2].0);
    let partition = review_partition(&h.app);
    review_source_action(&mut h, "ui.clickWidget", json!({"id":"lens:grid"}));
    let (command, change, reset) = if use_filter {
        ("library.filter", json!({"rating":3,"wait":true}), json!({"rating":0,"wait":true}))
    } else {
        ("library.source", json!({"kind":"picks"}), json!({"kind":"all"}))
    };
    review_source_action(&mut h, "engine.execute", json!({"command":command,"params":change}));
    assert_eq!(h.app.session.visible_cloned().len(), 2);
    let selected = h.app.session.selection.clone();
    let source = h.app.session.source;
    let filter = h.app.session.filter.clone();
    assert_review_resume_preserved(&mut h, &original, &partition);

    // This is the same source-only task control a photographer uses, not an
    // explicit named selection or a synthetic restart command.
    review_source_action(&mut h, "ui.clickWidget", json!({"id":"lens:cull"}));
    assert_eq!(h.app.ui.workstation(), Workstation::Review);
    assert_review_resume_preserved(&mut h, &original, &partition);
    assert!(crate::panels::cull::source_mismatch(&h.app));
    assert!(h.painted_text().iter().any(|s| s.contains("Source or filters changed")), "real restart-offer heading");
    assert!(h.painted_text().iter().any(|s| s.contains("Cull this source")), "real explicit restart action");
    assert!(crate::control::widget_rect(&h.app, "cull:keep").is_none(), "cannot decide against the old membership");
    assert_eq!(h.app.session.selection, selected);
    assert_eq!((h.app.session.source, h.app.session.filter.clone()), (source, filter.clone()));
    assert_eq!(review_physical_marks(&h.app), marks);

    // An unmodified Return is the displayed mismatch card's explicit Restart,
    // not Keep. It must create the new two-member source without a decision.
    review_source_action(&mut h, "ui.key", json!({"key":"Enter"}));
    let fresh = h.app.run("cull.state", json!({})).unwrap();
    assert_ne!(fresh["run"], original["run"]);
    assert_eq!(fresh["shown"], 2);
    let mut members = review_partition(&h.app).into_iter().flatten().collect::<Vec<_>>();
    members.sort_unstable();
    let mut expected = ids[..2].iter().map(|id| id.0).collect::<Vec<_>>();
    expected.sort_unstable();
    assert_eq!(members, expected, "explicit restart freezes only the new source");
    assert!(!crate::panels::cull::source_mismatch(&h.app));
    assert_eq!(h.app.session.selection, selected);
    assert_eq!((h.app.session.source, h.app.session.filter.clone()), (source, filter));
    assert_eq!(review_physical_marks(&h.app), marks);

    // A deliberate explicit named-ID Review remains the legacy new-run route,
    // even when the previous source-based Review no longer matches this grid.
    review_source_action(&mut h, "ui.clickWidget", json!({"id":"lens:grid"}));
    review_source_action(&mut h, "engine.execute", json!({"command":command,"params":reset}));
    assert_eq!(h.app.session.visible_cloned().len(), 6);
    let selected = h.app.session.selection.clone();
    let explicit = h.app.run("view.cull", json!({"ids":[ids[3].0],"name":"Explicit named selection"})).unwrap();
    assert_ne!(explicit["run"], fresh["run"]);
    assert_eq!(explicit["shown"], 1);
    assert_eq!(review_partition(&h.app), vec![vec![ids[3].0]]);
    assert_eq!(h.app.session.selection, selected);
    assert_eq!(review_physical_marks(&h.app), marks);
}

#[test]
fn workspace_review_source_mismatch_preserves_old_run_until_explicit_restart() {
    review_mismatch_requires_explicit_restart(false);
}

#[test]
fn workspace_review_filter_mismatch_preserves_old_run_until_explicit_restart() {
    review_mismatch_requires_explicit_restart(true);
}

fn closed_menu(nodes: &[crate::menubar::MenuNode]) {
    use crate::menubar::MenuNode;
    for node in nodes {
        match node {
            MenuNode::Item { id, enabled, .. } if !matches!(id.as_str(), "app.quit" | "view.back") => {
                assert!(!enabled, "visible menu action {id} must be disabled")
            }
            MenuNode::Submenu { children, .. } => closed_menu(children),
            _ => {}
        }
    }
}

fn assert_archive_route_blocked(app: &mut LightcraftApp, id: &str, soft_proof: bool) {
    use crate::menubar::{NativeCommand, native_command_policy, run_item, run_native_command};
    assert!(!crate::menus::ui_enabled(app, id), "{id} is disabled in menu");
    assert_eq!(native_command_policy(app, id), NativeCommand::Blocked, "{id}");
    let params = match id {
        "photo.rate" => json!({"rating":5}),
        "photo.flag" => json!({"flag":"pick"}),
        "view.softProof" => json!({"on":!soft_proof}),
        _ => json!({}),
    };
    assert_eq!(run_native_command(app, id, params.clone()), NativeCommand::Blocked, "{id}");
    assert!(run_item(app, id, params).is_err(), "{id}");
}

fn assert_archive_frozen_run(before: &serde_json::Value, after: &serde_json::Value, id: &str) {
    for key in ["run", "photo", "place", "plan", "scope"] {
        assert_eq!(before[key], after[key], "{id}: {key}");
    }
}

#[test]
fn archive_fences_legacy_native_and_in_window_view_commands_from_every_task() {
    use crate::{
        menubar::{NativeCommand, native_command_policy, run_item, run_native_command},
        state::Workstation,
    };
    let lib = crate::tests::fixtures::SyntheticLibrary::with_dimensions("archive-legacy-views", 6, [640, 480]);
    let mut app = lib.app();
    let ids = app.session.visible_cloned();
    let routes = [
        "view.photoGrid",
        "view.squareGrid",
        "view.gridToggle",
        "view.detail",
        "view.compare",
        "view.survey",
        "view.cull",
        "view.reference",
        "view.people",
        "view.map",
        "panel.map",
        "photo.showInMap",
        "view.person",
        "view.gridInfo",
        "view.filterBar",
        "view.timeline",
        "panel.edit",
        "panel.profiles",
        "panel.crop",
        "panel.remove",
        "panel.masking",
        "panel.redeye",
        "panel.negative",
        "panel.presets",
        "view.colorMixer",
        "view.rightPanel",
        "photo.convertNegative",
        "view.visualizeSpots",
        "lens.cullImport",
        "tool.brush",
        "tool.linear",
        "tool.radial",
        "tool.wbPicker",
        "tool.mixerPicker",
        "tool.guidedUpright",
        "brush.smaller",
        "view.softProof",
        "view.soloSections",
        "photo.pick",
        "photo.flag",
        "photo.rate",
        "photo.delete",
        "photo.deletePermanently",
        "library.selectAll",
        "edit.undo",
    ];
    app.run("view.cull", json!({"ids":ids,"name":"Frozen archive test"})).unwrap();
    for (command, workspace) in [("lens.cull", Workstation::Review), ("lens.grid", Workstation::Library), ("workspace.develop", Workstation::Develop)]
    {
        if app.ui.workstation() != workspace {
            app.run(command, json!({})).unwrap();
        }
        assert_eq!(app.ui.workstation(), workspace);
        app.run("archive.open", json!({})).unwrap();
        let source = app.session.source;
        let selection = app.session.selection.clone();
        let view = app.ui.view;
        // Capture exact synthetic exposures, not just the visible route:
        // a queued gradient can add a mask and a menu decision can edit a flag.
        let photos = |app: &LightcraftApp| {
            ids.iter()
                .map(|id| {
                    let p = app.session.catalog.photo(*id).unwrap();
                    (p.flag, p.rating, p.deleted, app.session.develop_of(*id))
                })
                .collect::<Vec<_>>()
        };
        let before_photos = photos(&app);
        let journal = app.session.journal.clone();
        let undo = app.session.undo.len();
        let soft_proof = app.ui.soft_proof;
        let tool = app.ui.tool.clone();
        for (_, nodes) in crate::menubar::menu_bar(&app) {
            closed_menu(&nodes);
        }
        let sitting = app.run("cull.state", json!({})).unwrap();
        assert_eq!(sitting["active"], true, "the frozen run remains present from {workspace:?}");
        assert!(sitting["run"].is_u64());
        assert!(app.session.active().is_some());
        for id in routes {
            assert_archive_route_blocked(&mut app, id, soft_proof);
            assert!(matches!(app.ui.dialog, Some(crate::state::Dialog::Archive)));
            assert_eq!(app.ui.workstation(), workspace);
            assert_eq!(app.ui.view, view);
            assert_eq!(app.session.source, source);
            assert_eq!(app.session.selection, selection);
            assert_eq!(photos(&app), before_photos, "{id}: recipe, flags, ratings or deletion");
            assert_eq!(app.session.journal, journal, "{id}: journal");
            assert_eq!(app.session.undo.len(), undo, "{id}: undo");
            assert_eq!(app.ui.soft_proof, soft_proof, "{id}: soft proof");
            assert_eq!(app.ui.tool, tool, "{id}: editor tool");
            let after = app.run("cull.state", json!({})).unwrap();
            assert_archive_frozen_run(&sitting, &after, id);
        }
        assert_eq!(native_command_policy(&app, "app.quit"), NativeCommand::Quit);
        assert_eq!(run_native_command(&mut app, "view.back", json!({})), NativeCommand::Run);
        assert!(app.ui.dialog.is_none());
    }
    assert_eq!(run_native_command(&mut app, "view.photoGrid", json!({})), NativeCommand::Run);
    assert_eq!(app.ui.view, ViewMode::PhotoGrid);
    run_item(&mut app, "view.compare", json!({})).unwrap();
    assert_eq!(app.ui.view, ViewMode::Compare);
}

/// The same full-room SDK action owns the quiet punctuation, spoken name and hit.
fn assert_quiet_overflow_menu(h: &Headless) {
    use egui::accesskit::Role;
    let menu = crate::control::widget_hit(&h.app, "menu:all").expect("real overflow hit");
    let rect = menu.interact_rect;
    assert!(rect.width() >= 32.0 && rect.width() <= 48.5 && rect.height() >= 32.0);
    assert_eq!(h.app.widgets.iter().filter(|(id, _)| id == "menu:all").count(), 1);
    let access = craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).unwrap();
    let tree = access.update();
    let node = &tree.nodes.iter().find(|(id, _)| *id == menu.id.accesskit_id()).unwrap().1;
    assert_eq!(node.role(), Role::Button);
    assert_eq!(node.label(), Some(crate::i18n::tr("Menu")));
    let painted = h
        .view
        .painted_shapes()
        .into_iter()
        .filter_map(|shape| match shape {
            egui::epaint::Shape::Text(text) if rect.contains(text.visual_bounding_rect().center()) => Some(text),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(painted.len(), 1, "the overflow must not paint a clipped word or overlay another caption");
    let text = &painted[0];
    let ink = text.visual_bounding_rect();
    assert_eq!(text.galley.text(), "…");
    assert!(!text.galley.elided && ink.is_positive() && rect.contains_rect(ink));
    assert!((ink.center().x - rect.center().x).abs() <= 4.0);
}

#[test]
fn board_shell_overflow_keeps_real_file_submenu() {
    use crate::panels::cull::Mode;
    let lib = crate::tests::fixtures::SyntheticLibrary::with_photos("board-shell-overflow", 3);
    let mut app = lib.app();
    let ids = app.session.visible_cloned();
    app.run("stack.group", json!({"ids":ids,"top":ids[0],"collapsed":false})).unwrap();
    let mut h = Headless::new(app, [1440.0, 900.0], 1.0);
    h.view.ctx.enable_accesskit();
    h.app.run("view.cull", json!({"ids":ids})).unwrap();
    let wait = std::time::Duration::from_secs(20);
    assert!(h.step_until(wait, |h| crate::control::widget_hit(&h.app, "cull:start").is_some()));
    review_source_action(&mut h, "ui.clickWidget", json!({"id":"cull:start"}));
    assert!(h.step_until(wait, |h| crate::control::widget_hit(&h.app, "cull:board").is_some()));
    review_source_action(&mut h, "ui.clickWidget", json!({"id":"cull:board"}));
    assert!(h.step_until(wait, |h| h.app.cull_view.mode == Mode::Board));
    assert_quiet_overflow_menu(&h);
    let marks = review_physical_marks(&h.app);
    review_source_action(&mut h, "ui.clickWidget", json!({"id":"menu:all"}));
    review_source_action(&mut h, "ui.hoverWidget", json!({"id":"menusub:File"}));
    assert!(h.step_until(wait, |h| crate::control::widget_hit(&h.app, "menuitem:file.addPhotos").is_some()));
    assert_eq!(h.app.cull_view.mode, Mode::Board);
    assert_eq!(review_physical_marks(&h.app), marks);
}

#[test]
fn review_reference_shell_actual_paint_hits_and_accessibility() {
    use egui::accesskit::{Role, Toggled};
    let lib = crate::tests::fixtures::SyntheticLibrary::with_dimensions("review-reference-shell", 3, [640, 480]);
    let mut app = lib.app();
    let ids = app.session.visible_cloned();
    app.run("stack.group", json!({"ids":ids,"top":ids[0],"collapsed":false})).unwrap();
    let mut h = Headless::new(app, [1440.0, 900.0], 1.0);
    let wait = std::time::Duration::from_secs(20);
    h.view.ctx.enable_accesskit();
    h.app.run("view.theme", json!({"theme":"charcoal"})).unwrap();
    h.app.run("view.cull", json!({"ids":ids})).unwrap();
    review_source_action(&mut h, "ui.key", json!({"key":"Enter"}));
    let targets = [
        ("lens:grid", "Library", 299.0),
        ("lens:cull", "Review", 419.0),
        ("workspace:develop", "Develop", 545.0),
        ("archive:open", "Archive", 854.0),
        ("review:finish", "Finish for now", 1333.0),
    ];
    let hit = |h: &Headless, key| crate::control::widget_hit(&h.app, key).expect(key);
    let access = craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).unwrap();
    let tree = access.update();
    let rects: Vec<_> = targets
        .iter()
        .enumerate()
        .map(|(i, (id, label, center))| {
            let v = hit(&h, id);
            let r = v.interact_rect;
            assert!(r.width() >= 32.0 && r.height() >= 36.0 && r.top() >= 9.0 && r.bottom() <= 51.0);
            assert!((r.center().x - center).abs() <= 12.0, "{id}: {r:?}");
            let node = &tree.nodes.iter().find(|(id, _)| *id == v.id.accesskit_id()).unwrap().1;
            assert_eq!(node.role(), Role::Button);
            assert_eq!(node.label(), Some(*label));
            if i < 3 {
                assert_eq!(node.toggled(), Some(if i == 1 { Toggled::True } else { Toggled::False }));
            }
            r
        })
        .collect();
    for (i, r) in rects.iter().enumerate() {
        for b in &rects[i + 1..] {
            assert!(!r.intersect(*b).is_positive());
        }
    }
    assert!((rects[4].right() - 1416.0).abs() <= 2.0);
    for id in ["field:search", "icon:filter", "icon:sidebar", "icon:import", "menu:File", "menu:Edit", "menu:Photo", "menu:Window"] {
        assert!(crate::control::widget_rect(&h.app, id).is_none(), "idle Review retired {id}");
    }
    assert_quiet_overflow_menu(&h);
    let menu = crate::control::widget_rect(&h.app, "menu:all").expect("all application menu commands remain in a real overflow");
    assert!(menu.left() > rects[3].right() && menu.right() < rects[4].left());
    let palette = crate::theme::ShellPalette::current(&h.view.ctx);
    let shapes = h.view.painted_shapes();
    assert!(
        shapes.iter().any(|s| matches!(s, egui::epaint::Shape::Rect(r) if
         r.rect.contains(egui::pos2(100.0,30.0)) && r.rect.width() >= 1400.0 && (r.rect.bottom()-60.0).abs() <= 1.0 && r.fill == palette.chrome)),
        "real full-width 60pt charcoal title surface"
    );
    assert!(
        shapes.iter().any(|s| matches!(s, egui::epaint::Shape::Rect(r) if
        r.fill == palette.selected && (r.rect.center().x-419.0).abs() <= 12.0 && r.rect.height() >= 34.0 && r.corner_radius.nw <= 8)),
        "real selected muted-green rectangular tab, not pill"
    );
    assert!(!shapes.iter().any(|s| matches!(s,egui::epaint::Shape::LineSegment{points,stroke} if
        stroke.color == palette.active && (points[0].y-points[1].y).abs()<0.1 && points[0].y>37.0 && points[0].y<51.0 && (points[1].x-points[0].x).abs()>40.0)),
        "no decorative selected-tab underline");
    let text = h.painted_text();
    assert!(text.iter().any(|t| t == "teststrip") && text.iter().any(|t| t == "Finish for now"));
    assert!(!text.iter().any(|t| t.contains("STATIC CONCEPT") || t.starts_with("Archive ·")), "no static demo or invented Archive status");
    review_source_action(&mut h, "ui.clickWidget", json!({"id":"menu:all"}));
    // The SDK owns collapsed category rows rather than publishing a guessed hit.
    // Click the real painted Edit label, then the real registered Find item.
    let edit = h
        .view
        .painted_shapes()
        .into_iter()
        .find_map(|shape| match shape {
            egui::epaint::Shape::Text(t) if t.galley.job.text == "Edit" => Some(t.visual_bounding_rect().center()),
            _ => None,
        })
        .expect("real Edit menu still accessible");
    review_source_action(&mut h, "ui.click", json!({"x":edit.x,"y":edit.y}));
    assert!(h.step_until(wait, |h| crate::control::widget_rect(&h.app, "menuitem:view.focusSearch").is_some()));
    review_source_action(&mut h, "ui.clickWidget", json!({"id":"menuitem:view.focusSearch"}));
    assert!(h.step_until(wait, |h| crate::text_field::focused(&h.view.ctx, "field:search")));
    review_source_action(&mut h, "ui.key", json!({"key":"Escape"}));
    assert!(h.step_until(wait, |h| crate::control::widget_rect(&h.app, "field:search").is_none()));
    // Native host already provides the native menu, and the title reserve is not a target.
    h.app.native_menu = true;
    h.app.integrated_titlebar = true;
    h.size = egui::vec2(1025.0, 700.0);
    h.view.ctx.set_zoom_factor(1.25);
    for _ in 0..4 {
        h.step();
    }
    assert!(crate::control::widget_rect(&h.app, "menu:all").is_none());
    let compact = targets.iter().map(|(id, _, _)| hit(&h, id).interact_rect).collect::<Vec<_>>();
    for (i, r) in compact.iter().enumerate() {
        assert!(h.view.ctx.content_rect().contains_rect(*r) && r.left() >= 78.0 && r.width() >= 32.0);
        for b in &compact[i + 1..] {
            assert!(!r.intersect(*b).is_positive());
        }
    }
}

/// Observe the requested genuine picture before taking a decision baseline.
/// A quiet render queue alone is not proof that the exact staged photograph
/// was displayed at decision quality.
fn settled_finish_stage(h: &mut Headless, photo: lightcraft_catalog::PhotoId) -> serde_json::Value {
    let wait = std::time::Duration::from_secs(20);
    assert_eq!(h.app.cull_view.mode, crate::panels::cull::Mode::Stage);
    assert!(
        h.step_until(wait, |h| {
            h.app.session.cull_seen_decision(photo)
                && h.app.image_rect.is_some_and(|r| r.is_positive())
                && crate::control::widget_rect(&h.app, "cull:stage").is_some()
        }),
        "exact selected picture must be genuinely presented"
    );
    assert!(h.settle(wait));
    let state = h.app.run("cull.state", json!({})).unwrap();
    assert_eq!(state["photo"], photo.0);
    assert_eq!(state["decisionSeen"], true);
    state
}

fn assert_finish_ledger(actual: &serde_json::Value, expected: &serde_json::Value) {
    assert_eq!(actual["counts"], expected["counts"], "no cull count changes");
    // 'seen' is the durable observed-history bit; decisionSeen is the
    // transient exact-picture proof and must be reacquired on cold reopen.
    let durable = |s: &serde_json::Value| {
        s["frames"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| json!({"id":f["id"],"flag":f["flag"],"seen":f["seen"],"skipped":f["skipped"]}))
            .collect::<Vec<_>>()
    };
    assert_eq!(durable(actual), durable(expected), "no per-photo seen, skip or flag changes");
}

#[test]
fn review_finish_for_now_leaves_resumable_sitting_even_after_cold_open() {
    use crate::state::Workstation;
    let lib = crate::tests::fixtures::SyntheticLibrary::with_dimensions("review-reference-finish", 3, [640, 480]);
    let mut app = lib.on_disk_app();
    let catalog = app.run("library.info", json!({})).unwrap();
    assert_eq!(catalog["persistent"], true);
    // library_folder is only a browsed photo source; the engine reports the
    // actual opened persistent catalog path independently.
    let dir = std::path::PathBuf::from(catalog["path"].as_str().expect("persistent fixture catalog path"));
    let ids = app.session.visible_cloned();
    app.run("stack.group", json!({"ids":ids,"top":ids[0],"collapsed":false})).unwrap();
    app.run("photo.flag", json!({"id":ids[0],"flag":"pick"})).unwrap();
    app.run("photo.rate", json!({"id":ids[1],"rating":3})).unwrap();
    app.run("lens.grid", json!({})).unwrap();
    let mut h = Headless::new(app, [1440.0, 900.0], 1.0);
    h.view.ctx.enable_accesskit();
    h.step();
    h.step();
    review_source_action(&mut h, "ui.clickWidget", json!({"id":"lens:cull"}));
    // Choose the exact target while still on the Start card. The
    // renderer-driven run cannot credit this engine navigation as seen.
    assert_eq!(h.app.cull_view.mode, crate::panels::cull::Mode::Start);
    let initial = h.app.run("cull.state", json!({})).unwrap();
    let moved = h.app.run("cull.go", json!({"photo":ids[1],"run":initial["run"],"libraryGeneration":initial["libraryGeneration"]})).unwrap();
    assert_eq!(moved["photo"], ids[1].0);
    assert_eq!(moved["decisionSeen"], false);
    assert_eq!(moved["counts"], json!({"photos":3,"stops":1,"picked":1,"rejected":0,"skipped":0,"neverSeen":2,"undecided":0}));
    review_source_action(&mut h, "ui.clickWidget", json!({"id":"cull:start"}));
    let before = settled_finish_stage(&mut h, ids[1]);
    // Exactly the newly painted undecided frame moves from never seen to
    // seen-but-undecided; observation is explicitly not a decision.
    assert_eq!(before["counts"], json!({"photos":3,"stops":1,"picked":1,"rejected":0,"skipped":0,"neverSeen":1,"undecided":1}));
    let marks = review_physical_marks(&h.app);
    let partition = review_partition(&h.app);
    let source = (h.app.session.source, h.app.session.filter.clone(), h.app.session.selection.clone());
    h.app.run("archive.open", json!({})).unwrap();
    h.step();
    h.step();
    let _ = h.request("ui.clickWidget", json!({"id":"review:finish"}), std::time::Duration::from_secs(20));
    assert!(matches!(h.app.ui.dialog, Some(crate::state::Dialog::Archive)), "covered Finish does not dismiss or switch behind Archive");
    assert_eq!(h.app.ui.workstation(), Workstation::Review);
    assert_review_resume_preserved(&mut h, &before, &partition);
    assert_finish_ledger(&h.app.run("cull.state", json!({})).unwrap(), &before);
    h.app.run("view.back", json!({})).unwrap();
    let pre_pointer = settled_finish_stage(&mut h, ids[1]);
    assert_finish_ledger(&pre_pointer, &before);
    review_source_action(&mut h, "ui.clickWidget", json!({"id":"review:finish"}));
    assert_eq!(h.app.ui.workstation(), Workstation::Library);
    assert_eq!(review_physical_marks(&h.app), marks);
    assert_eq!((h.app.session.source, h.app.session.filter.clone(), h.app.session.selection.clone()), source);
    assert_review_resume_preserved(&mut h, &before, &partition);
    assert_finish_ledger(&h.app.run("cull.state", json!({})).unwrap(), &pre_pointer);
    review_source_action(&mut h, "ui.clickWidget", json!({"id":"lens:cull"}));
    assert_review_resume_preserved(&mut h, &before, &partition);
    assert_finish_ledger(&h.app.run("cull.state", json!({})).unwrap(), &pre_pointer);
    review_source_action(&mut h, "ui.clickWidget", json!({"id":"cull:start"}));
    let resumed = settled_finish_stage(&mut h, ids[1]);
    assert_finish_ledger(&resumed, &pre_pointer);
    let finish = crate::control::widget_hit(&h.app, "review:finish").unwrap().id.accesskit_id();
    h.events.push(egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
        action: egui::accesskit::Action::Focus,
        target_tree: egui::accesskit::TreeId::ROOT,
        target_node: finish,
        data: None,
    }));
    h.step();
    let tree = craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).unwrap();
    assert_eq!(tree.update().focus, finish, "real focused finish control, not displayed photo");
    let pre_key = h.app.run("cull.state", json!({})).unwrap();
    assert_eq!(pre_key["decisionSeen"], true);
    assert_finish_ledger(&pre_key, &resumed);
    // Space activates the focused SDK control. It must never also hit the
    // Cull skip binding (nor leave the old run's decision owner alive).
    review_source_action(&mut h, "ui.key", json!({"key":"Space"}));
    assert_eq!(h.app.ui.workstation(), Workstation::Library);
    assert_eq!(review_physical_marks(&h.app), marks);
    assert_review_resume_preserved(&mut h, &before, &partition);
    let after = h.app.run("cull.state", json!({})).unwrap();
    assert_finish_ledger(&after, &pre_key);
    assert_finish_ledger(&after, &before);
    // Use the real graceful-close boundary, which flushes the catalogue
    // and cull checkpoint, before releasing the native directory lock.
    h.app.session.close_library().unwrap();
    drop(h);
    let mut s = lightcraft_engine::Session::new().with_fs();
    s.open_library(dir, false).unwrap();
    let mut cold = Headless::new(LightcraftApp::new(s, Services::default()), [1440.0, 900.0], 1.0);
    cold.app.run("lens.grid", json!({})).unwrap();
    cold.step();
    cold.step();
    // The durable ledger is restored before any new Review frame is
    // presented; the exact-picture proof must not survive a process reset.
    let saved = cold.app.run("cull.state", json!({})).unwrap();
    assert_finish_ledger(&saved, &after);
    assert_eq!(saved["decisionSeen"], false);
    review_source_action(&mut cold, "ui.clickWidget", json!({"id":"lens:cull"}));
    assert_review_resume_preserved(&mut cold, &before, &partition);
    assert_finish_ledger(&cold.app.run("cull.state", json!({})).unwrap(), &after);
    review_source_action(&mut cold, "ui.clickWidget", json!({"id":"cull:start"}));
    let displayed = settled_finish_stage(&mut cold, ids[1]);
    assert_finish_ledger(&displayed, &after);
    assert_review_resume_preserved(&mut cold, &before, &partition);
    assert_eq!(review_physical_marks(&cold.app), marks);
}

/// The quiet collection chrome must be the real app layout, not hidden legacy
/// hit rectangles. Expanding and closing controls retains the same source,
/// selection and physical marks.
#[test]
fn editorial_library_reference_shell_and_context_controls() {
    use egui::accesskit::{Role, Toggled};
    let mut h = Headless::new(LightcraftApp::new(lightcraft_engine::Session::with_demo(), Services::default()), [1440.0, 900.0], 1.0);
    h.view.ctx.enable_accesskit();
    h.app.run("lens.grid", json!({})).unwrap();
    h.app.run("view.theme", json!({"theme":"paper"})).unwrap();
    let wait = std::time::Duration::from_secs(15);
    assert!(h.settle(wait));
    let before = (h.app.session.source, h.app.session.filter.clone(), h.app.session.selection.clone());
    let marks = review_physical_marks(&h.app);
    let hit = |h: &Headless, id: &str| crate::control::widget_hit(&h.app, id).unwrap_or_else(|| panic!("missing live {id}"));
    let ids = [
        ("lens:grid", "Library"),
        ("lens:cull", "Review"),
        ("workspace:develop", "Develop"),
        ("archive:open", "Archive"),
        ("icon:import", "Add photos"),
        ("menu:all", "Menu"),
        ("icon:sidebar", "Show/hide My Photos panel"),
    ];
    let tree = craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).unwrap();
    let tree = tree.update();
    let mut rects = Vec::new();
    for (id, label) in ids {
        let hit = hit(&h, id);
        let rect = hit.interact_rect;
        let node = &tree.nodes.iter().find(|(id, _)| *id == hit.id.accesskit_id()).unwrap().1;
        assert_eq!(node.role(), Role::Button);
        assert_eq!(node.label(), Some(label));
        if id == "lens:grid" {
            assert_eq!(node.toggled(), Some(Toggled::True));
        }
        assert!(rect.width() >= 32.0 && rect.height() >= 32.0 && rect.top() >= 0.0 && rect.bottom() <= 60.5);
        rects.push(rect);
    }
    assert_quiet_overflow_menu(&h);
    let find = hit(&h, "field:search").interact_rect;
    assert!(find.width() > 200.0 && find.bottom() <= 60.5);
    rects.push(find);
    for (i, a) in rects.iter().enumerate() {
        assert!(h.view.ctx.content_rect().contains_rect(*a));
        for b in &rects[i + 1..] {
            assert!(!a.intersect(*b).is_positive());
        }
    }
    for id in ["workspace:info", "workspace:keywords", "icon:appearance", "flag:pick", "button:copySettings"] {
        assert!(crate::control::widget_rect(&h.app, id).is_none(), "quiet Library must not duplicate {id}");
    }
    let text = h.painted_text();
    assert!(text.iter().any(|t| t == "teststrip"));
    assert!(!text.iter().any(|t| t == "Finish for now"));
    let palette = crate::theme::ShellPalette::current(&h.view.ctx);
    assert!(h.view.painted_shapes().iter().any(|s| matches!(s, egui::epaint::Shape::Rect(r) if
        r.rect.width() > 1400.0 && r.rect.contains(egui::pos2(100.0,30.0)) && (r.rect.bottom()-60.0).abs()<=1.0 && r.fill == palette.chrome)));
    let controls = hit(&h, "icon:libraryControls").interact_rect;
    let slider = hit(&h, "slider:thumbSize").interact_rect;
    let views = hit(&h, "icon:viewOptions").interact_rect;
    assert!(controls.top() >= 830.0 && slider.top() >= 830.0 && views.top() >= 830.0);
    assert!(!controls.intersect(slider).is_positive() && !controls.intersect(views).is_positive() && !slider.intersect(views).is_positive());
    review_source_action(&mut h, "ui.clickWidget", json!({"id":"icon:libraryControls"}));
    assert!(crate::control::widget_rect(&h.app, "flag:pick").is_some());
    assert!(crate::control::widget_rect(&h.app, "workspace:info").is_some());
    assert_eq!(review_physical_marks(&h.app), marks);
    assert_eq!((h.app.session.source, h.app.session.filter.clone(), h.app.session.selection.clone()), before);
    review_source_action(&mut h, "ui.clickWidget", json!({"id":"workspace:actions"}));
    review_source_action(&mut h, "ui.clickWidget", json!({"id":"shell-action:hide-library-controls"}));
    assert!(crate::control::widget_rect(&h.app, "flag:pick").is_none());
    assert_eq!(review_physical_marks(&h.app), marks);
    assert_eq!((h.app.session.source, h.app.session.filter.clone(), h.app.session.selection.clone()), before);
}

// Append to crates/ui-egui/src/shell_nav_tests.rs; uncompiled RED proposal.
#[test]
fn generic_review_never_replaces_a_saved_explicit_stack_on_native_close_reopen() {
    use crate::state::Workstation;
    use lightcraft_catalog::Filter;
    let lib = crate::tests::fixtures::SyntheticLibrary::with_dimensions("review-explicit-cold-choice", 12, [640, 480]);
    let app = lib.on_disk_app();
    let mut h = Headless::new(app, [1280.0, 800.0], 1.0);
    let ids = h.app.session.visible_cloned();
    let dir = std::path::PathBuf::from(h.app.run("library.info", json!({})).unwrap()["path"].as_str().unwrap());
    for &id in &ids[0..11] {
        h.app.run("photo.rate", json!({"id":id,"rating":3})).unwrap();
    }
    h.app.run("photo.flag", json!({"id":ids[1],"flag":"pick"})).unwrap();
    h.app.run("stack.group", json!({"ids":&ids[7..12],"top":ids[7],"collapsed":true})).unwrap();
    let album = h.app.run("album.create", json!({"name":"Authored review source","ids":ids})).unwrap()["id"].as_u64().unwrap();
    review_source_action(&mut h, "engine.execute", json!({"command":"library.source","params":{"kind":"album","id":album}}));
    review_source_action(&mut h, "engine.execute", json!({"command":"library.filter","params":{"rating":1,"ratingOp":"atLeast","wait":true}}));
    review_source_action(&mut h, "engine.execute", json!({"command":"library.sort","params":{"key":"fileName","ascending":true,"group":"none"}}));
    review_source_action(&mut h, "engine.execute", json!({"command":"library.select","params":{"ids":[ids[7]],"active":ids[7]}}));
    review_source_action(&mut h, "engine.execute", json!({"command":"view.photoGrid"}));
    let context = (h.app.session.source, h.app.session.sort, h.app.session.selection.clone());
    assert_ne!(h.app.session.filter, Filter::default());
    let started = h.app.run("view.cull", json!({"ids":&ids[7..11],"name":"Stack"})).unwrap();
    let original = h.app.run("cull.go", json!({"photo":ids[8],"run":started["run"],"libraryGeneration":started["libraryGeneration"]})).unwrap();
    assert_eq!(original["photo"], ids[8].0);
    let partition = review_partition(&h.app);
    let marks = review_physical_marks(&h.app);
    assert!(h.settle(std::time::Duration::from_secs(20)));
    review_source_action(&mut h, "ui.clickWidget", json!({"id":"cull:start"}));
    let _ = settled_finish_stage(&mut h, ids[8]);
    review_source_action(&mut h, "ui.clickWidget", json!({"id":"review:finish"}));
    assert_eq!(h.app.ui.workstation(), Workstation::Library);
    h.app.session.close_library().unwrap();
    drop(h);
    let mut s = lightcraft_engine::Session::new().with_fs();
    s.open_library(dir, false).unwrap();
    let mut cold = Headless::new(LightcraftApp::new(s, Services::default()), [1280.0, 800.0], 1.0);
    review_source_action(&mut cold, "engine.execute", json!({"command":"view.photoGrid"}));
    // Existing native ViewFile contract; no silent filter resurrection.
    assert_eq!((cold.app.session.source, cold.app.session.sort, cold.app.session.selection.clone()), context);
    assert_eq!(cold.app.session.filter, Filter::default());
    assert_review_resume_preserved(&mut cold, &original, &partition);
    // RED in baseline: generic Review constructs a sourceOnly run.
    review_source_action(&mut cold, "ui.clickWidget", json!({"id":"lens:cull"}));
    assert_review_resume_preserved(&mut cold, &original, &partition);
    assert_eq!(review_physical_marks(&cold.app), marks);
    assert!(crate::control::widget_hit(&cold.app, "cull:keep").is_none());
    assert!(crate::control::widget_hit(&cold.app, "cull:resume-saved").is_some());
    assert!(crate::control::widget_hit(&cold.app, "cull:start-new-source").is_some());
    review_source_action(&mut cold, "ui.clickWidget", json!({"id":"cull:resume-saved"}));
    assert_review_resume_preserved(&mut cold, &original, &partition);
    if crate::control::widget_hit(&cold.app, "cull:start").is_some() {
        review_source_action(&mut cold, "ui.clickWidget", json!({"id":"cull:start"}));
    }
    let _ = settled_finish_stage(&mut cold, ids[8]);
    assert_review_resume_preserved(&mut cold, &original, &partition);
    assert_eq!(review_physical_marks(&cold.app), marks);
    assert_eq!(cold.app.session.filter, Filter::default(), "frozen resume need not filter Library");
    review_source_action(&mut cold, "ui.clickWidget", json!({"id":"review:finish"}));
    review_source_action(&mut cold, "ui.clickWidget", json!({"id":"lens:cull"}));
    assert_review_resume_preserved(&mut cold, &original, &partition);
    review_source_action(&mut cold, "ui.clickWidget", json!({"id":"cull:start-new-source"}));
    let fresh = cold.app.run("cull.state", json!({})).unwrap();
    assert_ne!(fresh["run"], original["run"]);
    assert_eq!(fresh["shown"], 12);
    assert_eq!(review_physical_marks(&cold.app), marks);
    cold.app.session.close_library().unwrap();
}

#[test]
fn pending_explicit_stack_choice_blocks_shortcuts_and_revokes_changed_source() {
    let lib = crate::tests::fixtures::SyntheticLibrary::with_dimensions("review-explicit-choice-guards", 8, [640, 480]);
    let app = lib.app();
    let mut h = Headless::new(app, [1280.0, 800.0], 1.0);
    let ids = h.app.session.visible_cloned();
    h.app.run("stack.group", json!({"ids":&ids[..3],"top":ids[0],"collapsed":true})).unwrap();
    review_source_action(&mut h, "engine.execute", json!({"command":"view.photoGrid"}));
    let original = h.app.run("view.cull", json!({"ids":&ids[..3],"name":"Stack"})).unwrap();
    let partition = review_partition(&h.app);
    let marks = review_physical_marks(&h.app);
    assert!(h.settle(std::time::Duration::from_secs(20)));
    review_source_action(&mut h, "ui.clickWidget", json!({"id":"lens:grid"}));
    review_source_action(&mut h, "ui.clickWidget", json!({"id":"lens:cull"}));
    assert_review_resume_preserved(&mut h, &original, &partition);
    assert!(crate::control::widget_hit(&h.app, "cull:resume-saved").is_some());
    for key in ["cullView.start", "cullView.pick", "cullView.reject", "cullView.undo", "cullView.scope", "cullView.auto", "cullView.board"] {
        h.app.run(key, json!({})).unwrap();
        assert_review_resume_preserved(&mut h, &original, &partition);
        assert_eq!(review_physical_marks(&h.app), marks);
    }
    review_source_action(&mut h, "engine.execute", json!({"command":"library.source","params":{"kind":"picks"}}));
    review_source_action(&mut h, "engine.execute", json!({"command":"library.source","params":{"kind":"all"}}));
    assert_review_resume_preserved(&mut h, &original, &partition);
    assert!(crate::control::widget_hit(&h.app, "cull:resume-saved").is_none(), "away-and-back source must revoke the pending choice");
    assert!(crate::control::widget_hit(&h.app, "cull:start-new-source").is_none());
    review_source_action(&mut h, "ui.clickWidget", json!({"id":"cull:cancel-saved-choice"}));
    assert_eq!(h.app.ui.workstation(), crate::state::Workstation::Library);
    review_source_action(&mut h, "ui.clickWidget", json!({"id":"lens:cull"}));
    assert_review_resume_preserved(&mut h, &original, &partition);
    assert!(crate::control::widget_hit(&h.app, "cull:resume-saved").is_some());
    review_source_action(&mut h, "ui.clickWidget", json!({"id":"cull:cancel-saved-choice"}));
    assert_eq!(review_physical_marks(&h.app), marks);
}

#[test]
fn generic_review_retains_unfinished_selection_with_an_empty_display_scope() {
    let lib = crate::tests::fixtures::SyntheticLibrary::with_dimensions("review-empty-selection-choice", 8, [640, 480]);
    let mut h = Headless::new(lib.app(), [1280.0, 800.0], 1.0);
    let ids = h.app.session.visible_cloned();
    h.app.run("view.cull", json!({"ids":&ids[..3],"name":"Stack"})).unwrap();
    let original = h.app.run("cull.scope", json!({"scope":"picks"})).unwrap();
    assert!(original["photo"].is_null());
    assert_eq!(original["shown"], 0);
    assert!(h.app.session.cull_run.as_ref().unwrap().run().counts().to_go() > 0);
    let partition = review_partition(&h.app);
    let marks = review_physical_marks(&h.app);
    assert!(h.settle(std::time::Duration::from_secs(20)));
    review_source_action(&mut h, "ui.clickWidget", json!({"id":"lens:grid"}));
    review_source_action(&mut h, "ui.clickWidget", json!({"id":"lens:cull"}));
    assert_review_resume_preserved(&mut h, &original, &partition);
    assert!(crate::control::widget_hit(&h.app, "cull:resume-saved").is_none());
    assert!(crate::control::widget_hit(&h.app, "cull:start-new-source").is_some());
    assert!(crate::control::widget_hit(&h.app, "cull:cancel-saved-choice").is_some());
    h.app.run("cullView.start", json!({})).unwrap();
    assert_review_resume_preserved(&mut h, &original, &partition);
    review_source_action(&mut h, "ui.clickWidget", json!({"id":"cull:cancel-saved-choice"}));
    assert_eq!(review_physical_marks(&h.app), marks);
}

#[test]
fn explicit_selection_choice_revokes_when_named_album_membership_changes_and_returns() {
    let lib = crate::tests::fixtures::SyntheticLibrary::with_dimensions("review-album-membership-aba", 8, [640, 480]);
    let mut h = Headless::new(lib.app(), [1280.0, 800.0], 1.0);
    let ids = h.app.session.visible_cloned();
    let album = h.app.run("album.create", json!({"name":"Authored source","ids":&ids[..4]})).unwrap()["id"].as_u64().unwrap();
    review_source_action(&mut h, "engine.execute", json!({"command":"library.source","params":{"kind":"album","id":album}}));
    review_source_action(&mut h, "engine.execute", json!({"command":"view.photoGrid"}));
    let original = h.app.run("view.cull", json!({"ids":&ids[..3],"name":"Stack"})).unwrap();
    let partition = review_partition(&h.app);
    let marks = review_physical_marks(&h.app);
    assert!(h.settle(std::time::Duration::from_secs(20)));
    review_source_action(&mut h, "ui.clickWidget", json!({"id":"lens:grid"}));
    review_source_action(&mut h, "ui.clickWidget", json!({"id":"lens:cull"}));
    assert!(crate::control::widget_hit(&h.app, "cull:start-new-source").is_some());
    // Both mutations before another paint; the final source identity is
    // unchanged, but the old replacement gesture is no longer authorized.
    h.app.run("album.addPhotos", json!({"id":album,"ids":[ids[5]]})).unwrap();
    h.app.run("edit.undo", json!({})).unwrap();
    assert!(h.settle(std::time::Duration::from_secs(20)));
    assert_review_resume_preserved(&mut h, &original, &partition);
    assert_eq!(review_physical_marks(&h.app), marks);
    assert!(crate::control::widget_hit(&h.app, "cull:resume-saved").is_none());
    assert!(crate::control::widget_hit(&h.app, "cull:start-new-source").is_none());
    assert!(crate::control::widget_hit(&h.app, "cull:cancel-saved-choice").is_some());
}

mod saved_new_native_choice {
    use super::*;

    const NEW: &str = "cull:start-new-source";
    const WAIT: std::time::Duration = std::time::Duration::from_secs(20);

    fn open(tag: &str) -> (crate::tests::fixtures::SyntheticLibrary, Headless, serde_json::Value) {
        let lib = crate::tests::fixtures::SyntheticLibrary::with_dimensions(tag, 8, [640, 480]);
        let mut h = Headless::new(lib.app(), [1280.0, 800.0], 1.0);
        h.view.ctx.enable_accesskit();
        let ids = h.app.session.visible_cloned();
        let original = h.app.run("view.cull", json!({"ids":&ids[..3],"name":"Stack"})).unwrap();
        assert!(h.settle(WAIT));
        review_source_action(&mut h, "ui.clickWidget", json!({"id":"lens:grid"}));
        review_source_action(&mut h, "ui.clickWidget", json!({"id":"lens:cull"}));
        assert!(h.step_until(WAIT, |h| crate::control::widget_hit(&h.app, NEW).is_some()));
        h.step();
        (lib, h, original)
    }

    fn pointer(h: &mut Headless, at: egui::Pos2, pressed: bool) {
        h.events.push(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.step();
    }

    fn press(h: &mut Headless) -> egui::Pos2 {
        let at = crate::control::widget_rect(&h.app, NEW).unwrap().center();
        h.events.push(egui::Event::PointerMoved(at));
        h.step();
        pointer(h, at, true);
        assert!(h.view.ctx.input(|i| i.pointer.primary_down()));
        at
    }

    fn logic(h: &mut Headless, size: egui::Vec2, focused: bool) {
        let mut raw = crate::headless::HeadlessView::raw_input(size, h.pixels_per_point, h.time, vec![]);
        raw.focused = focused;
        raw.viewports.entry(egui::ViewportId::ROOT).or_default().focused = Some(focused);
        let ctx = h.view.ctx.clone();
        let _ = ctx.run_logic(&raw, |ctx| h.app.logic(ctx));
    }

    fn ax_click(h: &mut Headless, node: egui::accesskit::NodeId) {
        h.events.push(egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
            action: egui::accesskit::Action::Click,
            target_tree: egui::accesskit::TreeId::ROOT,
            target_node: node,
            data: None,
        }));
        h.step();
    }

    fn ax_node(h: &Headless) -> egui::accesskit::NodeId {
        let node = crate::control::widget_hit(&h.app, NEW).unwrap().id.accesskit_id();
        let tree = craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).unwrap();
        let button = &tree.update().nodes.iter().find(|(id, _)| *id == node).unwrap().1;
        assert_eq!(button.role(), egui::accesskit::Role::Button);
        assert!(button.supports_action(egui::accesskit::Action::Click));
        node
    }

    #[test]
    fn accepted_new_pointer_replaces_only_on_release() {
        let (_lib, mut h, original) = open("saved-new-live-pointer");
        let partition = review_partition(&h.app);
        let marks = review_physical_marks(&h.app);
        let at = press(&mut h);
        assert_review_resume_preserved(&mut h, &original, &partition);
        pointer(&mut h, at, false);
        let state = h.app.run("cull.state", json!({})).unwrap();
        assert_ne!(state["run"], original["run"]);
        assert_eq!(state["shown"], 8);
        assert_eq!(review_physical_marks(&h.app), marks);
    }

    #[test]
    fn resize_and_focus_aba_between_native_press_and_release_cannot_replace_saved_run() {
        for (tag, resize) in [("saved-new-resize-aba", true), ("saved-new-focus-aba", false)] {
            let (_lib, mut h, original) = open(tag);
            let partition = review_partition(&h.app);
            let marks = review_physical_marks(&h.app);
            let old = ax_node(&h);
            let at = press(&mut h);
            let size = h.size;
            logic(&mut h, if resize { size + egui::vec2(80.0, 40.0) } else { size }, resize);
            logic(&mut h, size, true);
            pointer(&mut h, at, false);
            assert_review_resume_preserved(&mut h, &original, &partition);
            ax_click(&mut h, old);
            assert_review_resume_preserved(&mut h, &original, &partition);
            assert_eq!(review_physical_marks(&h.app), marks);
            assert!(crate::control::widget_hit(&h.app, NEW).is_none());
            // Back remains actionable. A fresh choice has a fresh native ID.
            review_source_action(&mut h, "ui.clickWidget", json!({"id":"cull:cancel-saved-choice"}));
            review_source_action(&mut h, "ui.clickWidget", json!({"id":"lens:cull"}));
            h.step();
            let fresh = ax_node(&h);
            assert_ne!(old, fresh);
            ax_click(&mut h, old);
            assert_review_resume_preserved(&mut h, &original, &partition);
            ax_click(&mut h, fresh);
            assert_ne!(h.app.run("cull.state", json!({})).unwrap()["run"], original["run"]);
            assert_eq!(review_physical_marks(&h.app), marks);
        }
    }
}

/// The editorial title must offer the same direct sidebar control as the
/// compact shell. The photographer chooses the larger contact sheet; the
/// exact source, filter, selection, flags and saved sidebar width don't move.
#[test]
fn library_sidebar_toggle_is_accessible_and_preserves_contact_sheet_at_wide_and_compact_sizes() {
    use crate::state::{RightPanel, ViewMode, Workstation};
    use egui::accesskit::Role;
    let sizes = [[1280.0, 800.0], [1600.0, 1000.0], [1025.0, 700.0]];
    for (i, size) in sizes.into_iter().enumerate() {
        let tag = format!("library-sidebar-toggle-{i}");
        let fixture = crate::tests::fixtures::SyntheticLibrary::with_dimensions(&tag, 26, [640, 480]);
        let mut app = fixture.app();
        app.ui.view = ViewMode::PhotoGrid;
        app.ui.left_panel = true;
        app.ui.right = RightPanel::None;
        app.ui.language = crate::i18n::Locale::En;
        app.ui.follow_system_language = false;
        let mut h = Headless::new(app, size, 1.0);
        h.view.ctx.enable_accesskit();
        h.app.run("view.theme", json!({"theme":"paper"})).unwrap();
        let mut ids = h.app.session.visible_cloned();
        ids.sort_unstable();
        let album = h.app.run("album.create", json!({"name":"Contact sheet","ids":ids})).unwrap()["id"].as_u64().unwrap();
        h.app.run("library.source", json!({"kind":"album","id":album})).unwrap();
        h.app.run("library.sort", json!({"key":"fileName","ascending":true,"group":"none"})).unwrap();
        h.app.run("photo.rate", json!({"ids":&ids[..25],"rating":3})).unwrap();
        h.app.run("photo.flag", json!({"id":ids[1],"flag":"pick"})).unwrap();
        h.app.run("library.filter", json!({"rating":1,"ratingOp":"atLeast","wait":true})).unwrap();
        h.app.run("library.select", json!({"ids":[ids[0]],"active":ids[0]})).unwrap();
        assert!(h.settle(std::time::Duration::from_secs(20)));
        let context = (h.app.session.source, h.app.session.filter.clone(), h.app.session.sort, h.app.session.selection.clone());
        let marks = review_physical_marks(&h.app);
        let saved_width = h.app.ui.left_width;
        let grid = |h: &Headless| crate::control::widget_rect(&h.app, "grid:scroll").unwrap();
        let assert_toggle = |h: &Headless| {
            let hit = crate::control::widget_hit(&h.app, "icon:sidebar").expect("direct Library sidebar control");
            let r = hit.interact_rect;
            assert!(hit.enabled && r.width() >= 32.0 && r.height() >= 32.0 && r.is_positive());
            assert!(crate::control::widget_target_visible(&h.view.ctx, Some(hit), r.center()));
            assert_eq!(h.app.widgets.iter().filter(|(id, _)| id == "icon:sidebar").count(), 1);
            let tree = craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).unwrap();
            let tree = tree.update();
            let node = &tree.nodes.iter().find(|(id, _)| *id == hit.id.accesskit_id()).unwrap().1;
            assert_eq!(node.role(), Role::Button);
            assert_eq!(node.label(), Some("Show/hide My Photos panel"));
            if size[0] >= 1280.0 {
                let library = crate::control::widget_hit(&h.app, "lens:grid").unwrap();
                assert!((library.interact_rect.left() - 245.0).abs() <= 2.0, "the existing editorial task anchor must not move");
            }
            for id in ["lens:grid", "lens:cull", "workspace:develop", "archive:open", "field:search", "menu:all", "icon:import"] {
                if let Some(other) = crate::control::widget_hit(&h.app, id) {
                    assert!(!r.intersect(other.interact_rect).is_positive(), "{size:?}: sidebar overlaps {id}");
                }
            }
        };
        assert_toggle(&h); // RED at 1280/1600 on original wide shell.
        let open = grid(&h);
        let context_unchanged = |h: &Headless| {
            assert_eq!(h.app.ui.workstation(), Workstation::Library);
            assert_eq!((h.app.session.source, h.app.session.filter.clone(), h.app.session.sort, h.app.session.selection.clone()), context);
            assert_eq!(review_physical_marks(&h.app), marks);
            assert_eq!(h.app.ui.left_width, saved_width);
        };
        review_source_action(&mut h, "ui.clickWidget", json!({"id":"icon:sidebar"}));
        assert!(!h.app.ui.left_panel);
        let closed = grid(&h);
        assert!(closed.width() >= open.width() + 180.0, "toggle must release the real source dock");
        assert_toggle(&h);
        context_unchanged(&h);
        review_source_action(&mut h, "ui.key", json!({"key":"L","cmd":true,"shift":true}));
        assert!(h.app.ui.left_panel);
        assert_eq!(grid(&h), open);
        assert_toggle(&h);
        context_unchanged(&h);
        review_source_action(&mut h, "ui.key", json!({"key":"L","cmd":true,"shift":true}));
        assert_eq!(grid(&h), closed);
        review_source_action(&mut h, "ui.clickWidget", json!({"id":"icon:sidebar"}));
        assert!(h.app.ui.left_panel);
        assert_eq!(grid(&h), open);
        assert_toggle(&h);
        context_unchanged(&h);
    }
}

#[test]
fn compact_cold_generic_review_choice_survives_two_completed_bodies() {
    let lib = crate::tests::fixtures::SyntheticLibrary::with_dimensions("compact-cold-choice-live", 12, [640, 480]);
    let mut warm = Headless::new(lib.on_disk_app(), [1025.0, 700.0], 1.0);
    let ids = warm.app.session.visible_cloned();
    let dir = std::path::PathBuf::from(warm.app.run("library.info", json!({})).unwrap()["path"].as_str().unwrap());
    warm.app.run("stack.group", json!({"ids":&ids[7..12],"top":ids[7],"collapsed":true})).unwrap();
    let original = warm.app.run("view.cull", json!({"ids":&ids[7..12],"name":"Stack"})).unwrap();
    let original = warm.app.run("cull.go", json!({"photo":ids[8],"run":original["run"],"libraryGeneration":original["libraryGeneration"]})).unwrap();
    assert!(warm.settle(std::time::Duration::from_secs(20)));
    let partition = review_partition(&warm.app);
    let marks = review_physical_marks(&warm.app);
    warm.app.session.close_library().unwrap();
    drop(warm);
    let mut s = lightcraft_engine::Session::new().with_fs();
    s.open_library(dir, false).unwrap();
    let mut app = LightcraftApp::new(s, Services::default());
    crate::panels::empty_library::open_fresh_library_workspace(&mut app);
    let mut cold = Headless::new(app, [1025.0, 700.0], 1.0);
    assert!(cold.settle(std::time::Duration::from_secs(20)));
    review_source_action(&mut cold, "ui.clickWidget", json!({"id":"lens:cull"}));
    for _ in 0..4 {
        cold.step();
        assert_review_resume_preserved(&mut cold, &original, &partition);
        assert_eq!(review_physical_marks(&cold.app), marks);
        for id in ["cull:resume-saved", "cull:start-new-source", "cull:cancel-saved-choice"] {
            assert!(crate::control::widget_hit(&cold.app, id).is_some(), "compact cold choice lost {id} after a completed body");
        }
    }
    review_source_action(&mut cold, "ui.clickWidget", json!({"id":"cull:resume-saved"}));
    assert_review_resume_preserved(&mut cold, &original, &partition);
}

fn assert_develop_sidebar_toggle(h: &Headless, visible: bool) {
    use egui::accesskit::{Role, Toggled};
    let hit = crate::control::widget_hit(&h.app, "icon:sidebar").expect("actual sidebar toggle");
    assert!(hit.enabled && crate::control::widget_target_visible(&h.view.ctx, Some(hit), hit.interact_rect.center()));
    let access = craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).unwrap();
    let tree = access.update();
    let node = &tree.nodes.iter().find(|(id, _)| *id == hit.id.accesskit_id()).expect("native sidebar toggle").1;
    assert_eq!(node.role(), Role::Button);
    assert_eq!(node.label(), Some("Show/hide My Photos panel"));
    assert_eq!(node.toggled(), Some(if visible { Toggled::True } else { Toggled::False }));
    assert_eq!(crate::menubar::checked(&h.app, "view.leftPanel"), Some(visible));
}

/// The first-run Library intentionally opens its default source sidebar,
/// but the compact Develop projection must leave the photograph room
/// without changing the saved canonical arrangement. Explicit source
/// panel commands and wider windows still restore the real sidebar.
#[test]
fn fresh_compact_develop_projects_default_sidebar_without_overwriting_library() {
    use crate::state::{RightPanel, Workstation};
    let fixture = crate::tests::fixtures::SyntheticLibrary::with_dimensions("fresh-compact-develop-fit", 6, [800, 600]);
    let mut app = fixture.on_disk_app();
    app.ui.settings.gpu = false;
    app.ui.right = RightPanel::Edit;
    crate::panels::empty_library::open_fresh_library_workspace(&mut app);
    let mut h = Headless::new(app, [1025.0, 700.0], 1.0);
    h.view.ctx.enable_accesskit();
    let mut ids = h.app.session.visible_cloned();
    ids.sort_unstable();
    h.app.run("library.select", json!({"ids":[ids[0]],"active":ids[0]})).unwrap();
    let wait = std::time::Duration::from_secs(20);
    assert!(h.settle(wait));
    let widget = |h: &Headless, id: &str| crate::control::widget_rect(&h.app, id);
    let canonical = h.app.ui.docking.clone();
    let context = (h.app.session.source, h.app.session.filter.clone(), h.app.session.sort, h.app.session.selection.clone());
    let marks = review_physical_marks(&h.app);
    assert!(widget(&h, "panel:left_panel").is_some() && h.app.ui.left_panel);
    review_source_action(&mut h, "ui.clickWidget", json!({"id":"workspace:develop"}));
    assert_eq!(h.app.ui.workstation(), Workstation::Develop);
    assert!(h.step_until(wait, |h| h.app.loupe_shown.is_some_and(|(id, _)| id == ids[0])));
    assert!(widget(&h, "panel:left_panel").is_none(), "fresh compact Develop should park the default source sidebar, not the editing tools");
    assert!(widget(&h, "panel:right_panel").is_some());
    let photo = h.app.image_rect.expect("actual fitted 4:3 photo");
    assert!((photo.width() / photo.height() - 4.0 / 3.0).abs() < 0.02);
    assert!(photo.area() >= 0.23 * h.size.x * h.size.y, "compact Develop fitted photograph below the 23% visual contract: {photo:?}");
    assert!(h.app.ui.left_panel, "projection cannot overwrite the canonical Library preference");
    assert_eq!(h.app.ui.docking, canonical, "projection cannot rewrite saved docking");
    assert_develop_sidebar_toggle(&h, false);
    // Wider effective room restores the same canonical dock; narrowing
    // again parks only the fresh default, without changing the target.
    h.size = egui::vec2(1440.0, 900.0);
    assert!(h.settle(wait));
    assert!(widget(&h, "panel:left_panel").is_some());
    assert_eq!(h.app.ui.docking, canonical);
    // The breakpoint must be the actual viewport, not the narrower dock
    // room after the editing tool rail. Both menu and drawn pane agree.
    for (width, collapsed) in [(1101.0, false), (1100.0, true), (900.0, true), (1025.0, true)] {
        h.size = egui::vec2(width, 700.0);
        assert!(h.settle(wait));
        assert_eq!(widget(&h, "panel:left_panel").is_none(), collapsed, "viewport {width}");
        assert_develop_sidebar_toggle(&h, !collapsed);
        assert_eq!(h.app.ui.docking, canonical);
    }
    let toggle = crate::control::widget_hit(&h.app, "icon:sidebar").expect("real source sidebar control");
    assert!(toggle.enabled && crate::control::widget_target_visible(&h.view.ctx, Some(toggle), toggle.interact_rect.center()));
    review_source_action(&mut h, "ui.clickWidget", json!({"id":"icon:sidebar"}));
    assert!(widget(&h, "panel:left_panel").is_some(), "an explicit compact Develop sidebar request overrides the transient projection");
    assert_develop_sidebar_toggle(&h, true);
    review_source_action(&mut h, "ui.clickWidget", json!({"id":"lens:grid"}));
    assert_eq!(h.app.ui.workstation(), Workstation::Library);
    assert!(widget(&h, "panel:left_panel").is_some());
    assert_eq!(h.app.ui.docking, canonical);
    review_source_action(&mut h, "ui.clickWidget", json!({"id":"workspace:develop"}));
    assert!(widget(&h, "panel:left_panel").is_some(), "an explicit sidebar choice survives task reentry");
    assert_eq!(h.app.ui.docking, canonical);
    review_source_action(&mut h, "ui.clickWidget", json!({"id":"lens:grid"}));
    assert_eq!((h.app.session.source, h.app.session.filter.clone(), h.app.session.sort, h.app.session.selection.clone()), context);
    assert_eq!(review_physical_marks(&h.app), marks);
}

/// A saved visible/canonical sidebar is not proof of first launch. Even
/// the exact default width in a restored profile is an explicit choice.
#[test]
fn restored_compact_develop_never_projects_a_saved_sidebar() {
    use crate::state::RightPanel;
    let fixture = crate::tests::fixtures::SyntheticLibrary::with_dimensions("saved-compact-develop-fit", 3, [800, 600]);
    let mut app = fixture.on_disk_app();
    app.ui.settings.gpu = false;
    app.ui.left_panel = true;
    app.ui.right = RightPanel::Edit;
    app.run("lens.grid", json!({})).unwrap();
    let mut h = Headless::new(app, [1025.0, 700.0], 1.0);
    let wait = std::time::Duration::from_secs(20);
    assert!(h.settle(wait));
    let canonical = h.app.ui.docking.clone();
    review_source_action(&mut h, "ui.clickWidget", json!({"id":"workspace:develop"}));
    assert!(crate::control::widget_rect(&h.app, "panel:left_panel").is_some());
    assert_eq!(crate::menubar::checked(&h.app, "view.leftPanel"), Some(true));
    assert_eq!(h.app.ui.docking, canonical);
}

#[test]
fn explicit_fresh_library_sidebar_choice_survives_compact_develop() {
    let fixture = crate::tests::fixtures::SyntheticLibrary::with_dimensions("chosen-compact-develop-sidebar", 3, [800, 600]);
    let mut app = fixture.on_disk_app();
    app.ui.settings.gpu = false;
    crate::panels::empty_library::open_fresh_library_workspace(&mut app);
    let mut h = Headless::new(app, [1025.0, 700.0], 1.0);
    assert!(h.settle(std::time::Duration::from_secs(20)));
    review_source_action(&mut h, "ui.clickWidget", json!({"id":"icon:sidebar"}));
    assert!(!h.app.ui.left_panel);
    review_source_action(&mut h, "ui.clickWidget", json!({"id":"icon:sidebar"}));
    assert!(h.app.ui.left_panel);
    let canonical = h.app.ui.docking.clone();
    review_source_action(&mut h, "ui.clickWidget", json!({"id":"workspace:develop"}));
    assert!(crate::control::widget_rect(&h.app, "panel:left_panel").is_some());
    assert_eq!(h.app.ui.docking, canonical);
}
