//! Regression witnesses for actual Review geometry and explicit stack refresh.
use super::{Mode, Snapshot, action, snapshot};
use crate::{headless::Headless, tests::fixtures::SyntheticLibrary};
use lightcraft_catalog::{Flag, Op, Photo, PhotoId, Source};
use serde_json::json;
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(20);

fn key(h: &mut Headless, key: &str) {
    let r = h.request("ui.key", json!({"key":key}), WAIT);
    assert_eq!(r["ok"], true, "{r}");
}

fn paint(h: &mut Headless) {
    for _ in 0..4 {
        h.step();
    }
}

fn hit(h: &Headless, name: &str) -> egui::Rect {
    let r = crate::control::widget_rect(&h.app, name).unwrap_or_else(|| panic!("missing {name}"));
    let hit = crate::control::widget_hit(&h.app, name).unwrap_or_else(|| panic!("missing live {name}"));
    assert!(r.is_positive() && r.left() >= 0.0 && r.top() >= 0.0 && r.right() <= h.size.x + 1.0 && r.bottom() <= h.size.y + 1.0);
    assert!(hit.enabled && hit.interact_rect.expand(1.0).contains_rect(r), "{name} clipped: {r:?}");
    assert!(crate::control::widget_target_visible(&h.view.ctx, Some(hit), r.center()), "{name} obstructed");
    r
}

fn full_count(h: &Headless, s: &Snapshot) {
    let label = format!("Group {} of {}", s.pos.stop, s.pos.stops);
    let target = hit(h, &format!("cull:stop:{}", s.pos.stop));
    assert!(h.view.painted_shapes().iter().any(|shape|
        matches!(shape, egui::epaint::Shape::Text(t) if t.galley.job.text == label && !t.galley.elided && target.contains_rect(t.visual_bounding_rect()))),
        "actual count is not painted in full: {label:?} in {target:?}");
    let node_id = crate::control::widget_hit(&h.app, &format!("cull:stop:{}", s.pos.stop)).unwrap().id.accesskit_id();
    let tree = craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).unwrap();
    assert!(tree.update().nodes.iter().any(|(id, node)| *id == node_id && node.label().is_some_and(|name| name.contains(&label))));
}

#[test]
fn wide_group_count_is_unelided_for_a_real_large_frozen_run() {
    let lib = SyntheticLibrary::with_photos("wide-real-count", 2);
    let mut app = lib.app();
    let group = app.session.visible_cloned();
    let mut ids = group.clone();
    // Metadata-only disposable records give a real long run, not a fabricated
    // counter. No pixels or reads are asserted for missing originals.
    let dir = lib.paths()[0].parent().unwrap();
    let mut ops = Vec::new();
    for i in 0..1200 {
        let id = app.session.catalog.alloc_photo_id();
        let name = format!("MISSING-{i:04}.JPG");
        let p = Photo::new(id, Source::File { path: dir.join(&name).to_string_lossy().into_owned() }, &name, "JPEG", 960, 640, "2026-01-01T00:00:00");
        ops.push(Op::AddPhoto { photo: Box::new(p) });
        ids.push(id);
    }
    app.session.catalog.apply(Op::Batch { ops }).unwrap();
    app.run("stack.group", json!({"ids":group,"top":group[0],"collapsed":false})).unwrap();
    let mut h = Headless::new(app, [1600.0, 900.0], 1.0);
    h.view.ctx.enable_accesskit();
    h.app.run("view.cull", json!({"ids":ids})).unwrap();
    key(&mut h, "Enter");
    action(&mut h.app, "cull.go", json!({"photo":group[0]}));
    paint(&mut h);
    let s = snapshot(&h.app).unwrap();
    assert_eq!(s.target.photo, group[0].0);
    assert_eq!(s.frames.len(), 2);
    assert!(s.pos.stops >= 1200, "actual count {:?}", s.pos.stops);
    for width in [1320.0, 1440.0, 1600.0] {
        h.size.x = width;
        paint(&mut h);
        let s = snapshot(&h.app).unwrap();
        full_count(&h, &s);
        let text = h.painted_text();
        assert!(text.iter().any(|v| v == &format!("0/{} decided", s.counts.photos)));
        assert!(!text.iter().any(|v| v.ends_with("photographs left") || v == "0%" || v == "Previous / next group" || v == "No recommendation shown"));
    }
}

#[test]
fn explicit_refresh_stays_in_header_without_stealing_photo_height() {
    let lib = SyntheticLibrary::with_photos("review-refresh-row", 6);
    let mut app = lib.app();
    let mut ids = app.session.visible_cloned();
    ids.sort_unstable();
    // Missing originals prevent an unrelated asynchronous visual grouping.
    for p in lib.paths() {
        std::fs::remove_file(p).unwrap();
    }
    app.run("stack.group", json!({"ids":&ids[..2],"top":ids[0],"collapsed":false})).unwrap();
    let mut h = Headless::new(app, [1600.0, 900.0], 1.0);
    h.view.ctx.enable_accesskit();
    h.app.run("view.cull", json!({"ids":ids})).unwrap();
    key(&mut h, "Enter");
    action(&mut h.app, "cull.go", json!({"photo":ids[0]}));
    paint(&mut h);
    assert_eq!(h.app.cull_view.mode, Mode::Stage);
    assert!(crate::control::widget_hit(&h.app, "cull:refresh-stacks").is_none());
    let before = snapshot(&h.app).unwrap();
    let before_top = h.app.canvas_rect.unwrap().top();
    let before_count = before.pos.stops;
    // A deliberate new manual group outside the current frozen group.
    h.app.run("stack.group", json!({"ids":&ids[2..4],"top":ids[2],"collapsed":false})).unwrap();
    h.app.session.catalog.apply(Op::SetFlag { id: ids[4], flag: Flag::Pick }).unwrap();
    paint(&mut h);
    let pending = snapshot(&h.app).unwrap();
    assert!(pending.stack_updates_ready);
    assert_eq!(pending.pos.stops, before_count, "never silently regroup");
    assert!((h.app.canvas_rect.unwrap().top() - before_top).abs() <= 1.0);
    for (w, height) in [(1025.0, 700.0), (1280.0, 800.0), (1600.0, 900.0)] {
        h.size = egui::vec2(w, height);
        paint(&mut h);
        let refresh = hit(&h, "cull:refresh-stacks");
        let back = hit(&h, "cull:back");
        assert!((refresh.center().y - back.center().y).abs() <= 5.0, "refresh must belong to header row");
        assert!(!h.painted_text().iter().any(|s| s == "Stack updates ready"));
        assert!(refresh.bottom() <= h.app.canvas_rect.unwrap().top() + 1.0);
    }
    let r = h.request("ui.clickWidget", json!({"id":"cull:refresh-stacks"}), WAIT);
    assert_eq!(r["ok"], true, "{r}");
    paint(&mut h);
    assert_eq!(snapshot(&h.app).unwrap().target.photo, before.target.photo);
    assert_eq!(snapshot(&h.app).unwrap().pos.stops, before_count - 1);
    assert_eq!(h.app.session.catalog.photo(PhotoId(ids[4].0)).unwrap().flag, Flag::Pick);
    assert!(crate::control::widget_hit(&h.app, "cull:refresh-stacks").is_none());
}

#[test]
fn wide_matching_pair_remains_visible_without_side_context() {
    use lightcraft_catalog::MediaKind;
    let lib = SyntheticLibrary::with_photos("wide-matching-pair", 2);
    let mut app = lib.app();
    let other = app.session.visible_cloned()[0];
    let dir = lib.paths()[0].parent().unwrap();
    let raw = app.session.catalog.alloc_photo_id();
    let jpg = app.session.catalog.alloc_photo_id();
    // Two independent, matching physical records; intentionally no pixels so
    // the actual wide Stage takes its no-side-context fallback.
    for (id, name, format, kind) in [(raw, "PAIR.NEF", "NEF", MediaKind::Raw), (jpg, "PAIR.JPG", "JPEG", MediaKind::Image)] {
        let capture = "2026-01-01T11:00:00";
        let mut p = Photo::new(id, Source::File { path: dir.join(name).to_string_lossy().into_owned() }, name, format, 6000, 4000, capture);
        p.kind = kind;
        p.captured = Some(capture.into());
        app.session.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
    }
    assert_eq!(app.session.catalog.companion_of(jpg), Some(raw));
    app.run("stack.group", json!({"ids":[other,raw],"top":other,"collapsed":false})).unwrap();
    let mut h = Headless::new(app, [1600.0, 900.0], 1.0);
    h.view.ctx.enable_accesskit();
    h.app.run("view.cull", json!({"ids":[other,raw,jpg]})).unwrap();
    key(&mut h, "Enter");
    action(&mut h.app, "cull.go", json!({"photo":raw.0}));
    paint(&mut h);
    assert_eq!(snapshot(&h.app).unwrap().target.photo, raw.0);
    assert_eq!(snapshot(&h.app).unwrap().frames.len(), 2);
    assert!(crate::control::widget_hit(&h.app, &format!("cull:frame:{}", jpg.0)).is_none());
    for width in [1320.0, 1440.0, 1600.0] {
        h.size.x = width;
        paint(&mut h);
        let pair = hit(&h, "cull:companions");
        let count = hit(&h, &format!("cull:stop:{}", snapshot(&h.app).unwrap().pos.stop));
        assert!(pair.right() < count.left() && (pair.center().y - count.center().y).abs() <= 4.0);
        let text = h.painted_text();
        assert_eq!(text.iter().filter(|t| t.as_str() == "RAW+JPEG/HEIF").count(), 1);
        let node_id = crate::control::widget_hit(&h.app, "cull:companions").unwrap().id.accesskit_id();
        let tree = craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).unwrap();
        assert!(tree.update().nodes.iter().any(|(id, node)| *id == node_id && node.label().is_some_and(|name| name.contains("One exposure"))));
    }
    for id in [raw, jpg] {
        assert_eq!(h.app.session.catalog.photo(id).unwrap().flag, Flag::None);
    }
}
