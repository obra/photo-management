//! The Stage collapses only a truly solitary exposure, never an actual
//! frozen stack (even if its scope shows just one frame), and leaves Reads,
//! stop navigation and exact physical decisions available.

use super::{Mode, Snapshot, Why};
use crate::{headless::Headless, state::ViewMode, tests::fixtures::SyntheticLibrary};
use lightcraft_catalog::{ColorLabel, Flag, PhotoId};
use serde_json::{Value, json};
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(20);

fn ask(h: &mut Headless, method: &str, params: Value) {
    let r = h.request(method, params, WAIT);
    assert_eq!(r["ok"], true, "{method}: {r}");
    assert!(h.settle(WAIT), "{method} did not settle");
}

fn key(h: &mut Headless, key: &str) {
    ask(h, "ui.key", json!({"key":key}));
}

fn go(h: &mut Headless, id: PhotoId) {
    super::action(&mut h.app, "cull.go", json!({"photo":id}));
    assert!(h.settle(WAIT));
    assert_eq!(super::snapshot(&h.app).unwrap().target.photo, id.0);
}

fn rect(h: &Headless, name: &str) -> egui::Rect {
    crate::control::widget_rect(&h.app, name).unwrap_or_else(|| panic!("missing actual widget {name}"))
}

fn marks(h: &Headless) -> Vec<(PhotoId, Flag, u8, Option<ColorLabel>)> {
    let mut m: Vec<_> = h.app.session.catalog.photos().map(|p| (p.id, p.flag, p.rating, p.label)).collect();
    m.sort_unstable_by_key(|x| x.0);
    m
}

fn frozen_partition(h: &Headless) -> Vec<Vec<u64>> {
    let stops = h.app.session.cull_run.as_ref().unwrap().run().stops();
    (0..stops.len()).map(|stop| stops.frames(stop).to_vec()).collect()
}

fn snapshot(h: &Headless) -> Snapshot {
    let s = super::snapshot(&h.app).expect("a frozen Stage");
    assert!(s.target.photo != 0);
    s
}

fn access_contains(h: &Headless, text: &str) -> bool {
    let tree = craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).expect("actual AccessKit tree enabled");
    tree.update().nodes.iter().any(|(_, n)| n.label().or(n.value()).is_some_and(|s| s.contains(text)))
}

fn assert_dock_controls(h: &Headless, stage: egui::Rect) {
    for name in ["cull:keep", "cull:skip", "cull:undo", "cull:scope", "cull:previous-stop", "cull:next-stop", "cull:stop:1", "cull:stop:2"] {
        let r = rect(h, name);
        assert!(r.is_positive() && r.top() >= stage.bottom() && r.right() <= h.size.x && r.bottom() <= h.size.y, "{name}: {r:?}");
    }
}

fn assert_no_stack_rail(h: &Headless, expected: PhotoId) {
    let s = snapshot(h);
    assert_eq!(h.app.cull_view.mode, Mode::Stage);
    assert_eq!(h.app.ui.view, ViewMode::Cull);
    assert_eq!((s.target.photo, s.why, s.hidden, s.bracket), (expected.0, Why::Single, 0, false));
    assert_eq!(s.frames.len(), 1);
    assert_eq!(s.frames[0].id, expected.0);
    assert_eq!(s.frame_name, h.app.session.catalog.photo(expected).unwrap().file_name);
    // A remembered/prefetched rectangle is not a remaining rail. Neither
    // painted text nor real hit registrations may claim a current stack.
    assert!(!h.painted_text().iter().any(|t| t == "CURRENT STACK"));
    assert!(!h.app.widgets.iter().any(|(name, _)| name.starts_with("cull:frame:")));
    assert!(!h.app.widget_hits.iter().any(|(name, _)| name.starts_with("cull:frame:")));
    assert!(h.painted_text().iter().any(|t| t.contains("Single exposure")), "truthful solitary exposure label");
    assert!(h.painted_text().iter().any(|t| t.contains(&s.frame_name)), "the current filename remains painted");
    assert!(access_contains(h, "Single exposure"));
    assert!(h.painted_text().iter().any(|t| t == "Faces") && h.app.cull_view.reads, "Reads remain open and explicit");
}

fn assert_group_rail(h: &Headless, shown: &[PhotoId], hidden: usize) {
    let s = snapshot(h);
    assert_eq!((s.why, s.hidden), (Why::ByHand, hidden));
    let mut actual: Vec<_> = s.frames.iter().map(|f| PhotoId(f.id)).collect();
    actual.sort_unstable();
    assert_eq!(actual, shown);
    let scope = format!("{} shown · {hidden} hidden", shown.len());
    let text = h.painted_text();
    if h.size.x >= 1320.0 && h.size.y >= 840.0 && hidden > 0 && h.app.cull_view.mode == Mode::Stage {
        assert!(text.iter().any(|v| v == &format!("{} shown", shown.len())) && text.iter().any(|v| v == &format!("{hidden} hidden")));
        assert!(access_contains(h, &scope));
    } else {
        assert!(text.iter().any(|t| t.contains(&scope)), "scope must remain visible even with one shown frame");
    }
    let stage = rect(h, "cull:stage");
    let mut previous: Option<egui::Rect> = None;
    for id in shown {
        let name = format!("cull:frame:{}", id.0);
        let r = rect(h, &name);
        let hit = crate::control::widget_hit(&h.app, &name).unwrap();
        assert!(r.is_positive() && hit.interact_rect.expand(1.0).contains_rect(r), "actual visible sibling frame {id:?}");
        assert!(r.top() >= stage.bottom() - 1.0, "sibling belongs below the stage");
        if let Some(prev) = previous {
            assert!((prev.center().y - r.center().y).abs() <= 2.0 && prev.right() <= r.left() + 1.0);
        }
        previous = Some(r);
        let tree = craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).unwrap();
        let node_id = hit.id.accesskit_id();
        assert!(tree.update().nodes.iter().any(|(key, n)| *key == node_id && n.role() == egui::accesskit::Role::ListItem));
    }
}

/// Single, two-member hand stack, single: all actual exposures share the same
/// authored 2:1 aspect, but their timestamps are a minute apart. The picked
/// sibling lets another test hide one actual frame without inventing a stack.
fn walk(tag: &str) -> (SyntheticLibrary, Headless, Vec<PhotoId>) {
    let lib = SyntheticLibrary::with_dimensions(tag, 4, [800, 400]);
    let mut app = lib.app();
    app.ui.settings.gpu = false;
    let mut ids = app.session.visible_cloned();
    ids.sort_unstable();
    app.run("stack.group", json!({"ids":&ids[1..3],"top":ids[1],"collapsed":false})).unwrap();
    app.run("photo.flag", json!({"id":ids[1],"flag":"pick"})).unwrap();
    app.run("photo.rate", json!({"id":ids[3],"rating":3})).unwrap();
    app.run("photo.label", json!({"id":ids[3],"label":"blue"})).unwrap();
    // Make the absence of the optional model deterministic without starting
    // a download. The real stored whole-photo read still exists.
    app.session.face_models_dir = Some(lib.paths()[0].parent().unwrap().join("models"));
    app.session.execute("reads.scan", &json!({"ids":[ids[0]],"wait":true})).unwrap();
    assert_eq!(app.session.execute("reads.of", &json!({"id":ids[0]})).unwrap()["faces"], "notAnalyzed");
    let mut h = Headless::new(app, [1440.0, 900.0], 1.0);
    h.view.ctx.enable_accesskit();
    h.app.run("view.cull", json!({"ids":ids})).unwrap();
    key(&mut h, "Enter");
    super::action(&mut h.app, "cull.scope", json!({"scope":"all"}));
    assert!(h.settle(WAIT));
    assert_eq!(frozen_partition(&h), vec![vec![ids[0].0], vec![ids[1].0, ids[2].0], vec![ids[3].0]]);
    (lib, h, ids)
}

#[test]
fn solitary_current_stop_in_a_multi_stop_run_keeps_adaptive_stage_and_group_has_no_left_rail() {
    let (_lib, mut h, ids) = walk("adaptive-stage-geometry");
    let physical = marks(&h);
    let selection = h.app.session.selection.clone();
    let partition = frozen_partition(&h);
    let serial = snapshot(&h).target.run;
    go(&mut h, ids[1]);
    for (width, height) in [(1440.0, 900.0), (1100.0, 700.0), (1025.0, 700.0)] {
        h.size = egui::vec2(width, height);
        assert!(h.settle(WAIT));
        assert_group_rail(&h, &ids[1..3], 0);
        let group_stage = rect(&h, "cull:stage");
        // Real keyboard movement from the hand stack to the preceding
        // solitary stop and back. The frozen run and Library selection stay put.
        key(&mut h, "Left");
        let solo_stage = rect(&h, "cull:stage");
        assert!(group_stage.width() >= width * 0.85, "new grouped stage defaults to full-width canvas: {group_stage:?}");
        assert!(solo_stage.width() >= width * 0.65, "existing singleton still lacks a duplicate left rail: {solo_stage:?}");
        assert!(!h.app.widgets.iter().any(|(id, _)| id.starts_with("cull:frame:")));
        assert!(solo_stage.height() >= group_stage.height() - 4.0, "singleton should not gain a sibling row");
        assert_no_stack_rail(&h, ids[0]);
        assert_dock_controls(&h, solo_stage);
        assert!(rect(&h, "cull:faceSetup").is_positive(), "optional face setup remains discoverable");
        if width == 1025.0 {
            // Actual displayed 2:1 photo, not merely extra matte. Previous
            // exact candidate was 633×316.5 with the redundant 140pt rail.
            let image = h.app.image_rect.expect("authored panorama displayed");
            assert!(image.width() >= 768.0 && image.height() >= 384.0, "{image:?}");
        }
        assert_eq!(snapshot(&h).target.run, serial);
        assert_eq!(h.app.session.selection, selection);
        assert_eq!(marks(&h), physical);
        key(&mut h, "Right");
        assert_group_rail(&h, &ids[1..3], 0);
        assert!((rect(&h, "cull:stage").width() - group_stage.width()).abs() <= 1.0);
        assert_eq!(frozen_partition(&h), partition);
    }
}

#[test]
fn solitary_stage_keeps_real_reads_setup_and_only_collapses_in_stage_mode() {
    let (_lib, mut h, ids) = walk("adaptive-stage-reads");
    go(&mut h, ids[0]);
    assert_no_stack_rail(&h, ids[0]);
    let target = snapshot(&h).target;
    let physical = marks(&h);
    let selection = h.app.session.selection.clone();
    // Optional Reads stay a real keyboard route, and their setup is the
    // existing native Settings path, never a silent install.
    key(&mut h, "/");
    assert!(!h.app.cull_view.reads);
    assert!(crate::control::widget_hit(&h.app, "cull:faceSetup").is_none());
    key(&mut h, "/");
    assert_no_stack_rail(&h, ids[0]);
    ask(&mut h, "ui.clickWidget", json!({"id":"cull:faceSetup"}));
    assert!(matches!(h.app.ui.dialog, Some(crate::state::Dialog::Settings { ref tab }) if tab == "models"));
    key(&mut h, "Escape");
    assert!(h.app.ui.dialog.is_none());
    // The change is deliberately Stage-only. Other existing modes retain
    // their actual rail (even when there is just one visible frame).
    for (shortcut, mode) in [("G", Mode::Grid), ("C", Mode::Compare), ("B", Mode::AB)] {
        key(&mut h, shortcut);
        assert_eq!(h.app.cull_view.mode, mode);
        assert!(rect(&h, &format!("cull:frame:{}", ids[0].0)).is_positive());
        assert!(h.painted_text().iter().any(|t| t == "CURRENT STACK"));
        key(&mut h, "Escape");
        assert_no_stack_rail(&h, ids[0]);
        assert_eq!(snapshot(&h).target, target);
    }
    assert_eq!(h.app.session.selection, selection);
    assert_eq!(marks(&h), physical);
}

#[test]
fn one_shown_frame_of_a_real_stack_keeps_hidden_scope_and_the_rail() {
    let (_lib, mut h, ids) = walk("adaptive-stage-hidden");
    go(&mut h, ids[2]);
    let physical = marks(&h);
    let selection = h.app.session.selection.clone();
    let partition = frozen_partition(&h);
    let serial = snapshot(&h).target.run;
    let all_stage = rect(&h, "cull:stage");
    super::action(&mut h.app, "cull.scope", json!({"scope":"undecided"}));
    assert!(h.settle(WAIT));
    go(&mut h, ids[2]);
    assert_group_rail(&h, &ids[2..3], 1);
    assert!(crate::control::widget_hit(&h.app, &format!("cull:frame:{}", ids[1].0)).is_none(), "hidden sibling is not a target");
    assert_eq!(rect(&h, "cull:stage").width(), all_stage.width(), "do not expand a filtered real stack");
    super::action(&mut h.app, "cull.scope", json!({"scope":"all"}));
    assert!(h.settle(WAIT));
    go(&mut h, ids[2]);
    assert_group_rail(&h, &ids[1..3], 0);
    assert_eq!(snapshot(&h).target.run, serial);
    assert_eq!(frozen_partition(&h), partition);
    assert_eq!(h.app.session.selection, selection);
    assert_eq!(marks(&h), physical);
}

#[test]
fn solitary_paired_exposure_keeps_exact_companion_file_inspection() {
    use lightcraft_catalog::{MediaKind, Op, Photo, Source};
    let lib = SyntheticLibrary::new("adaptive-stage-pair");
    let mut app = lib.app();
    let other = app.session.visible_cloned()[0];
    let dir = lib.paths()[0].parent().unwrap();
    let raw = app.session.catalog.alloc_photo_id();
    let jpg = app.session.catalog.alloc_photo_id();
    for (id, name, format, kind, flag) in
        [(raw, "PAIR.NEF", "NEF", MediaKind::Raw, Flag::Reject), (jpg, "PAIR.JPG", "JPEG", MediaKind::Image, Flag::Pick)]
    {
        let mut p =
            Photo::new(id, Source::File { path: dir.join(name).to_string_lossy().into_owned() }, name, format, 6000, 4000, "2026-01-01T11:00:00");
        p.kind = kind;
        p.captured = Some("2026-01-01T11:00:00".into());
        p.flag = flag;
        app.session.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
    }
    app.session.catalog.apply(Op::SetRating { id: jpg, rating: 3 }).unwrap();
    app.session.catalog.apply(Op::SetLabel { id: raw, label: Some(ColorLabel::Blue) }).unwrap();
    assert!(!app.session.catalog.settings().pairs, "legacy exact file actions independent");
    assert_eq!(app.session.catalog.companion_of(jpg), Some(raw));
    let mut h = Headless::new(app, [1280.0, 850.0], 1.0);
    h.view.ctx.enable_accesskit();
    h.app.run("view.cull", json!({"ids":[other,raw,jpg]})).unwrap();
    key(&mut h, "Enter");
    super::action(&mut h.app, "cull.scope", json!({"scope":"all"}));
    go(&mut h, raw);
    assert_no_stack_rail(&h, raw);
    assert_eq!(snapshot(&h).pos.stops, 2, "the paired exposure is one of two real stops");
    assert!(h.painted_text().iter().any(|t| t.contains("Mixed decisions")));
    assert!(h.painted_text().iter().any(|t| t.contains("Different decisions on companion files")));
    assert!(rect(&h, "cull:companions").is_positive());
    for id in [raw, jpg] {
        assert!(rect(&h, &format!("exposure:inspect:{}", id.0)).is_positive(), "both originals remain explicit real controls");
    }
    let physical = marks(&h);
    let serial = snapshot(&h).target.run;
    ask(&mut h, "ui.clickWidget", json!({"id":format!("exposure:inspect:{}", jpg.0)}));
    assert_eq!(h.app.ui.view, ViewMode::Detail);
    assert_eq!(h.app.session.active(), Some(jpg), "explicit inspection targets the physical JPEG");
    let run = h.app.session.cull_run.as_ref().unwrap();
    assert_eq!((run.serial, run.staged()), (serial, Some(raw.0)));
    assert_eq!(marks(&h), physical, "inspection changed no physical marks");
}

/// Removing the duplicate singleton thumbnail must not remove the current
/// exposure's decision/rating badge. A real painted dock label, with actual
/// glyph bounds and a spoken status/rating, replaces that lost information.
fn assert_single_decision_status(h: &Headless, decision: &str, stars: u8) {
    let stage = rect(h, "cull:stage");
    let star_text = format!("{stars}★");
    let star_words = format!("{stars} stars");
    let has_rating = |s: &str| s.replace(' ', "").contains(&star_text) || s.contains(&star_words);
    let shape = h.view.shapes.iter().find_map(|shape| match &shape.shape {
        egui::Shape::Text(t) if t.galley.text().contains(decision) && has_rating(t.galley.text()) => Some((t, shape.clip_rect)),
        _ => None,
    });
    let (text, clip) = shape.unwrap_or_else(|| panic!("missing painted current decision {decision} and {stars} stars: {:?}", h.painted_text()));
    // Label's text origin is the right edge under right-to-left layout.
    // Galley::rect includes that alignment offset; the actual glyph meshes
    // provide an independent tighter paint witness instead of assuming a
    // left-aligned origin.
    let bounds = text.galley.rect.translate(text.pos.to_vec2());
    let painted = text.visual_bounding_rect();
    assert!(
        painted.is_positive()
            && clip.expand(1.0).contains_rect(painted)
            && painted.left() >= 0.0
            && painted.right() <= h.size.x
            && painted.top() >= stage.bottom()
            && painted.bottom() <= h.size.y,
        "painted glyphs {painted:?} in {clip:?}, stage {stage:?}"
    );
    assert!(
        !text.galley.elided
            && bounds.is_positive()
            && bounds.left() >= 0.0
            && bounds.right() <= h.size.x
            && bounds.top() >= stage.bottom()
            && bounds.bottom() <= h.size.y
            && clip.expand(1.0).contains_rect(bounds),
        "current decision/rating must be visibly in the dock, not clipped: {bounds:?} in {clip:?}, stage {stage:?}"
    );
    let tree = craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).expect("actual AccessKit tree");
    assert!(
        tree.update().nodes.iter().any(|(_, n)| n.label().or(n.value()).is_some_and(|s| s.contains(decision) && s.contains(&star_words))),
        "one actual accessible current exposure label must speak {decision}, {star_words}"
    );
}

#[test]
fn solitary_stage_preserves_current_decision_and_rating_without_the_thumbnail() {
    let lib = SyntheticLibrary::with_photos("adaptive-stage-status", 4);
    let mut app = lib.app();
    let mut ids = app.session.visible_cloned();
    ids.sort_unstable();
    app.run("photo.flag", json!({"id":ids[0],"flag":"pick"})).unwrap();
    app.run("photo.flag", json!({"id":ids[1],"flag":"reject"})).unwrap();
    for (&id, rating) in ids.iter().zip([2, 3, 4, 5]) {
        app.run("photo.rate", json!({"id":id,"rating":rating})).unwrap();
    }
    let mut h = Headless::new(app, [1440.0, 900.0], 1.0);
    h.view.ctx.enable_accesskit();
    h.app.run("view.cull", json!({"ids":ids})).unwrap();
    key(&mut h, "Enter");
    super::action(&mut h.app, "cull.scope", json!({"scope":"all"}));
    go(&mut h, ids[2]);
    let physical = marks(&h);
    let selection = h.app.session.selection.clone();
    let partition = frozen_partition(&h);
    let serial = snapshot(&h).target.run;
    assert_eq!(partition, ids.iter().map(|id| vec![id.0]).collect::<Vec<_>>());
    // Space is the real keyboard skip, not a fabricated flag. Revisiting it
    // must display "Skipped", distinct from an ordinary undecided exposure.
    key(&mut h, "Space");
    go(&mut h, ids[2]);
    assert!(snapshot(&h).frames[0].skipped);
    for (width, height) in [(1440.0, 900.0), (1100.0, 700.0), (1025.0, 700.0)] {
        h.size = egui::vec2(width, height);
        for (id, decision, stars) in [(ids[0], "Picked", 2), (ids[1], "Rejected", 3), (ids[2], "Skipped", 4), (ids[3], "Undecided", 5)] {
            go(&mut h, id);
            assert_no_stack_rail(&h, id);
            assert_single_decision_status(&h, decision, stars);
            assert_eq!(snapshot(&h).target.run, serial);
            assert_eq!(marks(&h), physical, "navigation/skip leaves physical flags and ratings alone");
        }
    }
    assert_eq!(h.app.session.selection, selection);
    assert_eq!(frozen_partition(&h), partition);
}

// Grouped Stage worktable: the architect's current-group filmstrip is not
// the older whole-sitting stop carousel. Exercise actual painted pictures,
// real pointer/keyboard controls and the frozen decision scope.
fn grouped_worktable(tag: &str) -> (SyntheticLibrary, Headless, Vec<PhotoId>) {
    grouped_worktable_dimensions(tag, [960, 640])
}

fn grouped_worktable_dimensions(tag: &str, dimensions: [usize; 2]) -> (SyntheticLibrary, Headless, Vec<PhotoId>) {
    let lib = SyntheticLibrary::with_dimensions(tag, 8, dimensions);
    let mut app = lib.app();
    app.ui.settings.gpu = false;
    let mut ids = app.session.visible_cloned();
    ids.sort_unstable();
    app.run("stack.group", json!({"ids":&ids[1..7],"top":ids[1],"collapsed":false})).unwrap();
    app.run("photo.flag", json!({"id":ids[1],"flag":"pick"})).unwrap();
    app.run("photo.flag", json!({"id":ids[6],"flag":"reject"})).unwrap();
    app.run("photo.rate", json!({"id":ids[3],"rating":3})).unwrap();
    app.run("photo.label", json!({"id":ids[3],"label":"blue"})).unwrap();
    // A deterministic missing optional face model. Real whole-photo reads
    // exist, but face setup remains a deliberate Settings action.
    app.session.face_models_dir = Some(lib.paths()[0].parent().unwrap().join("models"));
    app.session.execute("reads.scan", &json!({"ids":[ids[3]],"wait":true})).unwrap();
    assert_eq!(app.session.execute("reads.of", &json!({"id":ids[3]})).unwrap()["faces"], "notAnalyzed");
    let mut h = Headless::new(app, [1440.0, 900.0], 1.0);
    h.view.ctx.enable_accesskit();
    h.app.run("view.cull", json!({"ids":ids})).unwrap();
    key(&mut h, "Enter");
    super::action(&mut h.app, "cull.scope", json!({"scope":"all"}));
    super::action(&mut h.app, "cull.option", json!({"landOnBest":false}));
    go(&mut h, ids[3]);
    assert_eq!(frozen_partition(&h), vec![vec![ids[0].0], ids[1..7].iter().map(|id| id.0).collect(), vec![ids[7].0]]);
    if h.app.cull_view.reads {
        key(&mut h, "/");
    }
    assert!(!h.app.cull_view.reads);
    (lib, h, ids)
}

fn real_worktable_hit(h: &Headless, name: &str) -> egui::Rect {
    let r = rect(h, name);
    let hit = crate::control::widget_hit(&h.app, name).unwrap_or_else(|| panic!("missing real worktable hit {name}"));
    assert!(
        r.is_positive() && r.left() >= 0.0 && r.top() >= 0.0 && r.right() <= h.size.x + 1.0 && r.bottom() <= h.size.y + 1.0,
        "{name} outside viewport: {r:?}"
    );
    assert!(hit.enabled && hit.interact_rect.expand(1.0).contains_rect(r), "{name} is clipped or disabled: {r:?} / {:?}", hit.interact_rect);
    assert!(crate::control::widget_target_visible(&h.view.ctx, Some(hit), r.center()), "{name} has no real visible pointer target");
    r
}

fn worktable_frame_access(h: &Headless, id: PhotoId, selected: bool) {
    let name = format!("cull:frame:{}", id.0);
    let hit = crate::control::widget_hit(&h.app, &name).expect("registered real sibling response");
    let tree = craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).expect("AccessKit enabled");
    let node = tree.update().nodes.iter().find(|(key, _)| *key == hit.id.accesskit_id()).expect("actual sibling node").1.clone();
    let filename = &h.app.session.catalog.photo(id).unwrap().file_name;
    let s = snapshot(h);
    let f = s.frames.iter().find(|frame| frame.id == id.0).unwrap();
    assert_eq!(node.role(), egui::accesskit::Role::ListItem);
    assert_eq!(node.is_selected(), Some(selected));
    assert!(node.label().is_some_and(|label| label.contains(filename) && label.contains(super::frame_decision(f))), "{node:?}");
}

fn assert_whole_horizontal_siblings(h: &Headless, shown: &[PhotoId], hidden: usize) {
    let s = snapshot(h);
    assert_eq!(s.frames.iter().map(|f| f.id).collect::<Vec<_>>(), shown.iter().map(|id| id.0).collect::<Vec<_>>());
    assert_eq!(s.hidden, hidden);
    let stage = rect(h, "cull:stage");
    let keep = real_worktable_hit(h, "cull:keep");
    assert!((38.0..=42.0).contains(&keep.height()), "one real 40pt primary action, {keep:?}");
    let cards: Vec<_> = shown.iter().map(|id| real_worktable_hit(h, &format!("cull:frame:{}", id.0))).collect();
    assert!(!cards.is_empty());
    for (id, card) in shown.iter().zip(&cards) {
        assert!(card.top() >= stage.bottom() - 1.0 && card.bottom() <= keep.top() + 1.0, "sibling is not in a strip above Keep: {card:?}");
        assert!(card.width() >= 74.0 && card.height() >= 48.0, "meaningful preview target: {card:?}");
        assert!((card.center().y - cards[0].center().y).abs() <= 2.0, "one horizontal row, not the old vertical rail");
        worktable_frame_access(h, *id, s.target.photo == id.0);
    }
    assert!(cards.windows(2).all(|pair| pair[0].right() <= pair[1].left() + 1.0), "capture-order siblings overlap: {cards:?}");
    let real_ids = h.app.widgets.iter().filter(|(id, _)| id.starts_with("cull:frame:")).count();
    assert_eq!(real_ids, shown.len(), "one actual response per shown sibling, not dual rails or physical companion thumbnails");
    // Prev/next are group navigation, not sibling navigation. One compact
    // current-group button is acceptable; full representative stop cards
    // must not consume a second photographic strip in grouped Stage.
    for name in ["cull:previous-stop", "cull:next-stop", "cull:scope", "cull:auto"] {
        let nav = real_worktable_hit(h, name);
        if h.size.x >= 1320.0 && h.size.y >= 840.0 {
            assert!(
                nav.top() >= stage.bottom() && nav.bottom() <= keep.top() - 1.0,
                "wide navigation belongs beside the strip above the decision band: {name} {nav:?}"
            );
            if name == "cull:scope" {
                assert!(nav.right() <= cards[0].left(), "wide scope must occupy the left matte");
            } else {
                assert!(nav.left() >= cards.last().unwrap().right(), "wide group controls must occupy the right matte");
            }
        } else {
            assert!(nav.top() >= keep.bottom() - 1.0, "compact navigation stays below Keep: {name} {nav:?}");
        }
        assert!(cards.iter().all(|card| !nav.intersects(*card)), "group navigator overlaps a sibling: {nav:?}");
    }
    for name in ["cull:skip", "cull:undo", "cull:reads-toggle"] {
        let action = real_worktable_hit(h, name);
        let contextual = name == "cull:reads-toggle" && h.size.x >= 1320.0 && h.size.y >= 840.0 && action.top() < stage.bottom();
        if contextual {
            assert!(!action.intersects(h.app.image_rect.expect("actual fitted photo")) && action.left() >= h.size.x - 244.0);
        } else {
            assert!(action.top() >= cards[0].bottom() - 1.0, "{name} overlaps the sibling strip: {action:?}");
        }
    }
    let groups: Vec<_> = h.app.widgets.iter().filter(|(id, _)| id.starts_with("cull:stop:")).collect();
    assert!(groups.len() <= 1 && groups.iter().all(|(_, r)| r.height() < 44.0), "a second stop-thumbnail strip remains: {groups:?}");
    assert_worktable_scope_visibility(h, shown.len(), hidden, stage);
}

fn assert_worktable_scope_visibility(h: &Headless, shown: usize, hidden: usize, stage: egui::Rect) {
    let scope = format!("{shown} shown · {hidden} hidden");
    let text = h.painted_text();
    let wide = h.size.x >= 1320.0 && h.size.y >= 840.0;
    let contextual = wide && real_worktable_hit(h, "cull:reads-toggle").top() < stage.bottom();
    if contextual {
        let visible = format!("OF {shown} SHOWN");
        assert!(text.iter().any(|v| v.contains(&visible)), "actual side frame context supplies shown count");
        if hidden > 0 {
            assert!(text.iter().any(|v| v == &format!("{hidden} hidden")));
        }
    } else if wide && hidden > 0 {
        let count = format!("{hidden} hidden");
        assert!(
            text.iter().any(|v| v == &format!("{shown} shown")) && text.iter().any(|v| v == &count),
            "real wide hidden card supplies the omitted count without duplicate prose"
        );
    } else {
        assert!(text.iter().any(|v| v.contains(&scope)), "exact group visibility is still painted");
    }
    assert!(access_contains(h, &scope), "exact group scope remains accessible");
}

#[test]
fn grouped_worktable_has_one_horizontal_six_frame_strip_and_distinct_group_navigation() {
    let (_lib, mut h, ids) = grouped_worktable("worktable-six-siblings");
    let physical = marks(&h);
    let selection = h.app.session.selection.clone();
    let partition = frozen_partition(&h);
    let serial = snapshot(&h).target.run;
    for (width, height) in [(1440.0, 900.0), (1100.0, 700.0), (1025.0, 700.0)] {
        h.size = egui::vec2(width, height);
        go(&mut h, ids[3]);
        assert_whole_horizontal_siblings(&h, &ids[1..7], 0);
        let photo = h.app.image_rect.expect("actual 3:2 stage image painted");
        assert!((photo.center().x - width * 0.5).abs() <= 2.0, "{width}: stable worktable center {photo:?}");
        assert!((photo.width() / photo.height() - 1.5).abs() <= 0.02, "aspect unchanged: {photo:?}");
        let (min_w, min_h) = match width as u32 {
            1440 => (884.0, 589.0),
            1100 => (636.0, 424.0),
            _ => (633.0, 422.0),
        };
        assert!(photo.width() >= min_w - 2.0 && photo.height() >= min_h - 2.0, "{width}: actual fitted photo regressed {photo:?}");
        ask(&mut h, "ui.clickWidget", json!({"id":format!("cull:frame:{}", ids[4].0)}));
        assert_eq!(snapshot(&h).target.photo, ids[4].0);
        key(&mut h, "Down");
        assert_eq!(snapshot(&h).target.photo, ids[5].0, "Down walks siblings, not groups");
        key(&mut h, "Up");
        assert_eq!(snapshot(&h).target.photo, ids[4].0);
        ask(&mut h, "ui.clickWidget", json!({"id":"cull:previous-stop"}));
        assert_eq!(snapshot(&h).target.photo, ids[0].0, "previous group is separate");
        key(&mut h, "Right");
        assert_eq!(snapshot(&h).pos.stop, 2, "Right returns to the actual group");
        go(&mut h, ids[3]);
        ask(&mut h, "ui.clickWidget", json!({"id":"cull:next-stop"}));
        assert_eq!(snapshot(&h).target.photo, ids[7].0, "next group is separate");
        go(&mut h, ids[3]);
        assert_eq!(snapshot(&h).target.run, serial);
        assert_eq!(h.app.session.selection, selection);
        assert_eq!(frozen_partition(&h), partition);
        assert_eq!(marks(&h), physical, "navigation and resizing do not decide");
    }
}

/// Match the actual compact 1025×700 grouped Reads witness: four authored
/// photographs, a three-frame manual group, valid rendered pixels, and a
/// deterministic missing optional face detector. No user originals or model.
fn compact_reads_fit_fixture(tag: &str, dimensions: [usize; 2]) -> (SyntheticLibrary, Headless, Vec<PhotoId>) {
    let lib = SyntheticLibrary::with_dimensions(tag, 4, dimensions);
    let mut app = lib.app();
    app.ui.settings.gpu = false;
    let mut ids = app.session.visible_cloned();
    ids.sort_unstable();
    let models = lib.paths()[0].parent().unwrap().join("models");
    let h = compact_reads_fit_host(app, &ids, models, &ids[1..2]);
    (lib, h, ids)
}

fn compact_reads_fit_host(mut app: crate::LightcraftApp, ids: &[PhotoId], models: std::path::PathBuf, scan_ids: &[PhotoId]) -> Headless {
    app.run("stack.group", json!({"ids":&ids[..3],"top":ids[0],"collapsed":false})).unwrap();
    app.run("photo.flag", json!({"id":ids[0],"flag":"reject"})).unwrap();
    app.run("photo.flag", json!({"id":ids[1],"flag":"pick"})).unwrap();
    app.run("photo.rate", json!({"ids":&ids[..2],"rating":1})).unwrap();
    app.session.face_models_dir = Some(models);
    app.session.execute("reads.scan", &json!({"ids":scan_ids,"wait":true})).unwrap();
    assert_eq!(app.session.execute("reads.of", &json!({"id":ids[1]})).unwrap()["faces"], "notAnalyzed");
    let mut h = Headless::new(app, [1025.0, 700.0], 1.0);
    h.view.ctx.enable_accesskit();
    h.app.run("view.cull", json!({"ids":ids})).unwrap();
    // Prepare the exact A cursor while still in Start, before any real Stage
    // body can acknowledge a different frame. Enter remains actual host input.
    super::action(&mut h.app, "cull.scope", json!({"scope":"all"}));
    super::action(&mut h.app, "cull.go", json!({"photo":ids[1]}));
    assert_eq!(h.app.cull_view.mode, Mode::Start);
    assert_eq!(snapshot(&h).target.photo, ids[1].0);
    key(&mut h, "Enter");
    settle_compact_fit_photo(&mut h, ids[1]);
    assert_eq!(h.app.cull_view.mode, Mode::Stage);
    assert!(!h.app.cull_view.reads && !h.app.cull_view.zoom);
    assert_eq!(snapshot(&h).frames.len(), 3);
    assert_group_rail(&h, &ids[..3], 0);
    h
}

// Wait for the real accepted current frame, never a cached placeholder or
// an earlier owner's geometry. This is identical to the readiness gate used
// in the native responsive Stage dock tests.
fn await_compact_fit_owner(h: &mut Headless, id: PhotoId) {
    let target = snapshot(h).target;
    assert_eq!(target.photo, id.0);
    assert!(h.step_until(WAIT, |h| {
        h.app.cull_view.displayed_ready
            && h.app.cull_view.displayed == Some(target)
            && h.app.loupe_shown == Some((id, "Cull"))
            && h.app.session.cull_seen_decision(id)
    }));
    compact_fit_ready_photo(h);
}

fn settle_compact_fit_photo(h: &mut Headless, id: PhotoId) {
    await_compact_fit_owner(h, id);
    assert!(h.settle(WAIT));
    compact_fit_ready_photo(h);
}

fn compact_fit_ready_photo(h: &Headless) -> egui::Rect {
    let target = snapshot(h).target;
    assert!(h.app.cull_view.displayed_ready, "actual Stage paint must be decision-ready");
    assert_eq!(h.app.cull_view.displayed, Some(target), "fit must refer to the exact painted target");
    assert!(h.app.session.cull_seen_decision(PhotoId(target.photo)), "exact physical frame must already be observed at decision quality");
    assert_eq!(h.app.loupe_shown, Some((PhotoId(target.photo), "Cull")), "actual fitted texture belongs to the accepted frame");
    let photo = h.app.image_rect.expect("actual decision-quality Stage photo painted");
    let stage = rect(h, "cull:stage");
    assert_eq!(h.app.canvas_rect, Some(stage), "the completed Stage canvas and registry agree");
    assert!(stage.expand(0.5).contains_rect(photo), "actual photo must be inside its own Stage canvas");
    photo
}

fn compact_fit_geometry_near(a: egui::Rect, b: egui::Rect) -> bool {
    (a.min - b.min).length() <= 1.5 && (a.max - b.max).length() <= 1.5
}

fn compact_fit_read_disclosure_preserves_plan(h: &mut Headless, before: &Value, undo: &Value, physical: &[(PhotoId, Flag, u8, Option<ColorLabel>)]) {
    let state = h.app.run("cull.state", json!({})).unwrap();
    for key in ["run", "photo", "place", "frames", "plan", "scope", "decisionSeen"] {
        assert_eq!(&before[key], &state[key], "geometry must not change review authority {key}");
    }
    assert_eq!(h.app.run("cull.undoLastInfo", json!({})).unwrap(), *undo);
    assert_eq!(marks(h), physical);
    assert!(h.app.session.catalog.photos().all(|p| !p.deleted));
}

/// Verify the actual opened 3:2 fit and the minimum one-sided extension.
fn assert_compact_landscape_open_fit(h: &Headless, closed: egui::Rect, closed_stage: egui::Rect, old_symmetric_width: f32, old_fit_area: f32) {
    assert!(h.app.cull_view.reads && !h.app.cull_view.zoom);
    let opened = compact_fit_ready_photo(h);
    let opened_stage = rect(h, "cull:stage");
    let setup = real_worktable_hit(h, "cull:faceSetup");
    assert!(access_contains(h, "Faces"));
    assert!(!setup.intersects(opened));
    assert!(opened_stage.right() <= h.size.x - 200.0 - 10.0 + 1.0, "right drawer retains its own input space");
    assert!(
        (opened.width() - closed.width()).abs() <= 2.0 && (opened.height() - closed.height()).abs() <= 2.0,
        "recover actual photo size with only right drawer reserved: {closed:?} -> {opened:?}"
    );
    assert!((opened.width() / opened.height() - 1.5).abs() < 0.02);
    assert!(opened.width() * opened.height() > old_fit_area * 1.10, "must recover image, not just matte");
    let extension = closed.width() - old_symmetric_width;
    let expected_stage =
        egui::Rect::from_min_max(closed_stage.left_top() + egui::vec2(200.0 - extension, 0.0), closed_stage.right_bottom() - egui::vec2(200.0, 0.0));
    assert!(
        (opened_stage.left() - expected_stage.left()).abs() <= 2.0 && (opened_stage.right() - expected_stage.right()).abs() <= 1.0,
        "only the needed left matte may change; preserve the existing right drawer reserve: {opened_stage:?}, expected {expected_stage:?}"
    );
    let necessary_shift = extension * 0.5;
    assert!(
        opened.center().x <= closed.center().x + 1.0 && (opened.center().x - closed.center().x).abs() <= necessary_shift + 2.0,
        "reclaim only enough left matte for the actual fit, do not unnecessarily shift the photo"
    );
    assert!(
        ((closed.center().x - opened.center().x) - necessary_shift).abs() <= 2.0,
        "actual fit must use the minimum lateral shift, expected {necessary_shift}: {closed:?} -> {opened:?}"
    );
    assert!((opened_stage.top() - closed_stage.top()).abs() <= 1.0 && (opened_stage.bottom() - closed_stage.bottom()).abs() <= 1.0);
}

#[test]
fn compact_grouped_reads_uses_only_needed_empty_matte_to_preserve_photo_fit() {
    let (_lib, mut h, ids) = compact_reads_fit_fixture("compact-reads-preserve-three-two", [960, 640]);
    let closed = compact_fit_ready_photo(&h);
    let closed_stage = rect(&h, "cull:stage");
    let selection = h.app.session.selection.clone();
    let physical = marks(&h);
    assert_eq!(
        physical,
        vec![(ids[0], Flag::Reject, 1, None), (ids[1], Flag::Pick, 1, None), (ids[2], Flag::None, 0, None), (ids[3], Flag::None, 0, None)],
        "fixture has exact nontrivial physical marks and ratings before any disclosure"
    );
    let state = h.app.run("cull.state", json!({})).unwrap();
    let undo = h.app.run("cull.undoLastInfo", json!({})).unwrap();
    assert_eq!(state["decisionSeen"], true);
    assert!(!undo["available"].as_bool().unwrap(), "disclosure must not create a culling receipt");
    assert!((closed.width() / closed.height() - 1.5).abs() < 0.02);
    assert!((closed.center().x - 512.5).abs() < 2.0);
    let keep = real_worktable_hit(&h, "cull:keep");
    let read_toggle = real_worktable_hit(&h, "cull:reads-toggle");
    let cards: Vec<_> = ids[..3].iter().map(|id| real_worktable_hit(&h, &format!("cull:frame:{}", id.0))).collect();

    // The genuine compact drawer is 200pt and has no corresponding context
    // controls on the left. Its old symmetrical stage loses 400pt in total.
    // This 3:2 fixture fits entirely even with only the right drawer reserved.
    let old_symmetric_width = closed_stage.width() - 400.0;
    let old_fit_area = old_symmetric_width * (old_symmetric_width / 1.5);
    assert!(
        closed.width() > old_symmetric_width + 20.0 && closed.width() < closed_stage.width() - 200.0 - 4.0,
        "fixture must have recoverable image loss, not only unused matte: {closed:?}, {closed_stage:?}"
    );
    assert!(
        closed.width() * closed.height() > old_fit_area * 1.10,
        "fixture must offer more than a 10% genuine fitted-image area recovery before opening Reads"
    );
    ask(&mut h, "ui.clickWidget", json!({"id":"cull:reads-toggle"}));
    assert_compact_landscape_open_fit(&h, closed, closed_stage, old_symmetric_width, old_fit_area);
    assert!(compact_fit_geometry_near(keep, real_worktable_hit(&h, "cull:keep")));
    assert!(compact_fit_geometry_near(read_toggle, real_worktable_hit(&h, "cull:reads-toggle")));
    for (i, id) in ids[..3].iter().enumerate() {
        assert!(compact_fit_geometry_near(cards[i], real_worktable_hit(&h, &format!("cull:frame:{}", id.0))));
    }
    assert_group_rail(&h, &ids[..3], 0);
    compact_fit_read_disclosure_preserves_plan(&mut h, &state, &undo, &physical);
    assert_eq!(h.app.session.selection, selection);

    // Close via the established keyboard route; the original full canvas,
    // centre and all exact decision readiness return without a new action.
    key(&mut h, "/");
    assert!(!h.app.cull_view.reads && !h.app.cull_view.zoom);
    assert!(compact_fit_geometry_near(closed, compact_fit_ready_photo(&h)));
    assert!(compact_fit_geometry_near(closed_stage, rect(&h, "cull:stage")));
    assert!(crate::control::widget_hit(&h.app, "cull:faceSetup").is_none());
    compact_fit_read_disclosure_preserves_plan(&mut h, &state, &undo, &physical);
    assert_eq!(h.app.session.selection, selection);
}

#[test]
fn compact_grouped_reads_keeps_height_limited_portrait_centered() {
    let (_lib, mut h, ids) = compact_reads_fit_fixture("compact-reads-centered-portrait", [640, 960]);
    let closed = compact_fit_ready_photo(&h);
    let closed_stage = rect(&h, "cull:stage");
    let selection = h.app.session.selection.clone();
    let physical = marks(&h);
    let state = h.app.run("cull.state", json!({})).unwrap();
    let undo = h.app.run("cull.undoLastInfo", json!({})).unwrap();
    assert_eq!(state["decisionSeen"], true);
    assert!((closed.width() / closed.height() - 2.0 / 3.0).abs() < 0.02);
    assert!(closed.width() < closed_stage.width() - 400.0 - 20.0, "portrait fits existing symmetrical matte");
    let keep = real_worktable_hit(&h, "cull:keep");
    let read_toggle = real_worktable_hit(&h, "cull:reads-toggle");
    let cards: Vec<_> = ids[..3].iter().map(|id| real_worktable_hit(&h, &format!("cull:frame:{}", id.0))).collect();
    ask(&mut h, "ui.clickWidget", json!({"id":"cull:reads-toggle"}));
    assert!(h.app.cull_view.reads && !h.app.cull_view.zoom);
    let open = compact_fit_ready_photo(&h);
    assert!(compact_fit_geometry_near(closed, open), "no lateral photo shift without a fit gain: {closed:?} -> {open:?}");
    assert!(!real_worktable_hit(&h, "cull:faceSetup").intersects(open));
    assert!(access_contains(&h, "Faces"));
    let opened_stage = rect(&h, "cull:stage");
    assert!(
        compact_fit_geometry_near(opened_stage, closed_stage.shrink2(egui::vec2(200.0, 0.0))),
        "height-limited portrait must retain the existing centered canvas and right drawer reserve"
    );
    assert!(compact_fit_geometry_near(keep, real_worktable_hit(&h, "cull:keep")));
    assert!(compact_fit_geometry_near(read_toggle, real_worktable_hit(&h, "cull:reads-toggle")));
    for (i, id) in ids[..3].iter().enumerate() {
        assert!(compact_fit_geometry_near(cards[i], real_worktable_hit(&h, &format!("cull:frame:{}", id.0))));
    }
    assert_group_rail(&h, &ids[..3], 0);
    compact_fit_read_disclosure_preserves_plan(&mut h, &state, &undo, &physical);
    assert_eq!(h.app.session.selection, selection);
}

// Force a late discard only on an actual pointer-release pass. The
// replacement pass must belong to that same host frame. Like the existing
// grid-badge regression, this exercises the host's real end-pass boundary,
// not an invented call to a product geometry helper.
type CompactFitFlag = std::sync::Arc<std::sync::atomic::AtomicBool>;

fn compact_fit_late_release_witness(h: &mut Headless) -> (CompactFitFlag, CompactFitFlag) {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    };
    let armed = Arc::new(AtomicBool::new(false));
    let requested = armed.clone();
    let discarded_frame = Arc::new(AtomicU64::new(0));
    let witness = discarded_frame.clone();
    let replayed = Arc::new(AtomicBool::new(false));
    let its_replay = replayed.clone();
    h.view.ctx.options_mut(|o| o.max_passes = std::num::NonZeroUsize::new(4).unwrap());
    h.view.ctx.on_end_pass(
        "compact Reads fit late release discard",
        Arc::new(move |ui| {
            let ctx = ui.ctx();
            let frame = ctx.cumulative_frame_nr() + 1;
            if witness.load(Ordering::SeqCst) == frame {
                its_replay.store(true, Ordering::SeqCst);
            }
            if ctx.input(|i| i.pointer.any_released())
                && !ctx.will_discard()
                && ctx.current_pass_index() + 1 < ctx.options(|o| o.max_passes.get())
                && requested.swap(false, Ordering::SeqCst)
            {
                witness.store(frame, Ordering::SeqCst);
                ctx.request_discard("actual compact Reads Stage release late discard");
            }
        }),
    );
    (armed, replayed)
}

// A fit improvement must not jump back to the old centered matte on
// every real pointer press/drag/release or a wheel inside the Reads drawer.
// Baseline centered fit should pass this stability test; the separate
// minimum-extension test requires the improved geometry.
#[test]
fn compact_grouped_reads_fit_does_not_jump_during_photo_or_drawer_input() {
    let (_lib, mut h, _ids) = compact_reads_fit_fixture("compact-reads-input-stability", [960, 640]);
    ask(&mut h, "ui.clickWidget", json!({"id":"cull:reads-toggle"}));
    let opened = compact_fit_ready_photo(&h);
    let stage = rect(&h, "cull:stage");
    let physical = marks(&h);
    let state = h.app.run("cull.state", json!({})).unwrap();
    let undo = h.app.run("cull.undoLastInfo", json!({})).unwrap();
    let selection = h.app.session.selection.clone();
    let stable = |h: &Headless| {
        assert!(h.app.cull_view.reads && !h.app.cull_view.zoom);
        assert!(compact_fit_geometry_near(opened, compact_fit_ready_photo(h)), "actual fit jumped during real input");
        assert!(compact_fit_geometry_near(stage, rect(h, "cull:stage")), "actual Stage hit region jumped during real input");
    };

    // Actual pointer press, held frame, dragged movement and release, not
    // an action helper which settles away the transient paint.
    let (discard, replayed) = compact_fit_late_release_witness(&mut h);
    let start = opened.center();
    let end = start + egui::vec2(24.0, 0.0);
    h.events.push(egui::Event::PointerMoved(start));
    h.events.push(egui::Event::PointerButton { pos: start, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
    h.step();
    stable(&h);
    h.step();
    stable(&h);
    h.events.push(egui::Event::PointerMoved(end));
    h.step();
    stable(&h);
    use std::sync::atomic::Ordering;
    discard.store(true, Ordering::SeqCst);
    h.events.push(egui::Event::PointerButton { pos: end, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
    h.step();
    assert!(!discard.load(Ordering::SeqCst) && replayed.load(Ordering::SeqCst), "real release and same-frame late discarded retry must execute");
    stable(&h);
    h.step();
    stable(&h);

    let drawer = real_worktable_hit(&h, "cull:faceSetup");
    assert!(!drawer.intersects(stage));
    h.events.push(egui::Event::PointerMoved(drawer.center()));
    h.events.push(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -72.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: egui::Modifiers::NONE,
    });
    h.step();
    stable(&h);
    h.step();
    stable(&h);
    assert!(h.settle(WAIT));
    stable(&h);
    // A real compact More popup must neither acquire the Stage fit nor
    // disarm the already established geometry. Closing it returns the same
    // exact image and drawer to their ordinary input ownership.
    assert!(!egui::Popup::is_any_open(&h.view.ctx));
    ask(&mut h, "ui.clickWidget", json!({"id":"cull:more"}));
    h.step();
    assert!(egui::Popup::is_any_open(&h.view.ctx));
    stable(&h);
    ask(&mut h, "ui.click", json!({"x":100,"y":350}));
    assert!(!egui::Popup::is_any_open(&h.view.ctx));
    stable(&h);
    compact_fit_read_disclosure_preserves_plan(&mut h, &state, &undo, &physical);
    assert_eq!(h.app.session.selection, selection);
}

fn compact_fit_sibling_pointer(h: &mut Headless, id: PhotoId, discard: Option<&std::sync::atomic::AtomicBool>) {
    let before = snapshot(h).target;
    let name = format!("cull:frame:{}", id.0);
    let at = real_worktable_hit(h, &name).center();
    let pointer = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    h.events.extend([egui::Event::PointerMoved(at), pointer(true)]);
    h.step();
    assert_eq!(snapshot(h).target, before, "press alone must not retarget the exact accepted body");
    if let Some(discard) = discard {
        discard.store(true, std::sync::atomic::Ordering::SeqCst);
    }
    h.events.extend([egui::Event::PointerMoved(at), pointer(false)]);
    h.step();
    assert_eq!(snapshot(h).target.photo, id.0, "real sibling release targets the exact frame");
}

/// Allow only B's real, ordinary survey presentation receipt to differ.
fn compact_fit_witness_portrait_ack(h: &mut Headless, tall: PhotoId, b_index: usize, state: &Value) -> Value {
    assert!(h.settle(WAIT));
    assert!(h.app.session.cull_seen_stamp(tall).is_some(), "prewarmed ordinary B exposes the durable exact survey receipt");
    let b_state = h.app.run("cull.state", json!({})).unwrap();
    assert_eq!(b_state["photo"], tall.0);
    assert_eq!(b_state["decisionSeen"], true);
    let witnessed = &b_state["frames"][b_index];
    for key in ["id", "flag", "skipped"] {
        assert_eq!(witnessed[key], state["frames"][b_index][key], "B's observed row must retain {key}");
    }
    assert_eq!(witnessed["seen"], true);
    assert_eq!(witnessed["decisionSeen"], true);
    // Exactly the actual witnessed B acknowledgment may differ on return to
    // A. All remaining rows, their order and every decision field stay exact.
    let mut expected_state = (*state).clone();
    for key in ["seen", "decisionSeen"] {
        expected_state["frames"][b_index][key] = witnessed[key].clone();
    }
    expected_state
}

// Use distinct, real portrait pixels in the same frozen group as the
// landscape. A completed fit associated only with group/viewport, rather
// than the selected physical photo and its accepted body, would leak A's
// asymmetric geometry into B. Closing Reads in each frame gives the
// independent reference size and center.
#[test]
fn compact_grouped_reads_fit_replaces_completed_owner_on_photo_navigation() {
    use lightcraft_catalog::{Op, Photo, Source};
    let landscape = SyntheticLibrary::with_dimensions("compact-reads-owner-wide", 3, [960, 640]);
    let portrait = SyntheticLibrary::with_dimensions("compact-reads-owner-tall", 1, [640, 960]);
    let mut app = landscape.app();
    app.ui.settings.gpu = false;
    let mut ids = app.session.visible_cloned();
    ids.sort_unstable();
    let tall = app.session.catalog.alloc_photo_id();
    let path = portrait.paths()[0].to_string_lossy().into_owned();
    let captured = "2026-01-01T10:04:00";
    let mut photo = Photo::new(tall, Source::File { path }, "portrait.png", "PNG", 640, 960, captured);
    photo.captured = Some(captured.into());
    app.session.catalog.apply(Op::AddPhoto { photo: Box::new(photo) }).unwrap();
    ids.insert(2, tall);
    let models = landscape.paths()[0].parent().unwrap().join("models");
    let mut h = compact_reads_fit_host(app, &ids, models, &ids[..3]);
    let selected = ids[1];
    let closed = compact_fit_ready_photo(&h);
    let selection = h.app.session.selection.clone();
    let physical = marks(&h);
    let partition = frozen_partition(&h);
    let undo = h.app.run("cull.undoLastInfo", json!({})).unwrap();
    let state = h.app.run("cull.state", json!({})).unwrap();
    let b_index = state["frames"].as_array().unwrap().iter().position(|row| row["id"] == tall.0).expect("portrait in this exact group");
    assert_eq!(state["frames"][b_index]["decisionSeen"], false, "B has never been acknowledged at decision quality");
    assert!(!h.app.session.cull_seen_decision(tall));

    ask(&mut h, "ui.clickWidget", json!({"id":"cull:reads-toggle"}));
    let landscape_open = compact_fit_ready_photo(&h);
    let landscape_stage = rect(&h, "cull:stage");
    let (discard, replayed) = compact_fit_late_release_witness(&mut h);
    compact_fit_sibling_pointer(&mut h, tall, Some(&discard));
    use std::sync::atomic::Ordering;
    assert!(
        !discard.load(Ordering::SeqCst) && replayed.load(Ordering::SeqCst),
        "actual B selection release retried within a late discarded host frame"
    );
    // No settling before this witness: B's first actually accepted complete body
    // must never carry the previously displayed A-owned asymmetric geometry.
    await_compact_fit_owner(&mut h, tall);
    let portrait_open = compact_fit_ready_photo(&h);
    let portrait_stage = rect(&h, "cull:stage");
    assert!(h.app.cull_view.reads && !h.app.cull_view.zoom);
    assert!((portrait_open.width() / portrait_open.height() - 2.0 / 3.0).abs() < 0.02, "real portrait owner, not A's old texture");
    assert!((portrait_open.center().x - 512.5).abs() <= 2.0, "height-limited B must not inherit asymmetric A geometry");
    let expected_state = compact_fit_witness_portrait_ack(&mut h, tall, b_index, &state);
    assert!(compact_fit_geometry_near(portrait_open, compact_fit_ready_photo(&h)));
    assert!(compact_fit_geometry_near(portrait_stage, rect(&h, "cull:stage")));
    assert!(!real_worktable_hit(&h, "cull:faceSetup").intersects(portrait_open));
    key(&mut h, "/");
    let portrait_closed = compact_fit_ready_photo(&h);
    assert!(compact_fit_geometry_near(portrait_closed, portrait_open));
    assert!(compact_fit_geometry_near(rect(&h, "cull:stage").shrink2(egui::vec2(200.0, 0.0)), portrait_stage));
    key(&mut h, "/");
    assert!(compact_fit_geometry_near(portrait_open, compact_fit_ready_photo(&h)));

    compact_fit_sibling_pointer(&mut h, selected, None);
    settle_compact_fit_photo(&mut h, selected);
    assert!(h.app.cull_view.reads && !h.app.cull_view.zoom);
    assert!(compact_fit_geometry_near(landscape_open, compact_fit_ready_photo(&h)), "returning A must restore only A's fit");
    assert!(compact_fit_geometry_near(landscape_stage, rect(&h, "cull:stage")));
    key(&mut h, "/");
    assert!(compact_fit_geometry_near(closed, compact_fit_ready_photo(&h)));
    assert_eq!(h.app.session.selection, selection);
    assert_eq!(frozen_partition(&h), partition);
    compact_fit_read_disclosure_preserves_plan(&mut h, &expected_state, &undo, &physical);
}

#[test]
fn grouped_worktable_reads_disclosure_keeps_the_same_center_and_real_optional_setup() {
    let (_lib, mut h, ids) = grouped_worktable("worktable-stable-center");
    let target = snapshot(&h).target;
    let selection = h.app.session.selection.clone();
    let physical = marks(&h);
    let closed = h.app.image_rect.expect("actual stage image");
    assert!((closed.center().x - 720.0).abs() <= 2.0, "reference center x720: {closed:?}");
    assert!(rect(&h, "cull:stage").width() >= 1440.0 * 0.75, "no permanent empty rails when closed");
    assert!(!h.painted_text().iter().any(|text| text == "Faces" || text == "Whole photo"));
    assert!(crate::control::widget_hit(&h.app, "cull:faceSetup").is_none());
    // New discoverable, real reads disclosure button; not a fake rect or
    // hidden shortcut. Slash remains the exact existing keyboard route.
    real_worktable_hit(&h, "cull:reads-toggle");
    assert!(access_contains(&h, "Technical reads"));
    ask(&mut h, "ui.clickWidget", json!({"id":"cull:reads-toggle"}));
    assert!(h.app.cull_view.reads);
    let opened = h.app.image_rect.expect("same actual stage image while Reads is open");
    assert!((opened.center().x - 720.0).abs() <= 2.0, "no 146pt lateral photo lurch: {closed:?}, {opened:?}");
    // Wide 3:2 has usable matte beside the photo: the drawer belongs there,
    // rather than shrinking or occluding this photograph by default.
    assert!(
        (opened.width() - closed.width()).abs() <= 2.0 && (opened.height() - closed.height()).abs() <= 2.0,
        "wide 3:2 fit changed: {closed:?} -> {opened:?}"
    );
    let setup = real_worktable_hit(&h, "cull:faceSetup");
    assert!(!setup.intersects(opened), "optional face setup is not on top of the image: {setup:?}");
    assert!(access_contains(&h, "Faces"));
    assert_whole_horizontal_siblings(&h, &ids[1..7], 0);
    key(&mut h, "/");
    assert!(!h.app.cull_view.reads);
    let restored = h.app.image_rect.expect("actual restored stage image");
    assert!((restored.center().x - closed.center().x).abs() <= 1.0 && (restored.width() - closed.width()).abs() <= 1.0);
    assert!(crate::control::widget_hit(&h.app, "cull:faceSetup").is_none());
    assert_eq!(snapshot(&h).target, target);
    assert_eq!(h.app.session.selection, selection);
    assert_eq!(marks(&h), physical);
}

#[test]
fn grouped_worktable_scope_hidden_siblings_stay_out_of_the_horizontal_strip_and_plan() {
    let (_lib, mut h, ids) = grouped_worktable("worktable-hidden-siblings");
    let partition = frozen_partition(&h);
    let target = snapshot(&h).target;
    let physical = marks(&h);
    let selection = h.app.session.selection.clone();
    assert_whole_horizontal_siblings(&h, &ids[1..7], 0);
    assert_eq!(snapshot(&h).keep_scope.expect("exact Keep plan").rejects, 3, "prior Pick and Reject left alone");
    super::action(&mut h.app, "cull.scope", json!({"scope":"undecided"}));
    assert!(h.settle(WAIT));
    go(&mut h, ids[3]);
    assert_whole_horizontal_siblings(&h, &ids[2..6], 2);
    for hidden in [ids[1], ids[6]] {
        assert!(
            crate::control::widget_hit(&h.app, &format!("cull:frame:{}", hidden.0)).is_none(),
            "hidden physical exposures are not clickable siblings"
        );
    }
    assert!(access_contains(&h, "3 other shown undecided exposures"));
    assert_eq!(snapshot(&h).keep_scope.expect("exact Keep plan in narrowed scope").rejects, 3);
    super::action(&mut h.app, "cull.scope", json!({"scope":"all"}));
    assert!(h.settle(WAIT));
    go(&mut h, ids[3]);
    assert_whole_horizontal_siblings(&h, &ids[1..7], 0);
    assert_eq!(snapshot(&h).target, target);
    assert_eq!(frozen_partition(&h), partition);
    assert_eq!(h.app.session.selection, selection);
    assert_eq!(marks(&h), physical);
}

#[test]
fn grouped_worktable_mixed_pair_is_one_sibling_and_retains_exact_file_inspection() {
    use lightcraft_catalog::{MediaKind, Op, Photo, Source};
    let lib = SyntheticLibrary::with_photos("worktable-mixed-group", 5);
    let mut app = lib.app();
    let mut ids = app.session.visible_cloned();
    ids.sort_unstable();
    let dir = lib.paths()[0].parent().unwrap();
    let raw = app.session.catalog.alloc_photo_id();
    let jpg = app.session.catalog.alloc_photo_id();
    for (id, name, format, kind, flag) in
        [(raw, "MIXED.NEF", "NEF", MediaKind::Raw, Flag::Reject), (jpg, "MIXED.JPG", "JPEG", MediaKind::Image, Flag::Pick)]
    {
        let capture = "2026-01-01T11:00:00";
        let mut p = Photo::new(id, Source::File { path: dir.join(name).to_string_lossy().into_owned() }, name, format, 6000, 4000, capture);
        p.kind = kind;
        p.captured = Some(capture.into());
        p.flag = flag;
        app.session.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
    }
    // The synthetic pair records intentionally have no original bytes. This
    // is a physical-identity and scope test, not a fabricated read or Keep.
    assert!(!app.session.catalog.settings().pairs);
    assert_eq!(app.session.catalog.companion_of(jpg), Some(raw));
    ids.push(raw);
    app.run("stack.group", json!({"ids":ids,"top":ids[0],"collapsed":false})).unwrap();
    let mut h = Headless::new(app, [1440.0, 900.0], 1.0);
    h.view.ctx.enable_accesskit();
    let mut physical_ids = ids.clone();
    physical_ids.push(jpg);
    h.app.run("view.cull", json!({"ids":physical_ids})).unwrap();
    key(&mut h, "Enter");
    super::action(&mut h.app, "cull.scope", json!({"scope":"all"}));
    go(&mut h, ids[2]);
    if h.app.cull_view.reads {
        key(&mut h, "/");
    }
    assert_whole_horizontal_siblings(&h, &ids, 0);
    let physical = marks(&h);
    let serial = snapshot(&h).target.run;
    assert_eq!(
        snapshot(&h).keep_scope.expect("authoritative group plan").rejects,
        4,
        "protected mixed physical pair is not rejected by another exposure's Keep"
    );
    assert!(crate::control::widget_hit(&h.app, &format!("cull:frame:{}", jpg.0)).is_none());
    ask(&mut h, "ui.clickWidget", json!({"id":format!("cull:frame:{}", raw.0)}));
    assert_eq!(snapshot(&h).target.photo, raw.0);
    assert!(h.painted_text().iter().any(|text| text.contains("Mixed decisions")));
    real_worktable_hit(&h, "cull:reads-toggle");
    ask(&mut h, "ui.clickWidget", json!({"id":"cull:reads-toggle"}));
    assert!(h.app.cull_view.reads);
    assert!(access_contains(&h, "Different decisions on companion files"));
    for id in [raw, jpg] {
        real_worktable_hit(&h, &format!("exposure:inspect:{}", id.0));
    }
    ask(&mut h, "ui.clickWidget", json!({"id":format!("exposure:inspect:{}", jpg.0)}));
    assert_eq!(h.app.ui.view, ViewMode::Detail);
    assert_eq!(h.app.session.active(), Some(jpg));
    let run = h.app.session.cull_run.as_ref().unwrap();
    assert_eq!((run.serial, run.staged()), (serial, Some(raw.0)));
    assert_eq!(marks(&h), physical);
}

#[test]
fn complete_manual_stack_fits_nine_actual_compact_siblings_without_duplicate_scope() {
    let lib = SyntheticLibrary::with_dimensions("worktable-nine-compact", 9, [960, 640]);
    let mut app = lib.app();
    app.ui.settings.gpu = false;
    let mut ids = app.session.visible_cloned();
    ids.sort_unstable();
    app.run("stack.group", json!({"ids":ids,"top":ids[0],"collapsed":false})).unwrap();
    let mut h = Headless::new(app, [1025.0, 800.0], 1.0);
    h.view.ctx.enable_accesskit();
    h.app.run("view.cull", json!({"ids":ids})).unwrap();
    key(&mut h, "Enter");
    super::action(&mut h.app, "cull.scope", json!({"scope":"all"}));
    go(&mut h, ids[0]);
    let physical = marks(&h);
    let partition = frozen_partition(&h);
    let selection = h.app.session.selection.clone();
    assert_eq!(snapshot(&h).why, super::Why::ByHand);
    assert_eq!(snapshot(&h).pos.stops, 1);
    assert_whole_horizontal_siblings(&h, &ids, 0);
    let text = h.painted_text();
    assert_eq!(text.iter().filter(|v| v.as_str() == "9 shown · 0 hidden").count(), 1, "the visible header owns the sole scope count");
    assert!(!text.iter().any(|v| v.contains("Scroll for all")), "an entirely visible row does not need a scroll instruction");
    let first = real_worktable_hit(&h, &format!("cull:frame:{}", ids[0].0));
    let last = real_worktable_hit(&h, &format!("cull:frame:{}", ids[8].0));
    assert!((last.right() - first.left() - 850.0).abs() <= 2.0, "nine full native hit targets");
    assert!((first.height() - 56.0).abs() <= 2.0, "no scrollbar height consumed");
    ask(&mut h, "ui.clickWidget", json!({"id":format!("cull:frame:{}",ids[8].0)}));
    assert_eq!(snapshot(&h).target.photo, ids[8].0);
    assert_whole_horizontal_siblings(&h, &ids, 0);
    key(&mut h, "Up");
    assert_eq!(snapshot(&h).target.photo, ids[7].0);
    assert_eq!(marks(&h), physical);
    assert_eq!(frozen_partition(&h), partition);
    assert_eq!(h.app.session.selection, selection);
}
// Compact companion status occupies otherwise unused sibling matte only
// when the complete line fits; it is not a second horizontal scroll item.
// Missing originals here deliberately exercise layout/identity without
// inventing decision-quality pixels. Packaged authored runtime checks
// complement this native hit, paint and safety witness.
fn compact_companion_fixture(tag: &str, n: usize, mixed: bool) -> (SyntheticLibrary, Headless, Vec<PhotoId>, PhotoId, PhotoId) {
    use lightcraft_catalog::{MediaKind, Op, Photo, Source};
    let lib = SyntheticLibrary::with_dimensions(tag, n - 1, [960, 640]);
    let mut app = lib.app();
    app.ui.settings.gpu = false;
    let mut ids = app.session.visible_cloned();
    ids.sort_unstable();
    let dir = lib.paths()[0].parent().unwrap();
    let raw = app.session.catalog.alloc_photo_id();
    let jpg = app.session.catalog.alloc_photo_id();
    for (id, name, format, kind, flag) in [
        (raw, "MATTE.DNG", "DNG", MediaKind::Raw, if mixed { Flag::Reject } else { Flag::None }),
        (jpg, "MATTE.JPG", "JPEG", MediaKind::Image, if mixed { Flag::Pick } else { Flag::None }),
    ] {
        let capture = "2026-01-01T11:00:00";
        let mut p = Photo::new(id, Source::File { path: dir.join(name).to_string_lossy().into_owned() }, name, format, 960, 640, capture);
        p.kind = kind;
        p.captured = Some(capture.into());
        p.flag = flag;
        app.session.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
    }
    app.run("library.pairs", json!({"on":true})).unwrap();
    assert_eq!(app.session.catalog.companion_of(jpg), Some(raw));
    ids.push(raw);
    app.run("stack.group", json!({"ids":ids,"top":ids[0],"collapsed":false})).unwrap();
    let mut physical_ids = ids.clone();
    physical_ids.push(jpg);
    let mut h = Headless::new(app, [1025.0, 700.0], 1.0);
    h.view.ctx.enable_accesskit();
    h.app.run("view.cull", json!({"ids":physical_ids})).unwrap();
    key(&mut h, "Enter");
    super::action(&mut h.app, "cull.scope", json!({"scope":"all"}));
    go(&mut h, ids[0]);
    if h.app.cull_view.reads {
        key(&mut h, "/");
    }
    assert_eq!(snapshot(&h).frames.len(), n);
    (lib, h, ids, raw, jpg)
}

fn companion_badge(h: &Headless, words: &str) -> egui::Rect {
    let badge = rect(h, "cull:companions");
    let hit = crate::control::widget_hit(&h.app, "cull:companions").expect("same real hover/AX response");
    assert!(hit.interact_rect.expand(1.0).contains_rect(badge), "clipped companion response {badge:?}");
    assert_eq!(h.painted_text().iter().filter(|t| t.as_str() == words).count(), 1, "exactly one complete physical status");
    assert!(access_contains(h, words));
    let (text, clip) = h
        .view
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(t) if t.galley.text() == words => Some((t, shape.clip_rect)),
            _ => None,
        })
        .expect("actual companion text mesh");
    assert!(!text.galley.elided && clip.expand(1.0).contains_rect(text.visual_bounding_rect()));
    assert!(badge.top() >= rect(h, "cull:stage").bottom() - 1.0 && badge.right() <= h.size.x && badge.bottom() <= h.size.y);
    badge
}

fn assert_companion_in_sibling_matte(h: &Headless, ids: &[PhotoId], words: &str) {
    let badge = companion_badge(h, words);
    let cards: Vec<_> = ids.iter().map(|id| real_worktable_hit(h, &format!("cull:frame:{}", id.0))).collect();
    let last = cards.last().unwrap();
    assert!(
        badge.left() >= last.right() + 7.0 && badge.top() >= last.top() && badge.bottom() <= last.bottom() + 1.0,
        "physical status must occupy genuinely spare right sibling matte, {badge:?} vs {last:?}"
    );
    assert_whole_horizontal_siblings(h, ids, 0);
}

#[test]
fn compact_short_group_folds_companion_status_without_a_second_row() {
    for (n, mixed) in [(2, false), (3, true)] {
        let (_lib, mut h, ids, raw, jpg) = compact_companion_fixture("compact-companion-short", n, mixed);
        let ordinary_height = rect(&h, "cull:stage").height();
        let before = marks(&h);
        let selection = h.app.session.selection.clone();
        let serial = snapshot(&h).target.run;
        go(&mut h, raw);
        let words = if mixed { "RAW+JPEG/HEIF · Mixed decisions" } else { "RAW+JPEG/HEIF · One exposure" };
        assert_companion_in_sibling_matte(&h, &ids, words);
        assert!((rect(&h, "cull:stage").height() - ordinary_height).abs() <= 1.0, "a fitting companion label must cost no additional stage height");
        assert!(crate::control::widget_hit(&h.app, &format!("cull:frame:{}", jpg.0)).is_none());
        // Pointer navigation and explicit keyboard landing retain physical
        // scope; none of these passive paint operations is a decision.
        ask(&mut h, "ui.clickWidget", json!({"id":format!("cull:frame:{}",ids[0].0)}));
        assert!(crate::control::widget_hit(&h.app, "cull:companions").is_none());
        for _ in 1..n {
            key(&mut h, "Down");
        }
        assert_eq!(snapshot(&h).target.photo, raw.0);
        assert_companion_in_sibling_matte(&h, &ids, words);
        h.pixels_per_point = 2.0;
        h.step();
        assert!(h.settle(WAIT));
        assert_companion_in_sibling_matte(&h, &ids, words);
        assert_eq!(marks(&h), before);
        assert_eq!(h.app.session.selection, selection);
        assert_eq!(snapshot(&h).target.run, serial);
    }
}

#[test]
fn compact_companion_fold_preserves_full_refusal_notice_and_physical_scope() {
    let (_lib, mut h, ids, raw, jpg) = compact_companion_fixture("compact-companion-refusal", 3, true);
    let before = marks(&h);
    let receipt = h.app.run("cull.undoLastInfo", json!({})).unwrap();
    let target = snapshot(&h).target.run;
    go(&mut h, raw);
    let words = "RAW+JPEG/HEIF · Mixed decisions";
    let normal = rect(&h, "cull:stage").height();
    ask(&mut h, "ui.clickWidget", json!({"id":"cull:keep"}));
    let message = h.app.cull_view.message.as_ref().expect("real refusal").clone();
    assert!(message.contains("Different original decisions"));
    let blocked = rect(&h, "cull:stage").height();
    assert!(normal - blocked >= 10.0, "the separate measured notice must still be reserved");
    assert_companion_in_sibling_matte(&h, &ids, words);
    assert!(access_contains(&h, &message));
    assert!(h.app.cull_view.armed.is_none());
    assert_eq!(snapshot(&h).target.photo, raw.0);
    let keep = crate::control::widget_hit(&h.app, "cull:keep").unwrap();
    h.events.push(egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
        action: egui::accesskit::Action::Click,
        target_tree: egui::accesskit::TreeId::ROOT,
        target_node: keep.id.accesskit_id(),
        data: None,
    }));
    h.step();
    assert!(h.settle(WAIT));
    assert_eq!(h.app.cull_view.message.as_deref(), Some(message.as_str()));
    assert_eq!(marks(&h), before);
    // Same genuine refusal words through the ordinary measured notice path
    // control: companion status is not an extra height reservation.
    go(&mut h, ids[0]);
    h.app.cull_view.set_unowned_message(Some(message.clone()));
    h.step();
    assert!(h.settle(WAIT));
    assert!((rect(&h, "cull:stage").height() - blocked).abs() <= 1.0);
    go(&mut h, raw);
    key(&mut h, "/");
    assert!(h.app.cull_view.reads);
    assert_companion_in_sibling_matte(&h, &ids, words);
    real_worktable_hit(&h, &format!("exposure:inspect:{}", jpg.0));
    assert_eq!(marks(&h), before);
    assert_eq!(h.app.run("cull.undoLastInfo", json!({})).unwrap(), receipt);
    assert_eq!(snapshot(&h).target.run, target);
}

#[test]
fn compact_dense_or_overflow_group_keeps_dedicated_companion_row() {
    for n in [9, 12] {
        let (_lib, mut h, ids, raw, _) = compact_companion_fixture("compact-companion-dense", n, true);
        let ordinary_height = rect(&h, "cull:stage").height();
        let before = marks(&h);
        go(&mut h, raw);
        let badge = companion_badge(&h, "RAW+JPEG/HEIF · Mixed decisions");
        let card = real_worktable_hit(&h, &format!("cull:frame:{}", raw.0));
        assert!(badge.top() >= card.bottom() - 1.0, "no stolen photo hit/scroll area when right matte is too small");
        assert!(ordinary_height - rect(&h, "cull:stage").height() >= 18.0, "fallback retains dedicated reservation");
        if n > 9 {
            assert!(h.painted_text().iter().any(|t| t.contains("Scroll for all")));
        }
        assert_eq!(marks(&h), before);
        assert!(h.app.cull_view.armed.is_none());
        go(&mut h, ids[0]);
        assert!(crate::control::widget_hit(&h.app, "cull:companions").is_none());
    }
}

#[test]
fn compact_companion_geometry_refuses_unabridged_long_or_tall_text() {
    let (_lib, h, _, _, _) = compact_companion_fixture("compact-companion-long-label", 3, true);
    let s = snapshot(&h);
    let width = 1009.0;
    let layout = super::sibling_strip_layout(&s, width, false);
    let row = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 56.0));
    // Same measured-galley extent gate as production, with deliberately
    // excessive unabridged translation/large-font sizes. No clipping,
    // elision or sibling area sacrifice can opt these into the fold.
    assert!(layout.companion_slot(row, egui::vec2(181.0, 13.0)).is_some());
    assert!(layout.companion_slot(row, egui::vec2(500.0, 13.0)).is_none());
    assert!(layout.companion_slot(row, egui::vec2(181.0, 64.0)).is_none());
    let narrow = super::sibling_strip_layout(&s, 650.0, false);
    let narrow_row = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(650.0, 56.0));
    assert!(narrow.companion_slot(narrow_row, egui::vec2(181.0, 13.0)).is_none());
}

#[test]
fn compact_fold_keeps_one_shown_exposure_of_real_hidden_group_explicit() {
    let (_lib, mut h, ids, raw, _) = compact_companion_fixture("compact-companion-hidden", 3, true);
    let before = marks(&h);
    let partition = frozen_partition(&h);
    super::action(&mut h.app, "cull.scope", json!({"scope":super::Scope::Picks}));
    assert!(h.settle(WAIT));
    go(&mut h, raw);
    let s = snapshot(&h);
    assert_eq!((s.frames.len(), s.hidden), (1, 2));
    assert_whole_horizontal_siblings(&h, &[raw], 2);
    assert!(access_contains(&h, "1 shown · 2 hidden"));
    let badge = companion_badge(&h, "RAW+JPEG/HEIF · Mixed decisions");
    let card = real_worktable_hit(&h, &format!("cull:frame:{}", raw.0));
    assert!(badge.left() >= card.right() + 7.0 && badge.bottom() <= card.bottom() + 1.0);
    for id in &ids[..2] {
        assert!(crate::control::widget_hit(&h.app, &format!("cull:frame:{}", id.0)).is_none());
    }
    assert!(s.keep_scope.is_none() && h.app.cull_view.armed.is_none());
    assert_eq!(frozen_partition(&h), partition);
    assert_eq!(marks(&h), before);
}

fn companion_test_dock_frame(ui: &egui::Ui) -> egui::Frame {
    egui::Frame::NONE.fill(crate::theme::Tokens::get(ui.ctx()).chrome).inner_margin(egui::Margin::same(8))
}

// Deterministic host clip imposed *after* normal preflight: the planned
// slot is fully admitted, then the real paint entry loses its lower part.
// A passive failure must not own a response or permanently suppress its
// own dedicated fallback on the following complete dock layouts.
fn inject_late_companion_clip(h: &mut Headless, s: &Snapshot, time: f64) -> f32 {
    let mut height = None;
    let app = &mut h.app;
    h.view.run(crate::headless::HeadlessView::raw_input(h.size, 1.0, time, vec![]), |ui| {
        let frame = companion_test_dock_frame(ui);
        let dock = super::stage_dock_layout(app, ui, s, true, false, frame);
        let Some(fold) = dock.companion_fold.as_ref() else {
            // A framework multipass may see the just-latched fallback.
            // The first upstream plan must still have offered the fold.
            assert!(height.is_some());
            return;
        };
        height = Some(dock.height);
        let width = ui.available_width() - frame.total_margin().sum().x;
        let row = egui::Rect::from_min_size(ui.available_rect_before_wrap().min + egui::vec2(8.0, 8.0), egui::vec2(width, fold.strip.height));
        let slot = fold.strip.companion_slot(row, fold.galley.size()).unwrap();
        let mut host = ui.new_child(egui::UiBuilder::new().id_salt("late-clipped-companion-host").max_rect(row));
        host.shrink_clip_rect(egui::Rect::from_min_max(row.min, egui::pos2(row.right(), slot.center().y)));
        assert!(!host.clip_rect().contains_rect(slot), "the actual folded label cannot fit this late clip");
        super::paint_folded_companion(app, &mut host, s, fold, row);
    });
    let geometry = crate::widgets::take_registry(&h.view.ctx);
    assert!(!geometry.iter().any(|(id, _)| id == "cull:companions"), "no clipped status response");
    height.expect("the normal upstream geometry permits the fold")
}

fn draw_companion_dock_after_clip(h: &mut Headless, s: &Snapshot, size: egui::Vec2, time: f64, folded: bool) -> f32 {
    let mut height = 0.0;
    let app = &mut h.app;
    h.view.run(crate::headless::HeadlessView::raw_input(size, 1.0, time, vec![]), |ui| {
        let frame = companion_test_dock_frame(ui);
        let dock = super::stage_dock_layout(app, ui, s, true, false, frame);
        height = dock.height;
        assert_eq!(dock.companion_fold.is_some(), folded, "stable host geometry must not retry a failed fold on every paint");
        super::stage_bottom(app, ui, s, false, false, &dock, frame);
    });
    let geometry = crate::widgets::take_registry(&h.view.ctx);
    let badge: Vec<_> = geometry.iter().filter(|(id, _)| id == "cull:companions").collect();
    assert_eq!(badge.len(), 1, "actual dedicated or folded status must exist once");
    let right = geometry.iter().filter(|(id, _)| id.starts_with("cull:frame:")).map(|(_, r)| r.right()).fold(0.0f32, f32::max);
    let bottom = geometry.iter().filter(|(id, _)| id.starts_with("cull:frame:")).map(|(_, r)| r.bottom()).fold(0.0f32, f32::max);
    if folded {
        assert!(badge[0].1.left() >= right + 7.0 && badge[0].1.bottom() <= bottom + 1.0);
    } else {
        assert!(badge[0].1.top() >= bottom - 1.0);
    }
    let words = "RAW+JPEG/HEIF · Mixed decisions";
    assert!(access_contains(h, words));
    assert_eq!(h.painted_text().iter().filter(|v| v.as_str() == words).count(), 1);
    let (paint, clip) = h
        .view
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(t) if t.galley.text() == words => Some((t, shape.clip_rect)),
            _ => None,
        })
        .expect("actual unelided fallback text paint");
    assert!(!paint.galley.elided && clip.expand(1.0).contains_rect(paint.visual_bounding_rect()));
    height
}

#[test]
fn compact_companion_late_host_clip_restores_full_row_without_oscillation() {
    let (_lib, mut h, _, raw, _) = compact_companion_fixture("compact-companion-late-clip", 3, true);
    go(&mut h, raw);
    let before = marks(&h);
    let selection = h.app.session.selection.clone();
    let receipt = h.app.run("cull.undoLastInfo", json!({})).unwrap();
    let s = snapshot(&h);
    let t = h.time();
    let size = h.size;
    let _ = crate::widgets::take_registry(&h.view.ctx);
    let initial = inject_late_companion_clip(&mut h, &s, t);
    // Three actual complete dock paints under the same upstream geometry:
    // the unmodified v1 would keep attempting the clipped fold.
    for i in 1..=3 {
        let fallback = draw_companion_dock_after_clip(&mut h, &s, size, t + i as f64 / 60.0, false);
        assert!(fallback - initial >= 18.0, "the dedicated row really regained its reservation");
    }
    // A genuine viewport enlargement can try the photo-first fold again.
    let expanded = draw_companion_dock_after_clip(&mut h, &s, egui::vec2(1100.0, 700.0), t + 4.0 / 60.0, true);
    assert!((expanded - initial).abs() <= 1.0);
    assert_eq!(snapshot(&h).target, s.target);
    assert_eq!(marks(&h), before);
    assert_eq!(h.app.session.selection, selection);
    assert_eq!(h.app.run("cull.undoLastInfo", json!({})).unwrap(), receipt);
}

#[test]
fn compact_companion_stale_clip_cannot_retire_the_current_layout() {
    let (_lib, mut h, ids, raw, _) = compact_companion_fixture("compact-companion-stale-clip", 3, true);
    go(&mut h, raw);
    let stale = snapshot(&h);
    let before = marks(&h);
    go(&mut h, ids[0]);
    let t = h.time();
    let size = h.size;
    let _ = crate::widgets::take_registry(&h.view.ctx);
    inject_late_companion_clip(&mut h, &stale, t);
    // Return before the next paint. A stale rejected geometry must not
    // force a fallback for the current run at this otherwise valid size.
    super::action(&mut h.app, "cull.go", json!({"photo":raw.0}));
    let current = snapshot(&h);
    draw_companion_dock_after_clip(&mut h, &current, size, t + 1.0 / 60.0, true);
    assert_eq!(current.target.photo, raw.0);
    assert_eq!(marks(&h), before);
    assert!(h.app.cull_view.armed.is_none());
}

/// A wide row of ten siblings fits without scrolling. Narrowing the
/// viewport must find the already selected last photo, not leave it outside
/// the filmstrip merely because the actual decision target did not change.
/// A deliberate wheel move remains owned by the user until a real scope or
/// selection change invalidates the old viewport.
#[test]
fn grouped_long_strip_reanchors_on_resize_and_scope_but_respects_the_wheel() {
    let lib = SyntheticLibrary::with_dimensions("worktable-long-anchor", 10, [960, 640]);
    let mut app = lib.app();
    app.ui.settings.gpu = false;
    let mut ids = app.session.visible_cloned();
    ids.sort_unstable();
    app.run("stack.group", json!({"ids":ids,"top":ids[0],"collapsed":false})).unwrap();
    app.run("photo.flag", json!({"id":ids[0],"flag":"pick"})).unwrap();
    let mut h = Headless::new(app, [1600.0, 1000.0], 1.0);
    h.view.ctx.enable_accesskit();
    h.app.run("view.cull", json!({"ids":ids})).unwrap();
    key(&mut h, "Enter");
    super::action(&mut h.app, "cull.scope", json!({"scope":"all"}));
    let last = *ids.last().unwrap();
    go(&mut h, last);
    let target = snapshot(&h).target;
    let physical = marks(&h);
    let partition = frozen_partition(&h);
    let selection = h.app.session.selection.clone();
    let first_hit = format!("cull:frame:{}", ids[0].0);
    let last_hit = format!("cull:frame:{}", last.0);
    real_worktable_hit(&h, &first_hit);
    real_worktable_hit(&h, &last_hit);

    h.size = egui::vec2(900.0, 700.0);
    assert!(h.settle(WAIT));
    real_worktable_hit(&h, &last_hit);
    assert_eq!(snapshot(&h).target, target, "resize must not change the selected photograph");
    // A raw click near the bottom of an ordinary card must select that
    // exposure, rather than be intercepted by the same-layer scrollbar.
    let other = ids[6];
    let other_rect = real_worktable_hit(&h, &format!("cull:frame:{}", other.0));
    ask(&mut h, "ui.move", json!({"x":other_rect.center().x,"y":other_rect.bottom()-2.0}));
    for _ in 0..20 {
        h.step();
    }
    ask(&mut h, "ui.click", json!({"x":other_rect.center().x,"y":other_rect.bottom()-2.0}));
    assert_eq!(snapshot(&h).target.photo, other.0, "scrollbar must not cover a real cell");
    go(&mut h, last);
    let visible_last = real_worktable_hit(&h, &last_hit);
    h.app.synthetic.push(egui::Event::PointerMoved(visible_last.center()));
    h.app.synthetic.push(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(1200.0, 0.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: egui::Modifiers::NONE,
    });
    for _ in 0..120 {
        h.step();
    }
    assert!(h.settle(WAIT));
    real_worktable_hit(&h, &first_hit);
    assert!(
        crate::control::widget_hit(&h.app, &last_hit).is_none_or(|hit| !hit.interact_rect.is_positive()),
        "the unchanged selected end sibling should no longer be painted on this manually scrolled viewport"
    );
    assert_eq!(snapshot(&h).target, target, "scroll is not photo navigation");

    key(&mut h, "S");
    let scoped = snapshot(&h);
    assert_eq!(scoped.scope, super::Scope::Undecided);
    assert_eq!(scoped.target, target);
    assert_eq!(scoped.hidden, 1);
    assert!(crate::control::widget_hit(&h.app, &first_hit).is_none());
    real_worktable_hit(&h, &last_hit);
    assert_eq!(frozen_partition(&h), partition);
    assert_eq!(h.app.session.selection, selection);
    assert_eq!(marks(&h), physical, "resize, scroll and scope never decide a physical original");
}

/// Exact wide design anchors are measured from actual stage geometry and
/// actual textured/lettered paint shapes, not a separately fabricated overlay.
#[test]
fn grouped_wide_worktable_matches_reference_photo_contact_band_and_action_anchors() {
    let (_lib, mut h, ids) = grouped_worktable("worktable-wide-reference-anchors");
    let physical = marks(&h);
    let partition = frozen_partition(&h);
    let target = snapshot(&h).target;
    let near = |a: f32, b: f32, tolerance: f32| (a - b).abs() <= tolerance;
    let photo = h.app.image_rect.expect("real settled rendered photograph");
    assert!(
        near(photo.left(), 269.0, 2.0) && near(photo.top(), 101.0, 2.0) && near(photo.width(), 902.0, 3.0) && near(photo.height(), 601.0, 2.0),
        "architect's centered wide image: {photo:?}"
    );
    let keep = real_worktable_hit(&h, "cull:keep");
    assert!(
        near(keep.left(), 24.0, 2.0) && near(keep.top(), 844.0, 2.0) && near(keep.width(), 204.0, 3.0) && near(keep.height(), 40.0, 2.0),
        "actual wide Keep: {keep:?}"
    );
    let shapes = h.view.painted_shapes();
    let all_cards: Vec<_> = ids[1..7].iter().map(|id| real_worktable_hit(&h, &format!("cull:frame:{}", id.0))).collect();
    for (ordinal, card) in all_cards.iter().enumerate() {
        let preview = shapes
            .iter()
            .find_map(|shape| match shape {
                egui::epaint::Shape::Rect(s) if s.brush.is_some() && card.contains_rect(s.rect) => Some(s.rect),
                _ => None,
            })
            .expect("each displayed sibling has a real textured rectangle");
        assert!(
            near(preview.top(), 719.0, 2.0) && near(preview.width(), 106.0, 2.0) && near(preview.height(), 71.0, 2.0),
            "actual sibling preview: {preview:?}"
        );
        let ordinal = format!("{:02}", ordinal + 1);
        let caption = shapes
            .iter()
            .find_map(|shape| match shape {
                egui::epaint::Shape::Text(t) if t.galley.job.text == ordinal && card.contains(t.visual_bounding_rect().center()) => {
                    Some(t.visual_bounding_rect())
                }
                _ => None,
            })
            .expect("real external ordinal caption in the card");
        assert!(caption.top() > preview.bottom() && near(caption.bottom(), 807.0, 4.0), "external caption: {caption:?}");
    }
    assert!(near((all_cards[0].left() + all_cards[5].right()) / 2.0, 720.0, 2.0));
    assert!(
        shapes.iter().any(|shape| matches!(shape, egui::epaint::Shape::LineSegment { points, .. }
        if near(points[0].y, 825.0, 2.0) && near(points[1].y, 825.0, 2.0) && (points[1].x - points[0].x).abs() > 1300.0)),
        "actual action divider"
    );
    let previous = real_worktable_hit(&h, "cull:previous-stop");
    let next = real_worktable_hit(&h, "cull:next-stop");
    assert!(
        previous.left() >= 1325.0 && near(previous.top(), 751.0, 2.0) && next.left() > previous.left() && (32.0..=36.0).contains(&previous.height()),
        "separate right navigation {previous:?}, {next:?}"
    );
    for name in ["cull:skip", "cull:pick", "cull:reject", "cull:clear", "cull:more", "cull:undo", "cull:scope", "cull:auto", "cull:reads-toggle"] {
        real_worktable_hit(&h, name);
    }
    ask(&mut h, "ui.clickWidget", json!({"id":"cull:reads-toggle"}));
    let opened = h.app.image_rect.unwrap();
    assert!((opened.center() - photo.center()).length() <= 2.0 && (opened.size() - photo.size()).length() <= 2.0);
    assert!(!real_worktable_hit(&h, "cull:faceSetup").intersects(opened));
    key(&mut h, "/");
    // Hidden scope is a nonphoto disclosure. The actual hidden originals
    // never regain clickable sibling nodes or authorization.
    super::action(&mut h.app, "cull.scope", json!({"scope":"undecided"}));
    go(&mut h, ids[3]);
    assert_eq!(snapshot(&h).hidden, 2);
    assert!(h.painted_text().iter().any(|t| t == "2 hidden"));
    assert!(h.painted_text().iter().any(|t| t == "Left unchanged"));
    assert!(crate::control::widget_hit(&h.app, &format!("cull:frame:{}", ids[1].0)).is_none());
    assert!(crate::control::widget_hit(&h.app, &format!("cull:frame:{}", ids[6].0)).is_none());
    assert_eq!(snapshot(&h).keep_scope.unwrap().rejects, 3);
    assert_eq!(snapshot(&h).target, target);
    assert_eq!(frozen_partition(&h), partition);
    assert_eq!(marks(&h), physical);
}

/// A wide Review is a coherent photo worktable, including actual source,
/// group, contextual inspection, native actions, palette and shortcut chips.
/// Verify the real state and physical hits, not a separately drawn concept.
#[test]
fn wide_review_chrome_matches_the_mock_hierarchy_and_routes_real_controls() {
    let (_lib, mut h, ids) = grouped_worktable("review-chrome-fidelity");
    let photo = h.app.image_rect.unwrap();
    let snapshot_before = snapshot(&h);
    let physical = marks(&h);
    let partition = frozen_partition(&h);
    let selection = h.app.session.selection.clone();
    assert_wide_review_static_chrome(&h, photo, &snapshot_before);
    ask(&mut h, "ui.clickWidget", json!({"id":"cull:reads-toggle"}));
    assert!(h.app.cull_view.reads && !h.app.cull_view.zoom);
    assert_eq!(h.app.image_rect.unwrap(), photo, "open inspector preserves actual photograph");
    assert!(!real_worktable_hit(&h, "cull:faceSetup").intersects(photo));
    key(&mut h, "/");
    assert!(!h.app.cull_view.reads);
    ask(&mut h, "ui.clickWidget", json!({"id":"cull:zoom"}));
    assert!(h.app.cull_view.zoom, "real side button invokes scoped zoom");
    let fallback = real_worktable_hit(&h, "cull:zoom");
    assert!(fallback.top() >= real_worktable_hit(&h, "cull:keep").top() - 1.0, "zoomed image gains matte, same control falls back to dock");
    key(&mut h, "Z");
    assert!(!h.app.cull_view.zoom);
    assert_eq!(h.app.image_rect.unwrap(), photo);
    ask(&mut h, "ui.clickWidget", json!({"id":"cull:stop:2"}));
    assert_eq!(snapshot(&h).target.photo, ids[1].0);
    go(&mut h, ids[3]);
    ask(&mut h, "ui.clickWidget", json!({"id":"cull:compare"}));
    assert_eq!(h.app.cull_view.mode, Mode::Compare);
    key(&mut h, "C");
    assert_eq!(h.app.cull_view.mode, Mode::Stage);
    // Real More exposes the preserved Backlog route instead of duplicating
    // separate labels in the sparse header. Click outside to dismiss.
    ask(&mut h, "ui.clickWidget", json!({"id":"cull:more"}));
    assert!(egui::Popup::is_any_open(&h.view.ctx));
    real_worktable_hit(&h, "cull:backlog");
    ask(&mut h, "ui.click", json!({"x":100,"y":350}));
    assert!(!egui::Popup::is_any_open(&h.view.ctx));
    assert_eq!(snapshot(&h).target, snapshot_before.target);
    assert_eq!(frozen_partition(&h), partition);
    assert_eq!(h.app.session.selection, selection);
    assert_eq!(marks(&h), physical);
}

fn assert_wide_review_static_chrome(h: &Headless, photo: egui::Rect, snapshot_before: &Snapshot) {
    let near = |a: f32, b: f32, d: f32| (a - b).abs() <= d;
    let group = real_worktable_hit(h, "cull:stop:2");
    assert!(near(group.center().y, 79.0, 4.0) && near(group.left(), 612.0, 4.0), "header group: {group:?}");
    for name in ["cull:back", "cull:board", "cull:compare", "cull:more"] {
        let hit = real_worktable_hit(h, name);
        assert!(near(hit.center().y, 79.0, 4.0) && !hit.intersects(photo));
    }
    let reads = real_worktable_hit(h, "cull:reads-toggle");
    assert!(near(reads.left(), 1205.0, 3.0) && near(reads.top(), 119.0, 3.0) && near(reads.width(), 94.0, 3.0) && near(reads.height(), 35.0, 3.0));
    let zoom = real_worktable_hit(h, "cull:zoom");
    assert!(near(zoom.left(), 1305.0, 3.0) && near(zoom.top(), 119.0, 3.0) && !zoom.intersects(photo) && !reads.intersects(photo));
    let text = h.painted_text();
    for phrase in
        ["FRAME 3 OF 6 SHOWN", "Preview available", "Group 2 of 3", "Manual group", "Reversible · no files moved or deleted", "1 Already picked"]
    {
        assert!(text.iter().any(|v| v == phrase), "missing actual visual context {phrase:?}: {text:?}");
    }
    assert!(text.iter().any(|v| v == &snapshot_before.frame_name));
    let current = h.app.session.catalog.photo(PhotoId(snapshot_before.target.photo)).unwrap();
    let metadata = format!("{} · {} × {}", current.format.to_uppercase(), current.width, current.height);
    assert!(text.iter().any(|v| v == &metadata));
    let recommendation = h
        .app
        .cull_view
        .verdict
        .as_ref()
        .filter(|v| !v.early && !snapshot_before.bracket)
        .and_then(|v| match (&v.best, v.reason) {
            (lightcraft_reads::Best::Clear(i), lightcraft_reads::Reason::Sharper { .. } | lightcraft_reads::Reason::OthersHaveIssues { .. })
                if *i < v.frames.len() =>
            {
                Some(*i)
            }
            _ => None,
        })
        .and_then(|i| snapshot_before.frames.iter().find(|f| f.index == i))
        .map(|f| format!("Recommended frame {}", f.index + 1));
    if let Some(recommendation) = recommendation {
        assert!(text.iter().any(|v| v == &recommendation));
    }
    assert!(!text.iter().any(|v| v == "No recommendation shown"));

    assert!(!text.iter().any(|v| v.contains("0 Left alone") || v.contains("0 Already picked") || v == "Faces" || v == "Whole photo"));
    assert!(access_contains(h, "Technical reads · Closed"));
    assert!(access_contains(h, "Other existing decisions and hidden or protected exposures are left alone."));
    let keep = real_worktable_hit(h, "cull:keep");
    let shapes = h.view.painted_shapes();
    let palette = crate::theme::ShellPalette::current(&h.view.ctx);
    assert!(
        shapes.iter().any(|s| matches!(s,egui::epaint::Shape::Rect(r) if r.rect==keep && r.fill==palette.accent)),
        "real Keep carries the soft mint editorial role"
    );
    assert!(
        shapes
            .iter()
            .any(|s| matches!(s,egui::epaint::Shape::Rect(r) if keep.contains_rect(r.rect) && near(r.rect.height(),20.0,0.1) && r.stroke.width>0.0)),
        "actual distinct shortcut chip"
    );
    assert!(text.iter().any(|v| v == "Keep this + reject 3"));
}

#[test]
fn wide_review_panorama_and_compact_fallback_keep_inspection_reachable_without_covering_photo() {
    let (_lib, mut h, ids) = grouped_worktable_dimensions("review-chrome-panorama", [1920, 640]);
    let before = marks(&h);
    let photo = h.app.image_rect.unwrap();
    assert!(photo.width() > 1000.0);
    for name in ["cull:reads-toggle", "cull:zoom"] {
        let hit = real_worktable_hit(&h, name);
        assert!(hit.top() >= real_worktable_hit(&h, "cull:keep").top() - 1.0 && !hit.intersects(photo));
        assert_eq!(h.app.widgets.iter().filter(|(id, _)| id == name).count(), 1);
    }
    ask(&mut h, "ui.clickWidget", json!({"id":"cull:reads-toggle"}));
    let opened = h.app.image_rect.unwrap();
    assert!((opened.center().x - 720.0).abs() <= 2.0);
    assert!(!real_worktable_hit(&h, "cull:faceSetup").intersects(opened));
    key(&mut h, "/");
    assert_eq!(h.app.image_rect.unwrap(), photo);
    for (w, height) in [(1100.0, 700.0), (1025.0, 700.0)] {
        h.size = egui::vec2(w, height);
        go(&mut h, ids[3]);
        assert_whole_horizontal_siblings(&h, &ids[1..7], 0);
        let reads = real_worktable_hit(&h, "cull:reads-toggle");
        assert!(reads.top() >= real_worktable_hit(&h, "cull:keep").top() - 1.0);
    }
    assert_eq!(marks(&h), before);
}

fn assert_unelided_real_control(h: &Headless, name: &str, label: &str, key: &str) {
    let hit = real_worktable_hit(h, name);
    let shapes = h.view.painted_shapes();
    for wanted in [label, key] {
        assert!(
            shapes.iter().any(|s| matches!(s,egui::epaint::Shape::Text(t)
            if t.galley.job.text==wanted && !t.galley.elided && hit.contains_rect(t.visual_bounding_rect()))),
            "actual {name} must paint {wanted:?} in full inside its own live target: {hit:?}"
        );
    }
    assert!(access_contains(h, label));
}

fn measured_standing_band_count(h: &Headless) -> usize {
    let cards: Vec<_> = h.app.widgets.iter().filter(|(name, _)| name.starts_with("cull:frame:")).map(|(_, rect)| *rect).collect();
    h.view
        .painted_shapes()
        .iter()
        .filter(|shape| {
            matches!(shape,egui::epaint::Shape::Rect(r)
        if cards.iter().any(|card| (r.rect.top()-card.top()-77.0).abs()<0.5 &&
            (r.rect.height()-2.0).abs()<0.5 && (r.rect.width()-106.0).abs()<0.5 && card.contains_rect(r.rect)))
        })
        .count()
}

#[test]
fn wide_review_visible_keychips_and_quiet_photo_strip_preserve_real_routes() {
    let (_lib, mut h, ids) = grouped_worktable("review-polish-keychips");
    let physical = marks(&h);
    let partition = frozen_partition(&h);
    assert_unelided_real_control(&h, "cull:scope", "Everything", "S");
    assert_unelided_real_control(&h, "cull:hints", "Keys", "?");
    assert_eq!(measured_standing_band_count(&h), 0, "default quiet strip has no always-on technical bars");
    for (id, label) in [("cull:board", "Board"), ("cull:compare", "Compare"), ("cull:more", "More")] {
        let hit = crate::control::widget_hit(&h.app, id).unwrap();
        let tree = craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).unwrap();
        let node = tree.update().nodes.iter().find(|(k, _)| *k == hit.id.accesskit_id()).unwrap().1.clone();
        assert_eq!(node.role(), egui::accesskit::Role::Button);
        assert!(node.label().is_some_and(|s| s.contains(label)) && node.supports_action(egui::accesskit::Action::Click));
    }
    ask(&mut h, "ui.clickWidget", json!({"id":"cull:scope"}));
    assert_unelided_real_control(&h, "cull:scope", "Undecided", "S");
    assert_eq!(snapshot(&h).hidden, 2);
    super::action(&mut h.app, "cull.scope", json!({"scope":"all"}));
    go(&mut h, ids[3]);
    ask(&mut h, "ui.clickWidget", json!({"id":"cull:reads-toggle"}));
    let snap = snapshot(&h);
    let measured = h
        .app
        .cull_view
        .verdict
        .as_ref()
        .filter(|v| {
            !v.early
                && !snap.bracket
                && matches!(
                    v.reason,
                    lightcraft_reads::Reason::Sharper { .. }
                        | lightcraft_reads::Reason::OthersHaveIssues { .. }
                        | lightcraft_reads::Reason::TooClose { .. }
                        | lightcraft_reads::Reason::FocusMoved { .. }
                )
        })
        .map_or(0, |v| snap.frames.iter().filter(|f| v.frames.get(f.index).and_then(|x| x.standing).is_some_and(f32::is_finite)).count());
    assert_eq!(measured_standing_band_count(&h), measured, "only actual finite comparable readings appear when explicitly requested");
    if measured > 0 {
        assert!(access_contains(&h, "Relative technical standing"));
    }
    key(&mut h, "/");
    assert_eq!(measured_standing_band_count(&h), 0);
    assert_eq!(marks(&h), physical);
    assert_eq!(frozen_partition(&h), partition);
}

#[test]
fn wide_review_hidden_card_and_progress_are_actual_reference_geometry() {
    let (_lib, mut h, ids) = grouped_worktable("review-polish-hidden");
    let partition = frozen_partition(&h);
    let mut physical = marks(&h);
    // One real earlier Reject is deliberately cleared so the frozen group
    // contains five shown siblings and one protected prior Pick.
    go(&mut h, ids[6]);
    key(&mut h, "U");
    physical.iter_mut().find(|(id, _, _, _)| *id == ids[6]).unwrap().1 = Flag::None;
    super::action(&mut h.app, "cull.scope", json!({"scope":"undecided"}));
    go(&mut h, ids[3]);
    assert_whole_horizontal_siblings(&h, &ids[2..7], 1);
    assert!(crate::control::widget_hit(&h.app, &format!("cull:frame:{}", ids[1].0)).is_none());
    let first = real_worktable_hit(&h, &format!("cull:frame:{}", ids[2].0));
    assert!((first.left() - 377.0).abs() <= 2.0);
    let shapes = h.view.painted_shapes();
    let p = crate::theme::ShellPalette::current(&h.view.ctx);
    let hidden_fill = p.background.lerp_to_gamma(p.field, 0.55);
    assert!(
        shapes.iter().any(|s| matches!(s,egui::epaint::Shape::Rect(r)
        if (r.rect.left()-1001.0).abs()<=2.0 && (r.rect.top()-719.0).abs()<=2.0 &&
        (r.rect.width()-96.0).abs()<0.5 && (r.rect.height()-92.0).abs()<0.5 && r.fill==hidden_fill)),
        "real neutral nonphoto hidden tile, no reborn photo or extra full card"
    );
    assert!(
        shapes.iter().any(|s| matches!(s,egui::epaint::Shape::Rect(r)
        if (r.rect.left()-24.0).abs()<=2.0 && (r.rect.width()-152.0).abs()<=2.0 &&
        (4.0..=6.0).contains(&r.rect.height()) && r.fill==p.divider)),
        "actual full progress track"
    );
    let snap = snapshot(&h);
    let done = snap.counts.picked + snap.counts.rejected;
    assert!(h.painted_text().iter().any(|v| v == &format!("{done}/{} decided", snap.counts.photos)));
    assert!(h.painted_text().iter().any(|v| v == "Left unchanged"));
    assert_eq!(marks(&h), physical);
    assert_eq!(frozen_partition(&h), partition);
}

/// Six landscape exposures fit three across in two rows. Four columns waste
/// two slots and fit materially smaller photos without freeing any height.
fn check_five_six_compare_geometry(h: &mut Headless, ids: &[PhotoId], size: [f32; 2]) {
    h.size = egui::vec2(size[0], size[1]);
    h.step();
    let id = |id: PhotoId| format!("cull:multi-image:{}", id.0);
    assert!(h.step_until(WAIT, |h| ids.iter().all(|&p| crate::control::widget_rect(&h.app, &id(p)).is_some())));
    let images = ids.iter().map(|&p| rect(h, &id(p))).collect::<Vec<_>>();
    assert!(images.iter().all(|r| r.width() > size[0] * 0.185 && r.height() > 100.0), "actual photos must use the available width: {images:?}");
    for row in images.chunks(3) {
        assert!(row.windows(2).all(|p| p[0].right() < p[1].left() && (p[0].center().y - p[1].center().y).abs() <= 1.0));
    }
    let first = images[0].union(images[2]);
    let last = images[3].union(*images.last().unwrap());
    assert!(last.top() > first.bottom(), "the second row is a separate row");
    assert!((first.center().x - last.center().x).abs() <= 1.0, "the last row must be centered");
    assert!(rect(h, "cull:keep").top() >= last.bottom());
}

#[test]
fn compare_five_and_six_landscape_frames_use_three_columns_without_changing_review_scope() {
    for n in [5, 6] {
        let lib = SyntheticLibrary::with_dimensions(if n == 5 { "compare-five-fit" } else { "compare-six-fit" }, n, [960, 640]);
        let mut app = lib.on_disk_app();
        let mut ids = app.session.visible_cloned();
        ids.sort_unstable();
        app.run("stack.group", json!({"ids":ids,"top":ids[0],"collapsed":false})).unwrap();
        let mut h = Headless::new(app, [1600.0, 1000.0], 1.0);
        h.app.run("view.cull", json!({"ids":ids,"name":"Authored contact comparison"})).unwrap();
        key(&mut h, "Enter");
        let target = snapshot(&h).target;
        let partition = frozen_partition(&h);
        let physical = marks(&h);
        let selection = h.app.session.selection.clone();
        key(&mut h, "C");
        assert_eq!(h.app.cull_view.mode, Mode::Compare);
        // Use frozen frame order, not filename or fixture import order.
        let order = snapshot(&h).frames.iter().map(|f| PhotoId(f.id)).collect::<Vec<_>>();
        assert_eq!(order.len(), n);
        for size in [[1600.0, 1000.0], [1025.0, 800.0]] {
            check_five_six_compare_geometry(&mut h, &order, size);
            assert_eq!(snapshot(&h).target, target);
            assert_eq!(frozen_partition(&h), partition);
            assert_eq!(marks(&h), physical);
        }
        key(&mut h, "C");
        assert_eq!(h.app.cull_view.mode, Mode::Stage);
        assert_eq!(snapshot(&h).target, target);
        assert_eq!(h.app.session.selection, selection);
        assert_eq!(marks(&h), physical);
    }
}

/// The contact-sheet comparison should be a photographic surface, not a
/// permanent technical inspector. The actual model evidence remains a
/// reversible direct action, and an explicit disclosure survives mode changes.
#[test]
fn multi_compare_starts_photo_first_and_reads_are_a_real_optional_toggle() {
    let lib = SyntheticLibrary::with_dimensions("compare-photo-first", 6, [960, 640]);
    let mut app = lib.on_disk_app();
    let mut ids = app.session.visible_cloned();
    ids.sort_unstable();
    app.run("stack.group", json!({"ids":ids,"top":ids[0],"collapsed":false})).unwrap();
    let mut h = Headless::new(app, [1025.0, 800.0], 1.0);
    h.view.ctx.enable_accesskit();
    h.app.run("view.cull", json!({"ids":ids,"name":"Authored six-frame contact comparison"})).unwrap();
    key(&mut h, "Enter");
    let target = snapshot(&h).target;
    let partition = frozen_partition(&h);
    let physical = marks(&h);
    let selection = h.app.session.selection.clone();
    key(&mut h, "C");
    assert_eq!(h.app.cull_view.mode, Mode::Compare);
    assert!(!h.app.cull_view.reads, "default comparison should not reserve space for a technical inspector");
    let order = snapshot(&h).frames.iter().map(|f| PhotoId(f.id)).collect::<Vec<_>>();
    assert_eq!(order.len(), 6);
    let image_area = |h: &mut Headless| {
        assert!(h.step_until(WAIT, |h| order.iter().all(|id| crate::control::widget_rect(&h.app, &format!("cull:multi-image:{}", id.0)).is_some())));
        order.iter().map(|id| rect(h, &format!("cull:multi-image:{}", id.0)).area()).sum::<f32>()
    };
    for size in [[1025.0, 800.0], [1280.0, 800.0]] {
        h.size = egui::vec2(size[0], size[1]);
        h.step();
        let large = image_area(&mut h);
        let toggle = rect(&h, "cull:reads-toggle");
        let hit = crate::control::widget_hit(&h.app, "cull:reads-toggle").expect("direct technical evidence disclosure");
        assert!(hit.enabled && crate::control::widget_target_visible(&h.view.ctx, Some(hit), toggle.center()));
        assert!(toggle.right() < rect(&h, "cull:undo").left() && toggle.top() >= rect(&h, "cull:keep").top() - 2.0, "{size:?}: no action overlap");
        assert!(access_contains(&h, "Technical reads"));
        ask(&mut h, "ui.clickWidget", json!({"id":"cull:reads-toggle"}));
        assert!(h.app.cull_view.reads);
        let small = image_area(&mut h);
        assert!(large > small * 1.5, "{size:?}: actual six-photo area {large:.0} versus inspector-open {small:.0}");
        key(&mut h, "/");
        assert!(!h.app.cull_view.reads);
        assert!(image_area(&mut h) > small * 1.5);
        assert_eq!(snapshot(&h).target, target);
        assert_eq!(frozen_partition(&h), partition);
        assert_eq!(marks(&h), physical);
        assert_eq!(h.app.session.selection, selection);
    }
    ask(&mut h, "ui.clickWidget", json!({"id":"cull:reads-toggle"}));
    assert!(h.app.cull_view.reads);
    key(&mut h, "C");
    assert_eq!(h.app.cull_view.mode, Mode::Stage);
    assert!(h.app.cull_view.reads, "explicit reads choice persists on the stage");
    key(&mut h, "C");
    assert_eq!(h.app.cull_view.mode, Mode::Compare);
    assert!(h.app.cull_view.reads, "explicit reads choice persists when returning to Compare");
    assert_eq!(snapshot(&h).target, target);
    assert_eq!(frozen_partition(&h), partition);
    assert_eq!(marks(&h), physical);
    assert_eq!(h.app.session.selection, selection);
}
