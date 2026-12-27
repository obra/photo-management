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
    assert!(h.painted_text().iter().any(|t| t == "CURRENT STACK"));
    let scope = format!("{} shown · {hidden} hidden", shown.len());
    assert!(h.painted_text().iter().any(|t| t.contains(&scope)), "scope must remain visible even with one shown frame");
    for id in shown {
        let name = format!("cull:frame:{}", id.0);
        let r = rect(h, &name);
        let hit = crate::control::widget_hit(&h.app, &name).unwrap();
        assert!(r.is_positive() && hit.interact_rect.is_positive(), "actual visible rail frame {id:?}");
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
fn solitary_current_stop_in_a_multi_stop_run_reclaims_the_real_rail_width() {
    let (_lib, mut h, ids) = walk("adaptive-stage-geometry");
    let physical = marks(&h);
    let selection = h.app.session.selection.clone();
    let partition = frozen_partition(&h);
    let serial = snapshot(&h).target.run;
    go(&mut h, ids[1]);
    for (width, height, expected) in [(1440.0, 900.0, 184.0), (1100.0, 700.0, 140.0), (1025.0, 700.0, 140.0)] {
        h.size = egui::vec2(width, height);
        assert!(h.settle(WAIT));
        assert_group_rail(&h, &ids[1..3], 0);
        let group_stage = rect(&h, "cull:stage");
        // Real keyboard movement from the hand stack to the preceding
        // solitary stop and back. The frozen run and Library selection stay put.
        key(&mut h, "Left");
        let solo_stage = rect(&h, "cull:stage");
        assert!(
            (solo_stage.width() - group_stage.width() - expected).abs() <= 2.0,
            "{width}: one empty rail must disappear, grouped={group_stage:?}, single={solo_stage:?}"
        );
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
    assert!(matches!(h.app.ui.dialog, Some(crate::state::Dialog::Settings { ref tab }) if tab == "faces"));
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
