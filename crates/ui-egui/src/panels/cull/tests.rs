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
fn actual_escape_leaves_board_for_stage_then_returns_to_same_square_grid() {
    use crate::state::ViewMode;
    let lib = SyntheticLibrary::with_photos("cull-escape-route", 3);
    let mut h = Headless::new(lib.app(), [1200.0, 800.0], 1.0);
    let r = h.request("engine.execute", json!({"command":"view.squareGrid"}), TIMEOUT);
    assert_eq!(r["ok"], true, "{r}");
    assert!(h.step_until(TIMEOUT, |h| h.app.ui.view == ViewMode::SquareGrid && h.app.widgets.iter().any(|(id, _)| id == "lens:cull")));
    assert_eq!(h.app.ui.last_grid, ViewMode::SquareGrid);
    let selection = h.app.session.selection.clone();
    let ids = h.app.session.visible_cloned();
    let click = |h: &mut Headless, id: &str| {
        let r = h.request("ui.clickWidget", json!({"id":id}), TIMEOUT);
        assert_eq!(r["ok"], true, "{r}");
    };
    click(&mut h, "lens:cull");
    assert!(h.step_until(TIMEOUT, |h| h.app.cull_view.mode == Mode::Start && h.app.widgets.iter().any(|(id, _)| id == "cull:start")));
    click(&mut h, "cull:start");
    assert!(h.step_until(TIMEOUT, |h| h.app.cull_view.mode == Mode::Stage && h.app.widgets.iter().any(|(id, _)| id == "cull:keep")));
    let before = h.app.run("cull.state", json!({})).unwrap();
    click(&mut h, "cull:board");
    assert!(h.step_until(TIMEOUT, |h| h.app.cull_view.mode == Mode::Board
        && h.app.widgets.iter().any(|(id, _)| matches!(id.as_str(), "cull:board:back" | "cull:board:emptyBack"))));
    key(&mut h, "Escape");
    assert_eq!(h.app.ui.view, ViewMode::Cull, "the first Escape does not leave Review");
    assert_eq!(h.app.cull_view.mode, Mode::Stage, "the actual Board Escape returns to Stage");
    assert!(h.step_until(TIMEOUT, |h| h.app.widgets.iter().any(|(id, _)| id == "cull:keep")));
    key(&mut h, "Escape");
    assert_eq!(h.app.ui.view, ViewMode::SquareGrid, "Stage Escape returns to the original grid presentation");
    assert_eq!(h.app.ui.last_grid, ViewMode::SquareGrid);
    assert_eq!(h.app.session.selection, selection);
    assert!(ids.iter().all(|id| h.app.session.catalog.photo(*id).unwrap().flag == Flag::None));
    let after = h.app.run("cull.state", json!({})).unwrap();
    for key in ["run", "photo", "place", "scope", "shown"] {
        assert_eq!(after[key], before[key], "navigation changed {key}");
    }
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
fn new_stack_affordance_is_visible_in_stage_and_refresh_keeps_place_and_flags() {
    let lib = SyntheticLibrary::with_photos("cull-refresh-visible", 3);
    let mut app = lib.app();
    let mut ids = app.session.visible_cloned();
    ids.sort_unstable();
    for path in lib.paths() {
        std::fs::remove_file(path).unwrap();
    }
    let mut h = Headless::new(app, [1024.0, 720.0], 1.0);
    h.app.run("view.cull", json!({"ids":ids})).unwrap();
    key(&mut h, "Enter");
    h.app.session.catalog.apply(lightcraft_catalog::Op::SetFlag { id: ids[0], flag: Flag::Pick }).unwrap();
    key(&mut h, "Right");
    h.step();
    let here = h.app.session.cull_run.as_ref().unwrap().staged();
    let visible = |h: &Headless| h.app.widgets.iter().find(|(id, _)| id == "cull:refresh-stacks").map(|(_, r)| *r);
    assert!(visible(&h).is_none());
    h.app.session.catalog.add_look_hashes(&ids.iter().map(|&id| (id, 0xaaaa_aaaa_aaaa_aaaa)).collect::<Vec<_>>());
    h.step();
    assert_eq!(h.app.session.cull_run.as_ref().unwrap().run().counts().stops, 3);
    let button = visible(&h).expect("new stack updates have a visible action without opening More");
    assert!(button.is_positive() && button.bottom() < h.app.canvas_rect.unwrap().top() && button.right() < h.size.x);
    let r = h.request("ui.clickWidget", json!({"id":"cull:refresh-stacks"}), TIMEOUT);
    assert_eq!(r["ok"], true, "{r}");
    h.step();
    let run = h.app.session.cull_run.as_ref().unwrap();
    assert_eq!(run.staged(), here);
    assert_eq!(run.run().counts().stops, 1);
    assert_eq!(h.app.session.catalog.photo(ids[0]).unwrap().flag, Flag::Pick);
    assert!(visible(&h).is_none(), "refresh clears the update notice");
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
fn board_contact_sheets_do_not_expand_to_scroll_viewport() {
    // The geometry must come from genuine laid-out board rows, not a pure
    // size estimate. Six three-frame fixture stacks fit in the bounded initial board window.
    let lib = SyntheticLibrary::with_photos("cull-board-row-height", 18);
    let mut app = lib.app();
    let mut ids = app.session.visible_cloned();
    ids.sort_unstable();
    for group in ids.chunks(3) {
        app.run("stack.group", json!({"ids":group,"top":group[0],"collapsed":false})).unwrap();
    }
    // Geometry is independent of decode success. Keep every fixture unread so
    // the test also checks that a visible placeholder cannot acknowledge a row.
    for path in lib.paths() {
        std::fs::remove_file(path).unwrap();
    }
    let mut h = Headless::new(app, [1440.0, 900.0], 1.0);
    h.app.run("view.cull", json!({"ids":ids,"name":"Six contact sheets"})).unwrap();
    key(&mut h, "Enter");
    key(&mut h, "R");
    for _ in 0..4 {
        h.step();
    }
    let row_tops = |h: &Headless| {
        let rows = h.app.cull_view.board["rows"].as_array().expect("real board rows");
        assert_eq!(rows.len(), 6);
        rows.iter()
            .filter_map(|row| {
                let stop = row["stop"].as_u64().unwrap();
                let frames = row["frames"].as_array().unwrap();
                assert_eq!(frames.len(), 3);
                let rects: Vec<_> = frames
                    .iter()
                    .filter_map(|id| {
                        h.app.widgets.iter().find(|(name, _)| name == &format!("cull:board:{stop}:{}", id.as_u64().unwrap())).map(|(_, r)| *r)
                    })
                    .collect();
                if rects.len() != frames.len()
                    || !rects.iter().all(|r| r.is_positive() && r.top() >= 0.0 && r.bottom() <= h.size.y && r.left() >= 0.0 && r.right() <= h.size.x)
                {
                    return None;
                }
                Some(rects[0].top())
            })
            .collect::<Vec<_>>()
    };
    let tops = row_tops(&h);
    assert!(tops.len() >= 2, "at 1440×900 at least two complete rows must be visible: {tops:?}");
    assert!((80.0..=300.0).contains(&(tops[1] - tops[0])), "row spacing must follow contact-sheet content rather than viewport height: {tops:?}");
    h.size = egui::vec2(1100.0, 700.0);
    for _ in 0..4 {
        h.step();
    }
    let compact = row_tops(&h);
    assert!(!compact.is_empty(), "compact window must show a genuine contact sheet");
    assert!(compact.windows(2).all(|pair| pair[1] - pair[0] <= 300.0), "compact rows must not grow to viewport height: {compact:?}");
    assert!(h.app.cull_view.board["rows"].as_array().unwrap().iter().all(|row| row["onScreen"] == false));
    assert!(ids.iter().all(|id| h.app.session.catalog.photo(*id).unwrap().flag == Flag::None));
}

#[test]
fn oversized_board_row_has_only_explicit_stage_navigation() {
    for manual in [true, false] {
        oversized_board_navigation_case(manual);
    }
}

fn assert_oversized_board_row(h: &Headless, giant_stop: u32, large: &[lightcraft_catalog::PhotoId], why: &lightcraft_cull::stops::Why, manual: bool) {
    let row = h.app.cull_view.board["rows"].as_array().unwrap().iter().find(|r| r["stop"] == giant_stop).unwrap();
    assert_eq!(row["oversized"], large.len());
    assert_eq!(row["why"], json!(why));
    let title = format!("{} {:02}", if manual { "Stack" } else { "Time group" }, giant_stop + 1);
    let (_, lines) = compact_notice_paint(h, &title, true);
    assert_eq!(lines, 1);
    if !manual {
        access_text(h, "grouped by capture timing, not a verified shutter burst");
    }
    assert_eq!(row["frames"], json!([]));
    assert!(!row["onScreen"].as_bool().unwrap());
    assert!(crate::control::widget_hit(&h.app, &format!("cull:board:apply:{giant_stop}")).is_none());
    assert!(crate::control::widget_hit(&h.app, &format!("cull:board:{giant_stop}:{}", large[0].0)).is_none());
    // The Board header must not re-clone the giant staged stack's frames or decision plan.
    let snapshot = super::snapshot(&h.app).unwrap();
    assert!(snapshot.frames.is_empty());
    assert!(snapshot.keep_scope.is_none());
}

fn assert_restricted_oversized_board_row(
    h: &mut Headless,
    large: &[lightcraft_catalog::PhotoId],
    why: &lightcraft_cull::stops::Why,
    all: &[lightcraft_catalog::PhotoId],
) {
    // A new restricted run may contain only two frames of this huge stack.
    // Its tiny actual row stays eligible; the stale Stage plan must not
    // re-materialize the 255 outside members for every Board header paint.
    h.app.run("view.cull", json!({"ids":[large[0],large[1]],"restart":true})).unwrap();
    key(h, "Enter");
    key(h, "R");
    assert!(h.step_until(TIMEOUT, |h| h.app.cull_view.board["rows"].as_array().is_some_and(|rows| rows.len() == 1)));
    let row = &h.app.cull_view.board["rows"][0];
    assert_eq!(row["frames"], json!([large[0].0, large[1].0]));
    assert_eq!(row["hidden"], 255);
    assert_eq!(row["why"], json!(why));
    assert!(row["oversized"].is_null());
    let snapshot = super::snapshot(&h.app).unwrap();
    assert!(snapshot.frames.is_empty());
    assert!(snapshot.keep_scope.is_none());
    assert!(all.iter().all(|id| h.app.session.catalog.photo(*id).unwrap().flag == Flag::None));
}

fn oversized_board_navigation_case(manual: bool) {
    use lightcraft_catalog::{Op, Photo, Source};
    use lightcraft_cull::stops::Why;
    let lib = SyntheticLibrary::with_photos(if manual { "cull-board-oversized" } else { "cull-board-oversized-inferred" }, 2);
    let mut app = lib.app();
    let small = app.session.visible_cloned();
    let mut large = Vec::new();
    for n in 0..257 {
        let id = app.session.catalog.alloc_photo_id();
        let name = format!("large-{n:04}.jpg");
        let when = "2026-06-01T12:00:00";
        let mut p = Photo::new(id, Source::File { path: format!("/nowhere/{name}") }, &name, "JPEG", 40, 30, when);
        // Avoid the all-at-one-timestamp typed-clock guard in the
        // inferred case; 257 captures at distinct 100ms timestamps fit the ordinary
        // 400-frame / 300s rules, without asserting physical trigger truth.
        p.captured = Some(if manual { when.into() } else { format!("2026-06-01T12:00:{:02}.{:03}", n / 10, (n % 10) * 100) });
        app.session.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
        large.push(id);
    }
    app.run("stack.group", json!({"ids":small,"top":small[0],"collapsed":false})).unwrap();
    if manual {
        app.run("stack.group", json!({"ids":large,"top":large[0],"collapsed":false})).unwrap();
    }
    let giant_stop = app.session.catalog.stops().stop_of(large[0].0).unwrap() as u32;
    let why = if manual { Why::ByHand } else { Why::Burst };
    assert_eq!(app.session.catalog.stops().why(giant_stop as usize), why);
    assert_eq!(app.session.catalog.stops().frames(giant_stop as usize).len(), large.len());
    let all = large.iter().chain(small.iter()).copied().collect::<Vec<_>>();
    let mut h = Headless::new(app, [1440.0, 900.0], 1.0);
    h.view.ctx.enable_accesskit();
    h.app.run("view.cull", json!({"ids":all})).unwrap();
    key(&mut h, "Enter");
    h.app.run("cull.go", json!({"stop":giant_stop})).unwrap();
    key(&mut h, "R");
    let open = format!("cull:board:open:{giant_stop}");
    assert!(h.step_until(TIMEOUT, |h| crate::control::widget_hit(&h.app, &open).is_some_and(|hit| hit.enabled)));
    assert_oversized_board_row(&h, giant_stop, &large, &why, manual);
    key(&mut h, "1");
    key(&mut h, "Space");
    key(&mut h, "Enter");
    assert!(all.iter().all(|id| h.app.session.catalog.photo(*id).unwrap().flag == Flag::None));
    let reply = h.request("ui.clickWidget", json!({"id":open}), TIMEOUT);
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(h.step_until(TIMEOUT, |h| h.app.cull_view.mode == Mode::Stage));
    assert_eq!(h.app.session.cull_run.as_ref().unwrap().run().place().stop, giant_stop);
    let stage = super::snapshot(&h.app).unwrap();
    assert_eq!(stage.frames.len(), large.len(), "Stage is still the full explicit review");
    assert!(all.iter().all(|id| h.app.session.catalog.photo(*id).unwrap().flag == Flag::None));
    assert_restricted_oversized_board_row(&mut h, &large, &why, &all);
}

#[test]
fn board_pointer_gesture_and_return_same_batch_cannot_commit_yesterdays_row() {
    let lib = SyntheticLibrary::with_photos("cull-board-mixed-pointer-return", 6);
    let mut app = lib.on_disk_app();
    let mut ids = app.session.visible_cloned();
    ids.sort_unstable();
    for group in ids.chunks(2) {
        app.run("stack.group", json!({"ids":group,"top":group[0],"collapsed":false})).unwrap();
    }
    let mut h = Headless::new(app, [1440.0, 900.0], 1.0);
    h.app.run("view.cull", json!({"ids":ids})).unwrap();
    key(&mut h, "Enter");
    key(&mut h, "R");
    let frames = |h: &Headless, stop| {
        h.app.cull_view.board["rows"]
            .as_array()
            .and_then(|rows| rows.iter().find(|row| row["stop"] == stop))
            .and_then(|row| row["frames"].as_array())
            .map(|ids| ids.iter().map(|id| id.as_u64().unwrap()).collect::<Vec<_>>())
    };
    assert!(h.step_until(TIMEOUT, |h| [0, 1].into_iter().all(|stop| {
        h.app.cull_view.board["rows"].as_array().is_some_and(|rows| rows.iter().any(|row| row["stop"] == stop && row["onScreen"] == true))
    })));
    key(&mut h, "2");
    assert!(h.step_until(TIMEOUT, |h| crate::control::widget_hit(&h.app, "cull:board:apply:0").is_some_and(|hit| hit.enabled)));
    let row0 = frames(&h, 0).unwrap();
    let row1 = frames(&h, 1).unwrap();
    let id = format!("cull:board:1:{}", row1[1]);
    let at = crate::control::widget_rect(&h.app, &id).expect("second row real tile").center();
    assert!(crate::control::widget_hit(&h.app, &id).is_some_and(|hit| hit.enabled && hit.interact_rect.contains(at)));
    let m = egui::Modifiers::NONE;
    let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: m };
    let enter = |pressed| egui::Event::Key { key: egui::Key::Enter, physical_key: Some(egui::Key::Enter), pressed, repeat: false, modifiers: m };
    h.events.extend([egui::Event::PointerMoved(at), button(true), enter(true)]);
    h.step();
    let open = |h: &Headless| ids.iter().all(|id| h.app.session.catalog.photo(*id).unwrap().flag == Flag::None);
    assert!(open(&h), "keyboard processed before the pointer must not apply the old row");
    h.events.extend([enter(false), button(false)]);
    h.step();
    assert!(open(&h), "pointer selection is only a draft");
    assert_eq!(h.app.cull_view.board_cursor.0, 1, "real pointer selects the new row");
    // A fresh explicit keyboard choice and subsequent Return after paint
    // is still a valid gesture on the newly focused row.
    key(&mut h, "2");
    assert!(h.step_until(TIMEOUT, |h| crate::control::widget_hit(&h.app, "cull:board:apply:1").is_some_and(|hit| hit.enabled)));
    key(&mut h, "Enter");
    assert_eq!(h.app.session.catalog.photo(lightcraft_catalog::PhotoId(row1[1])).unwrap().flag, Flag::Pick);
    assert_eq!(h.app.session.catalog.photo(lightcraft_catalog::PhotoId(row1[0])).unwrap().flag, Flag::Reject);
    let outside = |h: &Headless| ids.iter().filter(|id| !row1.contains(&id.0)).all(|id| h.app.session.catalog.photo(*id).unwrap().flag == Flag::None);
    assert!(outside(&h));
    assert!(row0.iter().all(|id| h.app.session.catalog.photo(lightcraft_catalog::PhotoId(*id)).unwrap().flag == Flag::None));
    // Separate real pointer-only Apply remains enabled by prior completed
    // paint; the mixed-event guard must not invalidate all pointer proof.
    key(&mut h, "Backspace");
    assert!(h.step_until(TIMEOUT, open));
    assert!(h.step_until(TIMEOUT, |h| {
        h.app.cull_view.board["rows"].as_array().is_some_and(|rows| rows.iter().any(|row| row["stop"] == 1 && row["onScreen"] == true))
    }));
    key(&mut h, "2");
    assert!(h.step_until(TIMEOUT, |h| crate::control::widget_hit(&h.app, "cull:board:apply:1").is_some_and(|hit| hit.enabled)));
    let reply = h.request("ui.clickWidget", json!({"id":"cull:board:apply:1"}), TIMEOUT);
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(h.step_until(TIMEOUT, |h| h.app.session.catalog.photo(lightcraft_catalog::PhotoId(row1[1])).unwrap().flag == Flag::Pick));
    assert_eq!(h.app.session.catalog.photo(lightcraft_catalog::PhotoId(row1[0])).unwrap().flag, Flag::Reject);
    assert!(outside(&h));
}

fn check_board_item(h: &Headless, name: &str, ordinal: usize, photo: u64) -> egui::accesskit::NodeId {
    use egui::accesskit::{Action, Role};
    let (id, node) = access_node(h, name);
    let full = format!("Review stack {ordinal} of 13");
    assert_eq!(node.role(), Role::ListItem);
    assert!(
        node.label().is_some_and(|label| {
            label.contains(&full) && label.contains(&h.app.session.catalog.photo(lightcraft_catalog::PhotoId(photo)).unwrap().file_name)
        }),
        "{node:?}"
    );
    assert!(node.supports_action(Action::Focus) && node.supports_action(Action::Click));
    let tree = craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).unwrap();
    assert_eq!(
        tree.update().nodes.iter().filter(|(_, n)| n.role() == Role::Group && n.label() == Some(full.as_str())).count(),
        1,
        "one actual accessible card group for the logical row"
    );
    id
}

fn check_board_apply(h: &Headless, stop: u32, ordinal: usize) -> egui::accesskit::NodeId {
    use egui::accesskit::Role;
    let (id, node) = access_node(h, &format!("cull:board:apply:{stop}"));
    assert_eq!(node.role(), Role::Button);
    assert!(node.label().is_some_and(|label| label.contains(&format!("Review stack {ordinal} of 13"))));
    id
}

fn assert_accesskit_board_exact_apply(
    h: &mut Headless,
    ids: &[lightcraft_catalog::PhotoId],
    row6: &[u64],
    f: usize,
    apply6: egui::accesskit::NodeId,
) {
    use egui::accesskit::Action;
    let row = |h: &Headless, stop: u32| h.app.cull_view.board["rows"].as_array()?.iter().find(|row| row["stop"] == stop).cloned();
    let ready = |h: &Headless, stop| crate::control::widget_hit(&h.app, &format!("cull:board:apply:{stop}")).is_some_and(|hit| hit.enabled);
    let all_open = |h: &Headless| ids.iter().all(|id| h.app.session.catalog.photo(*id).unwrap().flag == Flag::None);
    let keep = row(h, 6).unwrap()["keep"].as_array().unwrap().clone();
    if keep.contains(&json!(row6[1 - f])) {
        let (other, _) = access_node(h, &format!("cull:board:6:{}", row6[1 - f]));
        access_action(h, Action::Click, other);
    }
    assert!(h.step_until(TIMEOUT, |h| ready(h, 6)));
    assert_eq!(row(h, 6).unwrap()["keep"], json!([row6[f]]));
    access_action(h, Action::Focus, apply6);
    let tree = craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).unwrap();
    assert_eq!(tree.update().focus, apply6);
    access_action(h, Action::Click, apply6);
    assert!(h.step_until(TIMEOUT, |h| { h.app.session.catalog.photo(lightcraft_catalog::PhotoId(row6[f])).unwrap().flag == Flag::Pick }));
    assert_eq!(h.app.session.catalog.photo(lightcraft_catalog::PhotoId(row6[1 - f])).unwrap().flag, Flag::Reject);
    assert!(ids.iter().filter(|id| !row6.contains(&id.0)).all(|id| h.app.session.catalog.photo(*id).unwrap().flag == Flag::None));
    key(h, "Backspace");
    assert!(h.step_until(TIMEOUT, all_open));
}

fn assert_continuous_board_pointer_apply_and_undo(
    h: &mut Headless,
    ids: &[lightcraft_catalog::PhotoId],
    frames: &[u64],
    state_before: &serde_json::Value,
) {
    let input = |h: &mut Headless, method: &str, args: serde_json::Value| {
        let r = h.request(method, args, TIMEOUT);
        assert_eq!(r["ok"], true, "{r}");
    };
    let all_open = |h: &Headless| ids.iter().all(|id| h.app.session.catalog.photo(*id).unwrap().flag == Flag::None);
    input(h, "ui.clickWidget", json!({"id":"cull:board:apply:0"}));
    assert!(h.step_until(TIMEOUT, |h| h.app.session.catalog.photo(lightcraft_catalog::PhotoId(frames[1])).unwrap().flag == Flag::Pick));
    assert_eq!(h.app.session.catalog.photo(lightcraft_catalog::PhotoId(frames[0])).unwrap().flag, Flag::Reject);
    assert!(ids.iter().filter(|id| !frames.contains(&id.0)).all(|id| h.app.session.catalog.photo(*id).unwrap().flag == Flag::None));
    assert_eq!(h.app.cull_view.mode, Mode::Board);
    assert_eq!(h.app.cull_view.board["firstRow"], 0);
    key(h, "Backspace");
    assert!(h.step_until(TIMEOUT, all_open));
    assert_eq!(h.app.cull_view.mode, Mode::Board, "Undo must not return to Stage");
    assert_eq!(h.app.cull_view.board["firstRow"], 0);
    let state_after = h.app.run("cull.state", json!({})).unwrap();
    for name in ["run", "photo", "place", "scope", "shown"] {
        assert_eq!(state_before[name], state_after[name]);
    }
    // Keyboard navigation can go beyond the former page without changing
    // flags or sending a stale row Apply. Actual visible row follows focus.
    for _ in 0..7 {
        key(h, "Down");
    }
    assert!(h.step_until(TIMEOUT, |h| h.app.cull_view.board["firstRow"].as_u64().is_some_and(|x| x > 0)));
    assert!(all_open(h));
}

#[test]
fn continuous_board_accesskit_uses_absolute_positions_and_stable_exact_focus() {
    use egui::accesskit::Action;
    let lib = SyntheticLibrary::with_photos("board-accessible-absolute-focus", 26);
    let mut app = lib.on_disk_app();
    let mut ids = app.session.visible_cloned();
    ids.sort_unstable();
    for group in ids.chunks(2) {
        app.run("stack.group", json!({"ids":group,"top":group[0],"collapsed":false})).unwrap();
    }
    let mut h = Headless::new(app, [1440.0, 900.0], 1.0);
    h.view.ctx.enable_accesskit();
    h.app.run("view.cull", json!({"ids":ids,"name":"Thirteen authored stacks"})).unwrap();
    key(&mut h, "Enter");
    key(&mut h, "R");
    let row = |h: &Headless, stop: u32| h.app.cull_view.board["rows"].as_array()?.iter().find(|row| row["stop"] == stop).cloned();
    let frames = |h: &Headless, stop| row(h, stop).unwrap()["frames"].as_array().unwrap().iter().map(|id| id.as_u64().unwrap()).collect::<Vec<_>>();
    let painted = |h: &Headless, stop| row(h, stop).is_some_and(|row| row["onScreen"] == true);
    let all_open = |h: &Headless| ids.iter().all(|id| h.app.session.catalog.photo(*id).unwrap().flag == Flag::None);
    assert!(h.step_until(TIMEOUT, |h| painted(h, 0)));
    assert_eq!(h.app.cull_view.board["totalRows"], 13);
    for _ in 0..6 {
        key(&mut h, "Down");
    }
    key(&mut h, "Up");
    assert!(h.step_until(TIMEOUT, |h| painted(h, 5) && painted(h, 6)));
    assert_eq!(h.app.cull_view.board_cursor.0, 5);
    key(&mut h, "2");
    let ready = |h: &Headless, stop| crate::control::widget_hit(&h.app, &format!("cull:board:apply:{stop}")).is_some_and(|hit| hit.enabled);
    assert!(h.step_until(TIMEOUT, |h| ready(h, 5)));
    let row5 = frames(&h, 5);
    let row6 = frames(&h, 6);
    let fifth_name = format!("cull:board:5:{}", row5[1]);
    let old_keep = row(&h, 6).unwrap()["keep"].as_array().unwrap().clone();
    let f = row6.iter().position(|id| !old_keep.contains(&json!(id))).expect("one frame not yet chosen");
    let sixth_name = format!("cull:board:6:{}", row6[f]);
    let tile5 = check_board_item(&h, &fifth_name, 6, row5[1]);
    let tile6 = check_board_item(&h, &sixth_name, 7, row6[f]);
    let apply5 = check_board_apply(&h, 5, 6);
    let apply6 = check_board_apply(&h, 6, 7);
    assert_ne!(tile5, tile6);
    assert_ne!(apply5, apply6);
    assert!(!h.painted_text().iter().any(|s| s.contains("Review stack 6 of 13") || s.contains("Review stack 7 of 13")));

    // Native focus is not the Board keyboard cursor. Enter on the actual
    // focused tile must choose that tile as a draft, not apply yesterday's
    // still-ready row 5 before egui handles the real focused control.
    access_action(&mut h, Action::Focus, tile6);
    let tree = craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).unwrap();
    assert_eq!(tree.update().focus, tile6);
    key(&mut h, "Enter");
    assert!(all_open(&h), "native Enter cannot commit the old logical cursor");
    assert_eq!(h.app.cull_view.board_cursor, (6, f));
    assert!(row(&h, 6).unwrap()["keep"].as_array().unwrap().contains(&json!(row6[f])));

    // An old node id must not be recycled to the same slot in another window.
    let at = crate::control::widget_rect(&h.app, "cull:board:scroll").unwrap().center();
    let input = |h: &mut Headless, method: &str, args: serde_json::Value| {
        let r = h.request(method, args, TIMEOUT);
        assert_eq!(r["ok"], true, "{r}");
    };
    input(&mut h, "ui.move", json!({"x":at.x,"y":at.y}));
    input(&mut h, "ui.scroll", json!({"dy":-4000.0,"source":"trackpad"}));
    assert!(h.step_until(TIMEOUT, |h| painted(h, 12)));
    let tail = frames(&h, 12);
    let tail_id = check_board_item(&h, &format!("cull:board:12:{}", tail[0]), 13, tail[0]);
    let tail_apply = check_board_apply(&h, 12, 13);
    assert!(![tile5, tile6, apply5, apply6].contains(&tail_id));
    assert!(![tile5, tile6, apply5, apply6].contains(&tail_apply));
    assert!(crate::control::widget_hit(&h.app, &sixth_name).is_none());
    let tail_keep = row(&h, 12).unwrap()["keep"].clone();
    access_action(&mut h, Action::Click, tile6);
    access_action(&mut h, Action::Click, apply6);
    assert!(all_open(&h));
    assert_eq!(row(&h, 12).unwrap()["keep"], tail_keep);

    // Real wheel return, not a page command. Both absolute names and ids
    // follow the same photos even though they occupy different window slots.
    input(&mut h, "ui.scroll", json!({"dy":4000.0,"source":"trackpad"}));
    assert!(h.step_until(TIMEOUT, |h| painted(h, 0)));
    input(&mut h, "ui.scroll", json!({"dy":-1260.0,"source":"trackpad"}));
    assert!(h.step_until(TIMEOUT, |h| painted(h, 5) && painted(h, 6)));
    assert_eq!(check_board_item(&h, &fifth_name, 6, row5[1]), tile5);
    assert_eq!(check_board_item(&h, &sixth_name, 7, row6[f]), tile6);
    assert_eq!(check_board_apply(&h, 5, 6), apply5);
    assert_eq!(check_board_apply(&h, 6, 7), apply6);
    assert!(all_open(&h));
    assert_accesskit_board_exact_apply(&mut h, &ids, &row6, f, apply6);
}

#[test]
fn actual_continuous_board_scroll_preserves_draft_and_only_applies_a_fully_visible_exact_row() {
    let lib = SyntheticLibrary::with_photos("cull-continuous-wheel", 24);
    let mut app = lib.on_disk_app();
    let mut ids = app.session.visible_cloned();
    ids.sort_unstable();
    for group in ids.chunks(2) {
        app.run("stack.group", json!({"ids":group,"top":group[0],"collapsed":false})).unwrap();
    }
    let mut h = Headless::new(app, [1440.0, 900.0], 1.0);
    h.app.run("view.cull", json!({"ids":ids,"name":"Twelve authored stacks"})).unwrap();
    key(&mut h, "Enter");
    key(&mut h, "R");
    let row0 = |h: &Headless| h.app.cull_view.board["rows"].as_array().into_iter().flatten().find(|row| row["stop"] == 0).cloned();
    let wait_row0 = |h: &mut Headless| {
        assert!(h.step_until(TIMEOUT, |h| row0(h).is_some_and(|row| row["onScreen"] == true)));
    };
    wait_row0(&mut h);
    let first = h.app.cull_view.board.clone();
    assert_eq!(first["totalRows"], 12);
    assert_eq!(first["firstRow"], 0);
    assert!(first["page"].is_null() && first["pages"].is_null());
    assert!(first["rows"].as_array().unwrap().len() <= 8);
    for id in ["cull:board:next", "cull:board:previous", "cull:board:commit"] {
        assert!(crate::control::widget_hit(&h.app, id).is_none(), "{id} is legacy paging");
    }
    let state_before = h.app.run("cull.state", json!({})).unwrap();
    let frames = row0(&h).unwrap()["frames"].as_array().unwrap().iter().map(|x| x.as_u64().unwrap()).collect::<Vec<_>>();
    assert_eq!(frames.len(), 2);
    // Real keyboard selects the second frame. No mark before an explicit
    // exact-row gesture, and no carried proof from the prior displayed keep.
    key(&mut h, "2");
    wait_row0(&mut h);
    assert_eq!(row0(&h).unwrap()["keep"], json!([frames[1]]));
    let ready = |h: &Headless| crate::control::widget_hit(&h.app, "cull:board:apply:0").is_some_and(|hit| hit.enabled);
    assert!(h.step_until(TIMEOUT, ready));
    let view = crate::control::widget_rect(&h.app, "cull:board:scroll").expect("real continuous viewport");
    let apply_rect = crate::control::widget_rect(&h.app, "cull:board:apply:0").expect("row-local action");
    let first_tile = crate::control::widget_rect(&h.app, &format!("cull:board:0:{}", frames[0])).expect("first visible photo");
    let second_tile = crate::control::widget_rect(&h.app, &format!("cull:board:0:{}", frames[1])).expect("second visible photo");
    let contact_strip = apply_rect.union(first_tile).union(second_tile);
    assert!((contact_strip.center().x - view.center().x).abs() <= 24.0, "sparse group should be centered: {contact_strip:?} in {view:?}");
    assert!(contact_strip.width() <= view.width() * 0.7, "no full-width sparse group");
    assert!(first_tile.height() >= 210.0 && second_tile.height() >= 210.0, "decision-size thumbnails, not a mostly-empty card");
    let at = view.center();
    let input = |h: &mut Headless, method: &str, args: serde_json::Value| {
        let r = h.request(method, args, TIMEOUT);
        assert_eq!(r["ok"], true, "{r}");
    };
    input(&mut h, "ui.move", json!({"x":at.x,"y":at.y}));
    let all_open = |h: &Headless| ids.iter().all(|id| h.app.session.catalog.photo(*id).unwrap().flag == Flag::None);
    // A fractional scroll clips the top row but can leave the same engine
    // window/tuple. The current *paint*, not remembered onScreen, controls Apply.
    input(&mut h, "ui.scroll", json!({"dy":-110.0,"source":"trackpad"}));
    assert!(h.step_until(TIMEOUT, |h| !ready(h)));
    key(&mut h, "Enter");
    assert!(all_open(&h));
    // Crossing the old six-row boundary requires no next-page control.
    input(&mut h, "ui.scroll", json!({"dy":-1800.0,"source":"trackpad"}));
    assert!(h.step_until(TIMEOUT, |h| h.app.cull_view.board["firstRow"].as_u64().is_some_and(|x| x >= 6)));
    assert!(!ready(&h));
    assert!(h.app.cull_view.board["rows"].as_array().unwrap().len() <= 8);
    key(&mut h, "Enter");
    assert!(all_open(&h), "offscreen focused row is not a decision");
    // Real wheel back, not navigation through an engine page. Exact draft returns.
    input(&mut h, "ui.scroll", json!({"dy":4000.0,"source":"trackpad"}));
    wait_row0(&mut h);
    assert!(h.step_until(TIMEOUT, ready));
    assert_ne!(h.app.cull_view.board["window"], first["window"]);
    assert_eq!(row0(&h).unwrap()["keep"], json!([frames[1]]));
    assert!(all_open(&h));
    assert_continuous_board_pointer_apply_and_undo(&mut h, &ids, &frames, &state_before);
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
fn paired_run_matches_current_source_and_mode_change_invalidates_it() {
    let lib = SyntheticLibrary::new("cull-pair-mode");
    let mut app = lib.app();
    app.run("library.pairs", json!({"on":true})).unwrap();
    app.run("view.cull", json!({"sourceOnly":true})).unwrap();
    assert!(!crate::panels::cull::source_mismatch(&app), "paired mode is part of the source identity");
    app.run("library.pairs", json!({"on":false})).unwrap();
    assert!(crate::panels::cull::source_mismatch(&app));
    app.run("view.cull", json!({"sourceOnly":true})).unwrap();
    assert!(crate::panels::cull::source_mismatch(&app), "returning to Cull never silently replaces the run");
    app.run("view.cull", json!({"sourceOnly":true,"restart":true})).unwrap();
    assert!(!crate::panels::cull::source_mismatch(&app));
}

#[test]
fn late_companion_requires_explicit_fresh_cull_and_preserves_decisions() {
    use lightcraft_catalog::{MediaKind, Op, Photo, Source};
    let lib = SyntheticLibrary::new("cull-late-pair");
    let mut app = lib.app();
    let dir = lib.paths()[0].parent().unwrap();
    let raw = app.session.catalog.alloc_photo_id();
    let jpeg = app.session.catalog.alloc_photo_id();
    let make = |id, name: &str, format, kind| {
        let mut p =
            Photo::new(id, Source::File { path: dir.join(name).to_string_lossy().into_owned() }, name, format, 6000, 4000, "2026-01-01T11:00:00");
        p.kind = kind;
        p.captured = Some("2026-01-01T11:00:00".into());
        p
    };
    app.session.catalog.apply(Op::AddPhoto { photo: Box::new(make(raw, "LATE.NEF", "NEF", MediaKind::Raw)) }).unwrap();
    app.run("library.pairs", json!({"on":true})).unwrap();
    app.run("view.cull", json!({"sourceOnly":true})).unwrap();
    let serial = app.session.cull_run.as_ref().unwrap().serial;
    app.session.catalog.apply(Op::AddPhoto { photo: Box::new(make(jpeg, "LATE.JPG", "JPEG", MediaKind::Image)) }).unwrap();
    assert_eq!(app.session.catalog.companion_of(jpeg), Some(raw));
    let mut h = Headless::new(app, [1025.0, 700.0], 1.0);
    for _ in 0..4 {
        h.step();
    }
    assert!(crate::panels::cull::source_mismatch(&h.app));
    assert!(h.painted_text().iter().any(|s| s.contains("Exposure grouping changed")));
    super::action(&mut h.app, "cull.reject", json!({}));
    assert_eq!(h.app.session.cull_run.as_ref().unwrap().serial, serial);
    key(&mut h, "Enter");
    assert_ne!(h.app.session.cull_run.as_ref().unwrap().serial, serial);
    assert!(!crate::panels::cull::source_mismatch(&h.app));
    assert!([raw, jpeg].iter().all(|id| h.app.session.catalog.photo(*id).unwrap().flag == Flag::None));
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
    assert!(crate::panels::cull::source_mismatch(&app));
    super::action(&mut app, "cull.reject", json!({}));
    assert!(app.cull_view.armed.is_none());
    assert_eq!(app.session.catalog.photo(lightcraft_catalog::PhotoId(id)).unwrap().flag, Flag::None);
}

// Private, opt-in proof-shoot harness. Inputs are copied into a disposable
// library; the reference shoot itself is never opened for mutation.
#[derive(Clone)]
struct Truth {
    stop: usize,
    bracket: bool,
    best: bool,
}
fn proof_shot(h: &mut Headless, name: &str) {
    let Some(dir) = std::env::var_os("LC_SHOTS_DIR") else { return };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).unwrap();
    for _ in 0..4 {
        h.step();
    }
    let img = h.paint();
    let rgba = lightcraft_raster::Rgba8 { width: img.size[0], height: img.size[1], data: img.pixels.iter().map(|p| p.to_array()).collect() };
    let png = lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(&rgba), &lightcraft_codecs::EncodeMeta::default()).unwrap();
    std::fs::write(dir.join(format!("{name}.png")), png).unwrap();
    eprintln!("SHOT {name} {}x{}", rgba.width, rgba.height);
}
fn wait_for_stage(h: &mut Headless, id: u64) -> bool {
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_secs(60) {
        h.step();
        if h.app.cull_view.displayed_ready && h.app.session.cull_seen_decision(lightcraft_catalog::PhotoId(id)) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}
#[test]
#[ignore = "private opt-in proof shoot, set TESTSTRIP_PROOF_SHOOT to shoot folder and LC_SHOTS_DIR to a private output folder"]
fn proof_shoot_keyboard_walk_and_screenshots() {
    let shoot = std::path::PathBuf::from(std::env::var_os("TESTSTRIP_PROOF_SHOOT").expect("set TESTSTRIP_PROOF_SHOOT"));
    let temp = tempfile::tempdir().unwrap();
    let copy = temp.path().join("copy");
    std::fs::create_dir(&copy).unwrap();
    let csv = std::fs::read_to_string(shoot.join("truth.csv")).unwrap();
    let mut truth = std::collections::BTreeMap::new();
    let mut paths = Vec::new();
    for row in csv.lines().skip(1) {
        let fields: Vec<_> = row.split(',').collect();
        assert!(fields.len() >= 7, "invalid proof ledger row");
        let name = fields[0];
        assert_eq!(std::path::Path::new(name).file_name().and_then(|p| p.to_str()), Some(name));
        let path = copy.join(name);
        std::fs::copy(shoot.join("DCIM/100TEST").join(name), &path).unwrap();
        paths.push(path.to_string_lossy().into_owned());
        truth.insert(name.to_owned(), Truth { stop: fields[1].parse().unwrap(), bracket: fields[4] == "bracket", best: fields[5] == "best" });
    }
    assert!(!paths.is_empty());
    let mut session = lightcraft_engine::Session::new().with_fs();
    session.open_library(temp.path().join("library"), false).unwrap();
    session.execute("library.import", &json!({"paths":paths})).unwrap();
    let app = crate::LightcraftApp::new(session, crate::Services { png: None, ..Default::default() });
    let mut h = Headless::new(app, [1440.0, 900.0], 1.0);
    h.app.run("view.cull", json!({"sourceOnly":true,"name":"Proof shoot"})).unwrap();
    let counts = h.app.session.cull_run.as_ref().unwrap().run().counts();
    let expected_stops = truth.values().map(|t| t.stop).collect::<std::collections::BTreeSet<_>>().len();
    assert_eq!(counts.photos, truth.len());
    assert_eq!(counts.stops, expected_stops, "the proof shoot must preserve its authored stop partition");
    proof_shot(&mut h, "cull-01-start-1440");
    key(&mut h, "Enter");
    let first = h.app.session.cull_run.as_ref().unwrap().staged().unwrap();
    assert!(wait_for_stage(&mut h, first), "first decision image never loaded");
    proof_shot(&mut h, "cull-02-stage-1440");
    key(&mut h, "C");
    proof_shot(&mut h, "cull-03-compare-1440");
    key(&mut h, "Escape");
    key(&mut h, "R");
    for _ in 0..20 {
        h.step();
        std::thread::sleep(Duration::from_millis(30));
    }
    proof_shot(&mut h, "cull-04-board-1440");
    key(&mut h, "Escape");
    h.size = egui::vec2(1100.0, 700.0);
    h.pixels_per_point = 2.0;
    assert!(wait_for_stage(&mut h, first));
    proof_shot(&mut h, "cull-05-stage-1100-scale2");
    let mut walked = 0;
    let mut recommended = 0;
    let mut matched = 0;
    loop {
        let (stop, frames, staged, best) = {
            let c = h.app.session.cull_run.as_ref().unwrap();
            if c.run().counts().to_go() == 0 {
                break;
            }
            let stop = c.run().place().stop;
            (stop, c.run().stops().frames(stop as usize).to_vec(), c.staged().unwrap(), c.run().best(stop))
        };
        walked += 1;
        assert!(walked <= expected_stops + 1, "run failed to advance");
        let names: Vec<_> =
            frames.iter().map(|&id| h.app.session.catalog.photo(lightcraft_catalog::PhotoId(id)).unwrap().file_name.clone()).collect();
        let group = truth[&names[0]].stop;
        assert!(names.iter().all(|name| truth[name].stop == group), "stop {stop} mixed unrelated authored groups: {names:?}");
        let bracket = truth[&names[0]].bracket;
        if let Some(best) = best
            && names.iter().any(|name| truth[name].best)
        {
            recommended += 1;
            if frames.iter().position(|id| *id == best).is_some_and(|i| truth[&names[i]].best) {
                matched += 1;
            }
        }
        let goal = names.iter().position(|name| truth[name].best).unwrap_or(0);
        let current = frames.iter().position(|id| *id == staged).unwrap();
        for _ in current..goal {
            key(&mut h, "Down");
        }
        for _ in goal..current {
            key(&mut h, "Up");
        }
        let keep = frames[goal];
        assert_eq!(h.app.session.cull_run.as_ref().unwrap().staged(), Some(keep));
        assert!(wait_for_stage(&mut h, keep), "decision-quality image unavailable for {}", names[goal]);
        key(&mut h, "Enter");
        for (i, &id) in frames.iter().enumerate() {
            let expected = if bracket || i == goal { Flag::Pick } else { Flag::Reject };
            assert_eq!(h.app.session.catalog.photo(lightcraft_catalog::PhotoId(id)).unwrap().flag, expected, "{} {}", names[i], group);
        }
        if walked == 1 {
            key(&mut h, "Backspace");
            assert!(frames.iter().all(|&id| h.app.session.catalog.photo(lightcraft_catalog::PhotoId(id)).unwrap().flag == Flag::None));
            assert!(wait_for_stage(&mut h, keep));
            key(&mut h, "Enter");
        }
    }
    let counts = h.app.session.cull_run.as_ref().unwrap().run().counts();
    assert_eq!(counts.to_go(), 0);
    eprintln!(
        "PROOF stops={walked} picked={} rejected={} clear_recommendations_on_truth_groups={recommended} matching={matched}",
        counts.picked, counts.rejected
    );
    proof_shot(&mut h, "cull-06-end-1100-scale2");
    super::mode(&mut h.app, Mode::Backlog);
    proof_shot(&mut h, "cull-07-backlog-1100-scale2");
    h.app.session.close_library().unwrap();
}

/// The photo stage owns the middle: the actual accessible primary controls
/// live beneath it, remain clickable at compact width and don't bypass the
/// engine's observation guard.
#[test]
fn pointer_keep_and_skip_live_in_the_dock_below_the_photo() {
    let lib = SyntheticLibrary::with_photos("cull-darkroom-dock", 3);
    let mut app = lib.app();
    let ids = app.session.visible_cloned();
    for path in lib.paths() {
        std::fs::remove_file(path).unwrap();
    }
    let mut h = Headless::new(app, [1024.0, 720.0], 1.0);
    h.app.run("view.cull", json!({})).unwrap();
    key(&mut h, "Enter");
    for _ in 0..4 {
        h.step();
    }
    let stage = h.app.canvas_rect.expect("Cull photo stage");
    for id in ["cull:keep", "cull:skip", "cull:previous-stop", "cull:next-stop"] {
        let rect = h.app.widgets.iter().find(|(name, _)| name == id).expect("real dock control").1;
        assert!(rect.is_positive() && rect.top() >= stage.bottom() && rect.bottom() <= 720.0, "{id} {rect:?} stage {stage:?}");
    }
    let r = h.request("ui.clickWidget", json!({"id":"cull:keep"}), TIMEOUT);
    assert_eq!(r["ok"], true, "{r}");
    assert!(h.app.cull_view.armed.is_some(), "unread Keep must arm rather than decide");
    let r = h.request("ui.clickWidget", json!({"id":"cull:skip"}), TIMEOUT);
    assert_eq!(r["ok"], true, "{r}");
    assert!(h.app.cull_view.armed.is_none(), "Skip disarms a pending Keep");
    assert!(ids.iter().all(|id| h.app.session.catalog.photo(*id).unwrap().flag == Flag::None));
}

/// Read the same native AccessKit tree the framework exposes to screen
/// readers, not the automation rectangle registry or the painted text.
fn access_node(h: &Headless, widget: &str) -> (egui::accesskit::NodeId, egui::accesskit::Node) {
    let hit = crate::control::widget_hit(&h.app, widget).expect("widget has a real egui response");
    let id = hit.id.accesskit_id();
    let tree = craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).expect("AccessKit is enabled");
    let node = tree.update().nodes.iter().find(|(key, _)| *key == id).expect("real response is in the AccessKit tree").1.clone();
    (id, node)
}

fn access_text(h: &Headless, text: &str) {
    let tree = craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).expect("AccessKit is enabled");
    assert!(tree.update().nodes.iter().any(|(_, n)| n.label().or(n.value()).is_some_and(|s| s.contains(text))), "screen reader lacks {text:?}");
}

fn access_action(h: &mut Headless, action: egui::accesskit::Action, target_node: egui::accesskit::NodeId) {
    h.events.push(egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
        action,
        target_tree: egui::accesskit::TreeId::ROOT,
        target_node,
        data: None,
    }));
    h.step();
}

#[test]
fn cull_accesskit_controls_and_decided_context_are_real_and_safe() {
    use egui::accesskit::{Action, Role};
    // A real five-photo stack, with four photos in the frozen run and an
    // excluded sibling. Two prior decisions must remain recognizable as such.
    let lib = SyntheticLibrary::with_photos("cull-accesskit", 5);
    let mut app = lib.app();
    let mut ids = app.session.visible_cloned();
    ids.sort_unstable();
    app.run("stack.group", json!({"ids":ids, "top":ids[0], "collapsed":false})).unwrap();
    app.run("photo.pick", json!({"ids":[ids[0]]})).unwrap();
    app.run("photo.reject", json!({"ids":[ids[1]]})).unwrap();
    for path in lib.paths() {
        std::fs::remove_file(path).unwrap(); // deliberately unread, no fabricated observation
    }
    let mut h = Headless::new(app, [1440.0, 900.0], 1.0);
    h.view.ctx.enable_accesskit();
    h.app.run("view.cull", json!({"ids":&ids[..4],"name":"Accessible proof run"})).unwrap();
    key(&mut h, "Enter");
    super::action(&mut h.app, "cull.scope", json!({"scope":"all"}));
    super::action(&mut h.app, "cull.go", json!({"photo":ids[2]}));
    for _ in 0..4 {
        h.step();
    }
    access_text(&h, "Accessible proof run");
    access_text(&h, "4 shown · 0 hidden");
    access_text(&h, "4 shown · 1 hidden"); // the excluded sibling is disclosed by the rail

    let (_, board) = access_node(&h, "cull:board");
    assert_eq!(board.role(), Role::Button);
    assert!(board.label().is_some_and(|s| s.contains("Board")));
    for (id, expected, selected) in [(ids[0], "Picked", false), (ids[1], "Rejected", false), (ids[2], "Undecided", true)] {
        let (_, node) = access_node(&h, &format!("cull:frame:{}", id.0));
        let file = &h.app.session.catalog.photo(id).unwrap().file_name;
        assert_eq!(node.role(), Role::ListItem);
        assert_eq!(node.is_selected(), Some(selected));
        assert!(node.label().is_some_and(|s| s.contains(file) && s.contains(expected)), "{node:?}");
    }
    assert!(crate::control::widget_hit(&h.app, &format!("cull:frame:{}", ids[4].0)).is_none());

    // The actual screen-reader focus and click target, not a direct command.
    let (keep_id, keep) = access_node(&h, "cull:keep");
    assert_eq!(keep.role(), Role::Button);
    assert!(keep.label().is_some_and(|s| s.starts_with("Keep")));
    assert!(keep.supports_action(Action::Focus) && keep.supports_action(Action::Click));
    access_action(&mut h, Action::Focus, keep_id);
    let tree = craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).unwrap();
    assert_eq!(tree.update().focus, keep_id, "native focus is on the real Keep control");
    access_action(&mut h, Action::Click, keep_id);
    assert!(h.app.cull_view.armed.is_some());
    let (skip_id, skip) = access_node(&h, "cull:skip");
    assert_eq!(skip.role(), Role::Button);
    assert!(skip.label().is_some_and(|s| s.starts_with("Skip")));
    access_action(&mut h, Action::Focus, skip_id);
    access_action(&mut h, Action::Click, skip_id);
    assert!(h.app.cull_view.armed.is_none());

    // Decided context is still present in the board under undecided scope.
    // No unread row can be committed, and the hidden sibling has no target.
    super::action(&mut h.app, "cull.scope", json!({"scope":"undecided","fromStart":true}));
    key(&mut h, "R");
    for _ in 0..4 {
        h.step();
    }
    access_text(&h, "2 shown · 2 hidden");
    access_text(&h, "Review board controls");
    access_text(&h, "1 hidden · left alone");
    let rows = h.app.cull_view.board["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    let stop = rows[0]["stop"].as_u64().unwrap();
    for (id, expected, selected) in [(ids[0], "Already picked · protected", true), (ids[1], "Rejected", false), (ids[3], "Undecided", false)] {
        let (_, node) = access_node(&h, &format!("cull:board:{stop}:{}", id.0));
        let file = &h.app.session.catalog.photo(id).unwrap().file_name;
        assert_eq!(node.role(), Role::ListItem);
        assert_eq!(node.is_selected(), Some(selected));
        assert!(node.label().is_some_and(|s| s.contains(file) && s.contains(expected)), "{node:?}");
    }
    assert!(crate::control::widget_hit(&h.app, &format!("cull:board:{stop}:{}", ids[4].0)).is_none());
    let (_, commit) = access_node(&h, &format!("cull:board:apply:{stop}"));
    assert_eq!(commit.role(), Role::Button);
    assert!(commit.is_disabled(), "unread board row cannot commit");
    assert_eq!(
        ids.iter().map(|id| h.app.session.catalog.photo(*id).unwrap().flag).collect::<Vec<_>>(),
        vec![Flag::Pick, Flag::Reject, Flag::None, Flag::None, Flag::None]
    );
}

/// Check the actual reserved canvas, not the ratio of a letterboxed picture.
/// Both side panels remain available at the accepted desktop widths.
#[test]
fn compact_cull_keeps_the_photo_stage_dominant_at_desktop_widths() {
    // Both rails are necessary for a real group, rather than a singleton.
    let lib = SyntheticLibrary::with_photos("cull-compact-layout", 3);
    let mut app = lib.app();
    let ids = app.session.visible_cloned();
    app.run("stack.group", json!({"ids":ids,"collapsed":false})).unwrap();
    let mut h = Headless::new(app, [1440.0, 900.0], 1.0);
    h.app.run("view.cull", json!({"ids":ids})).unwrap();
    key(&mut h, "Enter");
    assert!(!h.app.cull_view.reads, "grouped worktable default is quiet");
    key(&mut h, "/");
    for (width, height, fraction) in [(1440.0, 900.0, 0.60), (1100.0, 700.0, 0.55), (1025.0, 700.0, 0.55)] {
        h.size = egui::vec2(width, height);
        for _ in 0..4 {
            h.step();
        }
        let stage = h.app.canvas_rect.expect("Cull stage is laid out");
        assert!(stage.width() >= width * fraction, "stage {stage:?} in {width}×{height}");
        for widget in ["cull:keep", "cull:skip", "cull:next-stop"] {
            let rect = crate::control::widget_rect(&h.app, widget).expect("the actual dock control exists");
            assert!(rect.top() >= stage.bottom() && rect.bottom() <= height && rect.right() <= width, "{widget} {rect:?} in {width}×{height}");
        }
        assert!(h.app.cull_view.reads, "compact width must not turn off readings");
        let text = h.painted_text();
        assert!(
            text.iter().any(|s| s == "Faces") && text.iter().any(|s| s.contains("3 shown · 0 hidden")),
            "reads and exact scope still render at {width}: {text:?}"
        );
        for id in &ids {
            dock_control_rect(&h, &format!("cull:frame:{}", id.0));
        }
    }
}

fn dock_control_rect(h: &Headless, name: &str) -> egui::Rect {
    let rect = crate::control::widget_rect(&h.app, name).unwrap_or_else(|| panic!("missing {name}"));
    let hit = crate::control::widget_hit(&h.app, name).unwrap_or_else(|| panic!("missing real {name} response"));
    let stage = h.app.canvas_rect.expect("actual reserved stage");
    let header = h.size.x >= 1320.0 && h.size.y >= 840.0 && (name.starts_with("cull:stop:") || name == "cull:more");
    let region = if header { rect.bottom() <= stage.top() + 1.0 } else { rect.top() >= stage.bottom() };
    assert!(
        rect.is_positive() && rect.left() >= 0.0 && rect.right() <= h.size.x && region && rect.bottom() <= h.size.y,
        "{name}: {rect:?} stage {stage:?}"
    );
    assert!(hit.enabled && hit.interact_rect.expand(1.0).contains_rect(rect), "disabled or clipped {name}: {rect:?}, {:?}", hit.interact_rect);
    rect
}

fn actual_questionmark(h: &mut Headless) {
    // Exercise the application's raw keyboard path rather than invoking a
    // toggle command directly. The same key must remain useful when the
    // default UI no longer advertises every shortcut.
    for pressed in [true, false] {
        h.events.push(egui::Event::Key {
            key: egui::Key::Questionmark,
            physical_key: Some(egui::Key::Questionmark),
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
    }
    for _ in 0..4 {
        h.step();
    }
}

fn assert_quiet_review_dock(h: &Headless, width: f32, height: f32) -> egui::Rect {
    let stage = h.app.canvas_rect.expect("actual photo stage");
    assert!(stage.is_positive() && stage.width() >= width * if width >= 1200.0 { 0.60 } else { 0.55 });
    for id in ["cull:keep", "cull:skip", "cull:undo", "cull:previous-stop", "cull:next-stop", "cull:scope"] {
        let r = dock_control_rect(h, id);
        assert!(r.bottom() <= height);
    }
    let text = h.painted_text();
    assert!(
        !text.iter().any(|s| s.contains("Stop 1 / 3") || s.contains("Frame 1 / 2")),
        "duplicate stop/frame counters should live in accessible context rather than take over the dock: {text:?}"
    );
    assert!(!text.iter().any(|s| s.contains("Next stop") && s.contains("→")), "no persistent shortcut legend");
    access_text(h, "Stop 1 / 3");
    access_text(h, "Frame 1 / 2");
    access_text(h, "0/6 decided");
    // The grouped rail, not a new text block, remains the frame navigator.
    assert!(h.app.widgets.iter().any(|(name, r)| name.starts_with("cull:frame:") && r.is_positive()));
    stage
}

#[test]
fn fresh_review_uses_quiet_dock_but_questionmark_still_reveals_key_hints() {
    let lib = SyntheticLibrary::with_photos("quiet-review-dock", 6);
    let mut app = lib.app();
    let mut ids = app.session.visible_cloned();
    ids.sort_unstable();
    for pair in ids.as_chunks::<2>().0 {
        app.run("stack.group", json!({"ids":pair,"top":pair[0],"collapsed":false})).unwrap();
    }
    // Unread on purpose: toggling help must never authorize any flag/rating.
    for path in lib.paths() {
        std::fs::remove_file(path).unwrap();
    }
    let mut h = Headless::new(app, [1440.0, 900.0], 1.0);
    h.view.ctx.enable_accesskit();
    h.app.run("view.cull", json!({"ids":ids})).unwrap();
    key(&mut h, "Enter");
    for _ in 0..4 {
        h.step();
    }
    let before = super::snapshot(&h.app).unwrap();
    assert_eq!((before.pos.stops, before.pos.frames), (3, 2));
    assert!(!h.app.cull_view.hints && !h.app.ui.settings.cull_key_hints, "fresh default should be quiet");
    for (width, height) in [(1440.0, 900.0), (1100.0, 700.0), (1025.0, 700.0)] {
        h.size = egui::vec2(width, height);
        for _ in 0..4 {
            h.step();
        }
        let quiet = assert_quiet_review_dock(&h, width, height);
        actual_questionmark(&mut h);
        assert!(h.app.cull_view.hints && h.app.ui.settings.cull_key_hints);
        let verbose = h.app.canvas_rect.unwrap();
        assert!(quiet.height() - verbose.height() >= 20.0, "quiet dock must give the photo actual space");
        assert!(h.painted_text().iter().any(|s| s.contains("Next stop")), "actual help legend is painted");
        actual_questionmark(&mut h);
        assert!(!h.app.cull_view.hints && !h.app.ui.settings.cull_key_hints);
        let restored = assert_quiet_review_dock(&h, width, height);
        assert!((restored.bottom() - quiet.bottom()).abs() <= 1.0);
    }
    let after = super::snapshot(&h.app).unwrap();
    assert_eq!(after.target, before.target);
    assert_eq!((after.pos.stop, after.pos.frame, after.scope), (before.pos.stop, before.pos.frame, before.scope));
    assert!(ids.iter().all(|id| h.app.session.catalog.photo(*id).is_some_and(|p| p.flag == Flag::None && p.rating == 0)));
}

fn assert_compact_stop_navigation(one: &Headless) {
    use egui::accesskit::{Action, Role};

    assert!(one.app.cull_view.reads);
    access_text(one, "6 shown · 0 hidden");
    access_text(one, "Faces");
    access_text(one, "0/6 decided");
    for id in [
        "cull:stop:1",
        "cull:previous-stop",
        "cull:next-stop",
        "cull:keep",
        "cull:skip",
        "cull:pick",
        "cull:reject",
        "cull:clear",
        "cull:more",
        "cull:undo",
        "cull:scope",
        "cull:auto",
    ] {
        dock_control_rect(one, id);
    }
    let stop = dock_control_rect(one, "cull:stop:1");
    let scope = dock_control_rect(one, "cull:scope");
    assert!(stop.height() < 44.0);
    if one.size.x >= 1320.0 && one.size.y >= 840.0 {
        let keep = dock_control_rect(one, "cull:keep");
        assert!(
            scope.left() < one.size.x / 4.0 && (stop.center().y - 79.0).abs() <= 4.0 && stop.bottom() < keep.top() && scope.bottom() < keep.top(),
            "wide group landing belongs in the header and scope in the left contact matte"
        );
    } else {
        assert!((stop.center().y - scope.center().y).abs() <= 10.0, "compact single stop navigator stays in the progress row: {stop:?}, {scope:?}");
    }
    let (_, selected) = access_node(one, "cull:stop:1");
    assert_eq!(selected.role(), Role::ListItem);
    assert_eq!(selected.is_selected(), Some(true));
    assert!(selected.label().is_some_and(|s| s.contains("Stop 1") && s.contains("6 photos")), "{selected:?}");
    assert!(selected.supports_action(Action::Click));
    for (id, label) in [("cull:previous-stop", "Previous stop"), ("cull:next-stop", "Next stop"), ("cull:keep", "Keep"), ("cull:skip", "Skip")] {
        let (_, node) = access_node(one, id);
        assert_eq!(node.role(), Role::Button);
        assert!(node.label().is_some_and(|s| s.contains(label)) && node.supports_action(Action::Click), "{id}: {node:?}");
    }
}

fn assert_multi_stop_navigation(three: &Headless) {
    let s = super::snapshot(&three.app).unwrap();
    let keep = dock_control_rect(three, "cull:keep");
    let current = format!("cull:stop:{}", s.pos.stop);
    let stop = dock_control_rect(three, &current);
    assert!(stop.height() < 44.0);
    assert_eq!(three.app.widgets.iter().filter(|(id, _)| id.starts_with("cull:stop:")).count(), 1);
    for frame in &s.frames {
        let rect = dock_control_rect(three, &format!("cull:frame:{}", frame.id));
        assert!(rect.height() >= 48.0 && rect.bottom() <= keep.top(), "{rect:?} Keep {keep:?}");
    }
    dock_control_rect(three, "cull:previous-stop");
    dock_control_rect(three, "cull:next-stop");
}

/// Test the actual reserved stage and real controls, not the proposed dock's
/// implementation constants. One total stop needs no duplicate thumbnail row;
/// three stops still need their existing photographic navigator.
#[test]
fn single_stop_dock_recovers_stage_height_without_losing_navigation_or_decision_controls() {
    let lib = SyntheticLibrary::with_photos("cull-one-stop-dock", 6);
    let mut one = lib.app();
    let mut three = lib.app();
    let mut ids = one.session.visible_cloned();
    ids.sort_unstable();
    assert_eq!(three.session.visible_cloned().len(), ids.len());
    one.run("stack.group", json!({"ids":ids,"top":ids[0],"collapsed":false})).unwrap();
    for pair in ids.as_chunks::<2>().0 {
        three.run("stack.group", json!({"ids":pair,"top":pair[0],"collapsed":false})).unwrap();
    }
    // Both fixtures are unread on purpose: a navigation gesture or resize must
    // never accidentally authorize a decision.
    for path in lib.paths() {
        std::fs::remove_file(path).unwrap();
    }
    let mut one = Headless::new(one, [1440.0, 900.0], 1.0);
    let mut three = Headless::new(three, [1440.0, 900.0], 1.0);
    for h in [&mut one, &mut three] {
        h.view.ctx.enable_accesskit();
        h.app.run("view.cull", json!({"ids":ids})).unwrap();
        key(h, "Enter");
        h.app.cull_view.hints = true;
        if !h.app.cull_view.reads {
            key(h, "/");
        }
        for _ in 0..4 {
            h.step();
        }
    }
    assert_eq!(super::snapshot(&one.app).unwrap().pos.stops, 1);
    assert_eq!(super::snapshot(&three.app).unwrap().pos.stops, 3);

    for (width, height) in [(1440.0, 900.0), (1100.0, 700.0), (1025.0, 700.0)] {
        for h in [&mut one, &mut three] {
            h.size = egui::vec2(width, height);
            for _ in 0..4 {
                h.step();
            }
        }
        let single = one.app.canvas_rect.unwrap();
        let multi = three.app.canvas_rect.unwrap();
        assert!(
            (single.top() - multi.top()).abs() <= 1.0 && (single.width() - multi.width()).abs() <= 1.0,
            "same header and rails: {single:?}, {multi:?}"
        );
        assert!((single.height() - multi.height()).abs() <= 1.0, "group count should not add a second thumbnail row: {single:?}, {multi:?}");
        assert!(single.width() >= width * 0.55);
        assert_compact_stop_navigation(&one);
        assert_multi_stop_navigation(&three);
        assert!(crate::control::widget_hit(&one.app, "cull:stop:2").is_none());
    }

    let click = |h: &mut Headless, id: &str| {
        let r = h.request("ui.clickWidget", json!({"id":id}), TIMEOUT);
        assert_eq!(r["ok"], true, "{id}: {r}");
    };
    let first = one.app.session.cull_run.as_ref().unwrap().staged();
    key(&mut one, "Down");
    let second = one.app.session.cull_run.as_ref().unwrap().staged();
    assert_ne!(first, second);
    key(&mut one, "Enter");
    assert!(one.app.cull_view.armed.is_some(), "unread Keep arms, never decides");
    click(&mut one, "cull:stop:1");
    assert!(one.app.cull_view.armed.is_none());
    assert_eq!(one.app.session.cull_run.as_ref().unwrap().staged(), first, "compact current stop retains cull.go landing semantics");
    click(&mut one, "cull:previous-stop");
    assert_eq!(one.app.session.cull_run.as_ref().unwrap().staged(), first, "previous from first stop is the edge");
    assert_eq!(one.app.cull_view.mode, Mode::Stage);
    click(&mut one, "cull:next-stop");
    assert_eq!(one.app.cull_view.mode, Mode::End, "next from sole stop still finishes the sitting");

    click(&mut three, "cull:next-stop");
    assert_eq!(super::snapshot(&three.app).unwrap().pos.stop, 2);
    key(&mut three, "Left");
    assert_eq!(super::snapshot(&three.app).unwrap().pos.stop, 1);
    key(&mut three, "Right");
    assert_eq!(super::snapshot(&three.app).unwrap().pos.stop, 2);
    for h in [&one, &three] {
        assert!(ids.iter().all(|id| h.app.session.catalog.photo(*id).unwrap().flag == Flag::None));
    }
}

#[test]
fn single_paired_stop_dock_preserves_mixed_originals_badge_and_progress() {
    use lightcraft_catalog::{MediaKind, Op, Photo, Source};
    let lib = SyntheticLibrary::new("cull-one-stop-mixed");
    let mut app = lib.app();
    let dir = lib.paths()[0].parent().unwrap();
    let raw = app.session.catalog.alloc_photo_id();
    let jpeg = app.session.catalog.alloc_photo_id();
    let make = |id, name: &str, format, kind, flag| {
        let mut p =
            Photo::new(id, Source::File { path: dir.join(name).to_string_lossy().into_owned() }, name, format, 6000, 4000, "2026-01-01T11:00:00");
        p.kind = kind;
        p.captured = Some("2026-01-01T11:00:00".into());
        p.flag = flag;
        p
    };
    app.session
        .catalog
        .apply(Op::Batch {
            ops: vec![
                Op::AddPhoto { photo: Box::new(make(raw, "MIXED.NEF", "NEF", MediaKind::Raw, Flag::Reject)) },
                Op::AddPhoto { photo: Box::new(make(jpeg, "MIXED.JPG", "JPEG", MediaKind::Image, Flag::Pick)) },
            ],
        })
        .unwrap();
    app.run("library.pairs", json!({"on":true})).unwrap();
    assert_eq!(app.session.catalog.companion_of(jpeg), Some(raw));
    let mut h = Headless::new(app, [1025.0, 700.0], 1.0);
    h.view.ctx.enable_accesskit();
    h.app.run("view.cull", json!({"ids":[raw.0,jpeg.0]})).unwrap();
    key(&mut h, "Enter");
    super::action(&mut h.app, "cull.scope", json!({"scope":"all"}));
    super::action(&mut h.app, "cull.go", json!({"photo":raw.0}));
    for hints in [true, false] {
        h.app.cull_view.hints = hints;
        for _ in 0..4 {
            h.step();
        }
        let snapshot = super::snapshot(&h.app).unwrap();
        assert_eq!(snapshot.pos.stops, 1);
        assert_eq!(snapshot.pos.photos, 1);
        assert_eq!(snapshot.target.photo, raw.0);
        access_text(&h, "Mixed decisions");
        access_text(&h, "1/1 decided");
        let stage = h.app.canvas_rect.unwrap();
        let stop = crate::control::widget_rect(&h.app, "cull:stop:1").unwrap();
        assert!(stop.height() < 44.0, "one exposure needs only the compact navigator: {stop:?}");
        for id in ["cull:companions", "cull:stop:1", "cull:previous-stop", "cull:next-stop", "cull:keep", "cull:undo", "cull:scope", "cull:auto"] {
            let rect = crate::control::widget_rect(&h.app, id).unwrap_or_else(|| panic!("missing {id}"));
            let hit = crate::control::widget_hit(&h.app, id).unwrap_or_else(|| panic!("missing real {id} response"));
            assert!(
                rect.is_positive() && rect.left() >= 0.0 && rect.right() <= h.size.x && rect.top() >= stage.bottom() && rect.bottom() <= h.size.y,
                "{id}: {rect:?}"
            );
            assert!(hit.interact_rect.expand(1.0).contains_rect(rect), "clipped {id}: {rect:?}, {:?}", hit.interact_rect);
        }
        let r = h.request("ui.clickWidget", json!({"id":"cull:stop:1"}), TIMEOUT);
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(h.app.session.catalog.photo(raw).unwrap().flag, Flag::Reject);
        assert_eq!(h.app.session.catalog.photo(jpeg).unwrap().flag, Flag::Pick);
    }
}

/// Inspect the settled paint of the actual enabled response, not just its role
/// name or a separate synthetic button. A stroke may be on a second rectangle.
pub(super) fn assert_keep_fill(h: &Headless, name: &str, neutral: egui::Color32, accent: egui::Color32, blocked: bool) -> egui::Rect {
    let rect = crate::control::widget_rect(&h.app, name).expect("Keep has a registered rectangle");
    let hit = crate::control::widget_hit(&h.app, name).expect("Keep has a real response");
    assert!(hit.enabled && hit.interact_rect.expand(1.0).contains_rect(rect), "{name}: {rect:?}");
    assert!(crate::control::widget_target_visible(&h.view.ctx, Some(hit), rect.center()), "{name} obstructed");
    let fills: Vec<_> = h
        .view
        .painted_shapes()
        .into_iter()
        .filter_map(|shape| match shape {
            egui::epaint::Shape::Rect(r) if (r.rect.min - rect.min).length() <= 2.0 && (r.rect.max - rect.max).length() <= 2.0 => Some(r.fill),
            _ => None,
        })
        .collect();
    let (expected, other) = if blocked { (neutral, accent) } else { (accent, neutral) };
    assert_ne!(expected, other);
    assert!(fills.contains(&expected) && !fills.contains(&other), "{name} blocked={blocked}, rect={rect:?}, fills={fills:?}");
    rect
}

#[test]
fn compact_paired_cull_keeps_mixed_status_and_dock_controls_unclipped() {
    use lightcraft_catalog::{MediaKind, Op, Photo, Source};
    let lib = SyntheticLibrary::new("cull-compact-paired");
    let mut app = lib.app();
    let unpaired = app.session.visible_cloned()[0];
    let dir = lib.paths()[0].parent().unwrap();
    let raw = app.session.catalog.alloc_photo_id();
    let jpeg = app.session.catalog.alloc_photo_id();
    let make = |id, name: &str, format, kind, flag| {
        let mut p =
            Photo::new(id, Source::File { path: dir.join(name).to_string_lossy().into_owned() }, name, format, 6000, 4000, "2026-01-01T11:00:00");
        p.kind = kind;
        p.captured = Some("2026-01-01T11:00:00".into());
        p.flag = flag;
        p
    };
    app.session
        .catalog
        .apply(Op::Batch {
            ops: vec![
                Op::AddPhoto { photo: Box::new(make(raw, "MIXED.NEF", "NEF", MediaKind::Raw, Flag::Reject)) },
                Op::AddPhoto { photo: Box::new(make(jpeg, "MIXED.JPG", "JPEG", MediaKind::Image, Flag::Pick)) },
            ],
        })
        .unwrap();
    app.run("library.pairs", json!({"on":true})).unwrap();
    assert_eq!(app.session.catalog.companion_of(jpeg), Some(raw));
    let mut h = Headless::new(app, [1025.0, 700.0], 1.0);
    h.app.run("view.cull", json!({"ids":[raw.0,jpeg.0,unpaired.0]})).unwrap();
    key(&mut h, "Enter");
    super::action(&mut h.app, "cull.scope", json!({"scope":"all"}));
    super::action(&mut h.app, "cull.go", json!({"photo":raw.0}));
    for (reads, hints) in [(true, false), (true, true), (false, false), (false, true)] {
        h.app.cull_view.reads = reads;
        h.app.cull_view.hints = hints;
        for _ in 0..4 {
            h.step();
        }
        let stage = h.app.canvas_rect.expect("Cull stage is laid out");
        assert!(stage.width() >= 1025.0 * 0.55, "stage {stage:?}");
        assert!(h.painted_text().iter().any(|s| s.contains("Mixed decisions")));
        assert!(h.painted_text().iter().any(|s| s.contains("Keep blocked")));
        for widget in ["cull:companions", "cull:keep", "cull:undo", "cull:scope"] {
            let rect = crate::control::widget_rect(&h.app, widget).unwrap_or_else(|| panic!("missing {widget}"));
            let hit = crate::control::widget_hit(&h.app, widget).unwrap_or_else(|| panic!("missing hit {widget}"));
            assert!(rect.is_positive() && rect.top() >= stage.bottom() && rect.bottom() <= 700.0 && rect.right() <= 1025.0, "{widget}: {rect:?}");
            assert!(hit.interact_rect.contains_rect(rect), "{widget} clipped: {:?} vs {rect:?}", hit.interact_rect);
        }
    }
    key(&mut h, "Enter");
    assert!(h.app.cull_view.armed.is_none(), "mixed selection must never arm Keep on an unread image");
    assert!(h.app.cull_view.message.as_deref().is_some_and(|m| m.contains("Different original decisions")));
    assert_eq!(h.app.session.catalog.photo(raw).unwrap().flag, Flag::Reject);
    assert_eq!(h.app.session.catalog.photo(jpeg).unwrap().flag, Flag::Pick);
}

fn assert_blocked_keep_accessibility(h: &mut Headless, staged_target: super::Target) {
    use egui::accesskit::{Action, Role};
    let (id, node) = access_node(h, "cull:keep");
    assert_eq!(node.role(), Role::Button);
    assert!(node.label().is_some_and(|name| name.starts_with("Keep blocked.")
        && name.contains("Different original decisions")
        && name.contains("linked actions off")));
    assert!(node.supports_action(Action::Focus) && node.supports_action(Action::Click));
    access_action(h, Action::Focus, id);
    let tree = craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).unwrap();
    assert_eq!(tree.update().focus, id);
    access_action(h, Action::Click, id);
    assert!(h.app.cull_view.message.as_deref().is_some_and(|m| m.contains("Different original decisions")));
    assert!(h.app.cull_view.armed.is_none());
    assert_eq!(super::target(&h.app), Some(staged_target));
}

fn enter_compare_and_assert_blocked_keep(h: &mut Headless, cell: egui::Color32, compact_accent: egui::Color32) {
    // The existing contact comparison uses the compact decision dock
    // even when the enclosing Stage is wide.
    key(h, "C");
    for _ in 0..4 {
        h.step();
    }
    assert_eq!(h.app.cull_view.mode, Mode::Compare);
    let keep = assert_keep_fill(h, "cull:keep", cell, compact_accent, true);
    assert!((keep.width() - 122.0).abs() <= 1.0 && (keep.height() - 30.0).abs() <= 1.0, "{keep:?}");
    let r = h.request("ui.clickWidget", json!({"id":"cull:keep"}), TIMEOUT);
    assert_eq!(r["ok"], true, "{r}");
    assert!(h.app.cull_view.message.as_deref().is_some_and(|m| m.contains("Different original decisions")));
    assert!(h.app.cull_view.armed.is_none());
}

fn return_to_ordinary_stage_and_assert_keep(h: &mut Headless, ordinary: u64, neutral: egui::Color32, accent: egui::Color32, width: f32) {
    key(h, "C");
    assert_eq!(h.app.cull_view.mode, Mode::Stage);
    super::action(&mut h.app, "cull.go", json!({"photo":ordinary}));
    h.events.push(egui::Event::PointerGone);
    for _ in 0..4 {
        h.step();
    }
    let ordinary_stage = super::snapshot(&h.app).unwrap();
    assert_eq!(ordinary_stage.target.photo, ordinary);
    assert!(!super::requires_original_choice(&h.app, ordinary) && ordinary_stage.keep_scope.is_some());
    let keep = assert_keep_fill(h, "cull:keep", neutral, accent, false);
    assert!(keep.width() + 1.0 >= width && (keep.height() - 40.0).abs() <= 1.0, "{keep:?}");
    assert!(!h.painted_text().iter().any(|s| s == "Keep blocked"));
}

#[test]
fn mixed_keep_refusal_has_neutral_paint_and_keeps_the_real_dock_hit() {
    use lightcraft_catalog::{MediaKind, Op, Photo, Source};
    let lib = SyntheticLibrary::with_photos("keeper-refusal-role", 2);
    let mut app = lib.app();
    let mut ordinary = app.session.visible_cloned();
    ordinary.sort_unstable();
    let dir = lib.paths()[0].parent().unwrap();
    let raw = app.session.catalog.alloc_photo_id();
    let jpeg = app.session.catalog.alloc_photo_id();
    for (id, name, format, kind, flag, rating) in
        [(raw, "MIXED.NEF", "NEF", MediaKind::Raw, Flag::Reject, 4), (jpeg, "MIXED.JPG", "JPEG", MediaKind::Image, Flag::Pick, 3)]
    {
        let mut p =
            Photo::new(id, Source::File { path: dir.join(name).to_string_lossy().into_owned() }, name, format, 960, 640, "2026-01-01T11:00:00");
        p.kind = kind;
        p.captured = Some("2026-01-01T11:00:00".into());
        p.flag = flag;
        p.rating = rating;
        app.session.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
    }
    app.run("library.pairs", json!({"on":true})).unwrap();
    assert_eq!(app.session.catalog.companion_of(jpeg), Some(raw));
    // A real grouped stage with two undecided siblings, not a wide viewport
    // whose singleton would still render the compact dock.
    app.run("stack.group", json!({"ids":[raw,ordinary[0],ordinary[1]],"top":raw,"collapsed":false})).unwrap();
    for path in lib.paths() {
        std::fs::remove_file(path).unwrap(); // no fabricated decision-quality picture
    }
    let mut h = Headless::new(app, [1025.0, 700.0], 1.0);
    h.view.ctx.enable_accesskit();
    h.app.run("view.cull", json!({"ids":[raw,jpeg,ordinary[0],ordinary[1]]})).unwrap();
    key(&mut h, "Enter");
    super::action(&mut h.app, "cull.scope", json!({"scope":"all"}));
    let physical = |h: &Headless| {
        [raw, jpeg, ordinary[0], ordinary[1]].map(|id| {
            let p = h.app.session.catalog.photo(id).unwrap();
            (p.flag, p.rating, p.label)
        })
    };
    let before = physical(&h);
    let receipt_before = h.app.session.execute("cull.undoLastInfo", &json!({})).unwrap();
    for (w, height) in [(1025.0, 700.0), (1280.0, 800.0), (1440.0, 900.0)] {
        h.size = egui::vec2(w, height);
        super::action(&mut h.app, "cull.go", json!({"photo":raw.0}));
        h.events.push(egui::Event::PointerGone);
        for _ in 0..4 {
            h.step();
        }
        let staged = super::snapshot(&h.app).unwrap();
        assert_eq!(staged.target.photo, raw.0);
        assert_eq!(staged.frames.len(), 3);
        assert!(super::grouped_stage(&h.app, &staged) && super::requires_original_choice(&h.app, raw.0));
        let wide = w >= 1320.0 && height >= 840.0;
        let t = crate::theme::Tokens::get(&h.view.ctx);
        let p = crate::theme::ShellPalette::current(&h.view.ctx);
        let compact_accent = super::selection_colors(t, h.view.ctx.global_style().visuals.dark_mode).0;
        let (neutral, accent, width) = if wide { (p.field, p.accent, 204.0) } else { (t.cell, compact_accent, 122.0) };
        let blocked = assert_keep_fill(&h, "cull:keep", neutral, accent, true);
        assert_eq!(blocked, dock_control_rect(&h, "cull:keep"));
        assert!((blocked.width() - width).abs() <= 1.0 && (blocked.height() - 40.0).abs() <= 1.0, "{blocked:?}");
        assert!(h.painted_text().iter().any(|s| s == "Keep blocked"));
        assert_blocked_keep_accessibility(&mut h, staged.target);
        assert_eq!(physical(&h), before);

        enter_compare_and_assert_blocked_keep(&mut h, t.cell, compact_accent);
        assert_eq!(physical(&h), before);
        return_to_ordinary_stage_and_assert_keep(&mut h, ordinary[0].0, neutral, accent, width);
        assert_eq!(physical(&h), before);
        assert_eq!(h.app.session.execute("cull.undoLastInfo", &json!({})).unwrap(), receipt_before);
    }
}

#[test]
fn always_grouped_exposure_files_can_be_inspected_without_changing_cull_decisions() {
    use lightcraft_catalog::{MediaKind, Op, Photo, Source};
    let lib = SyntheticLibrary::new("cull-inspect-pair");
    let mut app = lib.app();
    let dir = lib.paths()[0].parent().unwrap();
    let raw = app.session.catalog.alloc_photo_id();
    let jpeg = app.session.catalog.alloc_photo_id();
    let make = |id, name: &str, format, kind, flag| {
        let mut p =
            Photo::new(id, Source::File { path: dir.join(name).to_string_lossy().into_owned() }, name, format, 6000, 4000, "2026-01-01T11:00:00");
        p.kind = kind;
        p.captured = Some("2026-01-01T11:00:00".into());
        p.flag = flag;
        p
    };
    app.session
        .catalog
        .apply(Op::Batch {
            ops: vec![
                Op::AddPhoto { photo: Box::new(make(raw, "INSPECT.NEF", "NEF", MediaKind::Raw, Flag::None)) },
                Op::AddPhoto { photo: Box::new(make(jpeg, "INSPECT.JPG", "JPEG", MediaKind::Image, Flag::Pick)) },
            ],
        })
        .unwrap();
    assert!(!app.session.catalog.settings().pairs);
    assert!(app.session.visible().contains(&raw));
    assert!(!app.session.visible().contains(&jpeg));
    app.run("view.cull", json!({"ids":[raw.0,jpeg.0]})).unwrap();
    let serial = app.session.cull_run.as_ref().unwrap().serial;
    let mut h = Headless::new(app, [1280.0, 850.0], 1.0);
    key(&mut h, "Enter");
    let widget = format!("exposure:inspect:{}", jpeg.0);
    assert!(h.step_until(Duration::from_secs(2), |h| h.app.widgets.iter().any(|(id, _)| id == &widget)));
    let clicked = h.request("ui.clickWidget", json!({"id":widget}), TIMEOUT);
    assert_eq!(clicked["ok"], true, "{clicked}");
    assert_eq!(h.app.ui.view, crate::state::ViewMode::Detail);
    assert_eq!(h.app.session.active(), Some(jpeg));
    assert!(!h.app.session.visible().contains(&jpeg), "inspection does not add a grid cell");
    assert_eq!(h.app.session.cull_run.as_ref().unwrap().serial, serial);
    assert_eq!(h.app.session.catalog.photo(raw).unwrap().flag, Flag::None);
    assert_eq!(h.app.session.catalog.photo(jpeg).unwrap().flag, Flag::Pick);
    // The Detail controls are real exact file controls, not a no-op on a
    // hidden selection. The scoped inspection must not widen legacy OFF.
    h.app.ui.auto_advance = false;
    key(&mut h, "3");
    assert_eq!(h.app.session.catalog.photo(jpeg).unwrap().rating, 3);
    assert_eq!(h.app.session.catalog.photo(raw).unwrap().rating, 0);
    h.app.run("photo.reject", json!({})).unwrap();
    assert_eq!(h.app.session.catalog.photo(jpeg).unwrap().flag, Flag::Reject);
    assert_eq!(h.app.session.catalog.photo(raw).unwrap().flag, Flag::None);
    h.app.run("edit.undo", json!({})).unwrap();
    assert_eq!(h.app.session.catalog.photo(jpeg).unwrap().flag, Flag::Pick);
    assert!(crate::menus::confirm_delete(&mut h.app));
    let confirmed = h.app.ui.dialog.as_ref().unwrap();
    assert!(matches!(confirmed, crate::state::Dialog::ConfirmDelete { ids, .. } if ids==&[jpeg.0]));
    let r = h.request("ui.dialog.cancel", json!({}), TIMEOUT);
    assert_eq!(r["ok"], true, "{r}");
    h.app.run("lens.grid", json!({})).unwrap();
    assert_eq!(h.app.session.active(), Some(raw), "return to Grid selects the exposure");
    h.app.run("library.select", json!({"ids":[raw.0,jpeg.0],"active":jpeg.0})).unwrap();
    let pair = crate::panels::compare::compare_pair(&mut h.app).unwrap();
    assert_ne!(pair.0, pair.1);
    assert!([pair.0, pair.1].contains(&raw));
    assert!(![pair.0, pair.1].contains(&jpeg), "Compare and Survey don't treat the second file as another exposure");
    assert_eq!(crate::panels::compare::survey_photos(&mut h.app), vec![raw]);
}

#[test]
fn common_camera_names_make_an_unambiguous_compact_range() {
    assert_eq!(super::stack_name("DSC_0418.JPG", "DSC_0423.JPG"), "DSC_0418–0423.JPG");
    assert_eq!(super::stack_name("DSC_0418.JPG", "DSC_0418.JPG"), "DSC_0418.JPG");
    assert_eq!(super::stack_name("DSC_0418.JPG", "IMG_0423.JPG"), "DSC_0418.JPG – IMG_0423.JPG");
    assert_eq!(super::stack_name("DSC_0418.DNG", "DSC_0423.JPG"), "DSC_0418.DNG – DSC_0423.JPG");
    assert_eq!(super::stack_name("portrait.jpg", "landscape.jpg"), "portrait.jpg – landscape.jpg");
}

#[test]
fn cull_selection_and_recommendation_colors_remain_readable_in_every_theme() {
    use crate::{
        button::contrast,
        theme::{ThemeKind, Tokens},
    };
    for kind in ThemeKind::ALL {
        let t = Tokens::for_kind(kind);
        let (selection, ink) = super::selection_colors(t, kind.is_dark());
        assert!(contrast(selection, t.canvas) >= 3.0, "{kind:?}: selection on photo surround");
        assert!(contrast(selection, t.cell_selected) >= 3.0, "{kind:?}: active stop border");
        assert!(contrast(selection, t.chrome) >= 4.5, "{kind:?}: text accent on chrome");
        assert!(contrast(ink, selection) >= 4.5, "{kind:?}: text on primary action");
        assert!(contrast(t.text, t.cell) >= 4.5, "{kind:?}: neutral compact refusal");
        let p = crate::theme::ShellPalette::for_kind(kind);
        assert!(contrast(p.text, p.field) >= 4.5 && contrast(p.text, p.control) >= 4.5, "{kind:?}: neutral wide and A/B refusal");
        assert!(contrast(t.photo_caution, t.photo_plate) >= 4.5, "{kind:?}: gold recommendation");
    }
}

#[test]
fn six_frame_contact_rail_is_fully_visible_with_collapsed_activity_at_1440() {
    let lib = SyntheticLibrary::with_photos("cull-six-rail", 6);
    let mut app = lib.app();
    let ids = app.session.visible_cloned();
    app.run("stack.group", json!({"ids": ids, "collapsed":false})).unwrap();
    let mut h = Headless::new(app, [1440.0, 900.0], 1.0);
    h.app.run("view.cull", json!({"ids":ids})).unwrap();
    key(&mut h, "Enter");
    let _task = h.app.session.activity.start("previews", "Building previews", lightcraft_engine::activity::Cancel::No);
    assert!(h.step_until(TIMEOUT, |h| crate::control::widget_rect(&h.app, "activity:dock").is_some()));
    for _ in 0..4 {
        h.step();
    }
    for id in &ids {
        let widget = format!("cull:frame:{}", id.0);
        let rect = crate::control::widget_rect(&h.app, &widget).expect("all six actual rail cards fit");
        let hit = crate::control::widget_hit(&h.app, &widget).expect("card has a real response");
        assert!(hit.interact_rect.expand(1.0).contains_rect(rect), "fully visible card {widget}: {rect:?}, {:?}", hit.interact_rect);
    }
}

#[test]
fn workspace_review_leaves_and_reenters_without_armed_replay() {
    use crate::state::{Dialog, ViewMode, Workstation};
    let lib = SyntheticLibrary::with_photos("workstation-cull-resume", 3);
    let mut app = lib.app();
    let ids = app.session.visible_cloned();
    for path in lib.paths() {
        std::fs::remove_file(path).unwrap();
    }
    let mut h = Headless::new(app, [1100.0, 700.0], 1.0);
    h.app.run("lens.cull", json!({})).unwrap();
    key(&mut h, "Enter");
    key(&mut h, "Right");
    key(&mut h, "Enter");
    assert!(h.app.cull_view.armed.is_some());
    let run = h.app.session.cull_run.as_ref().unwrap();
    let (serial, staged, source, stops) = (run.serial, run.staged(), run.source_key().to_owned(), run.run().counts().stops);

    // No frame between departure and return: even a script cannot reuse the
    // previously armed UI decision or silently create a different run.
    h.app.run("lens.grid", json!({})).unwrap();
    assert_eq!(h.app.ui.workstation(), Workstation::Library);
    assert!(h.app.cull_view.armed.is_none());
    assert!(!h.app.cull_view.displayed_ready);
    h.app.run("lens.cull", json!({})).unwrap();
    assert_eq!(h.app.ui.workstation(), Workstation::Review);
    let run = h.app.session.cull_run.as_ref().unwrap();
    assert_eq!((run.serial, run.staged(), run.source_key().to_owned(), run.run().counts().stops), (serial, staged, source.clone(), stops));
    assert!(h.app.cull_view.armed.is_none());
    assert!(!h.app.cull_view.displayed_ready);

    // Return may be safely armed again, but opening Archive (even if closed
    // before the next pass) must invalidate that UI readiness/arm.
    key(&mut h, "Enter");
    key(&mut h, "Enter");
    let target = h.app.cull_view.armed.expect("a fresh Return has been armed");
    // This models the prior display receipt already captured by the host,
    // with the original route serial, not a decision-ready image.
    let prior = super::Presentation {
        context: Some(target),
        workstation_revision: h.app.ui.workstation_revision,
        stage: Some((target, false)),
        ..Default::default()
    };
    h.app.run("archive.open", json!({})).unwrap();
    assert!(matches!(h.app.ui.dialog, Some(Dialog::Archive)));
    assert!(h.app.cull_view.armed.is_none());
    assert!(!h.app.cull_view.displayed_ready);
    h.app.run("view.back", json!({})).unwrap();
    assert_eq!(h.app.ui.view, ViewMode::Cull);
    assert_eq!(h.app.ui.workstation(), Workstation::Review);
    let ctx = h.view.ctx.clone();
    super::apply_presentation(&mut h.app, &ctx, prior, false);
    assert!(h.app.cull_view.displayed.is_none(), "old pre-Archive display receipt cannot authorize the restored route");
    h.step();
    let run = h.app.session.cull_run.as_ref().unwrap();
    assert_eq!((run.serial, run.staged(), run.source_key().to_owned(), run.run().counts().stops), (serial, staged, source, stops));
    assert!(ids.iter().all(|id| h.app.session.catalog.photo(*id).unwrap().flag == Flag::None));
}

#[test]
fn workspace_develop_refuses_a_different_staged_review_exposure() {
    use crate::state::Workstation;
    let lib = SyntheticLibrary::with_photos("workstation-review-develop-target", 3);
    let mut app = lib.app();
    let ids = app.session.visible_cloned();
    let active = app.session.active().unwrap();
    let staged = *ids.iter().find(|id| **id != active).unwrap();
    let selection_before = app.session.selection.clone();
    let mut h = Headless::new(app, [1100.0, 700.0], 1.0);
    h.app.run("lens.cull", json!({})).unwrap();
    key(&mut h, "Enter");
    h.app.run("cull.go", json!({"photo":staged.0})).unwrap();
    h.step();
    assert_eq!(h.app.cull_view.mode, Mode::Stage);
    let run = h.app.session.cull_run.as_ref().unwrap();
    assert_eq!(run.staged(), Some(staged.0));
    assert_eq!(h.app.session.active(), Some(active));
    let serial = run.serial;
    assert!(!crate::menus::ui_enabled(&h.app, "workspace.develop"));
    let error = h.app.run("workspace.develop", json!({})).unwrap_err();
    assert!(error.contains("Library"), "{error}");
    assert_eq!(h.app.ui.workstation(), Workstation::Review);
    assert_eq!(h.app.session.selection, selection_before, "no implicit selection change to make the editor route possible");
    assert_eq!(h.app.session.cull_run.as_ref().unwrap().staged(), Some(staged.0));
    assert!(ids.iter().all(|id| h.app.session.catalog.photo(*id).unwrap().flag == Flag::None));

    // Deliberately select that photo via the existing Library command.
    // A subsequent compatible Review can Develop its exact staged photo.
    h.app.run("lens.grid", json!({})).unwrap();
    h.app.run("library.select", json!({"ids":[staged.0],"active":staged.0})).unwrap();
    h.app.run("lens.cull", json!({})).unwrap();
    h.app.run("cullView.start", json!({})).unwrap();
    assert_eq!(h.app.session.cull_run.as_ref().unwrap().serial, serial);
    assert_eq!(h.app.session.cull_run.as_ref().unwrap().staged(), Some(staged.0));
    assert!(crate::menus::ui_enabled(&h.app, "workspace.develop"));
    let response = h.app.run("workspace.develop", json!({})).unwrap();
    assert_eq!(response, json!({"view":"detail","workspace":"develop"}));
    assert_eq!(h.app.ui.workstation(), Workstation::Develop);
    assert_eq!(h.app.session.active(), Some(staged));
    assert!(ids.iter().all(|id| h.app.session.catalog.photo(*id).unwrap().flag == Flag::None));
}

#[test]
fn workspace_review_roundtrips_revoke_a_native_keep_press_before_release() {
    use crate::state::{ViewMode, Workstation};
    let lib = SyntheticLibrary::with_photos("workstation-review-held-keep", 3);
    let mut app = lib.app();
    let ids = app.session.visible_cloned();
    for path in lib.paths() {
        std::fs::remove_file(path).unwrap();
    }
    let mut h = Headless::new(app, [1100.0, 700.0], 1.0);
    h.app.run("lens.cull", json!({})).unwrap();
    key(&mut h, "Enter");
    h.step();
    let run = h.app.session.cull_run.as_ref().unwrap();
    let (serial, staged, scope) = (run.serial, run.staged(), run.source_key().to_owned());
    let selection = h.app.session.selection.clone();
    let keep_at = |h: &Headless| h.app.widgets.iter().find(|(id, _)| id == "cull:keep").expect("real Stage Keep control").1.center();
    let press = |h: &mut Headless, at: egui::Pos2| {
        h.events.push(egui::Event::PointerMoved(at));
        h.step();
        h.events.push(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
        h.step();
        assert!(h.view.ctx.input(|i| i.pointer.any_down()), "real host press reaches the Keep button");
        assert!(h.app.cull_view.armed.is_none(), "button press alone is not Keep");
        assert!(h.app.pending_gestures.is_empty(), "not a synthetic target");
    };
    let release = |h: &mut Headless, at: egui::Pos2| {
        h.events.push(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
        h.step();
        assert!(!h.view.ctx.input(|i| i.pointer.any_down()));
    };

    for leave_review in [true, false] {
        let at = keep_at(&h);
        press(&mut h, at);
        // Both routes round-trip without a host frame, so the prior clicked
        // Control ID and Stage layout can still be present at release.
        if leave_review {
            h.app.run("lens.grid", json!({})).unwrap();
            h.app.run("lens.cull", json!({})).unwrap();
            h.app.run("cullView.start", json!({})).unwrap();
        } else {
            h.app.run("archive.open", json!({})).unwrap();
            h.app.run("view.back", json!({})).unwrap();
        }
        assert_eq!(h.app.ui.view, ViewMode::Cull);
        assert_eq!(h.app.ui.workstation(), Workstation::Review);
        assert!(h.app.pointer_cleanup, "prior host press explicitly revoked before release");
        release(&mut h, at);
        let keep = h.app.widgets.iter().find(|(id, _)| id == "cull:keep").expect("same Keep control is present").1;
        assert!(keep.contains(at), "release point would still be a Keep hit: {at:?} {keep:?}");
        assert!(h.app.cull_view.armed.is_none());
        assert!(!h.app.cull_view.displayed_ready);
        let run = h.app.session.cull_run.as_ref().unwrap();
        assert_eq!((run.serial, run.staged(), run.source_key().to_owned()), (serial, staged, scope.clone()));
        assert_eq!(h.app.session.selection, selection);
        assert!(ids.iter().all(|id| h.app.session.catalog.photo(*id).unwrap().flag == Flag::None));
    }
    // A new unrevoked click still arms the unread exact frame.
    let at = keep_at(&h);
    press(&mut h, at);
    release(&mut h, at);
    assert!(h.app.cull_view.armed.is_some());
    assert!(ids.iter().all(|id| h.app.session.catalog.photo(*id).unwrap().flag == Flag::None));
}

/// Two close authored capture sequences, represented by the same-folder
/// temporal facts the splitter sees, never by a manually joined stack.
fn nearby_photos(tag: &str, n: usize) -> (SyntheticLibrary, crate::LightcraftApp, Vec<lightcraft_catalog::PhotoId>) {
    let lib = SyntheticLibrary::with_photos(tag, n);
    let mut app = lib.app();
    let mut ids = app.session.visible_cloned();
    ids.sort_unstable();
    for (index, &id) in ids.iter().enumerate() {
        let ms = if index < 3 { index * 100 } else { 1421 + (index - 3) * 100 };
        let captured = format!("2026-01-01T10:00:{:02}.{:03}", ms / 1000, ms % 1000);
        app.session.catalog.apply(lightcraft_catalog::Op::SetCaptured { id, captured: Some(captured) }).unwrap();
    }
    (lib, app, ids)
}

fn assert_board_time_title_at_size(h: &mut Headless, manual: bool, title: &str, open: &str, w: f32, height: f32) {
    h.size = egui::vec2(w, height);
    for _ in 0..4 {
        h.step();
    }
    let (_, lines) = compact_notice_paint(h, title, true);
    assert_eq!(lines, 1, "the replacement title must not add a row");
    assert!(!h.painted_text().iter().any(|t| t == if manual { "Time group 01" } else { "Stack 01" }));
    if !manual {
        access_text(h, "grouped by capture timing, not a verified shutter burst");
    }
    let rect = crate::control::widget_hit(&h.app, open).expect("existing navigation target").interact_rect;
    assert!(rect.is_positive() && h.view.ctx.content_rect().contains_rect(rect));
}

fn split_inferred_board_membership_and_refuse_stale(h: &mut Headless, ids: &[lightcraft_catalog::PhotoId], initial: &serde_json::Value) {
    // Real existing structural edit yields a new frozen row; an old
    // receipt with the old membership must never become current.
    super::action(&mut h.app, "cull.go", json!({"photo":ids[1]}));
    super::action(&mut h.app, "cull.splitStack", json!({"photo":ids[1]}));
    let cull = h.app.session.cull_run.as_ref().unwrap();
    assert_eq!(cull.run().counts().stops, 2);
    let stops = cull.run().stops();
    assert_eq!(stops.frames(0), &[ids[0].0]);
    assert_eq!(stops.frames(1), &[ids[1].0, ids[2].0]);
    assert!(!stops.is_stack(0));
    assert!(stops.is_stack(1));
    // Board lists open stacks, not singleton stops. Wait for the exact pair
    // at its new stop, not just one row (the stale pre-split board also has one).
    let remaining = json!([ids[1].0, ids[2].0]);
    key(h, "R");
    assert!(h.step_until(TIMEOUT, |h| {
        h.app.cull_view.board["rows"].as_array().is_some_and(|rows| rows.len() == 1 && rows[0]["stop"] == 1 && rows[0]["frames"] == remaining)
    }));
    let current = h.app.cull_view.board.clone();
    assert_eq!(current["totalRows"], 1, "the singleton remains a Stage stop, not a Board row");
    assert_eq!(current["rows"][0]["stop"], 1);
    assert_eq!(current["rows"][0]["frames"], remaining);
    let cull = h.app.session.cull_run.as_ref().unwrap();
    for row in current["rows"].as_array().unwrap() {
        let stop = row["stop"].as_u64().unwrap() as usize;
        assert_eq!(row["why"], json!(cull.run().stops().why(stop)));
    }
    assert_ne!(current["rows"][0]["frames"], initial["rows"][0]["frames"]);
    let stale = h.app.run(
        "cull.boardSeen",
        json!({
            "run":initial["run"],"libraryGeneration":initial["libraryGeneration"],"window":initial["window"],
            "stop":initial["rows"][0]["stop"],"frames":initial["rows"][0]["frames"],"requireDecisionQuality":true
        }),
    );
    let error = stale.expect_err("old frozen membership cannot be acknowledged");
    assert!(error.contains("presentation changed") || error.contains("row has changed"), "{error}");
}

fn assert_undo_restored_protected_trio(h: &Headless, ids: &[lightcraft_catalog::PhotoId]) {
    let cull = h.app.session.cull_run.as_ref().unwrap();
    assert_eq!(cull.run().counts().stops, 1);
    assert_eq!(cull.run().stops().frames(0), &[ids[0].0, ids[1].0, ids[2].0]);
    assert_eq!(cull.run().stops().why(0), lightcraft_cull::stops::Why::Burst);
    assert_eq!(cull.staged(), Some(ids[1].0));
    let plan = cull.plan(&h.app.session.catalog).unwrap();
    assert_eq!(plan.keep, ids[1].0);
    // Structural Undo restores membership/cursor but not the old exposure
    // guard envelope. Therefore an automatic trio must fail closed.
    assert!(plan.exposure_variation);
    assert!(plan.exposure_protection_uncertain);
    assert!(plan.reject.is_empty());
    assert_eq!(plan.left_out, vec![ids[0].0, ids[2].0]);
}

#[test]
fn inferred_board_rows_show_current_time_provenance_without_new_decisions() {
    use lightcraft_cull::stops::Why;

    for manual in [false, true] {
        let (_lib, mut app, ids) = nearby_photos(if manual { "board-time-manual" } else { "board-time-inferred" }, 3);
        if manual {
            app.run("stack.group", json!({"ids":ids,"top":ids[0],"collapsed":false})).unwrap();
        }
        let physical = |h: &Headless| {
            ids.iter()
                .map(|id| {
                    let p = h.app.session.catalog.photo(*id).unwrap();
                    (p.id, p.flag, p.rating, p.label, p.deleted)
                })
                .collect::<Vec<_>>()
        };
        let mut h = Headless::new(app, [1440.0, 900.0], 1.0);
        h.view.ctx.enable_accesskit();
        let marks = physical(&h);
        h.app.run("view.cull", json!({"ids":ids})).unwrap();
        key(&mut h, "Enter");
        let cull = h.app.session.cull_run.as_ref().unwrap();
        let why = if manual { Why::ByHand } else { Why::Burst };
        assert_eq!(cull.run().stops().why(0), why);
        assert_eq!(cull.plan(&h.app.session.catalog).unwrap().reject.len(), 2);
        key(&mut h, "R");
        let open = "cull:board:open:0";
        assert!(h.step_until(TIMEOUT, |h| crate::control::widget_hit(&h.app, open).is_some_and(|hit| hit.enabled)));
        let initial = h.app.cull_view.board.clone();
        assert_eq!(initial["rows"][0]["frames"], json!(ids.iter().map(|id| id.0).collect::<Vec<_>>()));
        assert_eq!(initial["rows"][0]["why"], json!(why), "reason comes from the exact frozen row");
        let title = if manual { "Stack 01" } else { "Time group 01" };

        for (w, height) in [(1440.0, 900.0), (1280.0, 800.0), (1025.0, 700.0)] {
            assert_board_time_title_at_size(&mut h, manual, title, open, w, height);
            assert_eq!(physical(&h), marks, "passive title paint is not a decision");
        }

        // Existing real navigation action is unchanged; no new split target.
        let r = h.request("ui.clickWidget", json!({"id":open}), TIMEOUT);
        assert_eq!(r["ok"], true, "{r}");
        assert!(h.step_until(TIMEOUT, |h| h.app.cull_view.mode == Mode::Stage));
        let cull = h.app.session.cull_run.as_ref().unwrap();
        assert_eq!(cull.plan(&h.app.session.catalog).unwrap().reject.len(), 2);
        assert_eq!(physical(&h), marks);

        if !manual {
            split_inferred_board_membership_and_refuse_stale(&mut h, &ids, &initial);
            assert_eq!(physical(&h), marks);
            key(&mut h, "Escape");
            assert!(h.step_until(TIMEOUT, |h| h.app.cull_view.mode == Mode::Stage));
            key(&mut h, "Backspace");
            assert_undo_restored_protected_trio(&h, &ids);
            assert_eq!(physical(&h), marks);
        }
    }
}

struct CompactInferredDockBaseline {
    target: super::Target,
    stage: egui::Rect,
    image: egui::Rect,
    keep: egui::Rect,
    siblings: Vec<egui::Rect>,
}

fn capture_compact_inferred_dock_baseline(h: &mut Headless, ids: &[lightcraft_catalog::PhotoId]) -> CompactInferredDockBaseline {
    use lightcraft_cull::stops::Why;
    assert!(h.step_until(TIMEOUT, |h| h.app.cull_view.displayed_ready && h.app.session.cull_seen_decision(ids[1])));
    assert!(h.settle(TIMEOUT));
    let pre = super::snapshot(&h.app).unwrap();
    assert_eq!(pre.why, Why::Burst);
    assert_eq!(pre.target.photo, ids[1].0);
    assert!(!pre.bracket && pre.frames.len() == 3);
    let c = h.app.session.cull_run.as_ref().unwrap();
    let plan = c.plan(&h.app.session.catalog).unwrap();
    assert_eq!(plan.reject, vec![ids[0].0, ids[2].0]);
    assert!(!plan.exposure_variation && !plan.exposure_protection_uncertain);
    assert!(h.painted_text().iter().any(|t| t.contains("Keep + reject 2")));
    assert!(!h.painted_text().iter().any(|t| t == "No bulk rejects"));
    compact_notice_paint(h, "Inferred time group", true);
    let stage = h.app.canvas_rect.expect("actual compact Stage");
    let image = h.app.image_rect.expect("actual ready photograph");
    let keep = dock_control_rect(h, "cull:keep");
    let siblings: Vec<_> = ids.iter().map(|id| crate::control::widget_rect(&h.app, &format!("cull:frame:{}", id.0)).unwrap()).collect();
    CompactInferredDockBaseline { target: pre.target, stage, image, keep, siblings }
}

fn split_ready_inferred_trio(h: &mut Headless, ids: &[lightcraft_catalog::PhotoId]) {
    // Existing exact structural action, not a new mark or bypass. Undo
    // is the genuine Stage keyboard route, with real ready pixels again.
    super::action(&mut h.app, "cull.splitStack", json!({"photo":ids[1]}));
    assert!(h.step_until(TIMEOUT, |h| { h.app.session.cull_run.as_ref().is_some_and(|run| run.run().counts().stops == 2) }));
    assert!(h.settle(TIMEOUT));
    let c = h.app.session.cull_run.as_ref().unwrap();
    assert_eq!(c.run().stops().frames(0), &[ids[0].0]);
    assert_eq!(c.run().stops().frames(1), &[ids[1].0, ids[2].0]);
}

fn undo_ready_inferred_trio(h: &mut Headless, ids: &[lightcraft_catalog::PhotoId], pre_target: super::Target) {
    use lightcraft_cull::stops::Why;
    key(h, "Backspace");
    assert!(h.step_until(TIMEOUT, |h| {
        h.app.cull_view.displayed_ready
            && h.app.session.cull_seen_decision(ids[1])
            && h.app.session.cull_run.as_ref().is_some_and(|run| run.run().counts().stops == 1)
    }));
    assert!(h.settle(TIMEOUT));
    let post = super::snapshot(&h.app).unwrap();
    assert_eq!(post.target, pre_target);
    assert_eq!(post.why, Why::Burst);
    assert_eq!(post.frames.iter().map(|f| f.id).collect::<Vec<_>>(), ids.iter().map(|id| id.0).collect::<Vec<_>>());
    assert_undo_restored_protected_trio(h, ids);
    assert!(!post.stack_updates_ready && crate::control::widget_hit(&h.app, "cull:refresh-stacks").is_none());
    assert!(h.app.cull_view.armed.is_none() && !post.bracket);
}

fn assert_restored_inferred_dock_geometry(h: &Headless, ids: &[lightcraft_catalog::PhotoId], baseline: CompactInferredDockBaseline, reason: &str) {
    let CompactInferredDockBaseline { stage, image, keep, siblings, .. } = baseline;
    // The old full provenance stays visible. A new passive protection
    // label occupies only spare existing left matte, never a new row
    // in the dock or a change in the actual photographic sibling strip.
    let (provenance, _) = compact_notice_paint(h, "Inferred time group", true);
    let (ink, lines) = compact_notice_paint(h, "No bulk rejects", true);
    assert_eq!(lines, 1);
    assert!(ink.top() >= provenance.bottom() - 1.0);
    assert!(ink.left() >= 0.0 && ink.top() >= stage.bottom() - 1.0 && ink.right() < siblings[0].left() && ink.bottom() < keep.top());
    assert_eq!(h.app.canvas_rect.unwrap(), stage);
    assert_eq!(h.app.image_rect.unwrap(), image);
    for (id, before) in ids.iter().zip(siblings) {
        assert_eq!(crate::control::widget_rect(&h.app, &format!("cull:frame:{}", id.0)).unwrap(), before);
    }
    let after = dock_control_rect(h, "cull:keep");
    assert_eq!((after.left(), after.top(), after.height()), (keep.left(), keep.top(), keep.height()));
    assert!(h.painted_text().iter().any(|t| t == "Keep" || t == "Keep  ↵"));
    assert!(!h.painted_text().iter().any(|t| t.contains("Keep + reject")));
    assert_eq!(h.painted_text().iter().filter(|t| t.as_str() == "No bulk rejects").count(), 1);
    access_text(h, &format!("No bulk rejects. {reason}"));
    let (_, keep_node) = access_node(h, "cull:keep");
    assert!(keep_node.label().unwrap().contains(reason));
    assert!(keep_node.supports_action(egui::accesskit::Action::Click) && keep_node.supports_action(egui::accesskit::Action::Focus));
}

fn assert_narrow_restored_inferred_dock(h: &mut Headless, ids: &[lightcraft_catalog::PhotoId]) {
    // The narrow overfull photographic rail retains its existing scroll hint;
    // an optional protection disclosure must not displace any real content.
    h.size = egui::vec2(400.0, 700.0);
    assert!(h.settle(TIMEOUT));
    for _ in 0..4 {
        h.step();
    }
    assert!(!h.painted_text().iter().any(|t| t == "No bulk rejects"));
    access_text(h, "Exposure evidence uncertain; other decisions stay unchanged.");
    assert_undo_restored_protected_trio(h, ids);
}

#[test]
fn compact_restored_inferred_group_discloses_guard_without_more_dock_height() {
    let (_lib, mut app, ids) = nearby_photos("cull-compact-undo-protection-disclosure", 3);
    app.ui.settings.gpu = false;
    let mut h = Headless::new(app, [1025.0, 700.0], 1.0);
    h.view.ctx.enable_accesskit();
    let physical = |h: &Headless| {
        ids.iter()
            .map(|id| {
                let p = h.app.session.catalog.photo(*id).unwrap();
                (p.id, p.flag, p.rating, p.label, p.deleted)
            })
            .collect::<Vec<_>>()
    };
    let marks = physical(&h);
    h.app.run("view.cull", json!({"ids":ids})).unwrap();
    key(&mut h, "Enter");
    super::action(&mut h.app, "cull.go", json!({"photo":ids[1]}));
    let baseline = capture_compact_inferred_dock_baseline(&mut h, &ids);
    let mark_undo = h.app.run("cull.undoLastInfo", json!({})).unwrap();

    split_ready_inferred_trio(&mut h, &ids);
    assert_eq!(physical(&h), marks);
    undo_ready_inferred_trio(&mut h, &ids, baseline.target);
    assert_eq!(physical(&h), marks);
    assert_eq!(h.app.run("cull.undoLastInfo", json!({})).unwrap(), mark_undo);

    assert_restored_inferred_dock_geometry(&h, &ids, baseline, "Exposure evidence uncertain; other decisions stay unchanged.");
    assert_eq!(physical(&h), marks);

    assert_narrow_restored_inferred_dock(&mut h, &ids);
    assert_eq!(physical(&h), marks);
}

#[test]
fn compact_recorded_clock_disagreement_discloses_guard_without_more_dock_height() {
    use lightcraft_catalog::{CaptureProvenance::RecordedMetadata, Op};
    use lightcraft_cull::run::ClockProtection;
    let (_lib, mut app, ids) = nearby_photos("cull-compact-clock-protection-disclosure", 3);
    app.ui.settings.gpu = false;
    for (i, &id) in ids.iter().enumerate() {
        app.session
            .catalog
            .apply(Op::capture_with_provenance(id, Some(format!("2026-11-01T01:30:00.{:03}-07:00", i * 100)), RecordedMetadata))
            .unwrap();
    }
    let mut h = Headless::new(app, [1025.0, 700.0], 1.0);
    h.view.ctx.enable_accesskit();
    let physical = |h: &Headless| {
        ids.iter()
            .map(|id| {
                let p = h.app.session.catalog.photo(*id).unwrap();
                (p.id, p.flag, p.rating, p.label, p.deleted)
            })
            .collect::<Vec<_>>()
    };
    let marks = physical(&h);
    h.app.run("view.cull", json!({"ids":ids})).unwrap();
    key(&mut h, "Enter");
    super::action(&mut h.app, "cull.go", json!({"photo":ids[1]}));
    let baseline = capture_compact_inferred_dock_baseline(&mut h, &ids);
    let mark_undo = h.app.run("cull.undoLastInfo", json!({})).unwrap();
    h.app.session.catalog.apply(Op::capture_with_provenance(ids[2], Some("2026-11-01T01:30:00.200-08:00".into()), RecordedMetadata)).unwrap();
    assert!(h.step_until(TIMEOUT, |h| {
        h.app.cull_view.displayed_ready
            && h.app.session.cull_seen_decision(ids[1])
            && h.app
                .session
                .cull_run
                .as_ref()
                .and_then(|r| r.plan(&h.app.session.catalog))
                .is_some_and(|p| p.clock_protection == Some(ClockProtection::Disagreement))
    }));
    assert!(h.settle(TIMEOUT));
    let post = super::snapshot(&h.app).unwrap();
    assert_eq!(post.target, baseline.target);
    assert_eq!(post.why, lightcraft_cull::stops::Why::Burst);
    let plan = h.app.session.cull_run.as_ref().unwrap().plan(&h.app.session.catalog).unwrap();
    assert!(plan.reject.is_empty() && !plan.exposure_variation);
    assert_eq!(plan.clock_protection, Some(ClockProtection::Disagreement));
    assert_eq!(physical(&h), marks);
    assert_eq!(h.app.run("cull.undoLastInfo", json!({})).unwrap(), mark_undo);
    assert_restored_inferred_dock_geometry(&h, &ids, baseline, "Recorded capture clocks disagree; other decisions stay unchanged.");
    assert_eq!(physical(&h), marks);
}

// The adaptive bottom rail may hide direct commands behind More, but it
// must not give two real controls the same piece of pointer territory.
fn stage_dock_overlaps(h: &Headless) -> Vec<String> {
    let mut controls = Vec::new();
    for name in ["cull:keep", "cull:skip", "cull:more", "cull:undo"] {
        controls.push((name, dock_control_rect(h, name)));
    }
    for name in ["cull:pick", "cull:reject", "cull:clear", "cull:compare", "cull:zoom"] {
        // Roomy desktop controls remain direct. At a smaller width their
        // deliberate absence is fine; the actual More menu replaces them.
        if h.size.x >= 1025.0 || crate::control::widget_hit(&h.app, name).is_some() {
            controls.push((name, dock_control_rect(h, name)));
        }
    }
    for name in ["cull:reads-toggle", "cull:hints"] {
        if crate::control::widget_hit(&h.app, name).is_some() {
            controls.push((name, dock_control_rect(h, name)));
        }
    }
    let mut overlaps = Vec::new();
    for (i, &(a, a_rect)) in controls.iter().enumerate() {
        for &(b, b_rect) in &controls[i + 1..] {
            let shared = a_rect.intersect(b_rect);
            let hit_rect = |name| {
                let hit = crate::control::widget_hit(&h.app, name).unwrap();
                h.view.ctx.layer_transform_to_global(hit.layer_id).map_or(hit.interact_rect, |transform| transform * hit.interact_rect)
            };
            let shared_hit = hit_rect(a).intersect(hit_rect(b));
            if (shared.width() > 0.5 && shared.height() > 0.5) || (shared_hit.width() > 0.5 && shared_hit.height() > 0.5) {
                overlaps.push(format!("{}×{}: {a} {a_rect:?} / {b} {b_rect:?}; shared {shared:?}, hit {shared_hit:?}", h.size.x, h.size.y));
            }
        }
    }
    overlaps
}

fn stage_dock_ready_geometry(h: &mut Headless, target: super::Target, width: f32) -> (egui::Rect, egui::Rect) {
    h.size = egui::vec2(width, 700.0);
    h.step();
    assert!(
        h.step_until(TIMEOUT, |h| {
            h.app.cull_view.mode == Mode::Stage
                && h.app.cull_view.displayed_ready
                && h.app.cull_view.displayed == Some(target)
                && h.app.session.cull_seen_decision(lightcraft_catalog::PhotoId(target.photo))
        }),
        "the selected frame must really paint at {width}"
    );
    assert!(h.settle(TIMEOUT));
    assert_eq!(super::snapshot(&h.app).unwrap().target, target);
    assert!(h.app.cull_view.displayed_ready && h.app.cull_view.displayed == Some(target));
    assert_eq!(h.app.loupe_shown, Some((lightcraft_catalog::PhotoId(target.photo), "Cull")));
    let stage = h.app.canvas_rect.expect("actual reserved Stage");
    let image = h.app.image_rect.expect("actual ready photograph");
    assert!(stage.is_positive() && image.is_positive() && stage.expand(1.0).contains_rect(image), "{width}: {stage:?}, {image:?}");
    (stage, image)
}

fn assert_stage_dock_keeps_plan(h: &Headless, ids: &[lightcraft_catalog::PhotoId], protected: bool) {
    let run = h.app.session.cull_run.as_ref().unwrap();
    let plan = run.plan(&h.app.session.catalog).unwrap();
    assert_eq!(plan.keep, ids[1].0);
    if protected {
        assert_undo_restored_protected_trio(h, ids);
    } else {
        assert!(!plan.exposure_variation && !plan.exposure_protection_uncertain);
        assert_eq!(plan.reject, vec![ids[0].0, ids[2].0]);
    }
    for id in ids {
        let p = h.app.session.catalog.photo(*id).unwrap();
        assert_eq!((p.flag, p.rating, p.label, p.deleted), (Flag::None, 0, None, false));
    }
}

fn assert_stage_dock_width_sweep(h: &mut Headless, ids: &[lightcraft_catalog::PhotoId], protected: bool) {
    let target = super::snapshot(&h.app).unwrap().target;
    assert_eq!(target.photo, ids[1].0);
    let before_undo = h.app.run("cull.undoLastInfo", json!({})).unwrap();
    // 640pt is an intentionally overflowed positive control. 800 and
    // 400 catch different overlap shapes; don't stop at the first pair.
    let compact = stage_dock_ready_geometry(h, target, 640.0);
    let mut overlaps = stage_dock_overlaps(h);
    assert_stage_dock_keeps_plan(h, ids, protected);
    for width in [1280.0, 1025.0, 800.0, 400.0, 640.0] {
        stage_dock_ready_geometry(h, target, width);
        overlaps.extend(stage_dock_overlaps(h));
        assert_stage_dock_keeps_plan(h, ids, protected);
    }
    assert!(overlaps.is_empty(), "Stage dock controls overlap: {overlaps:#?}");
    // A round trip through the narrow and desktop layouts cannot add a
    // row or shift this photograph when returning to the same viewport.
    assert_eq!((h.app.canvas_rect.unwrap(), h.app.image_rect.unwrap()), compact);
    assert_eq!(h.app.run("cull.undoLastInfo", json!({})).unwrap(), before_undo);
    assert!(!egui::Popup::is_any_open(&h.view.ctx));
    let more = h.request("ui.clickWidget", json!({"id":"cull:more"}), TIMEOUT);
    assert_eq!(more["ok"], true, "{more}");
    h.step();
    assert!(egui::Popup::is_any_open(&h.view.ctx), "the registered More click really opens its popup");
    // These are actual menu galleys, including the entries which have no
    // automation IDs; this does not claim an individual item was clicked.
    let painted = h.painted_text();
    for (text, id) in [
        ("Pick", "cullView.pick"),
        ("Reject", "cullView.reject"),
        ("Clear flag", "cullView.clear"),
        ("Compare", "cullView.compare"),
        ("Toggle zoom", "cullView.zoom"),
        ("Key hints", "cullView.hints"),
    ] {
        let label = super::keyed(&h.app, text, id);
        assert!(painted.iter().any(|s| s == &label), "More is missing {label}");
    }
    assert_eq!((h.app.canvas_rect.unwrap(), h.app.image_rect.unwrap()), compact, "opening More must not resize the Stage");
    assert_eq!(super::snapshot(&h.app).unwrap().target, target);
    assert_stage_dock_keeps_plan(h, ids, protected);
    assert_eq!(h.app.run("cull.undoLastInfo", json!({})).unwrap(), before_undo);
}

#[test]
fn ready_ordinary_stage_dock_keeps_more_and_undo_disjoint_at_overflow_widths() {
    let (_lib, mut app, ids) = nearby_photos("cull-ready-dock-overflow", 3);
    app.ui.settings.gpu = false;
    let mut h = Headless::new(app, [1025.0, 700.0], 1.0);
    h.view.ctx.enable_accesskit();
    h.app.run("view.cull", json!({"ids":ids})).unwrap();
    key(&mut h, "Enter");
    super::action(&mut h.app, "cull.go", json!({"photo":ids[1]}));
    capture_compact_inferred_dock_baseline(&mut h, &ids);
    assert_stage_dock_width_sweep(&mut h, &ids, false);
}

#[test]
fn ready_protected_stage_dock_keeps_more_and_undo_disjoint_at_overflow_widths() {
    let (_lib, mut app, ids) = nearby_photos("cull-protected-dock-overflow", 3);
    app.ui.settings.gpu = false;
    let mut h = Headless::new(app, [1025.0, 700.0], 1.0);
    h.view.ctx.enable_accesskit();
    h.app.run("view.cull", json!({"ids":ids})).unwrap();
    key(&mut h, "Enter");
    super::action(&mut h.app, "cull.go", json!({"photo":ids[1]}));
    let baseline = capture_compact_inferred_dock_baseline(&mut h, &ids);
    split_ready_inferred_trio(&mut h, &ids);
    undo_ready_inferred_trio(&mut h, &ids, baseline.target);
    assert_stage_dock_width_sweep(&mut h, &ids, true);
}

#[test]
fn inferred_cull_discloses_actual_reject_scope_at_desktop_widths() {
    use lightcraft_catalog::{MediaKind, Op, Photo, Source};
    let (lib, mut app, ids) = nearby_photos("cull-inferred-scope", 7);
    app.session.catalog.apply(Op::SetFlag { id: ids[0], flag: Flag::Pick }).unwrap();
    app.session.catalog.apply(Op::SetFlag { id: ids[1], flag: Flag::Reject }).unwrap();
    // An unlinked RAW/JPEG exposure must not be counted as an implicit
    // rejection. The seventh ordinary photo is outside this frozen run.
    let raw = app.session.catalog.alloc_photo_id();
    let jpg = app.session.catalog.alloc_photo_id();
    for (id, name, format, kind) in [(raw, "Protected.NEF", "NEF", MediaKind::Raw), (jpg, "Protected.JPG", "JPEG", MediaKind::Image)] {
        let path = lib.paths()[0].parent().unwrap().join(name);
        let mut p = Photo::new(id, Source::File { path: path.to_string_lossy().into_owned() }, name, format, 64, 48, "2026-01-01T10:00:01.900");
        p.kind = kind;
        p.captured = Some("2026-01-01T10:00:01.900".into());
        app.session.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
    }
    assert!(!app.session.catalog.settings().pairs);
    for path in lib.paths() {
        std::fs::remove_file(path).unwrap(); // no fabricated decision-quality image
    }
    let mut scope = ids[..6].to_vec();
    scope.extend([raw, jpg]);
    let mut h = Headless::new(app, [1440.0, 900.0], 1.0);
    h.view.ctx.enable_accesskit();
    h.app.run("view.cull", json!({"ids":scope})).unwrap();
    key(&mut h, "Enter");
    super::action(&mut h.app, "cull.scope", json!({"scope":"all"}));
    super::action(&mut h.app, "cull.go", json!({"photo":ids[1]}));
    let cull = h.app.session.cull_run.as_ref().unwrap();
    assert_eq!(cull.run().stops().why(0), lightcraft_cull::stops::Why::Burst);
    let plan = cull.plan(&h.app.session.catalog).unwrap();
    assert!(plan.was_rejected);
    assert_eq!(plan.reject, ids[2..6].iter().map(|id| id.0).collect::<Vec<_>>());
    assert!(plan.left_out.contains(&raw.0) && plan.left_out.contains(&ids[6].0));
    assert_eq!(plan.also_kept, vec![ids[0].0]);
    for (w, height) in [(1440.0, 900.0), (1100.0, 700.0), (1025.0, 700.0)] {
        h.size = egui::vec2(w, height);
        for _ in 0..4 {
            h.step();
        }
        let text = h.painted_text();
        assert!(text.iter().any(|s| s == "Inferred time group"), "{text:?}");
        let wide = w >= 1320.0 && height >= 840.0;
        if wide {
            assert!(text.iter().any(|s| s == "Keep this + reject 4"), "{text:?}");
        } else {
            assert!(text.iter().any(|s| s.contains("Keep + reject 4")), "{text:?}");
        }
        access_text(&h, "not a verified shutter burst");
        let (_, keep) = access_node(&h, "cull:keep");
        let label = keep.label().unwrap_or("");
        assert!(label.contains("previously rejected") && label.contains("reject 4 other shown undecided exposures"), "{label}");
        assert!(keep.supports_action(egui::accesskit::Action::Focus) && keep.supports_action(egui::accesskit::Action::Click));
        for widget in ["cull:keep", "cull:skip", "cull:more"] {
            // Validates the real enabled and unclipped hit response. Only
            // More's wide mock location changed, into the header rather than
            // the footer; both placements must remain outside the canvas.
            let rect = dock_control_rect(&h, widget);
            assert!(rect.is_positive() && rect.right() <= w && rect.bottom() <= height, "{widget} {rect:?}");
        }
    }
    assert_eq!(h.request("ui.clickWidget", json!({"id":"cull:keep"}), TIMEOUT)["ok"], true);
    assert!(h.app.cull_view.armed.is_some(), "unread Keep must still arm, not decide");
    assert_eq!(h.app.session.catalog.photo(ids[0]).unwrap().flag, Flag::Pick);
    assert_eq!(h.app.session.catalog.photo(ids[1]).unwrap().flag, Flag::Reject);
    assert!(ids[2..].iter().chain([&raw, &jpg]).all(|id| h.app.session.catalog.photo(*id).unwrap().flag == Flag::None));
}

#[test]
fn inferred_group_split_is_an_exact_structural_action_and_undoable() {
    let (lib, app, ids) = nearby_photos("cull-inferred-split", 6);
    for path in lib.paths() {
        std::fs::remove_file(path).unwrap();
    }
    let mut h = Headless::new(app, [1100.0, 700.0], 1.0);
    let no_marks = |h: &Headless| {
        ids.iter().all(|id| {
            let p = h.app.session.catalog.photo(*id).unwrap();
            p.flag == Flag::None && p.rating == 0 && p.label.is_none()
        })
    };
    h.app.run("view.cull", json!({"ids":ids})).unwrap();
    key(&mut h, "Enter");
    super::action(&mut h.app, "cull.go", json!({"photo":ids[3]}));
    let old = super::target(&h.app).unwrap();
    super::action(&mut h.app, "cull.go", json!({"photo":ids[0]}));
    super::split_before_frame(&mut h.app, old); // stale staged target must not split
    assert_eq!(h.app.session.cull_run.as_ref().unwrap().run().counts().stops, 1);
    h.step();
    let open = h.request("ui.clickWidget", json!({"id":"cull:more"}), TIMEOUT);
    assert_eq!(open["ok"], true, "{open}");
    h.step();
    assert!(egui::Popup::is_any_open(&h.view.ctx), "More really opened");
    assert!(crate::control::widget_hit(&h.app, "cull:split-before-frame").is_none(), "no split before the first shown frame");
    // At this compact height the tall popup covers its own trigger. A second
    // targeted More click is correctly refused (it could hit a colour label).
    // Click the empty header outside the popup, as a person would dismiss it.
    let dismiss = h.request("ui.click", json!({"x":260,"y":105}), TIMEOUT);
    assert_eq!(dismiss["ok"], true, "{dismiss}");
    h.step();
    assert!(!egui::Popup::is_any_open(&h.view.ctx), "outside click dismisses More");
    assert_eq!(h.app.cull_view.mode, Mode::Stage);
    assert_eq!(h.app.session.cull_run.as_ref().unwrap().staged(), Some(ids[0].0));
    assert!(no_marks(&h), "no flags, ratings or labels changed");
    super::action(&mut h.app, "cull.go", json!({"photo":ids[3]}));
    h.step();
    let keep = h.request("ui.clickWidget", json!({"id":"cull:keep"}), TIMEOUT);
    assert_eq!(keep["ok"], true, "{keep}");
    assert!(h.app.cull_view.armed.is_some());
    // Moving the pointer disarms the waiting Keep and its label changes width.
    // Let that real pointer motion lay out More at its new position before
    // resolving the next exact click; never retarget a stale press.
    let moved = h.request("ui.move", json!({"x":260,"y":105}), TIMEOUT);
    assert_eq!(moved["ok"], true, "{moved}");
    h.step();
    assert!(h.app.cull_view.armed.is_none());
    let reopen = h.request("ui.clickWidget", json!({"id":"cull:more"}), TIMEOUT);
    assert_eq!(reopen["ok"], true, "{reopen}");
    h.step();
    assert!(egui::Popup::is_any_open(&h.view.ctx));
    assert!(h.painted_text().iter().any(|s| s == "Split before this frame"));
    let split = h.request("ui.clickWidget", json!({"id":"cull:split-before-frame"}), TIMEOUT);
    assert_eq!(split["ok"], true, "{split}");
    h.step();
    let cull = h.app.session.cull_run.as_ref().unwrap();
    assert_eq!(cull.staged(), Some(ids[3].0));
    assert_eq!(cull.run().counts().stops, 2);
    assert_eq!(cull.plan(&h.app.session.catalog).unwrap().reject.len(), 2);
    assert!(h.app.cull_view.armed.is_none(), "split disarms the older Keep");
    assert!(h.painted_text().iter().any(|s| s.contains("Keep + reject 2")));
    assert!(no_marks(&h), "no flags, ratings or labels changed");
    key(&mut h, "Backspace");
    let cull = h.app.session.cull_run.as_ref().unwrap();
    assert_eq!(cull.run().counts().stops, 1);
    assert_eq!(cull.staged(), Some(ids[3].0));
    assert!(no_marks(&h), "no flags, ratings or labels changed");
}

#[test]
fn bracket_and_single_cull_do_not_claim_implicit_rejections() {
    use lightcraft_catalog::Op;
    let (_lib, mut app, ids) = nearby_photos("cull-keep-bracket-count", 3);
    for (id, bias) in ids.iter().copied().zip([-1.0, 0.0, 1.0]) {
        let mut meta = app.session.catalog.photo(id).unwrap().meta.clone();
        meta.exposure_bias = Some(bias);
        app.session.catalog.apply(Op::SetMeta { id, meta: Box::new(meta) }).unwrap();
    }
    let mut h = Headless::new(app, [1100.0, 700.0], 1.0);
    h.view.ctx.enable_accesskit();
    h.app.run("view.cull", json!({"ids":ids})).unwrap();
    key(&mut h, "Enter");
    h.step();
    let cull = h.app.session.cull_run.as_ref().unwrap();
    assert_eq!(cull.run().stops().why(0), lightcraft_cull::stops::Why::Bracket);
    assert_eq!(cull.plan(&h.app.session.catalog).unwrap().exposures.len(), 2);
    let (_, keep) = access_node(&h, "cull:keep");
    assert!(keep.label().is_some_and(|s| s.contains("2 other shown undecided bracket exposures") && !s.contains("reject")));
    assert!(h.painted_text().iter().any(|s| s.starts_with("Keep bracket")));
    assert!(!h.painted_text().iter().any(|s| s.contains("Inferred time group") || s.contains("Keep + reject")));

    let singleton = SyntheticLibrary::new("cull-keep-single-count");
    let mut h = Headless::new(singleton.app(), [1025.0, 700.0], 1.0);
    h.view.ctx.enable_accesskit();
    h.app.run("view.cull", json!({})).unwrap();
    key(&mut h, "Enter");
    h.step();
    let (_, keep) = access_node(&h, "cull:keep");
    assert!(keep.label().is_some_and(|s| s.contains("Keep selected exposure") && !s.contains("reject")));
    assert!(!h.painted_text().iter().any(|s| s.contains("Inferred time group") || s.contains("Keep + reject")));
}

#[cfg(not(target_arch = "wasm32"))]
mod cold_marks {
    use super::*;
    use crate::{LightcraftApp, Services};
    use lightcraft_catalog::PhotoId;
    use serde_json::Value;

    const UNDO: &str = "cull:undo-last-marks";

    fn seed(tag: &str) -> (SyntheticLibrary, LightcraftApp, PhotoId) {
        let lib = SyntheticLibrary::with_photos(tag, 3);
        let mut app = lib.on_disk_app();
        let state = app.session.execute("cull.start", &json!({"sourceOnly":true})).unwrap();
        let id = PhotoId(state["photo"].as_u64().unwrap());
        app.session.execute("cull.pick", &json!({"photo":id.0})).unwrap();
        assert_eq!(app.session.catalog.photo(id).unwrap().flag, Flag::Pick);
        assert!(app.session.catalog.last_cull_receipt().is_some());
        assert_eq!(app.session.execute("cull.undoLastInfo", &json!({})).unwrap()["available"], false);
        (lib, app, id)
    }

    fn open(tag: &str) -> (SyntheticLibrary, Headless, PhotoId) {
        let (lib, mut app, id) = seed(tag);
        let dir = lib.paths()[0].parent().unwrap().join("lib");
        app.session.close_library().unwrap();
        drop(app);
        let mut session = lightcraft_engine::Session::new().with_fs();
        session.open_library(dir, false).unwrap();
        assert_eq!(session.execute("cull.undoLastInfo", &json!({})).unwrap()["available"], true);
        let mut h = Headless::new(LightcraftApp::new(session, Services { png: None, ..Default::default() }), [1200.0, 800.0], 1.0);
        h.view.ctx.enable_accesskit();
        h.app.run("view.cull", json!({"sourceOnly":true})).unwrap();
        assert_eq!(h.app.cull_view.mode, Mode::Start);
        assert!(h.step_until(TIMEOUT, |h| crate::control::widget_hit(&h.app, UNDO).is_some()));
        h.step(); // drain the actual completed start card, not a speculative draw
        (lib, h, id)
    }

    fn state(h: &mut Headless) -> Value {
        h.app.run("cull.state", json!({})).unwrap()
    }
    fn available(h: &mut Headless) -> bool {
        h.app.session.execute("cull.undoLastInfo", &json!({})).unwrap()["available"] == true
    }
    fn click(h: &mut Headless, id: &str) {
        let r = h.request("ui.clickWidget", json!({"id":id}), TIMEOUT);
        assert_eq!(r["ok"], true, "{r}");
    }
    fn ax(h: &Headless) -> egui::accesskit::NodeId {
        let id = crate::control::widget_hit(&h.app, UNDO).expect("real recovery affordance").id.accesskit_id();
        let tree = craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).unwrap();
        let node = &tree.update().nodes.iter().find(|(key, _)| *key == id).expect("native button").1;
        assert_eq!(node.role(), egui::accesskit::Role::Button);
        assert!(node.supports_action(egui::accesskit::Action::Click));
        assert!(node.label().is_some_and(|name| name.contains("Undo last review marks") && name.contains("position") && name.contains("learning")));
        id
    }
    fn ax_click(h: &mut Headless, id: egui::accesskit::NodeId) {
        h.events.push(egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
            action: egui::accesskit::Action::Click,
            target_tree: egui::accesskit::TreeId::ROOT,
            target_node: id,
            data: None,
        }));
        h.step();
    }
    fn press(h: &mut Headless) -> egui::Pos2 {
        let at = crate::control::widget_rect(&h.app, UNDO).unwrap().center();
        h.events.push(egui::Event::PointerMoved(at));
        h.step();
        h.events.push(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
        h.step();
        assert!(h.view.ctx.input(|i| i.pointer.primary_down()));
        at
    }
    fn release(h: &mut Headless, at: egui::Pos2) {
        h.events.push(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
        h.step();
    }

    #[test]
    fn real_cold_resume_card_restores_marks_once_and_preserves_place() {
        let (_lib, mut h, id) = open("cull-cold-card-once");
        ax(&h);
        let before = state(&mut h);
        let taste = h.app.run("cull.taste", json!({})).unwrap();
        let selection = h.app.session.selection.clone();
        key(&mut h, "Backspace");
        assert_eq!(h.app.session.catalog.photo(id).unwrap().flag, Flag::Pick, "generic Undo must not become marks-only recovery");
        click(&mut h, UNDO);
        assert_eq!(h.app.session.catalog.photo(id).unwrap().flag, Flag::None);
        assert_eq!(h.app.cull_view.mode, Mode::Start);
        let after = state(&mut h);
        for field in ["run", "photo", "place", "scope"] {
            assert_eq!(after[field], before[field], "marks-only recovery changed {field}");
        }
        assert_eq!(h.app.run("cull.taste", json!({})).unwrap(), taste);
        assert_eq!(h.app.session.selection, selection);
        assert!(!available(&mut h));
        assert!(h.app.ui.toast.as_ref().is_some_and(|(msg, _, _)| msg.contains("Marks restored") && msg.contains("position not rewound")));
        h.step();
        assert!(crate::control::widget_hit(&h.app, UNDO).is_none());
    }

    #[test]
    fn focused_cold_action_enter_is_recovery_not_global_resume() {
        let (_lib, mut h, id) = open("cull-cold-focused-enter");
        let hit = crate::control::widget_hit(&h.app, UNDO).unwrap();
        h.events.push(egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
            action: egui::accesskit::Action::Focus,
            target_tree: egui::accesskit::TreeId::ROOT,
            target_node: hit.id.accesskit_id(),
            data: None,
        }));
        h.step();
        assert_eq!(h.view.ctx.memory(|m| m.focused()), Some(hit.id));
        key(&mut h, "Enter");
        assert_eq!(h.app.cull_view.mode, Mode::Start);
        assert_eq!(h.app.session.catalog.photo(id).unwrap().flag, Flag::None);
        assert!(!available(&mut h));
    }

    #[test]
    fn warm_run_keeps_normal_undo_without_recovery_control() {
        let (_lib, mut app, id) = seed("cull-warm-no-recovery");
        app.run("view.cull", json!({"sourceOnly":true})).unwrap();
        let mut h = Headless::new(app, [1200.0, 800.0], 1.0);
        h.step();
        assert!(crate::control::widget_hit(&h.app, UNDO).is_none());
        key(&mut h, "Enter");
        assert_eq!(h.app.cull_view.mode, Mode::Stage);
        assert!(h.step_until(TIMEOUT, |h| crate::control::widget_hit(&h.app, "cull:undo").is_some()));
        key(&mut h, "Backspace");
        assert_eq!(h.app.session.catalog.photo(id).unwrap().flag, Flag::None);
        assert!(!available(&mut h));
        assert!(crate::control::widget_hit(&h.app, UNDO).is_none());
    }

    #[test]
    fn held_cold_action_retires_across_scope_change_even_at_the_same_hit() {
        let (_lib, mut h, id) = open("cull-cold-scope-aba");
        let at = press(&mut h);
        let scope = state(&mut h)["scope"].clone();
        h.app.run("cull.scope", json!({"scope":if scope == "all" {"picks"} else {"all"}})).unwrap();
        h.app.run("cull.scope", json!({"scope":scope})).unwrap();
        release(&mut h, at);
        assert_eq!(h.app.session.catalog.photo(id).unwrap().flag, Flag::Pick);
        assert!(!available(&mut h));
        h.step();
        assert!(crate::control::widget_hit(&h.app, UNDO).is_none());
    }

    fn logic_only(h: &mut Headless, size: egui::Vec2, visible: bool) {
        // The SDK's real run_logic refreshes viewport metadata but runs no
        // frame, and deliberately leaves the previous UI input/focus intact.
        let mut raw = crate::headless::HeadlessView::raw_input(size, h.pixels_per_point, h.time, Vec::new());
        let info = raw.viewports.entry(egui::ViewportId::ROOT).or_default();
        info.minimized = Some(!visible);
        info.occluded = Some(false);
        let ctx = h.view.ctx.clone();
        let _ = ctx.run_logic(&raw, |ctx| h.app.logic(ctx));
    }

    #[test]
    fn hidden_and_resize_only_logic_aba_retire_cold_held_and_ax_authority_without_a_body() {
        let (_lib, mut h, id) = open("cull-cold-hidden-resize-logic");
        for hidden in [true, false] {
            let old = ax(&h);
            let at = press(&mut h);
            let size = h.size;
            if hidden {
                logic_only(&mut h, size, false);
            } else {
                logic_only(&mut h, size + egui::vec2(80.0, 40.0), true);
            }
            logic_only(&mut h, size, true);
            // No UI completion after the logic round trip: the old hit
            // registry is still exactly the prior native node.
            assert_eq!(crate::control::widget_hit(&h.app, UNDO).unwrap().id.accesskit_id(), old);
            assert!(available(&mut h));
            release(&mut h, at);
            assert_eq!(h.app.session.catalog.photo(id).unwrap().flag, Flag::Pick);
            assert!(available(&mut h));
            assert!(!h.app.ui.toast.as_ref().is_some_and(|(msg, _, _)| msg.contains("Marks restored")));
            assert!(h.step_until(TIMEOUT, |h| crate::control::widget_hit(&h.app, UNDO).is_some_and(|hit| hit.id.accesskit_id() != old)));
            h.step();
            ax_click(&mut h, old);
            assert_eq!(h.app.session.catalog.photo(id).unwrap().flag, Flag::Pick, "retired native ID cannot recover");
        }
        let current = ax(&h);
        ax_click(&mut h, current);
        assert_eq!(h.app.session.catalog.photo(id).unwrap().flag, Flag::None);
        assert!(!available(&mut h));
    }

    fn native_key(key: egui::Key) -> egui::Event {
        egui::Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }
    }

    #[test]
    fn cold_native_tab_enter_batch_defers_to_focus_and_plain_enter_still_resumes() {
        let (_lib, mut h, id) = open("cull-cold-tab-enter");
        assert!(h.view.ctx.memory(|m| m.focused().is_none()));
        h.events.push(native_key(egui::Key::Tab));
        h.events.push(native_key(egui::Key::Enter));
        h.step();
        // Native Tab may focus a different control; do not execute the
        // global Resume against the prior layout in the same batch.
        assert_ne!(h.app.cull_view.mode, Mode::Stage);
        assert_eq!(h.app.session.catalog.photo(id).unwrap().flag, Flag::Pick);

        let (_other_lib, mut fresh, id) = open("cull-cold-unowned-enter");
        assert!(fresh.view.ctx.memory(|m| m.focused().is_none()));
        key(&mut fresh, "Enter");
        assert_eq!(fresh.app.cull_view.mode, Mode::Stage, "ordinary unowned Enter resumes");
        assert_eq!(fresh.app.session.catalog.photo(id).unwrap().flag, Flag::Pick);
        assert!(available(&mut fresh));
    }

    #[test]
    fn focused_cold_action_space_is_native_recovery_not_global_skip() {
        let (_lib, mut h, id) = open("cull-cold-focused-space");
        let hit = crate::control::widget_hit(&h.app, UNDO).unwrap();
        h.events.push(egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
            action: egui::accesskit::Action::Focus,
            target_tree: egui::accesskit::TreeId::ROOT,
            target_node: hit.id.accesskit_id(),
            data: None,
        }));
        h.step();
        assert_eq!(h.view.ctx.memory(|m| m.focused()), Some(hit.id));
        key(&mut h, "Space");
        assert_eq!(h.app.cull_view.mode, Mode::Start);
        assert_eq!(h.app.session.catalog.photo(id).unwrap().flag, Flag::None);
        assert!(!available(&mut h));
    }

    #[test]
    fn cold_batched_pointer_down_up_and_enter_belongs_to_real_recovery_not_resume() {
        let (_lib, mut h, id) = open("cull-cold-pointer-enter-batch");
        let at = crate::control::widget_rect(&h.app, UNDO).unwrap().center();
        h.events.push(egui::Event::PointerMoved(at));
        h.step();
        for pressed in [true, false] {
            h.events.push(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        }
        h.events.push(native_key(egui::Key::Enter));
        // Craft runtime H0 delivers at most one press as the last event of
        // a pass, then replays the queued release and Enter on the next pass.
        h.step();
        assert!(h.view.ctx.input(|i| i.pointer.primary_down()));
        assert_eq!(h.app.cull_view.mode, Mode::Start);
        assert_eq!(h.app.session.catalog.photo(id).unwrap().flag, Flag::Pick);
        assert!(available(&mut h));
        h.step();
        assert!(!h.view.ctx.input(|i| i.pointer.primary_down()));
        assert_eq!(h.app.cull_view.mode, Mode::Start);
        assert_eq!(h.app.session.catalog.photo(id).unwrap().flag, Flag::None);
        assert!(!available(&mut h));
    }

    #[test]
    fn retired_focused_cold_button_does_not_confer_global_resume_on_enter() {
        let (_lib, mut h, id) = open("cull-cold-retired-focus");
        let old = crate::control::widget_hit(&h.app, UNDO).unwrap().id;
        h.events.push(egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
            action: egui::accesskit::Action::Focus,
            target_tree: egui::accesskit::TreeId::ROOT,
            target_node: old.accesskit_id(),
            data: None,
        }));
        h.step();
        assert_eq!(h.view.ctx.memory(|m| m.focused()), Some(old));
        // A real re-entry of the same saved sitting replaces the Cull
        // presentation without a host frame to clear the old egui focus.
        h.app.run("view.cull", json!({"sourceOnly":true})).unwrap();
        assert_eq!(h.app.cull_view.mode, Mode::Start);
        assert_eq!(h.view.ctx.memory(|m| m.focused()), Some(old));
        h.events.push(native_key(egui::Key::Enter));
        h.step();
        assert_eq!(h.app.cull_view.mode, Mode::Start, "Enter on retired recovery is not Resume");
        assert_eq!(h.app.session.catalog.photo(id).unwrap().flag, Flag::Pick);
        assert!(available(&mut h));
        assert!(h.step_until(TIMEOUT, |h| crate::control::widget_hit(&h.app, UNDO).is_some_and(|hit| hit.id != old)));
        h.step();
        let fresh = ax(&h);
        ax_click(&mut h, fresh);
        assert_eq!(h.app.session.catalog.photo(id).unwrap().flag, Flag::None);
    }

    #[test]
    fn retired_recovery_focus_does_not_restart_a_changed_source_on_enter() {
        let (_lib, mut h, id) = open("cull-cold-filter-focus");
        let old = crate::control::widget_hit(&h.app, UNDO).unwrap().id;
        h.events.push(egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
            action: egui::accesskit::Action::Focus,
            target_tree: egui::accesskit::TreeId::ROOT,
            target_node: old.accesskit_id(),
            data: None,
        }));
        h.step();
        assert_eq!(h.view.ctx.memory(|m| m.focused()), Some(old));
        let serial = h.app.session.cull_run.as_ref().unwrap().serial;
        let receipt = h.app.session.catalog.last_cull_receipt().unwrap().decision_sequence;

        // Filter to the known picked exposure so an accidental restart
        // would be a valid new run, not merely refused for an empty source.
        h.app.run("library.filter", json!({"flag":"pick"})).unwrap();
        assert!(crate::panels::cull::source_mismatch(&h.app));
        assert_eq!(h.app.cull_view.mode, Mode::Start);
        assert_eq!(h.view.ctx.memory(|m| m.focused()), Some(old));
        assert_eq!(h.app.session.catalog.last_cull_receipt().unwrap().decision_sequence, receipt);
        h.events.push(native_key(egui::Key::Enter));
        h.step();
        assert!(crate::panels::cull::source_mismatch(&h.app));
        assert_eq!(h.app.session.cull_run.as_ref().unwrap().serial, serial);
        assert_eq!(h.app.session.catalog.last_cull_receipt().unwrap().decision_sequence, receipt);
        assert_eq!(h.app.session.catalog.photo(id).unwrap().flag, Flag::Pick);

        // An independent, unowned Return on that same changed source still
        // explicitly starts a new run and retires the incompatible receipt.
        let (_other_lib, mut fresh, picked) = open("cull-cold-filter-unowned");
        let serial = fresh.app.session.cull_run.as_ref().unwrap().serial;
        fresh.app.run("library.filter", json!({"flag":"pick"})).unwrap();
        assert!(crate::panels::cull::source_mismatch(&fresh.app));
        fresh.step();
        assert!(fresh.view.ctx.memory(|m| m.focused().is_none()));
        assert!(fresh.app.session.catalog.last_cull_receipt().is_some());
        key(&mut fresh, "Enter");
        assert_ne!(fresh.app.session.cull_run.as_ref().unwrap().serial, serial);
        assert!(!crate::panels::cull::source_mismatch(&fresh.app));
        assert!(fresh.app.session.catalog.last_cull_receipt().is_none());
        assert_eq!(fresh.app.session.catalog.photo(picked).unwrap().flag, Flag::Pick);
    }

    #[test]
    fn held_and_native_cold_action_retire_across_modal_and_review_route_aba() {
        let (_lib, mut h, id) = open("cull-cold-route-aba");
        for modal in [true, false] {
            let prior = ax(&h);
            let at = press(&mut h);
            if modal {
                h.app.run("app.settings", json!({"tab":"general"})).unwrap();
                let (req, _) = crate::control::ControlRequest::new("ui.dialog.cancel", json!({}));
                let ctx = h.view.ctx.clone();
                assert!(matches!(crate::control::handle(&mut h.app,&ctx,&req),crate::control::Outcome::Done(reply) if reply["ok"] == true));
            } else {
                h.app.run("lens.grid", json!({})).unwrap();
                h.app.run("view.cull", json!({"sourceOnly":true})).unwrap();
            }
            assert_eq!(h.app.cull_view.mode, Mode::Start);
            release(&mut h, at);
            assert_eq!(h.app.session.catalog.photo(id).unwrap().flag, Flag::Pick);
            assert!(available(&mut h), "only UI authority retired, not the current catalog receipt");
            assert!(h.step_until(TIMEOUT, |h| crate::control::widget_hit(&h.app, UNDO).is_some_and(|hit| hit.id.accesskit_id() != prior)));
            h.step();
            ax_click(&mut h, prior);
            assert_eq!(h.app.session.catalog.photo(id).unwrap().flag, Flag::Pick, "old native button ID cannot recover");
        }
        let current = ax(&h);
        ax_click(&mut h, current);
        assert_eq!(h.app.session.catalog.photo(id).unwrap().flag, Flag::None);
        assert!(!available(&mut h));
    }
}

#[test]
fn unarmed_saved_choice_relayout_retires_only_new_geometry_authority() {
    let lib = SyntheticLibrary::with_photos("saved-choice-layout-proof", 3);
    let mut app = lib.app();
    let ids = app.session.visible_cloned();
    app.run("view.cull", json!({"ids":ids,"name":"Saved"})).unwrap();
    let mut choice = super::new_saved_selection_choice(&app).unwrap();
    let host = super::ChoiceViewport {
        inner: Some([1025.0_f32.to_bits(), 700.0_f32.to_bits()]),
        outer: None,
        native_scale: Some(1.0_f32.to_bits()),
        focused: true,
    };
    let painted = [1025.0_f32.to_bits(), 700.0_f32.to_bits(), 1.0_f32.to_bits()];
    let old = super::SavedNewProof {
        nonce: choice.nonce,
        host,
        painted,
        id: egui::Id::unique("foregone-new"),
        hit: egui::Rect::from_min_size(egui::pos2(453.0, 389.0), egui::vec2(119.0, 30.0)),
    };
    choice.viewport = Some(host);
    choice.painted = Some(painted);
    choice.displayed_new = Some(old.clone());
    let semantic = choice.target;
    super::retire_saved_new_layout(&mut choice, false);
    assert!(!choice.revoked, "unarmed, same-host geometry settle is not a semantic source change");
    assert_ne!(choice.nonce, old.nonce, "old native IDs cannot activate renewed choice");
    assert!(choice.pressed_new.is_none() && choice.displayed_new.is_none(), "new body needs a completed receipt");
    assert_eq!(choice.target, semantic);
    assert!(choice.scope.matches(&app.session));
    assert!(choice.viewport == Some(host));
    assert_eq!(choice.painted, Some(painted));

    // Same geometry drift after a real press gives up the entire ticket,
    // rather than permitting a carried release on the renewed button.
    let mut held = super::new_saved_selection_choice(&app).unwrap();
    held.displayed_new = Some(old.clone());
    held.pressed_new = Some(old.clone());
    super::retire_saved_new_layout(&mut held, false);
    assert!(held.revoked && held.displayed_new.is_none() && held.pressed_new.is_none());
    let mut raw_pointer = super::new_saved_selection_choice(&app).unwrap();
    raw_pointer.displayed_new = Some(old);
    super::retire_saved_new_layout(&mut raw_pointer, true);
    assert!(raw_pointer.revoked && raw_pointer.displayed_new.is_none() && raw_pointer.pressed_new.is_none());
}

#[test]
fn retired_same_host_choice_native_ax_id_cannot_start_new_review() {
    let lib = SyntheticLibrary::with_photos("saved-choice-layout-ax", 8);
    let mut h = Headless::new(lib.app(), [1280.0, 800.0], 1.0);
    h.view.ctx.enable_accesskit();
    let ids = h.app.session.visible_cloned();
    let original = h.app.run("view.cull", json!({"ids":&ids[..3],"name":"Saved"})).unwrap();
    assert!(h.settle(TIMEOUT));
    for id in ["lens:grid", "lens:cull"] {
        let r = h.request("ui.clickWidget", json!({"id":id}), TIMEOUT);
        assert_eq!(r["ok"], true, "{r}");
    }
    assert!(h.step_until(TIMEOUT, |h| h.app.cull_view.saved_selection_choice.as_ref().is_some_and(|c| c.displayed_new.is_some())));
    let old = crate::control::widget_hit(&h.app, "cull:start-new-source").unwrap().id.accesskit_id();
    // Exercise the exact idle same-host proof retirement seam, which the
    // actual compact cold route does on a two-point accepted layout settle.
    let choice = h.app.cull_view.saved_selection_choice.as_mut().unwrap();
    super::retire_saved_new_layout(choice, false);
    h.app.cull_view.presentation.saved_new = None;
    assert!(h.step_until(TIMEOUT, |h| {
        h.app.cull_view.saved_selection_choice.as_ref().is_some_and(|c| c.displayed_new.is_some())
            && crate::control::widget_hit(&h.app, "cull:start-new-source").is_some_and(|w| w.id.accesskit_id() != old)
    }));
    let fresh = crate::control::widget_hit(&h.app, "cull:start-new-source").unwrap().id.accesskit_id();
    let click = |h: &mut Headless, id: egui::accesskit::NodeId| {
        h.events.push(egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
            action: egui::accesskit::Action::Click,
            target_tree: egui::accesskit::TreeId::ROOT,
            target_node: id,
            data: None,
        }));
        h.step();
    };
    click(&mut h, old);
    assert_eq!(h.app.run("cull.state", json!({})).unwrap()["run"], original["run"]);
    click(&mut h, fresh);
    let state = h.app.run("cull.state", json!({})).unwrap();
    assert_ne!(state["run"], original["run"]);
    assert_eq!(state["shown"], 8);
    assert!(ids.iter().all(|id| h.app.session.catalog.photo(*id).unwrap().flag == Flag::None));
}

#[test]
fn keep_press_and_deferred_authority_retire_when_mixed_peer_converges() {
    use lightcraft_catalog::{LibrarySettings, MediaKind, Op, Photo, Source};
    let (lib, mut app, ids) = nearby_photos("held-keep-mixed-peer", 2);
    let raw = app.session.catalog.alloc_photo_id();
    let jpg = app.session.catalog.alloc_photo_id();
    for (id, name, format, kind) in [(raw, "Mixed.DNG", "DNG", MediaKind::Raw), (jpg, "Mixed.JPG", "JPEG", MediaKind::Image)] {
        let path = lib.paths()[0].parent().unwrap().join(name);
        let mut p = Photo::new(id, Source::File { path: path.to_string_lossy().into_owned() }, name, format, 64, 48, "2026-01-01T10:00:00.200");
        p.kind = kind;
        p.captured = Some("2026-01-01T10:00:00.200".into());
        app.session.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
    }
    app.session.catalog.apply(Op::SetLibrarySettings { settings: LibrarySettings { pairs: true, ..Default::default() } }).unwrap();
    app.session.catalog.apply(Op::SetRating { id: jpg, rating: 4 }).unwrap();
    assert_eq!(app.session.catalog.companion_of(jpg), Some(raw));
    for path in lib.paths() {
        std::fs::remove_file(path).unwrap();
    }
    let mut h = Headless::new(app, [1440.0, 900.0], 1.0);
    h.app.run("view.cull", json!({"ids":[ids[0].0,ids[1].0,raw.0,jpg.0]})).unwrap();
    key(&mut h, "Enter");
    h.step();
    super::action(&mut h.app, "cull.scope", json!({"scope":"all"}));
    super::action(&mut h.app, "cull.go", json!({"photo":ids[0].0}));
    h.step();
    h.step();
    let staged = super::target(&h.app).unwrap();
    let at = h.app.widgets.iter().find(|(id, _)| id == "cull:keep").unwrap().1.center();
    h.events.push(egui::Event::PointerMoved(at));
    h.step();
    h.events.push(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
    h.step();
    assert!(h.view.ctx.input(|i| i.pointer.any_down()));
    h.app.session.catalog.apply(Op::SetRating { id: jpg, rating: 0 }).unwrap();
    h.events.push(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
    h.step();
    assert!(h.app.cull_view.armed.is_none(), "old held Keep cannot arm newly broadened scope");
    h.app.session.catalog.apply(Op::SetRating { id: jpg, rating: 4 }).unwrap();
    h.step();
    h.step();
    key(&mut h, "Enter");
    assert_eq!(h.app.cull_view.armed, Some(staged), "fresh unread Keep arms exact visible scope");
    h.app.session.catalog.apply(Op::SetRating { id: jpg, rating: 0 }).unwrap();
    h.step();
    h.step();
    assert!(h.app.cull_view.armed.is_none(), "deferred Keep retires on scope change");
    assert_eq!(super::target(&h.app), Some(staged));
    for id in [ids[0], ids[1], raw, jpg] {
        assert_eq!(h.app.session.catalog.photo(id).unwrap().flag, Flag::None);
    }
}

/// Inspect the actual paint with its inherited clipping, not just the full
/// galley from painted_shapes(). A nested paint chunk may narrow the clip.
fn compact_notice_paint(h: &Headless, message: &str, must_fit: bool) -> (egui::Rect, usize) {
    fn find(shape: &egui::epaint::Shape, clip: egui::Rect, message: &str) -> Option<(egui::Rect, egui::Rect, usize, bool)> {
        match shape {
            egui::epaint::Shape::Text(t) if t.galley.job.text == message => {
                Some((t.visual_bounding_rect(), clip, t.galley.rows.len(), t.galley.elided))
            }
            egui::epaint::Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, clip, message)),
            egui::epaint::Shape::PaintChunk(chunk) => chunk.iter().find_map(|s| find(&s.shape, clip.intersect(s.clip_rect), message)),
            _ => None,
        }
    }
    let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, h.size);
    let (text, clip, rows, elided) =
        h.view.shapes.iter().find_map(|s| find(&s.shape, viewport.intersect(s.clip_rect), message)).expect("full notice galley is painted");
    assert!(!elided, "a safety notice must not ellipsize");
    if must_fit {
        assert!(clip.contains_rect(text), "notice text is clipped: {text:?}, effective clip {clip:?}");
    } else {
        assert!(clip.intersect(text).is_positive(), "bounded scroll notice is invisible: {text:?}, clip {clip:?}");
    }
    access_text(h, message);
    (text, rows)
}

/// Independently read the actual contact-cell response from the native tree.
fn compact_compare_cell(h: &Headless, id: u64) -> egui::Rect {
    use egui::accesskit::Role;
    let name = format!("Photo {id}");
    let tree = craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).expect("AccessKit is enabled");
    let bounds = tree
        .update()
        .nodes
        .iter()
        .find_map(|(_, node)| (node.role() == Role::ListItem && node.label() == Some(name.as_str())).then(|| node.bounds()).flatten())
        .expect("actual contact cell has bounds");
    egui::Rect::from_min_max(egui::pos2(bounds.x0 as f32, bounds.y0 as f32), egui::pos2(bounds.x1 as f32, bounds.y1 as f32))
}

fn compact_compare_canvas(h: &Headless, frames: &[lightcraft_catalog::PhotoId]) -> egui::Rect {
    // Three actual cells span all four edges of the two-by-two matrix; the
    // matte adds five points on each outside edge (pictures::multi).
    assert_eq!(frames.len(), 3);
    let cells = frames.iter().map(|id| compact_compare_cell(h, id.0)).reduce(|a, b| a.union(b)).unwrap().expand(5.0);
    let canvas = h.app.canvas_rect.expect("current Compare canvas");
    assert!(
        canvas.is_positive() && (canvas.min - cells.min).length() <= 1.0 && (canvas.max - cells.max).length() <= 1.0,
        "{canvas:?} != actual contact cells {cells:?}"
    );
    canvas
}

#[test]
fn compact_compare_reserves_a_readable_notice_row_at_both_sides_of_old_roomy_boundary() {
    let lib = SyntheticLibrary::with_photos("compact-compare-notice", 4);
    let mut app = lib.app();
    let mut ids = app.session.visible_cloned();
    ids.sort_unstable();
    app.run("stack.group", json!({"ids":&ids[..3],"top":ids[0],"collapsed":false})).unwrap();
    let mut h = Headless::new(app, [1025.0, 800.0], 1.0);
    h.view.ctx.enable_accesskit();
    h.app.run("view.cull", json!({"ids":ids})).unwrap();
    key(&mut h, "Enter");
    super::action(&mut h.app, "cull.scope", json!({"scope":"all"}));
    super::action(&mut h.app, "cull.go", json!({"photo":ids[0].0}));
    key(&mut h, "C");
    assert_eq!(h.app.cull_view.mode, Mode::Compare);
    let target = super::target(&h.app);
    let receipt = h.app.session.execute("cull.undoLastInfo", &json!({})).unwrap();
    let message = "Different original decisions. Open Exposure files or turn linked actions off to mark a file separately.";
    // 1165/1166 outer = 1149/1150 inside the actual 8+8pt frame: the old
    // threshold put the same full message in different, often elided places.
    for width in [1025.0, 1165.0, 1166.0, 1280.0] {
        h.size.x = width;
        h.app.cull_view.hints = false;
        h.app.cull_view.set_unowned_message(None);
        h.events.push(egui::Event::PointerGone);
        for _ in 0..4 {
            h.step();
        }
        let baseline = compact_compare_canvas(&h, &ids[..3]);
        let keep_before = dock_control_rect(&h, "cull:keep");
        let undo_before = dock_control_rect(&h, "cull:undo");
        let scope_before = dock_control_rect(&h, "cull:scope");
        h.app.cull_view.set_unowned_message(Some(message.into()));
        for _ in 0..4 {
            h.step();
        }
        let (text, rows) = compact_notice_paint(&h, message, true);
        assert_eq!(rows, 1, "the actual English refusal fits the full row");
        let keep = dock_control_rect(&h, "cull:keep");
        let undo = dock_control_rect(&h, "cull:undo");
        let scope = dock_control_rect(&h, "cull:scope");
        for (before, after) in [(keep_before, keep), (undo_before, undo), (scope_before, scope)] {
            assert!((before.left() - after.left()).abs() <= 1.0 && (before.size() - after.size()).length() <= 1.0, "{before:?} -> {after:?}");
        }
        assert!(
            text.top() >= scope.bottom() - 1.0 && text.left() >= 0.0 && text.right() <= width && text.bottom() <= h.size.y,
            "{text:?}, scope {scope:?}"
        );
        assert!(!text.intersects(keep) && !text.intersects(undo));
        let used = baseline.height() - compact_compare_canvas(&h, &ids[..3]).height();
        assert!((14.0..26.0).contains(&used), "a real one-line notice should not reserve the old unused 26pt row: {used}");
        assert_eq!(super::target(&h.app), target);
    }

    // Explicit hints are not silently hidden by a refusal or the old room
    // threshold. Long localized-length stress must wrap, not truncate.
    h.size.x = 1025.0;
    h.app.cull_view.set_unowned_message(Some(message.into()));
    for _ in 0..4 {
        h.step();
    }
    let notice_only = compact_compare_canvas(&h, &ids[..3]).height();
    h.app.cull_view.hints = true;
    for _ in 0..4 {
        h.step();
    }
    let (text, _) = compact_notice_paint(&h, message, true);
    assert!(text.bottom() <= h.size.y);
    assert!(h.painted_text().iter().any(|t| t == "←  Previous"));
    let hint_used = notice_only - compact_compare_canvas(&h, &ids[..3]).height();
    assert!((24.0..=28.0).contains(&hint_used), "{hint_used}");
    h.app.cull_view.hints = false;
    let long = "Die Entscheidungen der Originaldateien unterscheiden sich. Öffnen Sie Belichtungsdateien oder deaktivieren Sie die verknüpften Aktionen, um eine Datei separat zu markieren. ".repeat(3);
    h.app.cull_view.set_unowned_message(Some(long.clone()));
    for _ in 0..4 {
        h.step();
    }
    let (text, rows) = compact_notice_paint(&h, &long, true);
    assert!((2..=4).contains(&rows), "wrapped rows {rows}");
    assert!(text.top() >= dock_control_rect(&h, "cull:scope").bottom() - 1.0 && text.bottom() <= h.size.y, "{text:?}");
    assert!(text.right() <= h.size.x);
    dock_control_rect(&h, "cull:keep");
    dock_control_rect(&h, "cull:undo");

    // Pathological external error text remains complete in a bounded notice
    // scroll/accessible label, rather than clipping the photograph/dock away.
    let overflow = long.repeat(12);
    h.app.cull_view.set_unowned_message(Some(overflow.clone()));
    for _ in 0..4 {
        h.step();
    }
    let (_, rows) = compact_notice_paint(&h, &overflow, false);
    assert!(rows > 4);
    assert!(notice_only - compact_compare_canvas(&h, &ids[..3]).height() < 80.0);
    dock_control_rect(&h, "cull:keep");
    dock_control_rect(&h, "cull:undo");
    assert_eq!(super::target(&h.app), target);
    assert_eq!(h.app.session.execute("cull.undoLastInfo", &json!({})).unwrap(), receipt);
    assert!(ids.iter().all(|id| h.app.session.catalog.photo(*id).unwrap().flag == Flag::None));
}

// A real linked RAW/JPEG conflict and two ordinary siblings in one shown
// Review group. The actual refusal, navigation and positive dock controls
// use the same native UI helpers as a human; no synthetic decision picture.
fn original_choice_notice_fixture(tag: &str) -> (SyntheticLibrary, Headless, [lightcraft_catalog::PhotoId; 4]) {
    use lightcraft_catalog::{ColorLabel, MediaKind, Op, Photo, Source};
    let lib = SyntheticLibrary::with_photos(tag, 2);
    let mut app = lib.app();
    app.ui.settings.gpu = false;
    let mut ordinary = app.session.visible_cloned();
    ordinary.sort_unstable();
    let dir = lib.paths()[0].parent().unwrap();
    let raw = app.session.catalog.alloc_photo_id();
    let jpeg = app.session.catalog.alloc_photo_id();
    for (id, name, format, kind, flag, rating) in
        [(raw, "OWNER.DNG", "DNG", MediaKind::Raw, Flag::Reject, 4), (jpeg, "OWNER.JPG", "JPEG", MediaKind::Image, Flag::Pick, 3)]
    {
        let mut photo =
            Photo::new(id, Source::File { path: dir.join(name).to_string_lossy().into_owned() }, name, format, 320, 240, "2026-01-01T11:00:00");
        photo.kind = kind;
        photo.captured = Some("2026-01-01T11:00:00".into());
        photo.flag = flag;
        photo.rating = rating;
        if id == jpeg {
            photo.label = Some(ColorLabel::Blue);
        }
        app.session.catalog.apply(Op::AddPhoto { photo: Box::new(photo) }).unwrap();
    }
    app.run("library.pairs", json!({"on":true})).unwrap();
    assert_eq!(app.session.catalog.companion_of(jpeg), Some(raw));
    app.run("stack.group", json!({"ids":[raw,ordinary[0],ordinary[1]],"top":raw,"collapsed":false})).unwrap();
    let ids = [raw, jpeg, ordinary[0], ordinary[1]];
    let mut h = Headless::new(app, [1025.0, 800.0], 1.0);
    h.view.ctx.enable_accesskit();
    h.app.run("view.cull", json!({"ids":ids})).unwrap();
    key(&mut h, "Enter");
    super::action(&mut h.app, "cull.scope", json!({"scope":"all"}));
    h.app.run("cull.go", json!({"photo":raw.0})).unwrap();
    h.step();
    assert!(h.settle(TIMEOUT));
    let s = super::snapshot(&h.app).unwrap();
    assert_eq!(s.target.photo, raw.0);
    assert_eq!(s.frames.len(), 3);
    (lib, h, ids)
}

fn original_notice_marks(h: &Headless, ids: [lightcraft_catalog::PhotoId; 4]) -> [(Flag, u8, Option<lightcraft_catalog::ColorLabel>); 4] {
    ids.map(|id| {
        let p = h.app.session.catalog.photo(id).unwrap();
        (p.flag, p.rating, p.label)
    })
}

fn original_notice_receipt(h: &mut Headless) -> serde_json::Value {
    h.app.session.execute("cull.undoLastInfo", &json!({})).unwrap()
}

fn standalone_notice_visible(h: &Headless, message: &str, visible: bool) {
    assert_eq!(h.painted_text().iter().any(|t| t.as_str() == message), visible, "standalone visual notice");
    let tree = craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).unwrap();
    // Keep's accessible name also contains the reason on a conflicted photo.
    // Do not mistake that persistent *control* explanation for the notice.
    assert_eq!(tree.update().nodes.iter().any(|(_, n)| n.label().or(n.value()) == Some(message)), visible, "standalone accessible notice");
}

fn trigger_original_choice_notice(h: &mut Headless) -> String {
    let r = h.request("ui.clickWidget", json!({"id":"cull:keep"}), TIMEOUT);
    assert_eq!(r["ok"], true, "{r}");
    h.step();
    assert!(h.settle(TIMEOUT));
    let message = h.app.cull_view.message.clone().unwrap();
    assert!(message.contains("Different original decisions"));
    assert!(h.app.cull_view.armed.is_none() && h.app.cull_view.armed_keep.is_none());
    standalone_notice_visible(h, &message, true);
    message
}

#[test]
fn mixed_original_notice_expires_on_direct_target_change_not_same_target() {
    let (_lib, mut h, ids) = original_choice_notice_fixture("mixed-notice-direct");
    let [raw, _, ordinary, _] = ids;
    let before = original_notice_marks(&h, ids);
    let receipt = original_notice_receipt(&mut h);
    key(&mut h, "C");
    assert_eq!(h.app.cull_view.mode, Mode::Compare);
    let message = trigger_original_choice_notice(&mut h);
    h.app.run("cull.go", json!({"photo":raw.0})).unwrap(); // actual no-op target
    key(&mut h, "/"); // inspection disclosure is not navigation
    h.step();
    assert!(h.settle(TIMEOUT));
    assert_eq!(h.app.cull_view.message.as_deref(), Some(message.as_str()));
    standalone_notice_visible(&h, &message, true);

    // Exact Control/engine.execute route, not super::action's generic
    // command helper. A -> B -> A in a single logic turn may not revive it.
    h.app.run("cull.go", json!({"photo":ordinary.0})).unwrap();
    assert_eq!(super::target(&h.app).unwrap().photo, ordinary.0);
    assert!(h.app.cull_view.message.is_none(), "old mixed refusal must retire before paint");
    h.app.run("cull.go", json!({"photo":raw.0})).unwrap();
    assert!(h.app.cull_view.message.is_none(), "A-B-A cannot revive the old refused gesture");
    h.step();
    assert!(h.settle(TIMEOUT));
    standalone_notice_visible(&h, &message, false);

    trigger_original_choice_notice(&mut h); // new genuine refusal
    h.app.run("cull.go", json!({"photo":ordinary.0})).unwrap();
    h.step();
    assert!(h.settle(TIMEOUT));
    let staged = super::snapshot(&h.app).unwrap();
    assert_eq!(staged.target.photo, ordinary.0);
    assert!(staged.keep_scope.is_some() && !super::requires_original_choice(&h.app, ordinary.0));
    let (_, keep) = access_node(&h, "cull:keep");
    assert!(keep.label().is_some_and(|name| name.starts_with("Keep") && !name.starts_with("Keep blocked")));
    standalone_notice_visible(&h, &message, false);
    assert_eq!(original_notice_marks(&h, ids), before);
    assert_eq!(original_notice_receipt(&mut h), receipt);
}

#[test]
fn mixed_original_notice_expires_on_native_keyboard_and_review_route_change() {
    let (_lib, mut h, ids) = original_choice_notice_fixture("mixed-notice-route");
    let [raw, _, ordinary, _] = ids;
    let before = original_notice_marks(&h, ids);
    let receipt = original_notice_receipt(&mut h);
    let message = trigger_original_choice_notice(&mut h);
    // Choose a real neighboring frame from the frozen shown partition.
    let s = super::snapshot(&h.app).unwrap();
    let index = s.frames.iter().position(|f| f.id == raw.0).unwrap();
    let (key_name, other) = if index > 0 { ("Up", s.frames[index - 1].id) } else { ("Down", s.frames[index + 1].id) };
    key(&mut h, key_name);
    assert_eq!(super::target(&h.app).unwrap().photo, other);
    assert!(h.app.cull_view.message.is_none());
    h.step();
    assert!(h.settle(TIMEOUT));
    standalone_notice_visible(&h, &message, false);

    h.app.run("cull.go", json!({"photo":raw.0})).unwrap();
    h.step();
    assert!(h.settle(TIMEOUT));
    trigger_original_choice_notice(&mut h);
    key(&mut h, "C");
    assert_eq!(super::target(&h.app).unwrap().photo, raw.0);
    assert_eq!(h.app.cull_view.mode, Mode::Compare);
    assert!(h.app.cull_view.message.is_none(), "new route, same physical target");
    key(&mut h, "C");
    trigger_original_choice_notice(&mut h);
    key(&mut h, "Escape");
    assert_ne!(h.app.ui.view, crate::state::ViewMode::Cull);
    assert!(h.app.cull_view.message.is_none());
    h.app.run("view.cull", json!({"ids":[ordinary.0],"restart":true})).unwrap();
    key(&mut h, "Enter");
    h.step();
    assert!(h.settle(TIMEOUT));
    assert!(h.app.cull_view.message.is_none());
    standalone_notice_visible(&h, &message, false);
    assert_eq!(original_notice_marks(&h, ids), before);
    assert_eq!(original_notice_receipt(&mut h), receipt);
}

#[test]
fn mixed_original_notice_does_not_retire_replacement_unowned_safety_error() {
    let (_lib, mut h, ids) = original_choice_notice_fixture("mixed-notice-unowned");
    let [raw, _, ordinary, _] = ids;
    let before = original_notice_marks(&h, ids);
    let receipt = original_notice_receipt(&mut h);
    trigger_original_choice_notice(&mut h);
    // A real stale-library-guard error from the existing common command
    // path replaces the owned refusal. No marking command executes.
    let t = super::target(&h.app).unwrap();
    assert!(super::command(&mut h.app, "cull.go", json!({"photo":raw.0,"libraryGeneration":t.generation.wrapping_add(1)})).is_none());
    let error = h.app.cull_view.message.clone().unwrap();
    assert!(error.contains("library changed"));
    // Don't change existing generic-message lifetime: these direct route
    // and exposure changes never cleared unowned errors.
    h.app.run("cull.go", json!({"photo":ordinary.0})).unwrap();
    assert_eq!(h.app.cull_view.message.as_deref(), Some(error.as_str()));
    key(&mut h, "C");
    assert_eq!(h.app.cull_view.message.as_deref(), Some(error.as_str()));
    assert_eq!(original_notice_marks(&h, ids), before);
    assert_eq!(original_notice_receipt(&mut h), receipt);
}

fn original_notice_navigation(h: &Headless) -> lightcraft_cull::run::NavigationWitness {
    h.app.session.cull_run.as_ref().unwrap().run().navigation_witness().unwrap()
}

#[test]
fn mixed_original_notice_expires_on_direct_same_place_scope_and_terminal_move() {
    let (_lib, mut h, ids) = original_choice_notice_fixture("mixed-notice-scope-terminal");
    let [raw, _, _, _] = ids;
    let before = original_notice_marks(&h, ids);
    let receipt = original_notice_receipt(&mut h);
    let message = trigger_original_choice_notice(&mut h);
    let owner = original_notice_navigation(&h);
    h.app.run("cull.scope", json!({"scope":"all"})).unwrap();
    assert_eq!(super::target(&h.app).unwrap().photo, raw.0);
    assert_ne!(original_notice_navigation(&h), owner);
    assert!(h.app.cull_view.message.is_none(), "explicit same-place scope retires the old presentation");
    h.step();
    assert!(h.settle(TIMEOUT));
    standalone_notice_visible(&h, &message, false);

    trigger_original_choice_notice(&mut h);
    let target = super::target(&h.app);
    let owner = original_notice_navigation(&h);
    let moved = h.app.run("cull.nextStop", json!({})).unwrap();
    assert_eq!(moved["moved"], "finished");
    assert_eq!(super::target(&h.app), target, "the last stop's Place was not changed");
    assert_ne!(original_notice_navigation(&h), owner);
    assert!(h.app.cull_view.message.is_none(), "terminal same-place move retires the old presentation");
    assert_eq!(original_notice_marks(&h, ids), before);
    assert_eq!(original_notice_receipt(&mut h), receipt);
}

#[test]
fn mixed_original_notice_expires_on_same_target_partition_refresh() {
    use lightcraft_catalog::Op;
    let (_lib, mut h, ids) = original_choice_notice_fixture("mixed-notice-refresh");
    let [raw, _, ordinary, _] = ids;
    let before = original_notice_marks(&h, ids);
    let receipt = original_notice_receipt(&mut h);
    let message = trigger_original_choice_notice(&mut h);
    let owner = original_notice_navigation(&h);
    // Author a changed manual partition in the fixture catalog, not a
    // fabricated navigation revision; the actual refresh adopts it.
    let ops = h.app.session.catalog.remove_from_stacks_ops(&[ordinary]);
    assert!(!ops.is_empty());
    h.app.session.catalog.apply(Op::Batch { ops }).unwrap();
    h.app.run("cull.refreshStacks", json!({})).unwrap();
    assert_eq!(super::target(&h.app).unwrap().photo, raw.0);
    assert_ne!(original_notice_navigation(&h), owner);
    assert!(h.app.cull_view.message.is_none());
    h.step();
    assert!(h.settle(TIMEOUT));
    standalone_notice_visible(&h, &message, false);
    assert_eq!(original_notice_marks(&h, ids), before);
    assert_eq!(original_notice_receipt(&mut h), receipt);
}

#[cfg(not(target_arch = "wasm32"))]
mod paused_selected_stage {
    use super::*;
    use crate::state::ViewMode;
    use crate::{LightcraftApp, Services};
    use lightcraft_catalog::PhotoId;
    use lightcraft_engine::{Session, survey::Quality};

    fn open(tag: &str) -> (SyntheticLibrary, Headless, Vec<PhotoId>, PhotoId, u64) {
        let lib = SyntheticLibrary::with_dimensions(tag, 4, [640, 384]);
        let mut seed = lib.on_disk_app();
        let ids: Vec<_> = seed.session.catalog.photos().map(|p| p.id).collect();
        assert_eq!(ids.len(), 4);
        let selected = ids[1];
        seed.session.execute("reads.pause", &json!({"on":true})).unwrap();
        assert_no_reads(&mut seed.session, &ids);
        seed.session.execute("cull.start", &json!({"sourceOnly":true,"observedOnly":true})).unwrap();
        seed.session.execute("cull.option", &json!({"autoAdvance":false,"landOnBest":false})).unwrap();
        let saved = seed.session.execute("cull.go", &json!({"photo":selected.0})).unwrap();
        let serial = saved["run"].as_u64().expect("saved run serial");
        assert!(serial > 0);
        assert_saved(&saved, selected, serial);
        assert_no_reads(&mut seed.session, &ids);
        let dir = lib.paths()[0].parent().unwrap().join("lib");
        seed.session.close_library().unwrap();
        drop(seed);
        let mut session = Session::new().with_fs();
        session.open_library(dir, false).unwrap();
        session.execute("reads.pause", &json!({"on":true})).unwrap();
        assert_no_reads(&mut session, &ids);
        let restored = session.execute("cull.state", &json!({})).unwrap();
        assert_saved(&restored, selected, serial);
        let h = Headless::new(LightcraftApp::new(session, Services { png: None, ..Default::default() }), [1200.0, 800.0], 1.0);
        (lib, h, ids, selected, serial)
    }

    fn assert_saved(state: &serde_json::Value, selected: PhotoId, serial: u64) {
        assert_eq!(state["active"], true, "{state}");
        assert_eq!(state["run"], serial, "{state}");
        assert_eq!(state["photo"], selected.0, "{state}");
        assert_eq!(state["decisionSeen"], false, "{state}");
        assert_eq!(state["autoAdvance"], false, "{state}");
        assert_eq!(state["landOnBest"], false, "{state}");
        assert_eq!(state["observedOnly"], true, "{state}");
    }

    fn assert_no_reads(session: &mut Session, ids: &[PhotoId]) {
        let state = session.execute("reads.state", &json!({})).unwrap();
        assert_eq!(state["paused"], true, "{state}");
        for field in ["known", "done", "decoded", "examined", "running", "unavailable", "rememberedUnavailable", "cacheBytes"] {
            assert_eq!(state[field], 0, "{field}: {state}");
        }
        assert_eq!(state["faceModel"], "notChecked", "{state}");
        for id in ids {
            let reading = session.execute("reads.of", &json!({"id":id.0})).unwrap();
            assert_eq!(reading["status"], "notAnalyzed", "{reading}");
        }
    }

    fn no_reads(h: &mut Headless, ids: &[PhotoId]) {
        assert_no_reads(&mut h.app.session, ids);
    }

    fn no_marks(h: &Headless, ids: &[PhotoId]) {
        for id in ids {
            let p = h.app.session.catalog.photo(*id).unwrap();
            assert_eq!((p.flag, p.rating, p.label, p.deleted), (Flag::None, 0, None, false));
        }
    }

    fn enter_saved_stage(h: &mut Headless, selected: PhotoId, serial: u64) {
        h.app.run("view.cull", json!({"sourceOnly":true})).unwrap();
        assert_eq!(h.app.cull_view.mode, Mode::Start);
        assert!(h.app.cull_view.resumed);
        assert!(h.step_until(TIMEOUT, |h| crate::control::widget_hit(&h.app, "cull:start").is_some_and(|hit| hit.enabled)));
        h.step(); // complete the actual, reachable Start card before acting
        assert!(crate::control::widget_hit(&h.app, "cull:start").is_some_and(|hit| hit.enabled));
        assert_eq!(h.app.cull_view.mode, Mode::Start);
        assert!(h.app.cull_view.resumed);
        let restored = h.app.session.execute("cull.state", &json!({})).unwrap();
        assert_saved(&restored, selected, serial);
        assert!(h.app.image_rect.is_none() && h.app.loupe_shown.is_none());
        assert!(!h.app.session.cull_seen_decision(selected));
        key(h, "Enter");
        assert_eq!(h.app.cull_view.mode, Mode::Stage);
        assert_eq!(super::super::snapshot(&h.app).unwrap().target.photo, selected.0);
    }

    #[test]
    fn cold_saved_visible_stage_can_observe_one_picture_while_reads_stay_paused() {
        let (_lib, mut h, ids, selected, serial) = open("paused-saved-selected");
        no_reads(&mut h, &ids);
        no_marks(&h, &ids);
        // An ordinary queued Cull-size request is not an explicit visible Stage request.
        for id in &ids {
            assert!(h.app.session.cull_picture(*id, 2048).is_none());
        }
        for _ in 0..8 {
            h.app.session.execute("reads.pump", &json!({})).unwrap();
        }
        no_reads(&mut h, &ids);
        let state = h.app.session.execute("reads.state", &json!({})).unwrap();
        assert_eq!(state["queued"], ids.len(), "{state}");
        assert!(ids.iter().all(|id| !h.app.session.cull_seen_decision(*id)));

        enter_saved_stage(&mut h, selected, serial);
        assert!(
            h.step_until(TIMEOUT, |h| {
                h.app.ui.view == ViewMode::Cull
                    && h.app.cull_view.mode == Mode::Stage
                    && h.app.cull_view.displayed_ready
                    && super::super::snapshot(&h.app)
                        .is_some_and(|s| s.target.photo == selected.0 && s.target.run == serial && h.app.cull_view.displayed == Some(s.target))
                    && h.app.loupe_shown == Some((selected, "Cull"))
                    && h.app
                        .image_rect
                        .is_some_and(|r| r.is_positive() && h.app.canvas_rect.is_some_and(|canvas| canvas.expand(0.5).contains_rect(r)))
                    && h.app.session.cull_seen_decision(selected)
            }),
            "the selected cold Stage never painted an accepted decision picture while Reads were paused"
        );
        assert_eq!(super::super::snapshot(&h.app).unwrap().target.photo, selected.0);
        assert!(ids.iter().all(|id| *id == selected || !h.app.session.cull_seen_decision(*id)));
        no_reads(&mut h, &ids);
        no_marks(&h, &ids);
        // The Stage decision picture must not become a generic survey picture for any scope.
        for id in &ids {
            assert!(h.app.session.cull_picture(*id, 2048).is_none());
        }
        no_reads(&mut h, &ids);
        assert!(h.app.session.cull_seen_decision(selected));
        assert!(ids.iter().all(|id| *id == selected || !h.app.session.cull_seen_decision(*id)));

        // No mark until the explicit, ordinary Stage gesture.
        key(&mut h, "P");
        assert!(h.step_until(TIMEOUT, |h| h.app.session.catalog.photo(selected).unwrap().flag == Flag::Pick));
        for id in &ids {
            let p = h.app.session.catalog.photo(*id).unwrap();
            assert_eq!(p.flag, if *id == selected { Flag::Pick } else { Flag::None });
            assert_eq!((p.rating, p.label, p.deleted), (0, None, false));
        }
        no_reads(&mut h, &ids);

        // Explicit marking also cannot promote the isolated Stage display into an ordinary picture.
        for id in &ids {
            assert!(h.app.session.cull_picture(*id, 2048).is_none());
        }
        no_reads(&mut h, &ids);

        // A display-only picture must not suppress the real deferred background products.
        resume_reads_and_assert_products(&mut h, &ids, selected);
        h.app.session.close_library().unwrap();
    }

    fn resume_reads_and_assert_products(h: &mut Headless, ids: &[PhotoId], selected: PhotoId) {
        h.app.run("reads.pause", json!({"on":false})).unwrap();
        let start = std::time::Instant::now();
        loop {
            h.step();
            let state = h.app.session.execute("reads.state", &json!({})).unwrap();
            if state["known"] == ids.len() && state["done"] == ids.len() && state["running"] == 0 && state["queued"] == 0 {
                assert_eq!(state["paused"], false, "{state}");
                assert_eq!(state["decoded"], ids.len(), "{state}");
                assert!(state["cacheBytes"].as_u64().unwrap() > 0, "{state}");
                break;
            }
            assert!(start.elapsed() < TIMEOUT, "ordinary Reads did not resume for all fixture files: {state}");
        }
        for id in ids {
            let reading = h.app.session.execute("reads.of", &json!({"id":id.0})).unwrap();
            assert_eq!(reading["status"], "measured", "{reading}");
            let picture = h.app.session.cull_picture(*id, 2048).expect("ordinary Class::Run picture after resume");
            assert_ne!(picture.quality, Quality::StandIn);
            let p = h.app.session.catalog.photo(*id).unwrap();
            assert_eq!(p.flag, if *id == selected { Flag::Pick } else { Flag::None });
            assert_eq!((p.rating, p.label, p.deleted), (0, None, false));
        }
    }

    fn ready_paused_fit_owner(h: &mut Headless, selected: PhotoId, run: u64) -> (lightcraft_engine::survey::StageDisplayOwner, u64) {
        assert!(h.step_until(TIMEOUT, |h| {
            h.app.ui.view == ViewMode::Cull
                && h.app.cull_view.mode == Mode::Stage
                && !h.app.cull_view.zoom
                && h.app.cull_view.displayed_ready
                && super::super::snapshot(&h.app)
                    .is_some_and(|s| s.target.photo == selected.0 && s.target.run == run && h.app.cull_view.displayed == Some(s.target))
                && h.app.loupe_shown == Some((selected, "Cull"))
                && h.app.image_rect.is_some_and(|r| r.is_positive() && h.app.canvas_rect.is_some_and(|canvas| canvas.expand(0.5).contains_rect(r)))
                && h.app.session.cull_seen_decision(selected)
        }));
        let owner = super::super::stage_display_owner(&h.app).expect("real accepted fit Stage owner");
        let pic = h.app.session.stage_display_picture(&owner).expect("the real accepted isolated picture");
        assert_ne!(pic.picture.quality, Quality::StandIn);
        assert!(pic.serial > 0);
        assert!(h.app.session.cull_seen_stamp(selected).is_none(), "isolated Stage does not mint an ordinary stamp");
        (owner, pic.serial)
    }

    #[test]
    fn actual_paused_fit_stage_zoom_aba_retires_real_receipt_before_another_paint() {
        let (_lib, mut h, ids, selected, run) = open("paused-stage-zoom-aba");
        enter_saved_stage(&mut h, selected, run);
        let (old_owner, old_receipt) = ready_paused_fit_owner(&mut h, selected, run);
        no_reads(&mut h, &ids);
        no_marks(&h, &ids);

        // These are the real command routes with no Headless step between
        // them. The old painted frame still exists in the host's registry.
        h.app.run("cullView.zoom", json!({})).unwrap();
        assert!(h.app.cull_view.zoom);
        assert!(!h.app.cull_view.displayed_ready && !h.app.session.cull_seen_decision(selected));
        assert!(h.app.session.stage_display_picture(&old_owner).is_none());
        h.app.run("cullView.pick", json!({})).unwrap();
        no_marks(&h, &ids);

        h.app.run("cullView.zoom", json!({})).unwrap();
        assert!(!h.app.cull_view.zoom);
        let current = super::super::stage_display_owner(&h.app).expect("same fit route, new host owner");
        assert_ne!(current, old_owner);
        assert!(!h.app.cull_view.displayed_ready && !h.app.session.cull_seen_decision(selected));
        assert!(h.app.session.stage_display_picture(&current).is_none());
        // Replay only the prior real accepted owner's exact serial at the
        // normal receipt endpoint: a delayed old completion cannot revive it.
        assert!(!h.app.session.stage_display_presented(&old_owner, old_receipt));
        assert!(!h.app.session.cull_seen_decision(selected));
        h.app.run("cullView.pick", json!({})).unwrap();
        no_marks(&h, &ids);
        no_reads(&mut h, &ids);

        // A new accepted actual fit render is required even though the
        // persisted run and selected photo did not change.
        let (fresh_owner, fresh_receipt) = ready_paused_fit_owner(&mut h, selected, run);
        assert_ne!(fresh_owner, old_owner);
        assert_ne!(fresh_receipt, old_receipt);
        assert!(!h.app.session.stage_display_presented(&old_owner, old_receipt));
        assert!(h.app.session.cull_seen_decision(selected));
        assert!(ids.iter().all(|id| *id == selected || !h.app.session.cull_seen_decision(*id)));
        for id in &ids {
            assert!(h.app.session.cull_picture(*id, 2048).is_none());
        }
        no_marks(&h, &ids);
        no_reads(&mut h, &ids);
        key(&mut h, "P");
        assert!(h.step_until(TIMEOUT, |h| h.app.session.catalog.photo(selected).unwrap().flag == Flag::Pick));
        for id in &ids {
            let p = h.app.session.catalog.photo(*id).unwrap();
            assert_eq!(p.flag, if *id == selected { Flag::Pick } else { Flag::None });
            assert_eq!((p.rating, p.label, p.deleted), (0, None, false));
        }
        no_reads(&mut h, &ids);
        h.app.session.close_library().unwrap();
    }
}
