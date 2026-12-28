//! Interaction contracts for a non-filtering date destination within Library.
//! These tests exercise the real header, pointer target, viewport and warm
//! workstation return, not a synthetic invocation of a scrolling helper.
use std::time::Duration;

use egui::Rect;
use lightcraft_catalog::{ColorLabel, Flag, Op, PhotoId};
use serde_json::{Value, json};

use crate::{headless::Headless, state::ViewMode, tests::fixtures::SyntheticLibrary};

const WAIT: Duration = Duration::from_secs(20);
const JUMP: &str = "grid:jump-date";
const FEBRUARY: &str = "grid:jump-date:2026-02";

fn ask(h: &mut Headless, method: &str, params: Value) {
    let reply = h.request(method, params, WAIT);
    assert_eq!(reply["ok"], true, "{method}: {reply}");
    assert!(h.settle(WAIT), "settling after {method}");
}

fn click(h: &mut Headless, id: &str) {
    let hit = crate::control::widget_hit(&h.app, id).unwrap_or_else(|| panic!("missing real {id}"));
    assert!(hit.enabled && hit.interact_rect.is_positive(), "{id}: {hit:?}");
    assert!(crate::control::widget_target_visible(&h.view.ctx, Some(hit), hit.interact_rect.center()), "clipped or obstructed {id}");
    ask(h, "ui.clickWidget", json!({"id":id}));
}

fn command(h: &mut Headless, command: &str, params: Value) {
    ask(h, "engine.execute", json!({"command":command,"params":params}));
}

fn viewport(h: &Headless) -> Rect {
    crate::control::widget_rect(&h.app, "grid:scroll").expect("actual grid viewport")
}

fn onscreen(h: &Headless, id: PhotoId) -> Option<Rect> {
    let name = format!("thumb:{}", id.0);
    let rect = crate::control::widget_rect(&h.app, &name)?;
    let hit = crate::control::widget_hit(&h.app, &name)?;
    let actual = hit.interact_rect.intersect(viewport(h));
    // A raw registration can include prefetch. Demand a positively clipped,
    // unoccluded real interaction point, as the accepted contact sheet does.
    (actual.is_positive() && hit.enabled && crate::control::widget_target_visible(&h.view.ctx, Some(hit), actual.center())).then_some(rect)
}

// Headless::settle waits for 12 quiet frames (0.2 simulated seconds), not
// egui's scroll-to-active animation (up to 0.3s at the default motion
// setting). Fast/cached thumbnail work may leave that animation in flight.
// Establish the real test precondition through normal UI frames, without
// moving the offset ourselves or disabling motion.
fn settle_active_follow(h: &mut Headless) {
    let glide = f64::from(h.view.ctx.global_style().scroll_animation.duration.max);
    let deadline = h.time() + glide;
    assert!(h.step_until(WAIT, |h| h.time() > deadline), "bounded simulated scroll animation");
    assert!(h.settle(WAIT), "settling the actual viewport after the active-follow glide");
}

fn marks(h: &Headless) -> Vec<(PhotoId, Flag, u8, Option<ColorLabel>)> {
    let mut out: Vec<_> = h.app.session.catalog.photos().map(|p| (p.id, p.flag, p.rating, p.label)).collect();
    out.sort_unstable_by_key(|m| m.0);
    out
}

fn library_state(h: &mut Headless) -> Value {
    h.app.run("library.state", json!({})).unwrap()
}

fn same_library(before: &Value, after: &Value) {
    for key in ["source", "libraryFolder", "filter", "sort", "selection", "visibleCount", "undo", "redo"] {
        assert_eq!(before[key], after[key], "date navigation changed {key}");
    }
}

fn same_viewport(a: Rect, b: Rect) {
    assert!((a.min - b.min).length() <= 1.0 && (a.max - b.max).length() <= 1.0, "permanent chrome or viewport loss: {a:?} → {b:?}");
}

fn fixture(tag: &str, view: ViewMode, size: [f32; 2]) -> (SyntheticLibrary, Headless, Vec<PhotoId>) {
    let lib = SyntheticLibrary::with_photos(tag, 24);
    let mut app = lib.app();
    let mut ids: Vec<_> = app.session.catalog.photos().map(|p| p.id).collect();
    ids.sort_unstable();
    // Six months, four distinct exposures each. The newest February photo
    // is genuinely hidden by a preexisting rating filter. A date jump must
    // land on the first *shown* February exposure, not the hidden original.
    let mut ops = Vec::new();
    for (i, &id) in ids.iter().enumerate() {
        ops.push(Op::SetCaptured { id, captured: Some(format!("2026-{:02}-{:02}T10:00:00", i / 4 + 1, i % 4 + 1)) });
        ops.push(Op::SetRating { id, rating: if i == 7 { 0 } else { 3 } });
    }
    ops.extend([
        Op::SetFlag { id: ids[0], flag: Flag::Pick },
        Op::SetFlag { id: ids[23], flag: Flag::Reject },
        Op::SetLabel { id: ids[23], label: Some(ColorLabel::Blue) },
    ]);
    app.session.commit("Authored dated fixture", Op::Batch { ops }).unwrap();
    app.ui.settings.gpu = false;
    app.ui.left_panel = false;
    app.ui.right = crate::state::RightPanel::None;
    app.ui.thumb_size = 420.0;
    let mut h = Headless::new(app, size, 1.0);
    let view_cmd = if view == ViewMode::SquareGrid { "view.squareGrid" } else { "view.photoGrid" };
    command(&mut h, view_cmd, json!({}));
    command(&mut h, "library.filter", json!({"rating":1,"ratingOp":"atLeast","wait":true}));
    command(&mut h, "library.sort", json!({"key":"fileName","ascending":true,"group":"month"}));
    assert_eq!(h.app.ui.view, view);
    assert_eq!(h.app.session.visible_cloned().len(), 23);
    assert!(!h.app.session.visible_cloned().contains(&ids[7]));
    (lib, h, ids)
}

fn assert_nondate_inactive(h: &Headless) {
    assert!(crate::control::widget_hit(&h.app, JUMP).is_none_or(|hit| !hit.enabled), "non-date sort cannot offer an enabled calendar destination");
    assert!(crate::control::widget_hit(&h.app, FEBRUARY).is_none());
}

fn enter_and_return(h: &mut Headless, view: ViewMode, selection: &lightcraft_engine::Selection) -> Value {
    click(h, "lens:cull");
    assert_eq!(h.app.ui.view, ViewMode::Cull);
    if crate::control::widget_hit(&h.app, "cull:start").is_some() {
        click(h, "cull:start");
    }
    assert!(h.step_until(WAIT, |h| crate::control::widget_hit(&h.app, "cull:keep").is_some()), "actual Review Stage");
    let review = h.app.run("cull.state", json!({})).unwrap();
    assert_eq!(review["counts"]["photos"], 23, "Review freezes the entire preexisting filter, not the jumped month");
    assert_eq!(&h.app.session.selection, selection);
    assert!(crate::control::widget_rect(&h.app, "grid:scroll").is_none());
    if view == ViewMode::SquareGrid {
        ask(h, "ui.key", json!({"key":"Escape"}));
    } else {
        click(h, "lens:grid");
    }
    assert_eq!(h.app.ui.view, view);
    review
}

fn assert_date_picker_location(h: &Headless, view: ViewMode, size: [f32; 2], before_viewport: Rect) {
    let jump = crate::control::widget_rect(&h.app, JUMP).expect("real exact-date destination");
    if view == ViewMode::PhotoGrid && size[0] >= 1240.0 {
        assert!(
            jump.is_positive() && jump.top() >= before_viewport.bottom() - 1.0 && jump.bottom() <= size[1],
            "wide calendar is the actual footer timeline label"
        );
    } else {
        assert!(jump.is_positive() && jump.bottom() <= before_viewport.top() + 1.0, "compact calendar stays in existing header");
    }
}

fn assert_returned_date_geometry(h: &Headless, view: ViewMode, before_viewport: Rect, target: PhotoId, active: PhotoId, jump_y: f32) {
    let returned = onscreen(h, target).expect("Review return preserves the actual newly accepted date destination");
    assert!((returned.top() - viewport(h).top() - jump_y).abs() <= 1.0, "Review return displaced the date anchor");
    assert!(onscreen(h, active).is_none(), "Review return must not follow the active photo");
    if view == ViewMode::PhotoGrid {
        // A genuine resume card now occupies the 82pt body row. The
        // accepted date anchor is unchanged relative to the real viewport.
        let returned_viewport = viewport(h);
        assert!((returned_viewport.top() - before_viewport.top() - 82.0).abs() <= 6.0);
        assert!((returned_viewport.max - before_viewport.max).length() <= 1.0);
        assert!(crate::control::widget_hit(&h.app, "grid:resume").is_some());
    } else {
        same_viewport(before_viewport, viewport(h));
    }
}

fn date_jump_roundtrip(tag: &str, view: ViewMode, size: [f32; 2]) {
    let (_lib, mut h, ids) = fixture(tag, view, size);
    let without_date = viewport(&h);
    // Control can be absent or truly disabled in a non-date order. It must
    // not reserve another row when the date sort enables it.
    assert_nondate_inactive(&h);
    command(&mut h, "library.sort", json!({"key":"captureDate","ascending":false,"group":"month"}));
    command(&mut h, "library.select", json!({"ids":[ids[23].0,ids[22].0],"active":ids[23].0}));
    settle_active_follow(&mut h);
    let before = library_state(&mut h);
    let selection = h.app.session.selection.clone();
    let visible = h.app.session.visible_cloned();
    let physical = marks(&h);
    let active = ids[23];
    let target = ids[6]; // February 3, newest shown February exposure.
    assert_eq!(
        visible.iter().find(|&&id| h.app.session.catalog.photo(id).unwrap().captured.as_deref().unwrap().starts_with("2026-02")),
        Some(&target)
    );
    assert!(
        onscreen(&h, active).is_some(),
        "active must actually begin on screen: scroll {:?}, viewport {:?}, active hit {:?}",
        h.app.grid_scroll,
        viewport(&h),
        crate::control::widget_hit(&h.app, &format!("thumb:{}", active.0))
    );
    assert!(onscreen(&h, target).is_none(), "target month must begin outside the viewport");
    let before_viewport = viewport(&h);
    same_viewport(without_date, before_viewport);
    let initial_scroll = h.app.grid_scroll.expect("small grid scroll");
    assert_date_picker_location(&h, view, size, before_viewport);
    click(&mut h, JUMP);
    // This fixture has one year, so direct month choices can be shown
    // without a first year-expansion interaction.
    click(&mut h, FEBRUARY);
    assert!(crate::control::widget_hit(&h.app, FEBRUARY).is_none(), "navigation dismisses the transient date picker");
    assert_eq!(h.app.ui.view, view);
    assert!(h.app.grid_scroll.unwrap() > initial_scroll + 300.0, "real date jump must move the viewport well away");
    assert!(onscreen(&h, active).is_none(), "jump must not follow active selection");
    assert!(onscreen(&h, ids[7]).is_none(), "filtered exposure cannot be a jump destination");
    let jumped = onscreen(&h, target).expect("first shown February exposure must be genuinely visible");
    let jump_y = jumped.top() - viewport(&h).top();
    assert!((-1.0..=100.0).contains(&jump_y), "land at the beginning of the date, not any random visible row: {jump_y}");
    same_viewport(before_viewport, viewport(&h));
    same_library(&before, &library_state(&mut h));
    assert_eq!(h.app.session.selection, selection);
    assert_eq!(h.app.session.visible_cloned(), visible);
    assert_eq!(marks(&h), physical);
    // Idle frames must retain the jump before an actual warm excursion.
    for _ in 0..4 {
        h.step();
    }
    let idle = onscreen(&h, target).unwrap();
    assert!((idle.top() - viewport(&h).top() - jump_y).abs() <= 1.0);

    let review = enter_and_return(&mut h, view, &selection);
    assert_returned_date_geometry(&h, view, before_viewport, target, active, jump_y);
    same_library(&before, &library_state(&mut h));
    assert_eq!(h.app.session.selection, selection);
    assert_eq!(h.app.session.visible_cloned(), visible);
    assert_eq!(marks(&h), physical);
    let after_run = h.app.run("cull.state", json!({})).unwrap();
    for key in ["run", "photo", "place", "scope", "shown"] {
        assert_eq!(after_run[key], review[key], "return changed frozen Review {key}");
    }
    for key in ["picked", "rejected", "skipped"] {
        assert_eq!(after_run["counts"][key], review["counts"][key], "return changed Review decision count {key}");
    }
}

#[test]
fn date_destination_photo_grid_at_desktop_width() {
    date_jump_roundtrip("date-jump-photo", ViewMode::PhotoGrid, [1440.0, 800.0]);
}

#[test]
fn date_destination_square_grid_at_compact_width() {
    date_jump_roundtrip("date-jump-square", ViewMode::SquareGrid, [1025.0, 800.0]);
}

#[test]
fn modal_dismisses_date_picker_and_closed_grid_does_not_index() {
    let (_lib, mut h, ids) = fixture("date-jump-modal", ViewMode::PhotoGrid, [1280.0, 800.0]);
    command(&mut h, "library.sort", json!({"key":"captureDate","ascending":false,"group":"month"}));
    command(&mut h, "library.select", json!({"ids":[ids[23].0],"active":ids[23].0}));
    settle_active_follow(&mut h);
    assert!(h.app.caches.grid.date_jump.test_scanned().is_none(), "closed date picker must not create an index");
    let original = library_state(&mut h);
    let physical = marks(&h);
    let scroll = h.app.grid_scroll.unwrap();
    let active = onscreen(&h, ids[23]).unwrap();
    click(&mut h, JUMP);
    assert!(crate::control::widget_hit(&h.app, FEBRUARY).is_some());
    assert_eq!(h.app.caches.grid.date_jump.test_scanned(), Some(23));
    // An independently authorized application modal may arrive while the
    // date picker is open. Its real widget layer must own the next input,
    // and dismiss the old popup rather than reviving a stale calendar action.
    command(&mut h, "app.settings", json!({"tab":"general"}));
    assert!(h.app.ui.dialog.is_some());
    assert!(crate::control::widget_hit(&h.app, "field:settingsFilter").is_some(), "real Settings modal");
    assert!(crate::control::widget_hit(&h.app, FEBRUARY).is_none(), "date destinations must not exist behind the modal");
    ask(&mut h, "ui.key", json!({"key":"Escape"}));
    assert!(h.app.ui.dialog.is_none());
    for _ in 0..4 {
        h.step();
    }
    assert!(crate::control::widget_hit(&h.app, FEBRUARY).is_none(), "old date popup must not revive after modal dismissal");
    assert!(h.app.caches.grid.date_jump.test_scanned().is_none(), "dismissed picker cannot continue indexing");
    assert!((h.app.grid_scroll.unwrap() - scroll).abs() <= 1.0);
    assert!((onscreen(&h, ids[23]).unwrap().top() - active.top()).abs() <= 1.0);
    same_library(&original, &library_state(&mut h));
    assert_eq!(marks(&h), physical);
    // The same visible control can still perform a new, explicit jump.
    click(&mut h, JUMP);
    click(&mut h, FEBRUARY);
    assert!(onscreen(&h, ids[6]).is_some());
    assert!(onscreen(&h, ids[23]).is_none());
    same_library(&original, &library_state(&mut h));
    assert_eq!(marks(&h), physical);
}

#[test]
fn editorial_ribbon_jumps_to_real_visible_card_and_resume_keeps_same_frozen_run() {
    let (_lib, mut h, ids) = fixture("editorial-ribbon-resume", ViewMode::PhotoGrid, [1440.0, 900.0]);
    assert!(crate::control::widget_hit(&h.app, "grid:ribbon:2026-02").is_none());
    assert!(crate::control::widget_hit(&h.app, "grid:resume").is_none());
    command(&mut h, "library.sort", json!({"key":"captureDate","ascending":false,"group":"month"}));
    command(&mut h, "library.select", json!({"ids":[ids[23].0],"active":ids[23].0}));
    let physical = marks(&h);
    let before = library_state(&mut h);
    let selection = h.app.session.selection.clone();
    let target = ids[6];
    assert!(onscreen(&h, target).is_none());
    click(&mut h, "grid:ribbon:2026-02");
    assert!(onscreen(&h, target).is_some());
    assert_eq!(marks(&h), physical);
    same_library(&before, &library_state(&mut h));
    let run = enter_and_return(&mut h, ViewMode::PhotoGrid, &selection);
    assert!(onscreen(&h, target).is_some(), "warm excursion retains date destination");
    click(&mut h, "grid:resume");
    assert_eq!(h.app.ui.view, ViewMode::Cull);
    let after = h.app.run("cull.state", json!({})).unwrap();
    for key in ["run", "photo", "place", "scope", "shown"] {
        assert_eq!(after[key], run[key], "resume changed {key}");
    }
    assert_eq!(marks(&h), physical);
    click(&mut h, "lens:grid");
    command(&mut h, "library.filter", json!({"rating":4,"ratingOp":"atLeast","wait":true}));
    assert!(crate::control::widget_hit(&h.app, "grid:resume").is_none(), "incompatible source is not a resume");
}

#[test]
fn ribbon_preserves_empty_calendar_years_and_never_filters_or_marks() {
    let (_lib, mut h, ids) = fixture("editorial-ribbon-sparse", ViewMode::PhotoGrid, [1440.0, 900.0]);
    let mut ops = Vec::new();
    for (i, &id) in ids.iter().enumerate() {
        let year = if i / 4 == 1 {
            2027
        } else if i / 4 == 5 {
            2030
        } else {
            2026
        };
        ops.push(Op::SetCaptured { id, captured: Some(format!("{year}-{:02}-{:02}T10:00:00", i / 4 + 1, i % 4 + 1)) });
    }
    h.app.session.commit("Sparse dates", Op::Batch { ops }).unwrap();
    command(&mut h, "library.sort", json!({"key":"captureDate","ascending":false,"group":"month"}));
    let x = |key: &str| crate::control::widget_hit(&h.app, &format!("grid:ribbon:{key}")).unwrap().interact_rect.center().x;
    let jan = x("2026-01");
    let may = x("2026-05");
    let feb = x("2027-02");
    let june = x("2030-06");
    assert!(((feb - may) / (may - jan) - 9.0 / 4.0).abs() < 0.1, "actual empty months occupy calendar time");
    assert!(((june - feb) / (may - jan) - 40.0 / 4.0).abs() < 0.2, "actual empty years occupy calendar time");
    assert!(crate::control::widget_hit(&h.app, "grid:ribbon:2028-02").is_none());
    let natural = library_state(&mut h);
    let physical = marks(&h);
    click(&mut h, "grid:ribbon:2027-02");
    assert!(onscreen(&h, ids[6]).is_some());
    assert_eq!(marks(&h), physical);
    same_library(&natural, &library_state(&mut h));
}
