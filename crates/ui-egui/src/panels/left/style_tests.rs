//! Scratch catalog and actual painted sidebar rows; no files or renderer inputs from a user library.
use std::time::Duration;

use lightcraft_catalog::{Op, Photo, Source};
use serde_json::json;

use crate::{LightcraftApp, Services, headless::Headless};

const SHORT: usize = 317;
const LONG: usize = 1_234;
const TIMEOUT: Duration = Duration::from_secs(8);

fn fixture(width: f32) -> (Headless, u64, u64) {
    let mut session = lightcraft_engine::Session::new();
    let mut photo_ids = Vec::new();
    for i in 0..(SHORT + LONG) {
        let id = session.catalog.alloc_photo_id();
        let time = if i < SHORT { "2025-03-14T10:00:00Z" } else { "2026-03-14T10:00:00Z" };
        let mut photo = Photo::new(id, Source::Demo { scene: 1 }, &format!("Fixture {i}.jpg"), "JPEG", 8, 6, time);
        photo.captured = Some(time.to_string());
        session.catalog.apply(Op::AddPhoto { photo: Box::new(photo) }).unwrap();
        photo_ids.push(id.0);
    }
    let mut command = |method, params| session.execute(method, &params).unwrap();
    let short = command("album.create", json!({"name":"Hill walks"}))["id"].as_u64().unwrap();
    let long = command("album.create", json!({"name":"Coastal surveys along the northern shoreline"}))["id"].as_u64().unwrap();
    command("album.addPhotos", json!({"id":short,"ids":&photo_ids[..SHORT]}));
    command("album.addPhotos", json!({"id":long,"ids":&photo_ids[SHORT..]}));
    command("library.source", json!({"kind":"album","id":long}));
    let mut app = LightcraftApp::new(session, Services { png: None, local_places: Some(Vec::new()), ..Default::default() });
    app.ui.settings.gpu = false;
    app.ui.show_counts = true;
    let mut h = Headless::new(app, [1100.0, 960.0], 2.0);
    h.view.ctx.enable_accesskit();
    let reply = h.request("ui.set", json!({"view":"photoGrid","leftPanel":true,"leftWidth":width,"sidebar":["albums","byDate"]}), TIMEOUT);
    assert_eq!(reply["ok"], true, "{reply}");
    for _ in 0..8 {
        h.step();
    }
    (h, short, long)
}

fn widget(h: &Headless, id: &str) -> egui::Rect {
    h.app.widgets.iter().find(|(key, _)| key == id).unwrap_or_else(|| panic!("missing {id}")).1
}

fn painted_count(h: &Headless, key: &str, count: usize) -> egui::Rect {
    let slot = widget(h, &format!("count:{key}"));
    painted_count_in_slot(h, key, slot, count)
}

fn painted_count_in_slot(h: &Headless, key: &str, slot: egui::Rect, count: usize) -> egui::Rect {
    let expected = count.to_string();
    let ink = h
        .view
        .painted_shapes()
        .into_iter()
        .find_map(|shape| match shape {
            egui::epaint::Shape::Text(text)
                if !text.galley.elided && text.galley.text() == expected && slot.expand(1.0).contains(text.visual_bounding_rect().center()) =>
            {
                Some(text.visual_bounding_rect())
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("full {count} not painted in {key}'s count slot {slot:?}"));
    assert!(slot.expand(1.0).contains_rect(ink), "{count} ink {ink:?} exceeds {slot:?}");
    ink
}

#[test]
fn library_sidebar_preserves_full_counts_when_selection_moves_and_styles_date_rows() {
    // Normal width exercises the real SDK count column. A fixed narrow column can keep its
    // automation rectangle and still elide the count, so also require the unabridged paint text.
    let (mut h, short, long) = fixture(300.0);
    let a = format!("album:{short}");
    let b = format!("album:{long}");
    // The first album count is computed off-thread. Count the painted slots, not frames.
    let count_ids = [format!("count:{a}"), format!("count:{b}")];
    assert!(
        h.step_until(TIMEOUT, |h| count_ids.iter().all(|id| h.app.widgets.iter().any(|(key, _)| key == id))),
        "both album count slots must appear after the tally"
    );
    let long_slot = widget(&h, &count_ids[1]);
    let header = widget(&h, "sidebarSection:albums");
    let ordinary = widget(&h, &format!("source:{b}"));
    assert_eq!(ordinary.height(), widget(&h, "source:date:2026").height());
    assert!(header.height() > ordinary.height(), "the scoped density must not resize the section header");
    painted_count(&h, &a, SHORT);
    painted_count(&h, &b, LONG);
    painted_count(&h, "date:2025", SHORT);
    painted_count(&h, "date:2026", LONG);
    h.app.run("library.source", json!({"kind":"album","id":short})).unwrap();
    for _ in 0..3 {
        h.step();
    }
    assert_eq!(widget(&h, &format!("count:{b}")), long_slot);
    assert_eq!(widget(&h, "sidebarSection:albums"), header);
    assert_eq!(widget(&h, &format!("source:{b}")), ordinary);
    painted_count(&h, &a, SHORT);
    painted_count(&h, &b, LONG);
}

#[test]
fn narrow_library_sidebar_keeps_date_count_ink_inside_the_viewport() {
    let (h, _, _) = fixture(205.0);
    let right = super::sidebar_visible_right(&h.view.ctx);
    for (key, count) in [("date:2025", SHORT), ("date:2026", LONG)] {
        let ink = painted_count(&h, key, count);
        assert!(ink.right() <= right, "{count} ink {ink:?} exceeds the visible sidebar at {right}");
    }
}

#[test]
fn a_dialog_does_not_change_the_narrow_sidebar_count_room() {
    let (mut h, _, long) = fixture(205.0);
    let r =
        h.request("ui.set", json!({"sidebar":["keywords","albums","byDate",{"id":"folders","hidden":true},{"id":"local","hidden":true}]}), TIMEOUT);
    assert_eq!(r["ok"], true, "{r}");
    let mut parent = None;
    for i in 0..6 {
        let folder = h.app.session.execute("album.create", &json!({"name":format!("Level {i}"),"folder":true,"parent":parent})).unwrap();
        parent = folder["id"].as_u64();
        assert!(parent.is_some());
    }
    let leaf = h.app.session.execute("album.create", &json!({"name":"Deep fixture","parent":parent})).unwrap()["id"].as_u64().unwrap();
    for _ in 0..8 {
        h.step();
    }
    let extent = |h: &Headless| (super::rows::content_width(&h.view.ctx), super::rows::indent_step(&h.view.ctx));
    assert!(widget(&h, &format!("source:album:{leaf}")).is_positive(), "deep album is drawn");
    let before = extent(&h);
    assert!(before.0 > h.app.ui.left_width, "the deep tree exercises horizontally scrollable content");
    let slot = format!("count:album:{long}");
    let before_slot = widget(&h, &slot);

    let target = widget(&h, "icon:keywordNew").center();
    let clip = h.view.ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::unique("left-scroll-test-clip"))).expect("sidebar clip");
    let pinned = h.view.ctx.data(|d| d.get_temp::<Option<egui::Rect>>(egui::Id::unique("left-pinned-rect"))).flatten();
    assert!(clip.contains(target) && pinned.is_none_or(|r| !r.contains(target)), "real modal target is visible");
    let r = h.request("ui.clickWidget", json!({"id":"icon:keywordNew"}), TIMEOUT);
    assert_eq!(r["ok"], true, "{r}");
    assert!(matches!(h.app.ui.dialog, Some(crate::state::Dialog::KeywordTag { .. })), "genuine modal is open");
    assert_eq!(extent(&h), before, "opening the modal does not replan behind it");
    for _ in 0..3 {
        h.step();
        assert_eq!(extent(&h), before, "the blocked sidebar preserves width and indent");
    }
    let r = h.request("ui.dialog.cancel", json!({}), TIMEOUT);
    assert_eq!(r["ok"], true, "{r}");
    assert!(h.app.ui.dialog.is_none());
    assert_eq!(extent(&h), before, "closing the modal does not replan in its sizing frame");
    h.step();
    assert_eq!(widget(&h, &slot), before_slot, "same slot after dismiss");
}

#[test]
fn a_folded_keyword_header_paints_its_full_four_digit_count() {
    let mut session = lightcraft_engine::Session::new();
    let id = session.catalog.alloc_photo_id();
    let mut photo = Photo::new(id, Source::Demo { scene: 1 }, "Fixture.jpg", "JPEG", 8, 6, "2026-03-14T10:00:00Z");
    photo.meta.keywords = (0..LONG).map(|i| format!("Fixture {i:04}")).collect();
    session.catalog.apply(Op::AddPhoto { photo: Box::new(photo) }).unwrap();
    let mut app = LightcraftApp::new(session, Services { png: None, local_places: Some(Vec::new()), ..Default::default() });
    app.ui.settings.gpu = false;
    app.ui.show_counts = true;
    app.ui.sidebar.toggle_collapsed(crate::sidebar::SidebarSection::Keywords);
    let mut h = Headless::new(app, [1100.0, 960.0], 2.0);
    let r = h.request("ui.set", json!({"leftPanel":true,"leftWidth":205.0}), TIMEOUT);
    assert_eq!(r["ok"], true, "{r}");
    for _ in 0..5 {
        h.step();
    }
    assert_eq!(h.app.caches.keyword_tree(&h.app.session.catalog).len(), LONG);
    let key = "sidebarSectionCount:keywords";
    painted_count_in_slot(&h, key, widget(&h, key), LONG);
}

#[test]
fn fresh_library_disclosure_is_quiet_but_saved_open_state_survives_empty_startup() {
    use crate::sidebar::{SidebarLayout, SidebarSection as S};
    let mut app = LightcraftApp::new(lightcraft_engine::Session::new(), Services::default());
    assert_eq!(app.ui.sidebar, SidebarLayout::default());
    crate::panels::empty_library::open_fresh_library_workspace(&mut app);
    for s in [S::Folders, S::Local, S::ByDate, S::Keywords] {
        assert!(app.ui.sidebar.is_collapsed(s));
    }
    assert!(!app.ui.sidebar.is_collapsed(S::Albums));
    app.ui.sidebar.toggle_collapsed(S::Folders);
    let saved = app.ui.sidebar.clone();
    crate::panels::empty_library::open_on_empty_library(&mut app);
    assert_eq!(app.ui.sidebar, saved);
}
#[test]
fn library_people_sidebar_row_runs_existing_view_command() {
    let (mut h, _, _) = fixture(300.0);
    let r = widget(&h, "source:people");
    assert!(widget(&h, "panel:left_panel").contains(r.center()));
    let reply = h.request("ui.clickWidget", json!({"id":"source:people"}), TIMEOUT);
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(h.settle(TIMEOUT));
    assert_eq!(h.app.ui.view, crate::state::ViewMode::People);
}

#[test]
fn editorial_sidebar_reference_routes_and_clean_header_use_real_input() {
    let lib = crate::tests::fixtures::SyntheticLibrary::with_photos("editorial-sidebar-real", 12);
    let mut app = lib.app();
    app.ui.right = crate::state::RightPanel::Edit;
    app.ui.left_panel = true;
    let mut h = Headless::new(app, [1440.0, 900.0], 1.0);
    h.view.ctx.enable_accesskit();
    h.app.run("lens.grid", json!({})).unwrap();
    assert!(h.step_until(TIMEOUT, |h| crate::control::widget_hit(&h.app, "source:all").is_some()));
    assert_editorial_sidebar_appearance(&h);
    assert_editorial_sidebar_routes(&mut h);
    assert_editorial_sidebar_resize_and_return(&mut h);
}

fn assert_editorial_sidebar_appearance(h: &Headless) {
    let rows = ["source:all", "source:recentlyAdded", "source:picks", "source:people", "source:places"];
    let rects: Vec<_> = rows.iter().map(|id| widget(h, id)).collect();
    assert!(rects[0].top() >= 105.0 && rects[0].top() <= 115.0, "first real row starts under the editorial heading, not two dock bars");
    for pair in rects.windows(2) {
        assert!((pair[1].center().y - pair[0].center().y - 36.0).abs() < 1.5);
    }
    assert!(h.painted_text().iter().any(|t| t == "LIBRARY"));
    let field = widget(h, "field:search");
    assert!(
        h.view.painted_shapes().iter().any(|shape| matches!(shape,
            egui::epaint::Shape::Rect(r) if r.rect.intersect(field).area() > field.area()*0.8 && r.corner_radius.nw >= 5
        )),
        "the actual search shell is rounded, not a decorative outline"
    );
    assert!(!h.painted_text().iter().any(|t| t == "Recently Deleted"), "non-primary sources are on demand in the wide Library");
}

fn editorial_sidebar_click(h: &mut Headless, id: &str) {
    let reply = h.request("ui.clickWidget", json!({"id":id}), TIMEOUT);
    assert_eq!(reply["ok"], true, "{id}: {reply}");
    for _ in 0..3 {
        h.step();
    }
}

fn assert_editorial_sidebar_routes(h: &mut Headless) {
    let initial = h.app.ui.docking.clone();
    editorial_sidebar_click(h, "source:picks");
    assert_eq!(h.app.session.source, lightcraft_engine::LibrarySource::Picks);
    editorial_sidebar_click(h, "source:all");
    assert_eq!(h.app.session.source, lightcraft_engine::LibrarySource::All);
    let archive = crate::control::widget_hit(&h.app, "sidebar:archive-health").expect("a real footer action");
    assert!(archive.interact_rect.top() > 815.0);
    let tree = h.view.accesskit.as_ref().expect("native AX");
    let node = &tree.nodes.iter().find(|(id, _)| *id == archive.id.accesskit_id()).unwrap().1;
    assert_eq!(node.role(), egui::accesskit::Role::Button);
    assert_eq!(node.label(), Some("Archive health"));
    editorial_sidebar_click(h, "sidebar:archive-health");
    assert!(matches!(h.app.ui.dialog, Some(crate::state::Dialog::Archive)));
    h.app.run("view.back", json!({})).unwrap();
    for _ in 0..3 {
        h.step();
    }
    assert_eq!(h.app.ui.docking, initial);
    editorial_sidebar_click(h, "sidebarTitle");
    assert!(h.app.widgets.iter().any(|(id, _)| id == "source:recentlyDeleted"));
    editorial_sidebar_click(h, "source:recentlyDeleted");
    assert_eq!(h.app.session.source, lightcraft_engine::LibrarySource::RecentlyDeleted);
    assert_eq!(h.app.ui.docking, initial, "revealing full routes never reconfigures Develop docks");
    h.app.run("view.libraryControls", json!({})).unwrap();
    h.app.session.execute("library.source", &json!({"kind":"all"})).unwrap();
    for _ in 0..3 {
        h.step();
    }
}

fn assert_editorial_sidebar_resize_and_return(h: &mut Headless) {
    let before = h.app.ui.left_width;
    let other_width = h.app.ui.right_width;
    let edge = widget(h, "panel:left_panel").right() - 2.0;
    let reply = h.request("ui.drag", json!({"x":edge,"y":500.0,"toX":edge+45.0,"toY":500.0,"steps":12}), TIMEOUT);
    assert_eq!(reply["ok"], true, "{reply}");
    for _ in 0..3 {
        h.step();
    }
    assert!(h.app.ui.left_width > before + 35.0, "actual divider transfers to canonical width");
    assert_eq!(h.app.ui.right_width, other_width);
    let resized = h.app.ui.docking.clone();
    assert_eq!(h.request("ui.resize", json!({"width":1100,"height":800}), TIMEOUT)["ok"], true);
    for _ in 0..3 {
        h.step();
    }
    assert!(h.app.widgets.iter().any(|(id, _)| id == "source:recentlyDeleted"));
    assert_eq!(h.app.ui.docking, resized);
    assert_eq!(h.request("ui.resize", json!({"width":1440,"height":900}), TIMEOUT)["ok"], true);
    for _ in 0..3 {
        h.step();
    }
    assert_eq!(h.app.ui.docking, resized);
    assert!(!h.app.widgets.iter().any(|(id, _)| id == "source:recentlyDeleted"));
    let id = h.app.session.visible_cloned()[0];
    h.app.run("library.select", json!({"ids":[id],"active":id})).unwrap();
    h.app.run("workspace.develop", json!({})).unwrap();
    for _ in 0..3 {
        h.step();
    }
    h.app.run("lens.grid", json!({})).unwrap();
    for _ in 0..3 {
        h.step();
    }
    assert_eq!(h.app.ui.docking, resized, "parked editor topology survives route transfer and window resize");
}
