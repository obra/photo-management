//! The integrated title bar behaves like a native one: drag the empty space to move the window,
//! double-click it to zoom and again to restore. Buttons and the search field keep their clicks.

use std::time::Duration;

use egui::ViewportCommand;
use serde_json::json;

use crate::headless::Headless;
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(20);

/// Given LightCraft with the integrated title bar (macOS) in a 1200×800 window.
fn integrated() -> Headless {
    let services = Services { png: None, ..Default::default() };
    let mut app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), services);
    app.integrated_titlebar = true;
    let mut h = Headless::new(app, [1200.0, 800.0], 1.0);
    h.settle(Duration::from_secs(120));
    h
}

fn widget(h: &Headless, id: &str) -> egui::Rect {
    h.app.widgets.iter().find(|(w, _)| w == id).map(|(_, r)| *r).unwrap_or_else(|| panic!("no widget {id}"))
}

/// Empty top-bar space: where the traffic lights sit, left of the sidebar button.
fn empty_spot(h: &Headless) -> egui::Pos2 {
    let bar = widget(h, crate::panels::topbar::TITLEBAR_REGION);
    egui::pos2(bar.left() + 20.0, bar.center().y)
}

fn play(h: &mut Headless) {
    for _ in 0..6 {
        h.step();
    }
}

// Scenario: double-clicking the empty top bar zooms the window, and again restores it
#[test]
fn double_click_on_the_empty_bar_zooms_then_restores() {
    let mut h = integrated();
    let p = empty_spot(&h);
    h.request("ui.click", json!({"x": p.x, "y": p.y, "count": 2}), T);
    play(&mut h);
    assert_eq!(h.window_commands, vec![ViewportCommand::Maximized(true)]);
    // a pause longer than egui's multi-click window, or the second pair would count as a triple click
    for _ in 0..30 {
        h.step();
    }
    h.request("ui.click", json!({"x": p.x, "y": p.y, "count": 2}), T);
    play(&mut h);
    assert_eq!(h.window_commands, vec![ViewportCommand::Maximized(true), ViewportCommand::Maximized(false)]);
}

// Scenario: dragging the empty top bar starts a window move
#[test]
fn dragging_the_empty_bar_moves_the_window() {
    let mut h = integrated();
    let p = empty_spot(&h);
    h.request("ui.drag", json!({"x": p.x, "y": p.y, "toX": p.x + 120.0, "toY": p.y + 40.0}), T);
    play(&mut h);
    assert_eq!(h.window_commands, vec![ViewportCommand::StartDrag]);
}

// Scenario: a single click on the empty bar does nothing
#[test]
fn single_click_on_the_empty_bar_does_nothing() {
    let mut h = integrated();
    let p = empty_spot(&h);
    h.request("ui.click", json!({"x": p.x, "y": p.y}), T);
    play(&mut h);
    assert!(h.window_commands.is_empty(), "{:?}", h.window_commands);
}

// Scenario: double-clicking a button does not zoom the window
#[test]
fn double_click_on_a_button_does_not_zoom() {
    let mut h = integrated();
    let r = widget(&h, "workspace:actions");
    h.request("ui.click", json!({"x": r.center().x, "y": r.center().y, "count": 2}), T);
    play(&mut h);
    assert!(h.window_commands.is_empty(), "{:?}", h.window_commands);
}

// Scenario: pressing a button and dragging off it does not move the window (as in a native title bar)
#[test]
fn dragging_from_a_button_does_not_move_the_window() {
    let mut h = integrated();
    let r = widget(&h, "workspace:actions");
    h.request("ui.drag", json!({"x": r.center().x, "y": r.center().y, "toX": r.center().x - 150.0, "toY": r.center().y + 30.0}), T);
    play(&mut h);
    assert!(h.window_commands.is_empty(), "{:?}", h.window_commands);
}

// Scenario: double-clicking the search field selects a word, it does not zoom the window
#[test]
fn double_click_in_the_search_field_does_not_zoom() {
    let mut h = integrated();
    let r = widget(&h, "field:search");
    h.request("ui.click", json!({"x": r.center().x, "y": r.center().y, "count": 2}), T);
    play(&mut h);
    assert!(h.window_commands.is_empty(), "{:?}", h.window_commands);
}

// Scenario: dragging within the search field selects text rather than moving the window (#1646)
#[test]
fn dragging_within_search_does_not_move_the_window() {
    let mut h = integrated();
    let r = widget(&h, "field:search");
    let x = r.left() + r.width() * 0.35;
    h.request("ui.click", json!({"x": x, "y": r.center().y}), T);
    h.request("ui.text", json!({"text": "landscape"}), T);
    play(&mut h);
    h.request("ui.drag", json!({"x": x, "y": r.center().y, "toX": x + 60.0, "toY": r.center().y}), T);
    play(&mut h);
    assert!(h.window_commands.is_empty(), "{:?}", h.window_commands);
}

// Scenario: a window with its native title bar (Windows, Linux) leaves the bar alone
#[test]
fn without_the_integrated_title_bar_the_bar_is_not_a_window_handle() {
    let services = Services { png: None, ..Default::default() };
    let app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), services);
    let mut h = Headless::new(app, [1200.0, 800.0], 1.0);
    h.settle(Duration::from_secs(120));
    assert!(!h.app.integrated_titlebar);
    let bar = h.app.widgets.iter().find(|(w, _)| w == crate::panels::topbar::TITLEBAR_REGION);
    assert!(bar.is_none());
}

// Search and filter remain independently usable as the titlebar reserve changes.
#[test]
fn search_and_filter_remain_usable_across_fullscreen() {
    // Both Develop and Library are entered through their actual workspace
    // buttons. Width alone does not choose the presentation.
    for (width, library) in [(1200, false), (1440, false), (1200, true), (1440, true)] {
        fullscreen_search_and_filter(width, library);
    }
}

fn direct_fullscreen_filter(h: &Headless, expected: &str) -> egui::Rect {
    let direct: Vec<_> = h.app.widgets.iter().filter(|(id, _)| matches!(id.as_str(), "icon:filter" | "grid:filters")).collect();
    assert_eq!(direct.len(), 1, "one real direct Filter in {:?}, fullscreen={}: {direct:?}", h.app.ui.workstation(), h.app.window_is_fullscreen);
    assert_eq!(direct[0].0, expected, "Filter must belong to the expected presentation");
    direct[0].1
}

fn fullscreen_search_and_filter(width: u32, library: bool) {
    use crate::state::{ViewMode, Workstation};
    let mut h = integrated();
    assert_eq!(h.request("ui.resize", json!({"width":width,"height":900}), T)["ok"], true);
    play(&mut h);
    let active = h.app.session.active().expect("the demo library has an active photo");
    let photo = h.app.session.catalog.photo(active).expect("the active photo is in the library");
    assert!(!photo.deleted && matches!(photo.source, lightcraft_catalog::Source::Demo { .. }));
    let filename = photo.file_name.clone();
    let stem = filename.rsplit_once('.').expect("demo filenames have an extension").0.to_owned();
    let selection = h.app.session.selection.clone();
    let (view, workstation, workspace_id) = if library {
        (ViewMode::PhotoGrid, Workstation::Library, "lens:grid")
    } else {
        (ViewMode::Detail, Workstation::Develop, "workspace:develop")
    };
    // The two explicitly admitted PhotoGrid widths use the same single
    // editorial shell. Develop still uses its actual legacy toolbar.
    let quiet = library && matches!(width, 1200 | 1440);
    let (filter_id, actions_id) = if quiet { ("grid:filters", "menu:all") } else { ("icon:filter", "workspace:actions") };
    for fullscreen in [false, true, false] {
        assert_eq!(h.request("ui.clickWidget", json!({"id":workspace_id}), T)["ok"], true);
        play(&mut h);
        if h.app.window_is_fullscreen != fullscreen {
            assert_eq!(h.request("ui.menu.invoke", json!({"id":"view.enterFullScreen"}), T)["ok"], true);
            play(&mut h);
        }
        assert_eq!(h.app.window_is_fullscreen, fullscreen);
        assert_eq!(h.app.ui.view, view);
        assert_eq!(h.app.ui.workstation(), workstation);
        assert_eq!(h.app.session.active(), Some(active));
        assert_eq!(h.app.session.selection, selection);
        assert_fullscreen_controls(&h, quiet, filter_id, actions_id);
        let moved_to_library = toggle_fullscreen_filter(&mut h, filter_id, &selection, view, library, width);
        // Two different real queries both match the active demo filename, so
        // the same playable photo remains available for returning to Develop.
        let query = if fullscreen { filename.as_str() } else { stem.as_str() };
        search_for_active(&mut h, query, active, &selection);
        if moved_to_library {
            return_to_develop(&mut h, query, active, &selection);
        }
    }
}

fn assert_fullscreen_controls(h: &Headless, quiet: bool, filter_id: &str, actions_id: &str) {
    let search = widget(h, "field:search");
    let filter = direct_fullscreen_filter(h, filter_id);
    if quiet {
        assert!(search.bottom() <= filter.top());
    } else {
        assert!(search.right() <= filter.left());
    }
    for id in ["lens:grid", "lens:cull", "workspace:develop", "archive:open", "icon:import", actions_id] {
        let other = widget(h, id);
        assert!(!search.intersect(other).is_positive(), "{id}");
        assert!(!filter.intersect(other).is_positive(), "{id}");
    }
}

fn toggle_fullscreen_filter(
    h: &mut Headless,
    filter_id: &str,
    selection: &lightcraft_engine::Selection,
    view: crate::state::ViewMode,
    library: bool,
    width: u32,
) -> bool {
    use crate::state::ViewMode;
    let enabled = h.app.ui.filter_bar;
    let before = h.app.session.filter.clone();
    assert_eq!(h.request("ui.clickWidget", json!({"id":filter_id}), T)["ok"], true);
    assert_ne!(h.app.ui.filter_bar, enabled);
    assert_eq!(h.app.session.filter, before);
    assert_eq!(&h.app.session.selection, selection);
    // Opening the filter bar from Develop intentionally presents the grid.
    // Verify that real transition, not a fictitious Detail filter panel.
    let moved_to_library = !library && !enabled;
    assert_eq!(h.app.ui.view, if moved_to_library { ViewMode::PhotoGrid } else { view });
    play(h);
    let after_filter = if (library || moved_to_library) && matches!(width, 1200 | 1440) { "grid:filters" } else { "icon:filter" };
    let _ = direct_fullscreen_filter(h, after_filter);
    moved_to_library
}

fn search_for_active(h: &mut Headless, query: &str, active: lightcraft_catalog::PhotoId, selection: &lightcraft_engine::Selection) {
    assert_eq!(h.request("ui.clickWidget", json!({"id":"field:search"}), T)["ok"], true);
    assert_eq!(h.request("ui.key", json!({"key":"A","cmd":true}), T)["ok"], true);
    assert_eq!(h.request("ui.text", json!({"text":query}), T)["ok"], true);
    assert_eq!(h.app.session.filter.text, query);
    assert!(h.step_until(T, |h| !h.app.session.view_updating()));
    assert!(h.app.session.visible_cloned().contains(&active));
    assert_eq!(&h.app.session.selection, selection);
}

fn return_to_develop(h: &mut Headless, query: &str, active: lightcraft_catalog::PhotoId, selection: &lightcraft_engine::Selection) {
    use crate::state::{ViewMode, Workstation};
    assert_eq!(h.request("ui.clickWidget", json!({"id":"workspace:develop"}), T)["ok"], true);
    play(h);
    assert_eq!(h.app.ui.view, ViewMode::Detail);
    assert_eq!(h.app.ui.workstation(), Workstation::Develop);
    assert!(h.app.ui.filter_bar);
    assert_eq!(h.app.session.filter.text, query);
    assert_eq!(h.app.session.active(), Some(active));
    assert_eq!(&h.app.session.selection, selection);
    let _ = direct_fullscreen_filter(h, "icon:filter");
}

/// A wide native window can still have compact content when a real saved
/// sidebar grows. Never strand Filters between two presentation modes.
#[test]
fn filter_route_follows_actual_room_after_sidebar_resize() {
    let mut h = integrated();
    assert_eq!(h.request("ui.resize", json!({"width":1440,"height":900}), T)["ok"], true);
    assert_eq!(h.request("ui.set", json!({"view":"photoGrid","leftPanel":true,"leftWidth":480.0,"right":"none"}), T)["ok"], true);
    play(&mut h);
    for (width, route, absent) in [(480.0, "icon:filter", "grid:filters"), (224.0, "grid:filters", "icon:filter")] {
        assert_eq!(h.request("ui.set", json!({"leftWidth":width}), T)["ok"], true);
        play(&mut h);
        let _ = widget(&h, route);
        assert!(h.app.widgets.iter().all(|(id, _)| id != absent), "only the real route for this geometry");
        let before = h.app.ui.filter_bar;
        assert_eq!(h.request("ui.clickWidget", json!({"id":route}), T)["ok"], true);
        assert_ne!(h.app.ui.filter_bar, before);
    }
}

/// Local has its own folder path/actions header rather than the collection
/// header. Wide browsing must therefore keep the real toolbar Filter, and
/// toggling it must never add the currently visible Local record to My Photos.
#[test]
fn wide_browsed_local_keeps_the_toolbar_filter_without_adding_photos() {
    use lightcraft_engine::LibrarySource;
    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("lc-titlebar-local-filter-{}-{nonce}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let _scratch = Scratch(dir.clone());
    let image = lightcraft_raster::Rgba8::from_fn(24, 16, |x, y| [(x * 9) as u8, (y * 12) as u8, 80, 255]);
    let png = lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(&image), &lightcraft_codecs::EncodeMeta::default()).unwrap();
    std::fs::write(dir.join("card.png"), png).unwrap();

    let services = Services { png: None, local_places: Some(Vec::new()), ..Default::default() };
    let mut app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), services);
    app.integrated_titlebar = true;
    let mut h = Headless::new(app, [1440.0, 900.0], 1.0);
    h.settle(T);
    assert_eq!(h.request("ui.clickWidget", json!({"id":"lens:grid"}), T)["ok"], true);
    play(&mut h);
    let _ = widget(&h, "grid:filters");
    assert!(h.app.widgets.iter().all(|(id, _)| id != "icon:filter"));
    let nonlocal = |h: &Headless| h.app.session.catalog.photos().filter(|p| !p.local).map(|p| p.id).collect::<std::collections::BTreeSet<_>>();
    let original_library = nonlocal(&h);
    let result = h.request("engine.execute", json!({"command":"library.browse","params":{"path":dir.to_string_lossy(),"subfolders":false}}), T);
    assert_eq!(result["ok"], true, "{result}");
    h.settle(T);
    let browse = h.app.session.browse.clone().expect("actual Local browse");
    assert_eq!(h.app.session.source, LibrarySource::Folder);
    assert!(!browse.subfolders);
    let visible = h.app.session.visible_cloned();
    assert_eq!(visible.len(), 1, "only the authored fixture is visible");
    let id = visible[0];
    assert!(h.app.session.catalog.photo(id).unwrap().local);
    assert_eq!(nonlocal(&h), original_library);
    let selection = h.app.session.selection.clone();
    for _ in 0..2 {
        let _ = widget(&h, "grid:folderHeader");
        let _ = widget(&h, "button:addToLibrary");
        let search = widget(&h, "field:search");
        let filter = widget(&h, "icon:filter");
        assert!(search.right() <= filter.left());
        assert!(h.app.widgets.iter().all(|(id, _)| id != "grid:filters"));
        let before = h.app.ui.filter_bar;
        assert_eq!(h.request("ui.clickWidget", json!({"id":"icon:filter"}), T)["ok"], true);
        assert_ne!(h.app.ui.filter_bar, before);
        play(&mut h);
        assert_eq!(h.app.session.source, LibrarySource::Folder);
        assert_eq!(h.app.session.browse.as_ref(), Some(&browse));
        assert_eq!(h.app.session.visible_cloned(), visible);
        assert_eq!(h.app.session.selection, selection);
        assert!(h.app.session.catalog.photo(id).unwrap().local);
        assert_eq!(nonlocal(&h), original_library);
    }
}

// Scenario: in full screen the traffic lights are gone, so the bar's buttons move into their space
#[test]
fn full_screen_moves_the_left_buttons_into_the_traffic_lights_space() {
    let mut h = integrated();
    let windowed = widget(&h, "icon:sidebar").left();
    assert_eq!(windowed, 78.0, "windowed, the bar leaves room for the traffic lights");
    h.request("ui.menu.invoke", json!({"id": "view.enterFullScreen"}), T);
    play(&mut h);
    assert!(h.app.window_is_fullscreen);
    assert_eq!(widget(&h, "icon:sidebar").left(), 16.0, "full screen reclaims the traffic light reserve");
    h.request("ui.menu.invoke", json!({"id": "view.enterFullScreen"}), T);
    play(&mut h);
    assert!(!h.app.window_is_fullscreen);
    assert_eq!(widget(&h, "icon:sidebar").left(), windowed, "leaving full screen restores the room for the traffic lights");
}

// Scenario: a panel floating over the bar keeps a drag on it from moving the window (macOS's
// title-bar band would otherwise take the drag); a bar control does too
#[test]
fn a_panel_floating_over_the_bar_keeps_the_window_from_moving() {
    let mut h = integrated();
    h.app.ui.view = crate::state::ViewMode::Detail;
    play(&mut h);
    let bar = widget(&h, crate::panels::topbar::TITLEBAR_REGION);
    let empty = empty_spot(&h);
    let hover = |h: &mut Headless, p: egui::Pos2| {
        h.events.push(egui::Event::PointerMoved(p));
        play(h);
        crate::title_bar::window_movable(&h.view.ctx)
    };
    assert!(hover(&mut h, empty), "the empty bar moves the window");
    let actions = widget(&h, "workspace:actions").center();
    assert!(!hover(&mut h, actions), "a bar control");
    let params = json!({"operation": "float", "panel": "tools", "rect": [bar.left(), bar.top() + 4.0, 330.0, 500.0]});
    let r = h.request("engine.execute", json!({"command": "ui.dock", "params": params}), T);
    assert_eq!(r["ok"], true, "{r}");
    play(&mut h);
    assert!(!hover(&mut h, empty), "the floating panel covers the empty bar there");
    let r = h.request("ui.click", json!({"x": empty.x, "y": empty.y, "count": 2}), T);
    assert_eq!(r["ok"], true, "{r}");
    play(&mut h);
    assert!(h.window_commands.is_empty(), "double-clicking the panel must leave the window alone");
}

#[test]
fn shrinking_the_window_moves_the_floating_panel_hit_area_with_it() {
    let mut h = integrated();
    h.app.ui.view = crate::state::ViewMode::Detail;
    play(&mut h);
    let p = empty_spot(&h);
    let params = json!({"operation": "float", "panel": "tools", "rect": [380.0, 4.0, 780.0, 500.0]});
    let r = h.request("engine.execute", json!({"command": "ui.dock", "params": params}), T);
    assert_eq!(r["ok"], true, "{r}");
    play(&mut h);
    assert!(!crate::docking::floating_window_at(&h.view.ctx, p));
    let resize = |h: &mut Headless, width| {
        let r = h.request("ui.resize", json!({"width": width, "height": 800}), T);
        assert_eq!(r["ok"], true, "{r}");
        play(h);
    };
    resize(&mut h, 780);
    let tools = widget(&h, "panel:right_panel");
    let covered = egui::pos2(tools.left() + 12.0, p.y);
    assert!(tools.left() > p.x && covered.x < 380.0, "Tools should have moved left after resizing: {tools:?}");
    for x in [p.x, tools.left() - 12.0, covered.x, tools.center().x] {
        let point = egui::pos2(x, p.y);
        assert_eq!(crate::docking::floating_window_at(&h.view.ctx, point), tools.x_range().contains(x), "{point:?} vs {tools:?}");
    }
    let before = (h.app.ui.view, h.app.ui.workstation(), h.app.ui.workstation_revision, h.app.session.selection.clone());
    let r = h.request("ui.click", json!({"x": covered.x, "y": covered.y, "count": 2}), T);
    assert_eq!(r["ok"], true, "{r}");
    play(&mut h);
    assert_eq!((h.app.ui.view, h.app.ui.workstation(), h.app.ui.workstation_revision, h.app.session.selection.clone()), before);
    let r = h.request("ui.drag", json!({"x": covered.x, "y": covered.y, "toX": covered.x + 120.0, "toY": covered.y + 40.0}), T);
    assert_eq!(r["ok"], true, "{r}");
    play(&mut h);
    assert_eq!((h.app.ui.view, h.app.ui.workstation(), h.app.ui.workstation_revision, h.app.session.selection.clone()), before);
    assert!(h.window_commands.is_empty(), "{:?}", h.window_commands);
    let r = h.request("ui.drag", json!({"x": p.x, "y": p.y, "toX": p.x + 120.0, "toY": p.y + 40.0}), T);
    assert_eq!(r["ok"], true, "{r}");
    play(&mut h);
    assert_eq!(h.window_commands, vec![ViewportCommand::StartDrag]);
    resize(&mut h, 1200);
    assert!(!crate::docking::floating_window_at(&h.view.ctx, covered));
}

// A dialog on the integrated title bar behaves like a macOS sheet: the backdrop leaves the bar
// undimmed (the window buttons AppKit draws over it stay lit beside a bar that looks live), while
// the bar's own controls stay inactive.

fn pixel(img: &egui::ColorImage, p: egui::Pos2) -> egui::Color32 {
    img.pixels[p.y as usize * img.size[0] + p.x as usize]
}

fn with_export_dialog(mut h: Headless) -> Headless {
    h.app.run("dialog.export", json!({})).unwrap();
    h.step();
    h.step();
    h.settle(T);
    h
}

// Scenario: the dialog's backdrop does not dim the integrated title bar
#[test]
fn a_dialog_leaves_the_integrated_title_bar_undimmed() {
    let mut h = integrated();
    let spot = empty_spot(&h);
    let below = egui::pos2(spot.x, widget(&h, "region:titlebar").bottom() + 60.0);
    let closed = h.snapshot(T);
    let mut h = with_export_dialog(h);
    let open = h.snapshot(T);
    assert_eq!(pixel(&open, spot), pixel(&closed, spot), "the bar keeps its color under a dialog");
    assert_ne!(pixel(&open, below), pixel(&closed, below), "the window below the bar is dimmed");
}

// Scenario: a window with its native title bar dims everything, the top bar included
#[test]
fn a_dialog_dims_the_top_bar_without_the_integrated_title_bar() {
    let services = Services { png: None, ..Default::default() };
    let app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), services);
    let mut h = Headless::new(app, [1200.0, 800.0], 1.0);
    h.settle(Duration::from_secs(120));
    let spot = egui::pos2(20.0, 20.0);
    let closed = h.snapshot(T);
    let mut h = with_export_dialog(h);
    let open = h.snapshot(T);
    assert_ne!(pixel(&open, spot), pixel(&closed, spot), "the top bar is dimmed");
}

// Scenario: the full-screen photo view draws no top bar, so a dialog opened there has no title bar band to spare: the
// frame the view is entered on still holds the bar's region from the frame before, and must not lay a window handle
// over the backdrop (the band that handle covers is the strip the backdrop would leave undimmed)
#[test]
fn a_dialog_in_the_full_screen_photo_view_has_no_title_bar_handle() {
    let mut h = integrated();
    assert!(h.app.widgets.iter().any(|(w, _)| w == "region:titlebar"), "the bar was drawn the frame before");
    h.app.run("view.fullScreenPreview", json!({})).unwrap();
    h.app.run("dialog.export", json!({})).unwrap();
    h.step();
    assert!(h.app.ui.fullscreen && h.app.ui.dialog.is_some());
    let handles = [0usize, 1].map(|i| egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("dialog-title-bar").with(i)));
    let handle = h.view.ctx.memory(|m| handles.iter().any(|layer| m.areas().visible_last_frame(layer)));
    assert!(!handle, "no title bar handle over the photo");
}

// Scenario: a press on the backdrop just below the bar, released on the bar, is not a click outside the dialog
#[test]
fn a_press_below_the_title_bar_released_on_it_keeps_the_dialog_open() {
    let mut h = integrated();
    h.app.ui.settings.close_dialogs_outside = true;
    let mut h = with_export_dialog(h);
    let spot = empty_spot(&h);
    let bar = widget(&h, "region:titlebar");
    let below = egui::pos2(spot.x, bar.bottom() + 1.0);
    let on_bar = egui::pos2(spot.x, bar.bottom() - 1.0);
    h.request("ui.drag", json!({"x": below.x, "y": below.y, "toX": on_bar.x, "toY": on_bar.y}), T);
    play(&mut h);
    assert!(h.app.ui.dialog.is_some(), "the release on the bar is not a click on the backdrop");
}

// Scenario: a click on the undimmed bar is not a click outside the dialog
#[test]
fn a_click_on_the_title_bar_keeps_the_dialog_open() {
    let mut h = integrated();
    h.app.ui.settings.close_dialogs_outside = true;
    let mut h = with_export_dialog(h);
    let at = empty_spot(&h);
    h.request("ui.click", json!({"x": at.x, "y": at.y}), T);
    play(&mut h);
    assert!(h.app.ui.dialog.is_some(), "the bar is not the backdrop");
    let below = egui::pos2(at.x, widget(&h, "region:titlebar").bottom() + 60.0);
    h.request("ui.click", json!({"x": below.x, "y": below.y}), T);
    play(&mut h);
    assert!(h.app.ui.dialog.is_none(), "the backdrop below it still closes the dialog");
}

// Scenario: the bar's controls take no clicks under a dialog
#[test]
fn the_title_bar_buttons_are_inactive_under_a_dialog() {
    let mut h = with_export_dialog(integrated());
    let left = h.app.ui.left_panel;
    let at = widget(&h, "icon:sidebar").center();
    h.request("ui.click", json!({"x": at.x, "y": at.y}), T);
    play(&mut h);
    assert_eq!(h.app.ui.left_panel, left, "the sidebar button does nothing");
    assert!(h.app.ui.dialog.is_some());
}

// Scenario: dragging the empty bar still moves the window under a dialog, whether the dialog is
// tall enough to reach into the bar (Export) or not (Copy Settings)
#[test]
fn dragging_the_empty_bar_moves_the_window_under_a_dialog() {
    for command in ["dialog.export", "dialog.copySettings"] {
        let mut h = integrated();
        h.app.run(command, json!({})).unwrap();
        h.step();
        h.step();
        h.settle(T);
        let p = empty_spot(&h);
        h.window_commands.clear();
        h.request("ui.drag", json!({"x": p.x, "y": p.y, "toX": p.x + 120.0, "toY": p.y + 40.0}), T);
        play(&mut h);
        assert_eq!(h.window_commands, vec![ViewportCommand::StartDrag], "{command}");
    }
}

// Scenario: a tall dialog reaching into the bar keeps a press on itself from moving the window
// (AppKit's `movable` is off while the pointer is over it), the bar beside it still moves it
#[test]
fn a_dialog_inside_the_bar_keeps_the_window_from_moving() {
    let mut h = with_export_dialog(integrated());
    let bar = widget(&h, "region:titlebar");
    let window = widget(&h, "dialog:window");
    assert!(window.top() < bar.bottom(), "the dialog reaches into the bar");
    let hover = |h: &mut Headless, p: egui::Pos2| {
        h.events.push(egui::Event::PointerMoved(p));
        play(h);
        crate::title_bar::window_movable(&h.view.ctx)
    };
    let spot = empty_spot(&h);
    assert!(hover(&mut h, spot), "the bar beside the dialog moves the window");
    assert!(!hover(&mut h, egui::pos2(window.center().x, bar.center().y)), "the dialog over the bar does not");
}

// Scenario: with a dropdown open in the dialog, the bar's handle stays out of the way: egui lifts an area that was not
// there the frame before above the others, so a handle drawn again as the pointer leaves the dialog would take the
// press meant for the dropdown's item
#[test]
fn the_title_bar_handle_stays_below_a_dropdown_open_in_the_dialog() {
    let mut h = with_export_dialog(integrated());
    let spot = empty_spot(&h);
    let handle_at = |h: &mut Headless| {
        h.events.push(egui::Event::PointerMoved(spot));
        play(h);
        // (the handles sit in the tooltip order, above the framework's modal dialog layer)
        let handles = [0usize, 1].map(|i| egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("dialog-title-bar").with(i)));
        h.view.ctx.memory(|m| handles.iter().any(|layer| m.areas().visible_last_frame(layer)))
    };
    assert!(handle_at(&mut h), "without a dropdown the bar beside the dialog is the handle's");
    let r = h.request("ui.clickWidget", json!({"id": "combo:exportPreset"}), T);
    assert_eq!(r["ok"], true, "{r}");
    play(&mut h);
    // (the preset dropdown is a framework menu above the framework dialog)
    assert!(crate::dialogs::popup_open(&h.view.ctx), "the preset dropdown is open");
    assert!(!handle_at(&mut h), "with one open, no handle sits above it");
    assert!(crate::dialogs::popup_open(&h.view.ctx), "(and the pointer leaving the dialog did not close it)");
    // once the dropdown is closed the handle is back, so the bar beside the dialog moves the window again
    h.request("ui.key", json!({"key": "Escape"}), T);
    play(&mut h);
    assert!(!crate::dialogs::popup_open(&h.view.ctx), "Escape closes the dropdown");
    assert!(h.app.ui.dialog.is_some(), "and leaves the dialog");
    assert!(handle_at(&mut h), "the handle is back");
}

// Scenario: the search box's padding, around the text, is the field's too: pressing there (where
// a selection often starts) never moves the window, and a click there puts the cursor in the
// field (#2807)
#[test]
fn the_search_box_edges_keep_the_window_from_moving() {
    let mut h = integrated();
    let r = widget(&h, "field:search");
    let hover = |h: &mut Headless, p: egui::Pos2| {
        h.events.push(egui::Event::PointerMoved(p));
        play(h);
        crate::title_bar::window_movable(&h.view.ctx)
    };
    // The SDK search editor's hit target includes the painted padding, not just the text.
    let left_edge = egui::pos2(r.left() + 2.0, r.center().y);
    let top_edge = egui::pos2(r.center().x, r.top() + 1.0);
    assert!(!hover(&mut h, left_edge), "the box's left padding");
    assert!(!hover(&mut h, top_edge), "the box's top padding");
    assert!(!hover(&mut h, r.center()), "the text field");
    // above the box, the bar is empty again
    assert!(hover(&mut h, egui::pos2(r.center().x, r.center().y - 18.0)), "the empty bar above the box moves the window");
    h.request("ui.click", json!({"x": left_edge.x, "y": left_edge.y}), T);
    play(&mut h);
    assert!(crate::text_field::focused(&h.view.ctx, "field:search"), "a click on the box's edge focuses the field");
    assert!(h.window_commands.is_empty(), "{:?}", h.window_commands);
    // the box takes no keyboard focus: Shift+Tab from the field goes past it
    h.request("ui.key", json!({"key": "Tab", "shift": true}), T);
    play(&mut h);
    assert!(craft::ui::runtime::focus::focused_rec(&h.view.ctx).is_some(), "Tab moves to a real stop");
    assert!(!crate::text_field::focused(&h.view.ctx, "field:search"), "Tab moves past the search field");
}
