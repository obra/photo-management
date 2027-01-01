//! Headless tests of the filmstrip: file-name labels (#266) — a name with multi-byte (CJK)
//! characters is drawn without panicking — and its stack badges, which expand / collapse a stack.

use std::time::Duration;

use lightcraft_catalog::{Op, Stack, StackId};
use serde_json::json;

use crate::headless::Headless;
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(20);
const SETTLE: Duration = Duration::from_secs(120);

#[test]
fn filmstrip_shows_a_cjk_file_name() {
    let mut session = lightcraft_engine::Session::with_demo();
    let first = session.visible_cloned()[0];
    let source = session.catalog.photo(first).expect("demo photo").source.clone();
    // the name from #266: cutting it at byte 13 lands inside '限'
    session.catalog.apply(Op::SetFile { id: first, file_name: "202407層三限定訂閱圖(4).jpg".into(), source }).unwrap();
    let app = LightcraftApp::new(session, Services { png: None, ..Default::default() });
    let mut h = Headless::new(app, [1200.0, 800.0], 1.0);
    h.app.ui.settings.film_names = true; // labels at rest, not only on hover
    let r = h.request("ui.set", json!({"view": "detail"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
    let film = format!("film:{}", first.0);
    assert!(h.app.widgets.iter().any(|(w, _)| *w == film), "{film} drawn in the filmstrip");
}

/// The name and format of a cell show only while the pointer is over it or it has the keyboard focus
/// (or always when "Show file names" is on), and showing them moves nothing: the picture keeps its rect.
#[test]
fn filmstrip_labels_show_on_hover_and_keyboard_focus_without_moving_the_picture() {
    use egui::epaint::Shape;
    let library = crate::tests_fixtures::SyntheticLibrary::with_photos("filmstrip-labels", 3);
    let mut app = library.app();
    let vis = app.session.visible_cloned();
    let (active, hovered, focused) = (vis[0], vis[1], vis[2]);
    let mut h = Headless::new(app, [1200.0, 800.0], 1.0);
    // an unselected photo for the hovered and focused cells: selection must not be what shows the labels
    let r = h.request("engine.execute", json!({"command": "library.select", "params": {"ids": [active.0]}}), T);
    assert_eq!(r["ok"], true, "{r}");
    let r = h.request("ui.set", json!({"view": "detail"}), T);
    assert_eq!(r["ok"], true, "{r}");
    // the pointer starts away from the strip (the window's top-left corner)
    let r = h.request("ui.move", json!({"x": 1.0, "y": 1.0}), T);
    assert_eq!(r["ok"], true, "{r}");
    assert!(h.settle(SETTLE), "the filmstrip settles");
    // the cell's name and format texts, and its picture's rect, from the last frame
    let cell_paint = |h: &Headless, id: lightcraft_catalog::PhotoId| -> (Vec<String>, Option<egui::Rect>) {
        let cell = h.app.widgets.iter().find(|(w, _)| *w == format!("film:{}", id.0)).map(|(_, r)| *r).expect("cell drawn");
        let tex = h.app.renderer.thumb(id).map(|t| t.id());
        let (mut texts, mut picture) = (Vec::new(), None);
        for s in h.view.painted_shapes() {
            match s {
                Shape::Text(t) if cell.contains(t.pos) => texts.push(t.galley.job.text.clone()),
                Shape::Mesh(m) if Some(m.texture_id) == tex && cell.contains_rect(m.calc_bounds()) => picture = Some(m.calc_bounds()),
                _ => {}
            }
        }
        (texts, picture)
    };
    // the fixture's names are short, so `film_label` leaves the stem as it is
    let labels = |h: &Headless, id: lightcraft_catalog::PhotoId| -> bool {
        let photo = h.app.session.catalog.photo(id).expect("photo");
        let stem = photo.file_name.rsplit_once('.').map_or(photo.file_name.as_str(), |(n, _)| n).to_string();
        let (texts, _) = cell_paint(h, id);
        let (name, format) = (texts.contains(&stem), texts.contains(&photo.format));
        assert_eq!(name, format, "name and format go together: {texts:?}");
        name
    };
    let picture = |h: &Headless, id| cell_paint(h, id).1.expect("the cell's picture is painted");

    assert!(!labels(&h, hovered) && !labels(&h, focused), "no labels at rest, with the settings as they come");
    let (rest_h, rest_f) = (picture(&h, hovered), picture(&h, focused));

    let r = h.request("ui.hoverWidget", json!({"id": format!("film:{}", hovered.0)}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.step();
    h.step();
    assert!(labels(&h, hovered), "labels under the pointer");
    assert!(!labels(&h, focused) && !labels(&h, active), "and only there");
    assert_eq!(picture(&h, hovered), rest_h, "the picture does not move when the labels appear");

    // the pointer leaves, then the keyboard focus alone shows the labels
    let r = h.request("ui.move", json!({"x": 1.0, "y": 1.0}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.step();
    h.step();
    assert!(!labels(&h, hovered), "labels go when the pointer leaves");
    h.view.ctx.memory_mut(|m| m.request_focus(egui::Id::unique(("film", h.app.session.library_generation(), focused.0))));
    h.step();
    h.step();
    assert!(labels(&h, focused), "labels on the cell with the keyboard focus");
    assert!(!labels(&h, hovered), "and not on the others");
    assert_eq!(picture(&h, focused), rest_f, "the picture does not move for the focus either");

    // a saved `"filmNames": true` keeps them on every cell at rest
    h.view.ctx.memory_mut(|m| m.surrender_focus(egui::Id::unique(("film", h.app.session.library_generation(), focused.0))));
    let saved: crate::state::AppSettings = serde_json::from_value(json!({"filmNames": true})).unwrap();
    h.app.ui.settings.film_names = saved.film_names;
    h.step();
    h.step();
    assert!(labels(&h, hovered) && labels(&h, focused) && labels(&h, active), "always on when the setting is on");
}

#[test]
fn filmstrip_stack_badge_expands_and_collapses_the_stack() {
    // Badge routing needs three real photos, not full 24 MP demo renders.
    let library = crate::tests_fixtures::SyntheticLibrary::with_photos("filmstrip-stack-badge", 3);
    let mut app = library.app();
    let vis = app.session.visible_cloned();
    let (loose, top, member) = (vis[0], vis[1], vis[2]);
    let stack = Stack { id: StackId(1), photos: vec![top, member], collapsed: true };
    app.session.catalog.apply(Op::AddStack { stack }).unwrap();
    let mut h = Headless::new(app, [1200.0, 800.0], 1.0);
    // the loose photo is the one in the loupe: the stack isn't selected
    let r = h.request("engine.execute", json!({"command": "library.select", "params": {"ids": [loose.0]}}), T);
    assert_eq!(r["ok"], true, "{r}");
    let r = h.request("ui.set", json!({"view": "detail"}), T);
    assert_eq!(r["ok"], true, "{r}");
    assert!(h.settle(SETTLE), "the filmstrip settles before clicking its stack badge");
    assert!(!h.app.session.visible_cloned().contains(&member), "collapsed: only the top shows");
    let badge = format!("film:stack:{}", top.0);
    let r = h.request("ui.clickWidget", json!({"id": badge}), T);
    assert_eq!(r["ok"], true, "{r}");
    assert!(h.settle(SETTLE), "the expanded stack settles");
    assert_eq!(h.app.session.stack_collapsed(StackId(1)), Some(false), "a click on the badge expands the stack");
    assert!(h.app.session.catalog.stack(StackId(1)).unwrap().collapsed, "saved default unchanged");
    assert!(h.app.session.visible_cloned().contains(&member));
    assert_eq!(h.app.session.selection.active, Some(loose), "the loupe keeps its photo");
    // a click of its own: one soon after the first is a double-click's second, which the badge ignores
    for _ in 0..60 {
        h.step();
    }
    let r = h.request("ui.clickWidget", json!({"id": badge}), T);
    assert_eq!(r["ok"], true, "{r}");
    assert!(h.settle(SETTLE), "the collapsed stack settles");
    assert_eq!(h.app.session.stack_collapsed(StackId(1)), Some(true), "a second click collapses it");
    assert!(h.app.session.catalog.stack(StackId(1)).unwrap().collapsed, "saved default unchanged");
    assert!(!h.app.session.visible_cloned().contains(&member));
}

/// The filmstrip rings each selected photo in the theme's colours, set off from the picture by a
/// gap and inside its cell: the active photo's ring is heavier than the other selected photo's, and
/// a light theme gets no fixed white or grey ring.
#[test]
fn the_filmstrip_marks_the_active_photo_heavier_than_the_other_selected_one() {
    use egui::epaint::Shape;
    let mut session = lightcraft_engine::Session::with_demo();
    let ids = session.visible_cloned();
    let (a, b, c) = (ids[0], ids[1], ids[2]);
    let app = LightcraftApp::new(session, Services { png: None, ..Default::default() });
    let mut h = Headless::new(app, [1200.0, 800.0], 1.0);
    h.app.ui.settings.appearance_mode = crate::state::AppearanceMode::Light;
    let r = h.request("ui.set", json!({"view": "detail"}), T);
    assert_eq!(r["ok"], true, "{r}");
    let r = h.request("engine.execute", json!({"command": "library.select", "params": {"ids": [a.0, b.0]}}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
    let t = crate::theme::Tokens::get(&h.view.ctx);
    assert!(crate::theme::current(&h.view.ctx).is_some_and(|k| !k.is_dark()));
    let active = h.app.session.selection.active.expect("active");
    let other = if active == a { b } else { a };
    let shapes = h.view.painted_shapes();
    // the rings in a photo's cell, after checking each is set off from the picture and stays in the cell
    let rings = |id: lightcraft_catalog::PhotoId| -> Vec<egui::Stroke> {
        let cell = h.app.widgets.iter().find(|(w, _)| *w == format!("film:{}", id.0)).map(|(_, r)| *r).expect("cell drawn");
        let tex = h.app.renderer.thumb(id).expect("thumbnail loaded").id();
        let picture = shapes
            .iter()
            .find_map(|s| match s {
                Shape::Mesh(m) if m.texture_id == tex && cell.contains_rect(m.calc_bounds()) => Some(m.calc_bounds()),
                _ => None,
            })
            .expect("the cell's picture is painted");
        shapes
            .iter()
            .filter_map(|s| match s {
                Shape::Rect(rs) if rs.stroke.width > 0.0 && rs.stroke_kind == egui::StrokeKind::Outside && cell.contains_rect(rs.rect) => {
                    let (ring, outer) = (rs.rect, rs.rect.expand(rs.stroke.width));
                    assert!(
                        ring.left() < picture.left()
                            && ring.right() > picture.right()
                            && ring.top() < picture.top()
                            && ring.bottom() > picture.bottom(),
                        "a gap parts the ring {ring:?} from the picture {picture:?}"
                    );
                    let near = |a: f32, b: f32| (a - b).abs() < 0.01;
                    assert!(
                        near(picture.left() - ring.left(), 2.0)
                            && near(ring.right() - picture.right(), 2.0)
                            && near(picture.top() - ring.top(), 2.0)
                            && near(ring.bottom() - picture.bottom(), 2.0),
                        "a 2 pt gap parts the ring {ring:?} from the picture {picture:?}"
                    );
                    assert!(cell.contains_rect(outer), "the ring {outer:?} stays in the cell {cell:?}");
                    Some(rs.stroke)
                }
                _ => None,
            })
            .collect()
    };
    let (on_active, on_other, on_unselected) = (rings(active), rings(other), rings(c));
    assert_eq!((on_active.len(), on_other.len()), (1, 1), "one ring each: {on_active:?} {on_other:?}");
    assert_eq!((on_active[0].color, on_other[0].color), (t.ring_active, t.ring_selected));
    assert!(on_active[0].width > on_other[0].width, "{on_active:?} {on_other:?}");
    assert!(
        (on_active[0].width - 2.0).abs() < 0.01 && (on_other[0].width - 1.0).abs() < 0.01,
        "the active ring is 2 pt and the other 1 pt: {on_active:?} {on_other:?}"
    );
    assert!(on_unselected.is_empty(), "{on_unselected:?}");
}

// The first completed headless paint is the evidence here, not the number
// of retired/discarded paint passes nor a per-ID renderer request trace.
fn ordinary_follow_fixture() -> (crate::tests_fixtures::SyntheticLibrary, Headless, Vec<lightcraft_catalog::PhotoId>) {
    let library = crate::tests_fixtures::SyntheticLibrary::with_photos("film-follow-disjoint", 26);
    let mut app = library.app();
    app.run("library.sort", json!({"key":"fileName","ascending":true,"group":"none"})).unwrap();
    let ids = app.session.visible_cloned();
    app.run("library.select", json!({"ids":[ids[0]]})).unwrap();
    let mut h = Headless::new(app, [1200.0, 800.0], 1.0);
    h.view.ctx.enable_accesskit();
    let r = h.request("ui.set", json!({"view":"detail","filmstrip":true}), T);
    assert_eq!(r["ok"], true, "{r}");
    assert!(h.settle(SETTLE));
    (library, h, ids)
}

fn ordinary_strip_rect(h: &Headless) -> egui::Rect {
    h.app.widgets.iter().find(|(name, _)| name == "filmstrip").expect("actual strip").1
}

fn ordinary_strip_cell(h: &Headless, id: lightcraft_catalog::PhotoId) -> Option<egui::Rect> {
    h.app.widgets.iter().find(|(name, _)| name == &format!("film:{}", id.0)).map(|(_, r)| *r)
}

fn ordinary_strip_target_visible(h: &Headless, id: lightcraft_catalog::PhotoId) -> bool {
    let Some(cell) = ordinary_strip_cell(h, id) else {
        return false;
    };
    let strip = ordinary_strip_rect(h);
    let Some(hit) = crate::control::widget_hit(&h.app, &format!("film:{}", id.0)) else {
        return false;
    };
    cell.left() >= strip.left() - 0.5
        && cell.right() <= strip.right() + 0.5
        && hit.enabled
        && hit.interact_rect.is_positive()
        && crate::control::widget_target_visible(&h.view.ctx, Some(hit), cell.center())
}

fn ordinary_strip_ids(h: &Headless) -> Vec<u64> {
    let mut ids = h.app.widgets.iter().filter_map(|(name, _)| name.strip_prefix("film:")?.parse().ok()).collect::<Vec<u64>>();
    ids.sort_unstable();
    ids.dedup();
    ids
}

#[test]
fn ordinary_filmstrip_disjoint_active_follow_paints_destination_without_intermediate_cells() {
    let (_library, mut h, ids) = ordinary_follow_fixture();
    let marks = filmstrip_marks(&h);
    let source = h.app.session.source;
    let old = h.app.film_scroll.unwrap();
    let width = ordinary_strip_rect(&h).width();
    let cell = ordinary_strip_cell(&h, ids[0]).unwrap().width();
    let near_rank = (width / cell).ceil() as usize;
    let near = ids[near_rank];
    h.app.run("library.select", json!({"ids":[near]})).unwrap();
    h.step();
    assert!((h.app.film_scroll.unwrap() - old).abs() < width, "near follow retains its glide");
    assert!(h.step_until(T, |h| ordinary_strip_target_visible(h, near)), "adjacent follow eventually reveals its target");
    assert!(h.settle(SETTLE));
    let far = ids[22];
    let old = h.app.film_scroll.unwrap();
    h.app.run("library.select", json!({"ids":[far]})).unwrap();
    h.step();
    assert!(h.app.film_scroll.unwrap() > old + width, "disjoint view lands before its completed paint");
    assert!(ordinary_strip_target_visible(&h, far), "full destination thumbnail and enabled registered hit");
    assert_real_filmstrip_selected_node(&h, far);
    let offset = h.app.film_scroll.unwrap();
    let viewport = ordinary_strip_rect(&h).width();
    let low = (((offset - 4.0 * cell) / cell).floor().max(0.0) as usize).min(ids.len());
    let high = (((offset + viewport + 4.0 * cell) / cell).ceil() as usize).min(ids.len());
    let mut expected = ids[low..high].iter().map(|id| id.0).collect::<Vec<_>>();
    expected.sort_unstable();
    assert_eq!(ordinary_strip_ids(&h), expected, "registered cells are destination viewport + existing four-cell overscan only");
    assert_eq!(h.app.session.selection.active, Some(far));
    // Explicit horizontal scroll owns the view, even with far selection held.
    let at = ordinary_strip_rect(&h).center();
    assert_eq!(h.request("ui.move", json!({"x":at.x,"y":at.y}), T)["ok"], true);
    assert_eq!(h.request("ui.scroll", json!({"dx":6000.0,"source":"trackpad","unit":"point"}), T)["ok"], true);
    assert!(h.settle(SETTLE));
    assert!(!ordinary_strip_target_visible(&h, far));
    assert_eq!(h.app.session.selection.active, Some(far));
    h.size = egui::vec2(1120.0, 760.0);
    h.step();
    assert_eq!(h.app.session.selection.active, Some(far));
    assert!(!ordinary_strip_target_visible(&h, far), "resize alone does not take back manual scroll");
    assert_eq!(h.app.session.source, source);
    assert_eq!(filmstrip_marks(&h), marks);
}

#[test]
fn ordinary_filmstrip_disjoint_follow_declines_held_outside_and_release_frames() {
    for release in [false, true] {
        let (_library, mut h, ids) = ordinary_follow_fixture();
        let strip = ordinary_strip_rect(&h);
        let at = egui::pos2(strip.center().x, strip.bottom() - 1.0);
        assert!(strip.contains(at));
        assert!(!ids.iter().filter_map(|id| ordinary_strip_cell(&h, *id)).any(|r| r.contains(at)), "actual rail gutter, not photo drag");
        let outside = egui::pos2(strip.center().x, strip.top() - 20.0);
        h.events.push(egui::Event::PointerMoved(at));
        h.step();
        h.events.push(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
        h.step();
        h.events.push(egui::Event::PointerMoved(outside));
        h.step();
        assert_eq!(h.view.ctx.input(|i| i.pointer.press_origin()), Some(at));
        assert!(h.view.ctx.input(|i| i.pointer.any_down()));
        assert!(h.app.ui.dragging_photos.is_none());
        let old = h.app.film_scroll.unwrap();
        let marks = filmstrip_marks(&h);
        let far = ids[22];
        h.app.run("library.select", json!({"ids":[far]})).unwrap();
        if release {
            h.events.push(egui::Event::PointerButton {
                pos: outside,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            });
        }
        h.step();
        assert_eq!(h.app.session.selection.active, Some(far));
        assert!(
            (h.app.film_scroll.unwrap() - old).abs() < strip.width(),
            "held/released manual gesture must not teleport to far active on that paint"
        );
        assert_eq!(filmstrip_marks(&h), marks);
    }
}

fn filmstrip_marks(h: &Headless) -> Vec<(lightcraft_catalog::PhotoId, lightcraft_catalog::Flag, u8, Option<lightcraft_catalog::ColorLabel>, bool)> {
    let mut marks: Vec<_> = h.app.session.catalog.photos().map(|p| (p.id, p.flag, p.rating, p.label, p.deleted)).collect();
    marks.sort_unstable_by_key(|p| p.0);
    marks
}

fn assert_real_filmstrip_selected_node(h: &Headless, id: lightcraft_catalog::PhotoId) {
    let tree = craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).expect("real AccessKit tree");
    let node_id = egui::Id::unique(("film", h.app.session.library_generation(), id.0)).accesskit_id();
    let node = tree.update().nodes.iter().find(|(key, _)| *key == node_id).expect("real filmstrip cell AX node").1.clone();
    assert_eq!(node.role(), egui::accesskit::Role::ListItem);
    assert_eq!(node.is_selected(), Some(true));
}

#[test]
fn first_completed_loupe_filmstrip_paints_far_selected_exposure_without_intermediate_cells() {
    let library = crate::tests_fixtures::SyntheticLibrary::with_photos("film-follow-first-far", 26);
    let mut app = library.app();
    app.run("library.sort", json!({"key":"fileName","ascending":true,"group":"none"})).unwrap();
    let ids = app.session.visible_cloned();
    let far = ids[22];
    app.run("library.select", json!({"ids":[far]})).unwrap();
    let mut h = Headless::new(app, [1200.0, 800.0], 1.0);
    h.view.ctx.enable_accesskit();
    h.step();
    assert!(h.app.widgets.iter().all(|(name, _)| name != "filmstrip"));
    let selection = h.app.session.selection.clone();
    let source = h.app.session.source;
    let marks = filmstrip_marks(&h);
    // Queue the real route change without the extra frames in request().
    let reply = h.send("ui.set", json!({"view":"detail","filmstrip":true})).unwrap();
    h.step();
    assert_eq!(reply.try_recv().expect("route evaluated on this host frame")["ok"], true);
    assert_eq!(h.app.ui.view, crate::state::ViewMode::Detail);
    assert!(ordinary_strip_target_visible(&h, far), "far destination owns a full cell on the first completed filmstrip paint");
    assert_real_filmstrip_selected_node(&h, far);
    let width = ordinary_strip_rect(&h).width();
    let cell = ordinary_strip_cell(&h, far).unwrap().width();
    let offset = h.app.film_scroll.unwrap();
    assert!(offset > width);
    let low = (((offset - 4.0 * cell) / cell).floor().max(0.0) as usize).min(ids.len());
    let high = (((offset + width + 4.0 * cell) / cell).ceil() as usize).min(ids.len());
    let mut expected = ids[low..high].iter().map(|id| id.0).collect::<Vec<_>>();
    expected.sort_unstable();
    assert_eq!(ordinary_strip_ids(&h), expected, "only the destination and existing overscan are registered");
    assert_eq!(h.app.session.selection, selection);
    assert_eq!(h.app.session.source, source);
    assert_eq!(filmstrip_marks(&h), marks);
}

#[test]
fn ordinary_filmstrip_changed_filtered_publication_keeps_legacy_follow() {
    let (_library, mut h, ids) = ordinary_follow_fixture();
    // Keep a genuinely long filtered list, but remove one physical member
    // from the already painted source. Same album/order, new publication.
    h.app.run("photo.rate", json!({"ids": &ids[1..], "rating":1})).unwrap();
    assert!(h.settle(SETTLE));
    h.step();
    let (old_gen, old_ids) = h.app.session.visible_shared();
    assert_eq!(old_ids.len(), ids.len());
    let source = h.app.session.source;
    let old_scroll = h.app.film_scroll.unwrap();
    let width = ordinary_strip_rect(&h).width();
    let marks = filmstrip_marks(&h);
    let far = ids[22];
    h.app.run("library.filter", json!({"rating":1,"wait":true})).unwrap();
    h.app.run("library.select", json!({"ids":[far]})).unwrap();
    let (new_gen, new_ids) = h.app.session.visible_shared();
    assert_ne!(new_gen, old_gen);
    assert!(!std::sync::Arc::ptr_eq(&old_ids, &new_ids));
    assert_eq!(new_ids.len(), ids.len() - 1);
    assert!(!new_ids.contains(&ids[0]) && new_ids.contains(&far));
    h.step();
    assert_eq!(h.app.session.source, source);
    assert_eq!(h.app.session.selection.active, Some(far));
    assert_eq!(filmstrip_marks(&h), marks);
    assert!((h.app.film_scroll.unwrap() - old_scroll).abs() < width, "an unrelated previous publication may not teleport");
}

#[test]
fn ordinary_filmstrip_modal_blocks_new_snap_even_with_far_active() {
    let (_library, mut h, ids) = ordinary_follow_fixture();
    let old_scroll = h.app.film_scroll.unwrap();
    let width = ordinary_strip_rect(&h).width();
    let marks = filmstrip_marks(&h);
    let source = h.app.session.source;
    let far = ids[22];
    h.app.run("library.select", json!({"ids":[far]})).unwrap();
    h.app.run("app.settings", json!({"tab":"general"})).unwrap();
    assert!(h.app.ui.dialog.is_some(), "a real modal owns the route");
    h.step();
    assert!(h.app.ui.dialog.is_some());
    assert_eq!(h.app.session.source, source);
    assert_eq!(h.app.session.selection.active, Some(far));
    assert_eq!(filmstrip_marks(&h), marks);
    // A fully covered background may skip its filmstrip; if it is still
    // painted, it must retain the legacy no-teleport first paint.
    if h.app.widgets.iter().any(|(name, _)| name == "filmstrip") {
        assert!((h.app.film_scroll.unwrap() - old_scroll).abs() < width, "a modal may not enable the new background snap");
    }
}
