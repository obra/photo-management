//! Registered culling commands: only explicit decisions affect the catalog.
use lightcraft_catalog::{Flag, Op, Photo, PhotoId, Source};
use serde_json::{Value, json};

use crate::Session;

fn add(s: &mut Session, n: usize, when: &str) -> PhotoId {
    let id = s.catalog.alloc_photo_id();
    let name = format!("IMG_{n:04}.jpg");
    let mut photo = Photo::new(id, Source::File { path: format!("/nowhere/{name}") }, &name, "JPEG", 40, 30, when);
    photo.captured = Some(when.into());
    s.catalog.apply(Op::AddPhoto { photo: Box::new(photo) }).unwrap();
    id
}

fn fixture() -> (Session, [PhotoId; 4]) {
    let mut s = Session::new();
    let a = add(&mut s, 1, "2026-05-01T10:00:00");
    let b = add(&mut s, 2, "2026-05-01T10:00:01");
    let c = add(&mut s, 3, "2026-05-01T10:00:02");
    let d = add(&mut s, 4, "2026-05-01T11:00:00");
    assert_eq!(s.catalog.stops().frames(0), &[a.0, b.0, c.0]);
    (s, [a, b, c, d])
}

fn call(s: &mut Session, command: &str, params: Value) -> Value {
    s.execute(command, &params).unwrap_or_else(|e| panic!("{command}: {e}"))
}

fn flag(s: &Session, id: PhotoId) -> Flag {
    s.catalog.photo(id).unwrap().flag
}

#[test]
fn return_keeps_the_seen_frame_and_only_rejects_visible_undecided_siblings() {
    let (mut s, [a, b, c, d]) = fixture();
    s.catalog.apply(Op::SetFlag { id: b, flag: Flag::Pick }).unwrap();
    let state = call(&mut s, "cull.start", json!({"ids":[a.0,b.0,d.0]}));
    assert_eq!(state["photo"], a.0);
    let count = s.commits();
    assert!(s.execute("cull.commit", &json!({"photo":c.0})).is_err());
    assert_eq!(s.commits(), count);
    let result = call(&mut s, "cull.commit", json!({"photo":a.0}));
    assert_eq!(result["photo"], d.0);
    assert_eq!(result["kept"], a.0);
    assert_eq!(result["leftOut"], json!([c.0]));
    assert_eq!([flag(&s, a), flag(&s, b), flag(&s, c), flag(&s, d)], [Flag::Pick, Flag::Pick, Flag::None, Flag::None]);
    assert_eq!(s.commits(), count + 1);
    call(&mut s, "edit.undo", json!({}));
    assert_eq!(flag(&s, a), Flag::None);
    assert_eq!(call(&mut s, "cull.state", json!({}))["photo"], a.0);
    call(&mut s, "edit.redo", json!({}));
    assert_eq!(flag(&s, a), Flag::Pick);
    assert_eq!(call(&mut s, "cull.state", json!({}))["photo"], d.0);
}

#[test]
fn picks_and_rejects_are_synced_and_frozen_membership_does_not_include_new_photos() {
    let (mut s, [a, b, c, d]) = fixture();
    call(&mut s, "cull.start", json!({"ids":[a.0,b.0,c.0,d.0]}));
    let later = add(&mut s, 5, "2026-05-01T11:00:01");
    s.commit("elsewhere", Op::SetFlag { id: b, flag: Flag::Reject }).unwrap();
    let state = call(&mut s, "cull.state", json!({}));
    assert_eq!(state["counts"]["photos"], 4);
    assert_eq!(state["counts"]["rejected"], 1);
    let r = call(&mut s, "cull.commit", json!({"photo":a.0}));
    assert_eq!(r["rejected"], json!([c.0]));
    assert_eq!(flag(&s, b), Flag::Reject);
    assert_eq!(flag(&s, c), Flag::Reject);
    assert_eq!(flag(&s, later), Flag::None);
    assert_eq!(s.catalog.photo(d).unwrap().flag, Flag::None);
}

#[test]
fn refresh_stacks_adopts_later_lookalikes_without_expanding_membership_or_rewriting_decisions() {
    let mut s = Session::new();
    let a = add(&mut s, 1, "2026-05-01T10:00:00");
    let b = add(&mut s, 2, "2026-05-01T10:00:04");
    let c = add(&mut s, 3, "2026-05-01T10:00:08");
    let initial = call(&mut s, "cull.start", json!({"ids":[a.0,b.0,c.0]}));
    assert_eq!(initial["counts"]["stops"], 3);
    assert_eq!(initial["stackUpdatesReady"], false);
    call(&mut s, "cull.pick", json!({"photo":a.0}));
    let here = call(&mut s, "cull.state", json!({}))["photo"].clone();
    let outside = add(&mut s, 4, "2026-05-01T10:00:12");
    assert_eq!(call(&mut s, "cull.state", json!({}))["stackUpdatesReady"], false, "unrelated new photo does not stale the run");
    let look = 0xaaaa_aaaa_aaaa_aaaa;
    s.catalog.add_look_hashes(&[(a, look), (b, look), (c, look), (outside, look)]);
    assert_eq!(s.catalog.stops().frames(0), &[a.0, b.0, c.0, outside.0]);
    let survey = call(&mut s, "cull.survey", json!({"pause":true}));
    assert_eq!(survey["stackUpdatesReady"], true, "the survey response exposes its own stack update check");
    assert_eq!(survey["counts"]["stops"], 3, "no unsolicited scope change");
    assert_eq!(call(&mut s, "cull.state", json!({}))["stackUpdatesReady"], true);
    let commits = s.commits();
    let refreshed = call(&mut s, "cull.refreshStacks", json!({"run":initial["run"],"libraryGeneration":initial["libraryGeneration"]}));
    assert_eq!(refreshed["photo"], here, "keep the current photo");
    assert_eq!(refreshed["counts"]["stops"], 1);
    assert_eq!(refreshed["stackUpdatesReady"], false);
    assert_eq!(refreshed["counts"]["photos"], 3, "never expand frozen membership");
    assert_eq!(refreshed["counts"]["picked"], 1);
    assert_eq!(s.commits(), commits, "no catalog edits");
    assert_eq!(flag(&s, a), Flag::Pick);
    assert_eq!(flag(&s, outside), Flag::None);
    assert!(s.execute("cull.refreshStacks", &json!({"run":0})).is_err());
}

#[test]
fn a_latched_update_that_returns_to_the_original_partition_is_a_safe_noop() {
    let mut s = Session::new();
    let a = add(&mut s, 1, "2026-05-01T10:00:00");
    let b = add(&mut s, 2, "2026-05-01T10:00:04");
    call(&mut s, "cull.start", json!({"ids":[a.0,b.0]}));
    call(&mut s, "cull.pick", json!({"photo":a.0}));
    let look = 0xaaaa_aaaa_aaaa_aaaa;
    s.catalog.add_look_hashes(&[(a, look), (b, look)]);
    assert_eq!(call(&mut s, "cull.state", json!({}))["stackUpdatesReady"], true);
    s.catalog.remove_look_hash(b);
    assert_eq!(s.catalog.stops().len(), 2);
    let before = call(&mut s, "cull.state", json!({}));
    // Do not scan the entire run for every new survey batch once we've
    // announced an update. Revalidate the current partition when clicked.
    assert_eq!(before["stackUpdatesReady"], true);
    let commits = s.commits();
    let after = call(&mut s, "cull.refreshStacks", json!({}));
    assert_eq!(after["stackUpdatesReady"], false);
    assert_eq!(after["photo"], before["photo"]);
    assert_eq!(after["counts"], before["counts"]);
    assert_eq!(s.commits(), commits);
    assert_eq!(flag(&s, a), Flag::Pick);
}

#[test]
fn a_measured_split_is_allowed_after_missing_fingerprints_become_available() {
    let mut s = Session::new();
    let a = add(&mut s, 1, "2026-05-01T10:00:00");
    let b = add(&mut s, 2, "2026-05-01T10:00:04");
    let look = 0xaaaa_aaaa_aaaa_aaaa;
    s.catalog.add_look_hashes(&[(a, look), (b, look)]);
    let initial = call(&mut s, "cull.start", json!({"ids":[a.0,b.0]}));
    assert_eq!(initial["why"], "lookAlike");
    s.catalog.remove_look_hash(b);
    assert_eq!(s.catalog.stops().len(), 2);
    assert_eq!(call(&mut s, "cull.state", json!({}))["stackUpdatesReady"], false);
    assert!(s.execute("cull.refreshStacks", &json!({})).is_err());
    // The live partition can stay identical as a missing measurement becomes
    // a real dissimilar measurement. Check the fingerprint revision too.
    s.catalog.add_look_hashes(&[(b, !look)]);
    assert_eq!(s.catalog.stops().len(), 2);
    assert_eq!(call(&mut s, "cull.state", json!({}))["stackUpdatesReady"], true);
    let refreshed = call(&mut s, "cull.refreshStacks", json!({}));
    assert_eq!(refreshed["counts"]["stops"], 2);
    assert_eq!(refreshed["photo"], initial["photo"]);
}

#[test]
fn refreshing_during_temporary_removal_cannot_lose_a_frozen_member() {
    let mut s = Session::new();
    let a = add(&mut s, 1, "2026-05-01T10:00:00");
    let b = add(&mut s, 2, "2026-05-01T10:00:04");
    let c = add(&mut s, 3, "2026-05-01T10:00:08");
    call(&mut s, "cull.start", json!({"ids":[a.0,b.0,c.0]}));
    call(&mut s, "cull.pick", json!({"photo":a.0}));
    s.commit("remove temporarily", Op::RemovePhoto { id: c }).unwrap();
    let look = 0xaaaa_aaaa_aaaa_aaaa;
    s.catalog.add_look_hashes(&[(a, look), (b, look)]);
    let state = call(&mut s, "cull.state", json!({}));
    assert_eq!(state["counts"]["photos"], 2);
    assert_eq!(state["stackUpdatesReady"], false);
    let error = s.execute("cull.refreshStacks", &json!({})).unwrap_err().to_string();
    assert!(error.contains("removed"), "{error}");
    call(&mut s, "edit.undo", json!({}));
    let restored = call(&mut s, "cull.state", json!({}));
    assert_eq!(restored["counts"]["photos"], 3);
    assert_eq!(restored["stackUpdatesReady"], true);
    let refreshed = call(&mut s, "cull.refreshStacks", json!({}));
    assert_eq!(refreshed["counts"]["photos"], 3);
    assert_eq!(refreshed["counts"]["picked"], 1);
    assert_eq!(flag(&s, a), Flag::Pick);
    assert!(s.cull_run.as_ref().unwrap().run().stops().position(c.0).is_some());
}

#[test]
fn a_scope_with_no_shown_frames_cannot_change_a_flag() {
    let (mut s, [a, b, c, d]) = fixture();
    call(&mut s, "cull.start", json!({"ids":[a.0,b.0,c.0,d.0]}));
    let state = call(&mut s, "cull.scope", json!({"scope":"picks"}));
    assert_eq!(state["photo"], Value::Null);
    let commits = s.commits();
    assert!(s.execute("cull.commit", &json!({"photo":a.0})).is_err());
    assert!(s.execute("cull.reject", &json!({})).is_err());
    assert_eq!(s.commits(), commits);
    assert!([a, b, c, d].iter().all(|&id| flag(&s, id) == Flag::None));
}

#[test]
fn review_board_only_commits_rows_that_are_fully_seen_and_current() {
    let (mut s, [a, b, c, d]) = fixture();
    call(&mut s, "cull.start", json!({"ids":[a.0,b.0,c.0,d.0]}));
    let board = call(&mut s, "cull.board", json!({"rows":2}));
    assert_eq!(board["rows"][0]["frames"], json!([a.0, b.0, c.0]));
    let choose = json!({"rows":[{"stop":0,"keep":[a.0]}]});
    assert!(s.execute("cull.boardCommit", &choose).is_err());
    assert!(s.execute("cull.boardSeen", &json!({"stop":0,"frames":[a.0,b.0]})).is_err());
    call(&mut s, "cull.boardSeen", json!({"stop":0,"frames":[a.0,b.0,c.0]}));
    s.commit("elsewhere", Op::SetFlag { id: b, flag: Flag::Pick }).unwrap();
    assert!(s.execute("cull.boardCommit", &choose).is_err());
    call(&mut s, "cull.boardSeen", json!({"stop":0,"frames":[a.0,b.0,c.0]}));
    let before = s.commits();
    call(&mut s, "cull.boardCommit", choose);
    assert_eq!([flag(&s, a), flag(&s, b), flag(&s, c), flag(&s, d)], [Flag::Pick, Flag::Pick, Flag::Reject, Flag::None]);
    assert_eq!(s.commits(), before + 1);
    call(&mut s, "edit.undo", json!({}));
    assert_eq!([flag(&s, a), flag(&s, b), flag(&s, c)], [Flag::None, Flag::Pick, Flag::None]);
}

// The continuous board is an explicit mode; the legacy page commands and
// their established behavior remain unchanged in separate sessions.
fn continuous_library() -> (Session, Vec<[PhotoId; 3]>) {
    let mut s = Session::new();
    let groups = (0..20)
        .map(|row| std::array::from_fn(|frame| add(&mut s, row * 3 + frame + 1, &format!("2026-05-01T{row:02}:00:0{frame}"))))
        .collect::<Vec<_>>();
    let stops = s.catalog.stops();
    assert_eq!(stops.len(), 20, "fixture must actually contain twenty stacks");
    for (stop, ids) in groups.iter().enumerate() {
        assert_eq!(stops.frames(stop), &ids.map(|id| id.0));
    }
    (s, groups)
}

fn start_continuous_fixture(s: &mut Session, groups: &[[PhotoId; 3]]) -> Value {
    let ids = groups.iter().flatten().map(|id| id.0).collect::<Vec<_>>();
    call(s, "cull.start", json!({"ids":ids,"observedOnly":false}))
}

fn board_window(s: &mut Session, state: &Value, first: Option<usize>, count: Option<usize>) -> Value {
    let mut params = json!({"run":state["run"],"libraryGeneration":state["libraryGeneration"]});
    if let Some(first) = first {
        params["firstRow"] = json!(first);
    }
    if let Some(count) = count {
        params["rows"] = json!(count);
    }
    let result = call(s, "cull.boardWindow", params);
    assert!(result["window"].as_u64().is_some(), "a real viewport reply carries a current token: {result}");
    result
}

fn current_row(view: &Value, stop: u32) -> &Value {
    view["rows"].as_array().unwrap().iter().find(|r| r["stop"].as_u64() == Some(stop.into())).expect("current window contains this exact stop")
}

fn window_context(state: &Value, view: &Value, quality: bool, mut extra: Value) -> Value {
    extra["run"] = state["run"].clone();
    extra["libraryGeneration"] = state["libraryGeneration"].clone();
    extra["window"] = view["window"].clone();
    extra["requireDecisionQuality"] = json!(quality);
    extra
}

fn window_choice(s: &mut Session, state: &Value, view: &Value, quality: bool, id: PhotoId) -> Value {
    call(s, "cull.boardKeepOnly", window_context(state, view, quality, json!({"photo":id.0})))
}

fn window_seen_args(state: &Value, view: &Value, quality: bool, stop: u32) -> Value {
    let row = current_row(view, stop);
    window_context(state, view, quality, json!({"stop":stop,"frames":row["frames"]}))
}

fn window_commit_args(state: &Value, view: &Value, quality: bool, stop: u32) -> Value {
    let row = current_row(view, stop);
    let mut args = window_context(state, view, quality, json!({"stop":stop,"frames":row["frames"],"keep":row["keep"]}));
    if let Some(value) = row.get("protectionTicket") {
        args["protectionTicket"] = value.clone();
    }
    if let Some(value) = row.get("exposureVariation") {
        args["exposureVariation"] = value.clone();
    }
    if let Some(value) = row.get("exposureProtectionUncertain") {
        args["exposureProtectionUncertain"] = value.clone();
    }
    args
}

fn expect_window(s: &Value, first: usize, total: usize, stops: &[u32]) {
    assert_eq!(s["firstRow"], first);
    assert_eq!(s["totalRows"], total);
    let actual = s["rows"].as_array().unwrap().iter().map(|r| r["stop"].as_u64().unwrap() as u32).collect::<Vec<_>>();
    assert_eq!(actual, stops);
}

fn forbid(s: &mut Session, command: &str, params: &Value) {
    let before = s.commits();
    assert!(s.execute(command, params).is_err(), "unexpected success: {command} {params}");
    assert_eq!(s.commits(), before, "refusal must not write anything");
}

fn assert_group_flags(s: &Session, ids: [PhotoId; 3], expected: [Flag; 3]) {
    assert_eq!(ids.map(|id| flag(s, id)), expected);
}

#[test]
fn continuous_oversized_stack_is_a_bounded_non_decidable_navigation_row() {
    // 257 is one above the proposed 256-frame continuous row limit.
    let mut s = Session::new();
    let large = (1..=257).map(|n| add(&mut s, n, "2026-05-01T10:00:00")).collect::<Vec<_>>();
    let small = [add(&mut s, 258, "2026-05-01T11:00:00"), add(&mut s, 259, "2026-05-01T11:00:01")];
    let stack = s.catalog.alloc_stack_id();
    s.catalog.apply(Op::AddStack { stack: lightcraft_catalog::Stack { id: stack, photos: large.clone(), collapsed: false } }).unwrap();
    let stack = s.catalog.alloc_stack_id();
    s.catalog.apply(Op::AddStack { stack: lightcraft_catalog::Stack { id: stack, photos: small.to_vec(), collapsed: false } }).unwrap();
    let stops = s.catalog.stops();
    let big_stop = stops.stop_of(large[0].0).unwrap() as u32;
    let small_stop = stops.stop_of(small[0].0).unwrap() as u32;
    assert_eq!(stops.frames(big_stop as usize).len(), large.len());
    assert_eq!(stops.frames(small_stop as usize).len(), small.len());
    let all = large.iter().chain(small.iter()).map(|id| id.0).collect::<Vec<_>>();
    let state = call(&mut s, "cull.start", json!({"ids":all,"observedOnly":false}));
    let view = board_window(&mut s, &state, Some(0), Some(2));
    let giant = current_row(&view, big_stop);
    assert_eq!(giant["oversized"], large.len());
    assert_eq!(giant["frames"], json!([]), "the giant row must not materialize any partial decision pictures");
    assert!(giant["hidden"].is_null(), "unmeasured hidden count is not fabricated");
    assert_eq!(giant["keep"], json!([]));
    assert_eq!(giant["onScreen"], false);
    assert_eq!(giant["chosen"], false);
    assert!(giant["proposed"].is_null());
    assert_eq!(current_row(&view, small_stop)["frames"], json!([small[0].0, small[1].0]));
    for (cmd, args) in [
        ("cull.boardKeepOnly", window_context(&state, &view, false, json!({"photo":large[0].0}))),
        ("cull.boardToggle", window_context(&state, &view, false, json!({"photo":large[0].0}))),
        ("cull.boardSeen", window_seen_args(&state, &view, false, big_stop)),
        ("cull.boardSeen", window_context(&state, &view, false, json!({"stop":big_stop,"frames":all[..large.len()]}))),
        ("cull.boardCommitRow", window_commit_args(&state, &view, false, big_stop)),
    ] {
        forbid(&mut s, cmd, &args);
    }
    let far = board_window(&mut s, &state, Some(1), Some(1));
    let back = board_window(&mut s, &state, Some(0), Some(2));
    assert_ne!(far["window"], back["window"]);
    assert_eq!(current_row(&back, big_stop), giant);
    // An explicit Stage navigation still has the whole actual stack available.
    let moved = call(&mut s, "cull.go", json!({"stop":big_stop,"run":state["run"],"libraryGeneration":state["libraryGeneration"]}));
    assert_eq!(moved["moved"], "to");
    assert_eq!(moved["place"]["stop"], big_stop);
    assert_eq!(moved["frames"].as_array().unwrap().len(), large.len());
    assert!(large.iter().chain(small.iter()).all(|id| flag(&s, *id) == Flag::None));
    // Small real rows retain exact ordinary keep/seen/commit behavior.
    let back = board_window(&mut s, &state, Some(0), Some(2));
    let chosen = window_choice(&mut s, &state, &back, false, small[1]);
    let seen = call(&mut s, "cull.boardSeen", window_seen_args(&state, &chosen, false, small_stop));
    let committed = call(&mut s, "cull.boardCommitRow", window_commit_args(&state, &seen, false, small_stop));
    assert_eq!(committed["changed"], 2);
    assert_eq!([flag(&s, small[0]), flag(&s, small[1])], [Flag::Reject, Flag::Pick]);
    assert!(large.iter().all(|id| flag(&s, *id) == Flag::None));
}

#[test]
fn continuous_small_restricted_row_counts_many_outside_siblings_without_materializing_them() {
    let mut s = Session::new();
    let large = (1..=260).map(|n| add(&mut s, n, "2026-05-01T10:00:00")).collect::<Vec<_>>();
    let stack = s.catalog.alloc_stack_id();
    s.catalog.apply(Op::AddStack { stack: lightcraft_catalog::Stack { id: stack, photos: large.clone(), collapsed: false } }).unwrap();
    // Only two physical photos are in the explicit frozen run; the other
    // 258 are not displayed or decision targets, regardless of library grouping.
    let state = call(&mut s, "cull.start", json!({"ids":[large[0],large[1]],"observedOnly":false}));
    let stops = s.cull_run.as_ref().unwrap().run().stops();
    assert_eq!(stops.frames(0), &[large[0].0, large[1].0]);
    assert_eq!(stops.left_out_count(0), 258);
    assert_eq!(stops.left_out_count(0), stops.left_out(0).count());
    assert_eq!(stops.left_out_count(1), 0);
    assert_eq!(stops.left_out_count(usize::MAX), 0);
    let view = board_window(&mut s, &state, Some(0), Some(1));
    let row = current_row(&view, 0);
    assert!(row["oversized"].is_null());
    assert_eq!(row["hidden"], 258);
    assert_eq!(row["frames"], json!([large[0].0, large[1].0]));
    let chosen = window_choice(&mut s, &state, &view, false, large[1]);
    let seen = call(&mut s, "cull.boardSeen", window_seen_args(&state, &chosen, false, 0));
    let committed = call(&mut s, "cull.boardCommitRow", window_commit_args(&state, &seen, false, 0));
    assert_eq!(committed["changed"], 2);
    assert_eq!([flag(&s, large[0]), flag(&s, large[1])], [Flag::Reject, Flag::Pick]);
    assert!(large[2..].iter().all(|id| flag(&s, *id) == Flag::None));
}

#[test]
fn continuous_board_window_scrolls_without_discarding_drafts_and_applies_only_current_row_in_place() {
    let (mut s, groups) = continuous_library();
    let target = groups[5];
    let other = groups[12];
    s.catalog.apply(Op::SetFlag { id: target[0], flag: Flag::Pick }).unwrap();
    let state = start_continuous_fixture(&mut s, &groups);
    let before = s.commits();
    let first = board_window(&mut s, &state, Some(0), Some(6));
    expect_window(&first, 0, 20, &[0, 1, 2, 3, 4, 5]);
    let no_op = board_window(&mut s, &state, None, None);
    assert_eq!(no_op["window"], first["window"], "queries do not create new view tokens");
    // A later catalog stack cannot become a row of this frozen run.
    let outside = add(&mut s, 61, "2026-05-02T10:00:00");
    let outside_sibling = add(&mut s, 62, "2026-05-02T10:00:01");
    let first = board_window(&mut s, &state, None, None);
    expect_window(&first, 0, 20, &[0, 1, 2, 3, 4, 5]);
    for (first, rows) in [(0, 0), (0, 101), (20, 6), (usize::MAX, 6)] {
        forbid(&mut s, "cull.boardWindow", &json!({"firstRow":first,"rows":rows,"run":state["run"],"libraryGeneration":state["libraryGeneration"]}));
    }
    let chosen = window_choice(&mut s, &state, &first, false, target[1]);
    assert_eq!(current_row(&chosen, 5)["keep"], json!([target[0].0, target[1].0]));
    assert_eq!(current_row(&chosen, 5)["chosen"], true);
    let seen = call(&mut s, "cull.boardSeen", window_seen_args(&state, &chosen, false, 5));
    let old_commit = window_commit_args(&state, &seen, false, 5);

    let far = board_window(&mut s, &state, Some(12), Some(6));
    expect_window(&far, 12, 20, &[12, 13, 14, 15, 16, 17]);
    assert_ne!(far["window"], seen["window"]);
    forbid(&mut s, "cull.boardCommitRow", &old_commit);
    let mut forged_off_window = old_commit.clone();
    forged_off_window["window"] = far["window"].clone();
    forbid(&mut s, "cull.boardCommitRow", &forged_off_window);
    let _ = window_choice(&mut s, &state, &far, false, other[2]);

    let back = board_window(&mut s, &state, Some(0), Some(6));
    expect_window(&back, 0, 20, &[0, 1, 2, 3, 4, 5]);
    assert_ne!(back["window"], seen["window"], "re-entered row has a new presentation context");
    assert_eq!(current_row(&back, 5)["keep"], json!([target[0].0, target[1].0]));
    assert_eq!(current_row(&back, 5)["chosen"], true);
    assert_eq!(current_row(&back, 5)["onScreen"], false);
    assert_group_flags(&s, target, [Flag::Pick, Flag::None, Flag::None]);
    assert_group_flags(&s, other, [Flag::None; 3]);
    assert_eq!(s.commits(), before, "scrolling and drafting are not decisions");
    forbid(&mut s, "cull.boardCommitRow", &window_commit_args(&state, &back, false, 5));
    forbid(&mut s, "cull.boardSeen", &window_seen_args(&state, &seen, false, 5));
    let proof = call(&mut s, "cull.boardSeen", window_seen_args(&state, &back, false, 5));
    let choice = window_commit_args(&state, &proof, false, 5);
    let mut fake = choice.clone();
    fake["keep"] = json!([target[2].0]); // in the same row, but NOT the shown keep
    forbid(&mut s, "cull.boardCommitRow", &fake);
    forbid(&mut s, "cull.boardCommit", &window_context(&state, &proof, false, json!({"rows":[{"stop":5,"keep":[target[1].0]}]})));
    let result = call(&mut s, "cull.boardCommitRow", choice);
    expect_window(&result, 0, 20, &[0, 1, 2, 3, 4, 5]);
    assert_group_flags(&s, target, [Flag::Pick, Flag::Pick, Flag::Reject]);
    assert_group_flags(&s, other, [Flag::None; 3]);
    assert_eq!((flag(&s, outside), flag(&s, outside_sibling)), (Flag::None, Flag::None));
    assert_eq!(s.commits(), before + 1, "one exact user action is one undo transaction");
    assert_eq!(call(&mut s, "cull.state", json!({}))["photo"], state["photo"]);
    call(&mut s, "edit.undo", json!({}));
    let undone = board_window(&mut s, &state, None, None);
    expect_window(&undone, 0, 20, &[0, 1, 2, 3, 4, 5]);
    assert_group_flags(&s, target, [Flag::Pick, Flag::None, Flag::None]);
    assert_group_flags(&s, other, [Flag::None; 3]);
    assert_eq!(call(&mut s, "cull.state", json!({}))["photo"], state["photo"]);
    let far_again = board_window(&mut s, &state, Some(12), Some(6));
    assert_eq!(current_row(&far_again, 12)["keep"], json!([other[2].0]), "a different uncommitted draft survives an apply and Undo");
}

#[test]
fn continuous_board_refuses_hidden_frames_and_preserves_legacy_page_behavior() {
    let (mut s, [a, b, c, d]) = fixture();
    let state = call(&mut s, "cull.start", json!({"ids":[a.0,b.0,d.0],"observedOnly":false}));
    let view = board_window(&mut s, &state, Some(0), Some(6));
    assert_eq!(current_row(&view, 0)["frames"], json!([a.0, b.0]));
    assert_eq!(current_row(&view, 0)["hidden"], 1);
    forbid(&mut s, "cull.boardKeepOnly", &window_context(&state, &view, false, json!({"photo":c.0})));
    let chosen = window_choice(&mut s, &state, &view, false, a);
    let mut fake_seen = window_seen_args(&state, &chosen, false, 0);
    fake_seen["frames"] = json!([a.0, b.0, c.0]);
    forbid(&mut s, "cull.boardSeen", &fake_seen);
    let seen = call(&mut s, "cull.boardSeen", window_seen_args(&state, &chosen, false, 0));
    let mut fake_commit = window_commit_args(&state, &seen, false, 0);
    fake_commit["keep"] = json!([a.0, c.0]);
    forbid(&mut s, "cull.boardCommitRow", &fake_commit);
    call(&mut s, "cull.boardCommitRow", window_commit_args(&state, &seen, false, 0));
    assert_eq!([flag(&s, a), flag(&s, b), flag(&s, c), flag(&s, d)], [Flag::Pick, Flag::Reject, Flag::None, Flag::None]);
    call(&mut s, "edit.undo", json!({}));
    assert_eq!([flag(&s, a), flag(&s, b), flag(&s, c), flag(&s, d)], [Flag::None; 4]);

    // Explicitly exercise a *fresh legacy page client*. Its page numbers
    // and historical draft-discard semantics remain compatible.
    let (mut legacy, groups) = continuous_library();
    let _ = start_continuous_fixture(&mut legacy, &groups);
    let first = call(&mut legacy, "cull.board", json!({"rows":6,"page":0}));
    assert_eq!((first["page"].as_u64(), first["pages"].as_u64()), (Some(0), Some(4)));
    call(&mut legacy, "cull.boardKeepOnly", json!({"photo":groups[5][1].0}));
    call(&mut legacy, "cull.board", json!({"page":1}));
    let returned = call(&mut legacy, "cull.board", json!({"page":0}));
    assert_eq!(returned["rows"][5]["chosen"], false);
    assert_group_flags(&legacy, groups[5], [Flag::None; 3]);
}

#[test]
fn continuous_board_tokens_do_not_reauthorize_an_old_window_after_scope_change() {
    let (mut s, [a, b, c, d]) = fixture();
    let state = call(&mut s, "cull.start", json!({"ids":[a.0,b.0,c.0,d.0],"observedOnly":false}));
    let first = board_window(&mut s, &state, Some(0), Some(6));
    let chosen = window_choice(&mut s, &state, &first, false, a);
    let seen = call(&mut s, "cull.boardSeen", window_seen_args(&state, &chosen, false, 0));
    let old = window_commit_args(&state, &seen, false, 0);
    call(&mut s, "cull.scope", json!({"scope":"picks"}));
    forbid(&mut s, "cull.boardCommitRow", &old);
    call(&mut s, "cull.scope", json!({"scope":"all"}));
    let fresh = board_window(&mut s, &state, Some(0), Some(6));
    assert_ne!(fresh["window"], seen["window"], "same run and row after a scope round trip is a different presentation");
    forbid(&mut s, "cull.boardSeen", &window_seen_args(&state, &seen, false, 0));
    forbid(&mut s, "cull.boardCommitRow", &old);
    assert_eq!([flag(&s, a), flag(&s, b), flag(&s, c), flag(&s, d)], [Flag::None; 4]);
}

#[test]
fn continuous_board_same_scope_restart_and_quality_policy_roundtrip_retire_old_gestures() {
    let (mut s, [a, b, c, d]) = fixture();
    let state = call(&mut s, "cull.start", json!({"ids":[a.0,b.0,c.0,d.0],"observedOnly":false}));
    let first = board_window(&mut s, &state, Some(0), Some(6));
    let chosen = window_choice(&mut s, &state, &first, false, a);
    let seen = call(&mut s, "cull.boardSeen", window_seen_args(&state, &chosen, false, 0));
    let old = window_commit_args(&state, &seen, false, 0);
    call(&mut s, "cull.scope", json!({"scope":"all","fromStart":true}));
    let next = board_window(&mut s, &state, Some(0), Some(6));
    assert_ne!(next["window"], seen["window"]);
    forbid(&mut s, "cull.boardCommitRow", &old);
    let chosen = window_choice(&mut s, &state, &next, false, a);
    let seen = call(&mut s, "cull.boardSeen", window_seen_args(&state, &chosen, false, 0));
    let old = window_commit_args(&state, &seen, false, 0);
    call(&mut s, "cull.option", json!({"observedOnly":true}));
    forbid(&mut s, "cull.boardCommitRow", &old);
    call(&mut s, "cull.option", json!({"observedOnly":false}));
    let next = board_window(&mut s, &state, Some(0), Some(6));
    assert_ne!(next["window"], seen["window"]);
    forbid(&mut s, "cull.boardCommitRow", &old);
    assert_eq!([flag(&s, a), flag(&s, b), flag(&s, c), flag(&s, d)], [Flag::None; 4]);
}

#[test]
fn continuous_board_stale_window_cannot_reauthorize_same_tuple_after_repartition_undo() {
    let (mut s, [a, b, c, d]) = fixture();
    let state = call(&mut s, "cull.start", json!({"ids":[a.0,b.0,c.0,d.0],"observedOnly":false}));
    let view = board_window(&mut s, &state, Some(0), Some(6));
    let chosen = window_choice(&mut s, &state, &view, false, a);
    let seen = call(&mut s, "cull.boardSeen", window_seen_args(&state, &chosen, false, 0));
    let old = window_commit_args(&state, &seen, false, 0);
    call(&mut s, "cull.go", json!({"photo":b.0}));
    let split = call(&mut s, "cull.splitStack", json!({"photo":b.0}));
    assert_eq!(split["run"], state["run"]);
    let changed = board_window(&mut s, &state, Some(0), Some(6));
    expect_window(&changed, 0, 1, &[1]);
    assert_eq!(current_row(&changed, 1)["frames"], json!([b.0, c.0]));
    assert_ne!(changed["window"], seen["window"]);
    forbid(&mut s, "cull.boardCommitRow", &old);

    // Undoing the structural edit brings the exact same frame tuple back,
    // within the same run serial. A token tied only to page number / tuple
    // would mistakenly accept an old renderer completion here.
    call(&mut s, "edit.undo", json!({}));
    let restored = board_window(&mut s, &state, Some(0), Some(6));
    expect_window(&restored, 0, 1, &[0]);
    assert_eq!(current_row(&restored, 0)["frames"], current_row(&seen, 0)["frames"]);
    assert_eq!(current_row(&restored, 0)["chosen"], false);
    assert_eq!(current_row(&restored, 0)["onScreen"], false);
    assert_ne!(restored["window"], seen["window"]);
    forbid(&mut s, "cull.boardSeen", &window_seen_args(&state, &seen, false, 0));
    forbid(&mut s, "cull.boardCommitRow", &old);
    assert_eq!([flag(&s, a), flag(&s, b), flag(&s, c), flag(&s, d)], [Flag::None; 4]);
}

#[test]
fn continuous_row_commit_keeps_mixed_and_unlinked_physical_companions_protected() {
    use lightcraft_catalog::{LibrarySettings, MediaKind};
    for mixed in [false, true] {
        let (mut s, [a, b, c, _]) = fixture();
        let raw = s.catalog.alloc_photo_id();
        let mut photo = Photo::new(raw, Source::File { path: "/nowhere/IMG_0002.NEF".into() }, "IMG_0002.NEF", "NEF", 40, 30, "2026-05-01T10:00:01");
        photo.kind = MediaKind::Raw;
        photo.captured = Some("2026-05-01T10:00:01".into());
        s.catalog
            .apply(Op::Batch {
                ops: vec![
                    Op::SetLibrarySettings { settings: LibrarySettings { pairs: mixed, ..Default::default() } },
                    Op::AddPhoto { photo: Box::new(photo) },
                ],
            })
            .unwrap();
        assert_eq!(s.catalog.companion_of(b), Some(raw));
        if mixed {
            s.commit("External raw reject", Op::SetFlag { id: raw, flag: Flag::Reject }).unwrap();
        }
        let state = call(&mut s, "cull.start", json!({"ids":[a.0,b.0,c.0],"observedOnly":false}));
        let view = board_window(&mut s, &state, Some(0), Some(6));
        let before = s.commits();
        if mixed {
            // The sole keep is a mixed exposure: no confirmed survivor
            // permits implicitly rejecting the other shown originals.
            let chosen = window_choice(&mut s, &state, &view, false, raw);
            let seen = call(&mut s, "cull.boardSeen", window_seen_args(&state, &chosen, false, 0));
            let result = call(&mut s, "cull.boardCommitRow", window_commit_args(&state, &seen, false, 0));
            assert_eq!(result["leftAlone"], json!([0]));
            assert_eq!(s.commits(), before);
            assert_eq!((flag(&s, a), flag(&s, c)), (Flag::None, Flag::None));
        }
        let view = board_window(&mut s, &state, None, None);
        let chosen = window_choice(&mut s, &state, &view, false, a);
        let seen = call(&mut s, "cull.boardSeen", window_seen_args(&state, &chosen, false, 0));
        let result = call(&mut s, "cull.boardCommitRow", window_commit_args(&state, &seen, false, 0));
        expect_window(&result, 0, 1, &[0]);
        assert_eq!((flag(&s, a), flag(&s, c)), (Flag::Pick, Flag::Reject));
        assert_eq!((flag(&s, raw), flag(&s, b)), (if mixed { Flag::Reject } else { Flag::None }, Flag::None));
        assert_eq!(s.commits(), before + 1);
        call(&mut s, "edit.undo", json!({}));
        assert_eq!((flag(&s, a), flag(&s, c)), (Flag::None, Flag::None));
        assert_eq!((flag(&s, raw), flag(&s, b)), (if mixed { Flag::Reject } else { Flag::None }, Flag::None));
    }
}

#[test]
fn continuous_board_retires_paint_on_physical_companion_change_even_if_virtual_mark_stays_open() {
    use lightcraft_catalog::{LibrarySettings, MediaKind};
    let (mut s, [a, b, c, _]) = fixture();
    let raw = s.catalog.alloc_photo_id();
    let mut photo = Photo::new(raw, Source::File { path: "/nowhere/IMG_0002.NEF".into() }, "IMG_0002.NEF", "NEF", 40, 30, "2026-05-01T10:00:01");
    photo.kind = MediaKind::Raw;
    photo.captured = Some("2026-05-01T10:00:01".into());
    s.catalog
        .apply(Op::Batch {
            ops: vec![
                Op::SetLibrarySettings { settings: LibrarySettings { pairs: true, ..Default::default() } },
                Op::AddPhoto { photo: Box::new(photo) },
            ],
        })
        .unwrap();
    s.commit("External raw reject", Op::SetFlag { id: raw, flag: Flag::Reject }).unwrap();
    assert_eq!(crate::cull_run::mark(&s.catalog, raw.0), lightcraft_cull::run::Mark::None);
    let state = call(&mut s, "cull.start", json!({"ids":[a.0,b.0,c.0],"observedOnly":false}));
    let view = board_window(&mut s, &state, Some(0), Some(6));
    let chosen = window_choice(&mut s, &state, &view, false, a);
    let seen = call(&mut s, "cull.boardSeen", window_seen_args(&state, &chosen, false, 0));
    let old = window_commit_args(&state, &seen, false, 0);
    s.commit("External raw clear", Op::SetFlag { id: raw, flag: Flag::None }).unwrap();
    assert_eq!(crate::cull_run::mark(&s.catalog, raw.0), lightcraft_cull::run::Mark::None);
    let next = board_window(&mut s, &state, None, None);
    assert_ne!(next["window"], seen["window"]);
    assert_eq!(current_row(&next, 0)["keep"], current_row(&seen, 0)["keep"]);
    assert_eq!(current_row(&next, 0)["onScreen"], false);
    forbid(&mut s, "cull.boardCommitRow", &old);
    assert_eq!([flag(&s, a), flag(&s, b), flag(&s, c), flag(&s, raw)], [Flag::None; 4]);
    let seen = call(&mut s, "cull.boardSeen", window_seen_args(&state, &next, false, 0));
    call(&mut s, "cull.boardCommitRow", window_commit_args(&state, &seen, false, 0));
    assert_eq!([flag(&s, a), flag(&s, b), flag(&s, c), flag(&s, raw)], [Flag::Pick, Flag::Reject, Flag::Reject, Flag::Reject]);
}

#[cfg(not(target_arch = "wasm32"))]
fn actual_observed_window_proof(s: &mut Session, state: &Value, view: &Value, ids: [PhotoId; 3]) -> Value {
    // Wrong real stamp from another image must not acquire authority.
    let wrong = s.cull_picture(ids[1], 2048).unwrap().stamp.to_string();
    assert_ne!(wrong, s.cull_picture(ids[0], 2048).unwrap().stamp.to_string());
    forbid(s, "cull.presented", &json!({"run":state["run"],"libraryGeneration":state["libraryGeneration"],"photo":ids[0].0,"stamp":wrong}));
    ack(s, ids[0], state);
    let chosen = window_choice(s, state, view, true, ids[0]);
    forbid(s, "cull.boardKeepOnly", &window_context(state, &chosen, true, json!({"photo":ids[2].0})));
    forbid(s, "cull.boardSeen", &window_seen_args(state, &chosen, true, 0));
    forbid(s, "cull.boardCommitRow", &window_commit_args(state, &chosen, true, 0));
    // An observed stream cannot use the legacy CLI quality opt-out to
    // claim a row whose other frames were never presented.
    forbid(s, "cull.boardSeen", &window_seen_args(state, &chosen, false, 0));
    ack(s, ids[1], state);
    ack(s, ids[2], state);
    let mut missing_window = window_seen_args(state, &chosen, true, 0);
    missing_window.as_object_mut().unwrap().remove("window");
    forbid(s, "cull.boardSeen", &missing_window);
    let mut wrong_tuple = window_seen_args(state, &chosen, true, 0);
    wrong_tuple["frames"] = json!([ids[1].0, ids[0].0, ids[2].0]);
    forbid(s, "cull.boardSeen", &wrong_tuple);
    call(s, "cull.boardSeen", window_seen_args(state, &chosen, true, 0))
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn actual_continuous_board_quality_refuses_stale_window_and_edited_frame_even_with_cached_stamps() {
    let (mut s, ids, dir) = survey_fixture("continuous-board-quality");
    let other = [add(&mut s, 4, "2026-05-01T11:00:00"), add(&mut s, 5, "2026-05-01T11:00:01")];
    let all = ids.into_iter().chain(other).map(|id| id.0).collect::<Vec<_>>();
    let state = call(&mut s, "cull.start", json!({"ids":all,"observedOnly":true}));
    let view = board_window(&mut s, &state, Some(0), Some(1));
    expect_window(&view, 0, 2, &[0]);
    await_pictures(&mut s, &ids);
    let view = board_window(&mut s, &state, None, None);
    // Refuse a stale forged presentation even when the actual quality
    // pixels are decoded. Only the real displayed stamp counts.
    let seen = actual_observed_window_proof(&mut s, &state, &view, ids);
    let old = window_commit_args(&state, &seen, true, 0);
    let next = board_window(&mut s, &state, Some(1), Some(1));
    expect_window(&next, 1, 2, &[1]);
    forbid(&mut s, "cull.boardCommitRow", &old);
    let back = board_window(&mut s, &state, Some(0), Some(1));
    expect_window(&back, 0, 2, &[0]);
    assert_eq!(current_row(&back, 0)["onScreen"], false);
    assert_ne!(back["window"], seen["window"]);
    forbid(&mut s, "cull.boardSeen", &window_seen_args(&state, &seen, true, 0));
    forbid(&mut s, "cull.boardCommitRow", &window_commit_args(&state, &back, true, 0));
    let seen = call(&mut s, "cull.boardSeen", window_seen_args(&state, &back, true, 0));

    let mut settings = s.catalog.photo(ids[1]).unwrap().develop.clone();
    std::sync::Arc::make_mut(&mut settings).orientation = lightcraft_geom::Orientation::Rotate90;
    s.commit("Edited board", Op::SetDevelop { id: ids[1], settings, label: "Rotate".into(), edited: None }).unwrap();
    let count = s.commits();
    forbid(&mut s, "cull.boardCommitRow", &window_commit_args(&state, &seen, true, 0));
    assert_group_flags(&s, ids, [Flag::None; 3]);
    assert!(other.iter().all(|&id| flag(&s, id) == Flag::None));
    await_pictures(&mut s, &ids);
    for id in ids {
        ack(&mut s, id, &state);
    }
    let fresh = board_window(&mut s, &state, None, None);
    assert_ne!(fresh["window"], seen["window"], "an edited/redecoded frame retires the previous paint token");
    assert_eq!(current_row(&fresh, 0)["onScreen"], false);
    assert_eq!(current_row(&fresh, 0)["chosen"], true, "editing keeps the uncommitted draft");
    let old_after_edit = window_commit_args(&state, &seen, true, 0);
    let seen = call(&mut s, "cull.boardSeen", window_seen_args(&state, &fresh, true, 0));
    forbid(&mut s, "cull.boardCommitRow", &old_after_edit);
    let result = call(&mut s, "cull.boardCommitRow", window_commit_args(&state, &seen, true, 0));
    expect_window(&result, 0, 2, &[0]);
    assert_eq!(s.commits(), count + 1);
    assert_group_flags(&s, ids, [Flag::Pick, Flag::Reject, Flag::Reject]);
    assert!(other.iter().all(|&id| flag(&s, id) == Flag::None));
    call(&mut s, "edit.undo", json!({}));
    assert_group_flags(&s, ids, [Flag::None; 3]);
    expect_window(&board_window(&mut s, &state, None, None), 0, 2, &[0]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_run_resumes_its_frozen_stops_and_place_after_reopening() {
    let root = std::env::temp_dir().join(format!("teststrip-cull-resume-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (a, b, c, d);
    {
        let mut s = Session::new().with_fs();
        s.open_library(&root, false).unwrap();
        a = add_persisted(&mut s, 1, "2026-05-01T10:00:00");
        b = add_persisted(&mut s, 2, "2026-05-01T10:00:01");
        c = add_persisted(&mut s, 3, "2026-05-01T10:00:02");
        d = add_persisted(&mut s, 4, "2026-05-01T11:00:00");
        s.persist().unwrap();
        call(&mut s, "cull.start", json!({"ids":[a.0,b.0,c.0,d.0]}));
        call(&mut s, "cull.skip", json!({}));
        call(&mut s, "cull.commit", json!({"photo":b.0}));
        // Outside edit changes partition but must not reshape the active run.
        s.commit("split elsewhere", Op::SetStopHint { id: c, hint: lightcraft_catalog::StopHint::Break }).unwrap();
        s.close_library().unwrap();
        s.release_library_lock();
    }
    let mut s = Session::new().with_fs();
    s.open_library(&root, false).unwrap();
    let state = call(&mut s, "cull.state", json!({}));
    assert_eq!(state["photo"], d.0);
    assert_eq!(state["counts"]["photos"], 4);
    assert_eq!(s.cull_run.as_ref().unwrap().run().stops().frames(0), &[a.0, b.0, c.0]);
    assert_eq!([flag(&s, a), flag(&s, b), flag(&s, c)], [Flag::Reject, Flag::Pick, Flag::Reject]);
    s.close_library().unwrap();
    drop(s);
    std::fs::remove_dir_all(&root).unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
fn add_persisted(s: &mut Session, n: usize, when: &str) -> PhotoId {
    let id = s.catalog.alloc_photo_id();
    let name = format!("IMG_{n:04}.jpg");
    let mut p = Photo::new(id, Source::File { path: format!("/nowhere/{name}") }, &name, "JPEG", 40, 30, when);
    p.captured = Some(when.into());
    s.commit("fixture", Op::AddPhoto { photo: Box::new(p) }).unwrap();
    id
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn refreshed_stacks_and_current_place_survive_reopen() {
    let dir = super::TestDir::new("cull-refresh-reopen");
    let root = &*dir;
    let (a, b, c, d);
    {
        let mut s = Session::new().with_fs();
        s.open_library(root, false).unwrap();
        a = add_persisted(&mut s, 1, "2026-05-01T10:00:00");
        b = add_persisted(&mut s, 2, "2026-05-01T10:00:04");
        c = add_persisted(&mut s, 3, "2026-05-01T10:01:00");
        d = add_persisted(&mut s, 4, "2026-05-01T10:01:04");
        s.persist().unwrap();
        call(&mut s, "cull.start", json!({"ids":[a.0,b.0,c.0,d.0]}));
        call(&mut s, "cull.pick", json!({"photo":a.0}));
        let look = 0xaaaa_aaaa_aaaa_aaaa;
        s.catalog.add_look_hashes(&[(a, look), (b, look)]);
        let refreshed = call(&mut s, "cull.refreshStacks", json!({}));
        assert_eq!(refreshed["photo"], b.0);
        assert_eq!(refreshed["counts"]["stops"], 3);
        s.close_library().unwrap();
        s.release_library_lock();
    }
    let mut s = Session::new().with_fs();
    s.open_library(root, false).unwrap();
    let state = call(&mut s, "cull.state", json!({}));
    assert_eq!(state["photo"], b.0);
    assert_eq!(state["counts"]["stops"], 3);
    assert_eq!(state["stackUpdatesReady"], false, "cold fingerprints must not offer a false split");
    assert_eq!(s.catalog.stops().len(), 4);
    let commits = s.commits();
    let error = s.execute("cull.refreshStacks", &json!({})).unwrap_err().to_string();
    assert!(error.contains("Wait"), "{error}");
    assert_eq!(call(&mut s, "cull.state", json!({}))["counts"]["stops"], 3);
    assert_eq!(s.commits(), commits);
    let look = 0xaaaa_aaaa_aaaa_aaaa;
    s.catalog.add_look_hashes(&[(a, look), (b, look), (c, !look), (d, !look)]);
    assert_eq!(s.catalog.stops().len(), 2);
    assert_eq!(call(&mut s, "cull.state", json!({}))["stackUpdatesReady"], true);
    let refreshed = call(&mut s, "cull.refreshStacks", json!({}));
    assert_eq!(refreshed["counts"]["stops"], 2);
    assert_eq!(refreshed["photo"], b.0);
    assert_eq!(refreshed["counts"]["picked"], 1);
    assert_eq!(s.commits(), commits);
    assert_eq!(state["counts"]["picked"], 1);
    assert_eq!(flag(&s, a), Flag::Pick);
    s.close_library().unwrap();
}

#[test]
fn backlog_sitting_starts_only_an_open_run_and_counts_stay_consistent() {
    let (mut s, [a, b, c, d]) = fixture();
    s.commit("pick elsewhere", Op::SetFlag { id: d, flag: Flag::Pick }).unwrap();
    let summary = call(&mut s, "backlog.summary", json!({}));
    assert_eq!(summary["undecided"], 3);
    let result = call(&mut s, "backlog.sitting", json!({"minutes":1}));
    assert_eq!(result["sitting"]["photos"], 3);
    let state = call(&mut s, "cull.state", json!({}));
    assert_eq!(state["counts"]["photos"], 3);
    assert_eq!(state["stackUpdatesReady"], false);
    let source: Value = serde_json::from_str(s.cull_run.as_ref().unwrap().source_key()).unwrap();
    assert!(source["namedSource"].as_str().unwrap().starts_with("sitting:"));
    let error = s.execute("cull.refreshStacks", &json!({})).unwrap_err().to_string();
    assert!(error.contains("Timed sittings"), "{error}");
    assert_eq!(call(&mut s, "cull.state", json!({}))["counts"], state["counts"]);
    assert!([a, b, c].iter().all(|&id| flag(&s, id) == Flag::None));
}

#[test]
fn undoing_a_deleted_member_restores_it_but_never_admits_a_new_photo() {
    let (mut s, [a, b, c, d]) = fixture();
    call(&mut s, "cull.start", json!({"ids":[a.0,b.0,c.0,d.0]}));
    s.commit("remove elsewhere", Op::RemovePhoto { id: b }).unwrap();
    assert_eq!(call(&mut s, "cull.state", json!({}))["counts"]["photos"], 3);
    call(&mut s, "edit.undo", json!({}));
    assert_eq!(call(&mut s, "cull.state", json!({}))["counts"]["photos"], 4);
    assert_eq!(s.cull_run.as_ref().unwrap().run().stops().frames(0), &[a.0, b.0, c.0]);
}

#[test]
fn a_hand_split_is_part_of_the_undo_gesture() {
    let (mut s, [a, b, c, d]) = fixture();
    call(&mut s, "cull.start", json!({"ids":[a.0,b.0,c.0,d.0]}));
    call(&mut s, "cull.go", json!({"photo":b.0}));
    call(&mut s, "cull.splitStack", json!({"photo":b.0}));
    assert_eq!(s.cull_run.as_ref().unwrap().run().stops().frames(0), &[a.0]);
    call(&mut s, "edit.undo", json!({}));
    assert_eq!(s.cull_run.as_ref().unwrap().run().stops().frames(0), &[a.0, b.0, c.0]);
    call(&mut s, "edit.redo", json!({}));
    assert_eq!(s.cull_run.as_ref().unwrap().run().stops().frames(0), &[a.0]);
}

#[test]
fn a_stale_run_token_cannot_decide_even_the_same_photo_id() {
    let (mut s, [a, b, c, d]) = fixture();
    let old = call(&mut s, "cull.start", json!({"ids":[a.0,b.0,c.0,d.0]}));
    let new = call(&mut s, "cull.start", json!({"ids":[a.0,b.0,c.0,d.0],"restart":true}));
    assert_ne!(old["run"], new["run"]);
    let params = json!({"run":old["run"],"photo":a.0});
    assert!(s.execute("cull.commit", &params).is_err());
    assert_eq!(flag(&s, a), Flag::None);
}

#[cfg(not(target_arch = "wasm32"))]
fn survey_fixture(tag: &str) -> (Session, [PhotoId; 3], std::path::PathBuf) {
    let dir = crate::tests_xmp::temp_dir(tag);
    let mut s = Session::new().with_fs();
    let (w, h) = (1728, 1152);
    let sharp = lightcraft_scenes::render_srgb_linear(lightcraft_scenes::Kind::MistyForest, 17, w, h);
    let ids = std::array::from_fn(|i| {
        let img = match i {
            0 => sharp.clone(),
            1 => lightcraft_raster::blur::gaussian(&sharp, 5.0),
            _ => lightcraft_raster::blur::gaussian(&sharp, 9.0),
        }
        .to_srgb8();
        let name = format!("IMG_{i:04}.jpg");
        let path = dir.join(&name);
        std::fs::write(&path, lightcraft_preview::encode_jpeg(&img).unwrap()).unwrap();
        let id = s.catalog.alloc_photo_id();
        let time = format!("2026-05-01T10:00:0{i}");
        let mut p = Photo::new(id, Source::File { path: path.to_string_lossy().into_owned() }, &name, "JPEG", w as u32, h as u32, &time);
        p.captured = Some(time);
        s.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
        id
    });
    assert_eq!(s.catalog.stops().frames(0), &ids.map(|id| id.0));
    (s, ids, dir)
}
#[cfg(not(target_arch = "wasm32"))]
fn await_pictures(s: &mut Session, ids: &[PhotoId]) {
    let start = std::time::Instant::now();
    loop {
        s.cull_survey_tick(&[], false, 3);
        if ids.iter().all(|&id| s.cull_picture(id, 2048).is_some_and(|pic| pic.quality != crate::survey::Quality::StandIn)) && !s.survey_comparing() {
            break;
        }
        assert!(start.elapsed().as_secs() < 90, "survey did not deliver the required decision-quality pictures");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}
#[cfg(not(target_arch = "wasm32"))]
fn ack(s: &mut Session, id: PhotoId, state: &Value) {
    let stamp = s.cull_picture(id, 2048).unwrap().stamp.to_string();
    call(s, "cull.presented", json!({"run":state["run"],"libraryGeneration":state["libraryGeneration"],"photo":id.0,"stamp":stamp}));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn actual_survey_guards_decisions_and_retires_stale_display_stamps() {
    let (mut s, ids, dir) = survey_fixture("cull-survey-present");
    let state = call(&mut s, "cull.start", json!({"ids":ids.map(|id|id.0),"observedOnly":true}));
    assert_eq!(state["observedOnly"], true);
    assert_eq!(state["counts"]["neverSeen"], 3);
    let first = PhotoId(state["photo"].as_u64().unwrap());
    let gate = json!({"photo":first.0,"run":state["run"],"libraryGeneration":state["libraryGeneration"],"requireDecisionQuality":true});
    let before = s.commits();
    let epoch = s.cull_run.as_ref().unwrap().run().navigation_epoch().unwrap();
    assert!(s.execute("cull.commit", &gate).is_err());
    assert_eq!(s.commits(), before);
    await_pictures(&mut s, &ids);
    assert!(ids.iter().all(|&id| s.cull_traits(id).is_some()));
    assert!(ids.iter().all(|&id| !s.cull_run.as_ref().unwrap().run().is_seen(id.0)), "prefetch and recommendations are not presentation");
    let survey = call(&mut s, "cull.survey", json!({"run":state["run"],"libraryGeneration":state["libraryGeneration"]}));
    let verdict: lightcraft_reads::Verdict = serde_json::from_value(survey["verdict"].clone()).unwrap();
    if let lightcraft_reads::Best::Clear(i) = verdict.best {
        if matches!(verdict.reason, lightcraft_reads::Reason::Sharper { .. } | lightcraft_reads::Reason::OthersHaveIssues { .. }) {
            assert_eq!(survey["recommended"], ids[i].0);
        }
    } else {
        assert!(survey["recommended"].is_null());
    }
    assert_eq!(s.commits(), before, "warming, judging and recommendations write no user decisions");
    assert!(ids.iter().all(|&id| flag(&s, id) == Flag::None));
    let stamp = s.cull_picture(first, 2048).unwrap().stamp.to_string();
    let wrong = json!({"run":0,"libraryGeneration":state["libraryGeneration"],"photo":first.0,"stamp":stamp});
    assert!(s.execute("cull.presented", &wrong).is_err());
    let invalid =
        json!({"run":state["run"],"libraryGeneration":state["libraryGeneration"],"photo":first.0,"stamp":"00000000000000000000000000000000"});
    assert!(s.execute("cull.presented", &invalid).is_err());
    let thumb = s.cull_picture(first, 256).unwrap();
    assert_eq!(thumb.quality, crate::survey::Quality::StandIn);
    let stand_in = json!({"run":state["run"],"libraryGeneration":state["libraryGeneration"],"photo":first.0,"stamp":thumb.stamp.to_string()});
    assert!(
        s.execute("cull.presented", &stand_in).is_err(),
        "a stand-in cannot be confirmed merely because a decision image later entered the cache"
    );
    ack(&mut s, first, &state);
    assert!(s.cull_seen_decision(first));
    assert!(s.cull_run.as_ref().unwrap().run().is_seen(first.0));
    ack(&mut s, first, &state);
    call(&mut s, "cull.survey", json!({"run":state["run"],"libraryGeneration":state["libraryGeneration"],"pause":true}));
    assert_eq!(s.cull_run.as_ref().unwrap().run().navigation_epoch(), Some(epoch), "survey and real picture acknowledgments are not navigation");
    let mut settings = s.catalog.photo(first).unwrap().develop.clone();
    std::sync::Arc::make_mut(&mut settings).orientation = lightcraft_geom::Orientation::Rotate90;
    s.commit("Edit before deciding", Op::SetDevelop { id: first, settings, label: "Rotate".into(), edited: Some("2026-05-01T10:01:00".into()) })
        .unwrap();
    assert!(!s.cull_seen_decision(first));
    let stale = json!({"run":state["run"],"libraryGeneration":state["libraryGeneration"],"photo":first.0,"stamp":stamp});
    assert!(s.execute("cull.presented", &stale).is_err());
    let edited = s.commits();
    assert!(s.execute("cull.commit", &gate).is_err());
    assert_eq!(s.commits(), edited);
    await_pictures(&mut s, &ids);
    ack(&mut s, first, &state);
    call(&mut s, "cull.commit", gate);
    assert_eq!(flag(&s, first), Flag::Pick);
    assert_eq!(s.commits(), edited + 1);
    call(&mut s, "edit.undo", json!({}));
    assert!(ids.iter().all(|&id| flag(&s, id) == Flag::None));
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn board_quality_requires_every_frame_and_rechecks_an_edited_frame() {
    let (mut s, ids, dir) = survey_fixture("cull-survey-board");
    let state = call(&mut s, "cull.start", json!({"ids":ids.map(|id|id.0),"observedOnly":true}));
    await_pictures(&mut s, &ids);
    call(&mut s, "cull.board", json!({"rows":1}));
    let row =
        json!({"stop":0,"frames":ids.map(|id|id.0),"run":state["run"],"libraryGeneration":state["libraryGeneration"],"requireDecisionQuality":true});
    ack(&mut s, ids[0], &state);
    assert!(s.execute("cull.boardSeen", &row).is_err());
    ack(&mut s, ids[1], &state);
    ack(&mut s, ids[2], &state);
    call(&mut s, "cull.boardSeen", row);
    let mut settings = s.catalog.photo(ids[1]).unwrap().develop.clone();
    std::sync::Arc::make_mut(&mut settings).orientation = lightcraft_geom::Orientation::Rotate90;
    s.commit("Edited board", Op::SetDevelop { id: ids[1], settings, label: "Rotate".into(), edited: None }).unwrap();
    let count = s.commits();
    let choice = json!({"rows":[{"stop":0,"keep":[ids[0].0]}],"run":state["run"],"libraryGeneration":state["libraryGeneration"],"requireDecisionQuality":true});
    assert!(s.execute("cull.boardCommit", &choice).is_err());
    assert_eq!(s.commits(), count);
    assert!(ids.iter().all(|&id| flag(&s, id) == Flag::None));
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn board_can_present_decided_context_in_undecided_scope() {
    let (mut s, ids, dir) = survey_fixture("cull-survey-board-context");
    let state = call(&mut s, "cull.start", json!({"ids":ids.map(|id|id.0),"observedOnly":true}));
    call(&mut s, "cull.go", json!({"photo":ids[0].0}));
    await_pictures(&mut s, &ids);
    ack(&mut s, ids[0], &state);
    // Observed runs require the same live run and library-generation tokens
    // that the UI sends for a decision and a board presentation.
    assert!(s.execute("cull.pick", &json!({"photo":ids[0].0})).is_err());
    assert_eq!(flag(&s, ids[0]), Flag::None);
    let pick = json!({"photo":ids[0].0,"run":state["run"],"libraryGeneration":state["libraryGeneration"],"requireDecisionQuality":true});
    call(&mut s, "cull.pick", pick);
    assert_eq!(flag(&s, ids[0]), Flag::Pick);
    call(&mut s, "cull.scope", json!({"scope":"undecided"}));
    let board = call(&mut s, "cull.board", json!({"rows":1}));
    assert_eq!(board["rows"][0]["frames"], json!(ids.map(|id| id.0)), "decided context remains in the row");
    let count = s.commits();
    for id in ids {
        ack(&mut s, id, &state);
    }
    assert!(s.execute("cull.boardSeen", &json!({"stop":0,"frames":ids.map(|id|id.0)})).is_err());
    let seen =
        json!({"stop":0,"frames":ids.map(|id|id.0),"run":state["run"],"libraryGeneration":state["libraryGeneration"],"requireDecisionQuality":true});
    call(&mut s, "cull.boardSeen", seen);
    assert_eq!(s.commits(), count, "presentation does not create a decision");
    assert_eq!([flag(&s, ids[0]), flag(&s, ids[1]), flag(&s, ids[2])], [Flag::Pick, Flag::None, Flag::None]);
    std::fs::remove_dir_all(dir).unwrap();
}

/// The source lens freezes all filtered frames before folding; a retained
/// selection cannot add a hidden frame or silently narrow a source-only run.
#[test]
fn source_only_run_includes_matching_folded_frames_not_hidden_selection() {
    let (mut s, [a, b, c, d]) = fixture();
    for id in [a, b, d] {
        s.catalog.apply(Op::SetRating { id, rating: 5 }).unwrap();
    }
    call(&mut s, "library.filter", json!({"rating":5,"wait":true}));
    call(&mut s, "library.stopCollapsed", json!({"id":a.0,"collapsed":true}));
    assert_eq!(s.visible().len(), 2);
    s.selection = crate::Selection::new(vec![a, c], Some(a));
    assert!(s.execute("cull.start", &json!({"sourceOnly":true,"ids":[c.0]})).is_err());
    let before = s.commits();
    let state = call(&mut s, "cull.start", json!({"sourceOnly":true,"observedOnly":false}));
    assert_eq!(state["counts"]["photos"], 3);
    assert_eq!(state["photo"], a.0);
    assert_eq!(s.commits(), before);
    assert!([a, b, c, d].iter().all(|&id| flag(&s, id) == Flag::None));
    let account = call(&mut s, "library.account", json!({}));
    assert_eq!(account["hiddenByFilters"], 1);
    assert_eq!(account["skippedInRun"], 0);
    call(&mut s, "cull.skip", json!({}));
    // Skip changes no catalog revision; the account's cached counts must still
    // reflect the live run cursor rather than a cached skipped value.
    assert_eq!(call(&mut s, "library.account", json!({}))["skippedInRun"], 1);
    assert_eq!(s.commits(), before);
    let result = call(&mut s, "cull.commit", json!({"photo":b.0}));
    assert_eq!(result["leftOut"], json!([c.0]));
    assert_eq!([flag(&s, a), flag(&s, b), flag(&s, c), flag(&s, d)], [Flag::Reject, Flag::Pick, Flag::None, Flag::None]);
    call(&mut s, "edit.undo", json!({}));
    assert!([a, b, c, d].iter().all(|&id| flag(&s, id) == Flag::None));
}

/// The same implicit source can be changing on a worker. A stale grid gesture
/// must not act on its retained selection, while the explicitly requested run
/// waits for the new source to settle before freezing any member.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn source_only_run_waits_for_pending_query_without_stale_flags() {
    let (mut s, [a, b, c, d]) = fixture();
    s.catalog.apply(Op::SetRating { id: d, rating: 5 }).unwrap();
    s.selection = crate::Selection::single(a);
    assert_eq!(s.visible().len(), 4);
    s.async_view_min = 1;
    s.set_async_views(true);
    let pending = call(&mut s, "library.filter", json!({"rating":5,"wait":false}));
    assert_eq!(pending["updating"], true);
    assert_eq!(pending["count"], 4);
    assert!(s.execute("photo.reject", &json!({})).is_err());
    let state = call(&mut s, "cull.start", json!({"sourceOnly":true,"observedOnly":false}));
    assert_eq!(state["counts"]["photos"], 1);
    assert_eq!(state["photo"], d.0);
    assert!(!s.view_updating());
    assert!([a, b, c, d].iter().all(|&id| flag(&s, id) == Flag::None));
}

#[test]
fn stack_refresh_refuses_to_drop_a_jpeg_when_its_raw_companion_arrives_late() {
    use lightcraft_catalog::{LibrarySettings, MediaKind};
    let mut s = Session::new();
    let jpeg = s.catalog.alloc_photo_id();
    let raw = s.catalog.alloc_photo_id();
    let make = |id, name: &str, format, kind| {
        let mut p = Photo::new(id, Source::File { path: format!("/nowhere/{name}") }, name, format, 6000, 4000, "2026-05-01T10:00:00");
        p.kind = kind;
        p.captured = Some("2026-05-01T10:00:00".into());
        p
    };
    s.catalog
        .apply(Op::Batch {
            ops: vec![
                Op::SetLibrarySettings { settings: LibrarySettings { pairs: true, ..Default::default() } },
                Op::AddPhoto { photo: Box::new(make(jpeg, "IMG_0001.JPG", "JPEG", MediaKind::Image)) },
            ],
        })
        .unwrap();
    let started = call(&mut s, "cull.start", json!({"ids":[jpeg.0]}));
    assert_eq!(started["photo"], jpeg.0);
    s.catalog.apply(Op::AddPhoto { photo: Box::new(make(raw, "IMG_0001.NEF", "NEF", MediaKind::Raw)) }).unwrap();
    assert_eq!(s.catalog.companion_of(jpeg), Some(raw));
    assert!(s.catalog.photo(jpeg).unwrap().in_library());
    assert!(s.catalog.stops().position(jpeg.0).is_none());
    let commits = s.commits();
    // Check the partition-level guard independently of any stale-source
    // command guard, so a future internal caller also cannot drop a member.
    let problem = s.refresh_cull_stacks().unwrap_err().to_string();
    assert!(problem.contains("membership"), "{problem}");
    assert!(s.execute("cull.refreshStacks", &json!({})).is_err());
    let run = s.cull_run.as_ref().unwrap().run();
    assert_eq!(run.staged(), Some(jpeg.0));
    assert_eq!(run.stops().all(), &[jpeg.0]);
    assert_eq!(s.commits(), commits);
    assert_eq!((flag(&s, raw), flag(&s, jpeg)), (Flag::None, Flag::None));
}

/// Grid and run share one exposure lead, requiring explicit full physical scope
/// before reconciling mixed ratings while preserving independent undo.
#[test]
fn paired_grid_and_run_gestures_share_one_exposure_and_undo() {
    use lightcraft_catalog::{LibrarySettings, MediaKind};
    let mut s = Session::new();
    let raw = s.catalog.alloc_photo_id();
    let jpeg = s.catalog.alloc_photo_id();
    let make = |id, name: &str, format, kind, rating| {
        let mut p = Photo::new(id, Source::File { path: format!("/nowhere/{name}") }, name, format, 6000, 4000, "2026-05-01T10:00:00");
        p.kind = kind;
        p.captured = Some("2026-05-01T10:00:00".into());
        p.rating = rating;
        p
    };
    s.catalog
        .apply(Op::Batch {
            ops: vec![
                Op::SetLibrarySettings { settings: LibrarySettings { pairs: true, ..Default::default() } },
                Op::AddPhoto { photo: Box::new(make(raw, "IMG_0001.NEF", "NEF", MediaKind::Raw, 2)) },
                Op::AddPhoto { photo: Box::new(make(jpeg, "IMG_0001.JPG", "JPEG", MediaKind::Image, 4)) },
            ],
        })
        .unwrap();
    assert_eq!(s.catalog.companion_of(jpeg), Some(raw));
    assert_eq!(s.visible(), &[raw]);
    s.selection = crate::Selection::new(vec![raw, jpeg], Some(raw));
    let before = s.commits();
    let undo = s.undo.len();
    let problem = s.execute("photo.rate", &json!({"rating":3})).unwrap_err().to_string();
    assert!(problem.contains("Different original decisions"), "{problem}");
    assert_eq!((s.catalog.photo(raw).unwrap().rating, s.catalog.photo(jpeg).unwrap().rating), (2, 4));
    assert_eq!((s.commits(), s.undo.len()), (before, undo));
    call(&mut s, "photo.rate", json!({"ids":[raw.0,jpeg.0],"rating":3}));
    assert_eq!((s.catalog.photo(raw).unwrap().rating, s.catalog.photo(jpeg).unwrap().rating), (3, 3));
    call(&mut s, "edit.undo", json!({}));
    assert_eq!((s.catalog.photo(raw).unwrap().rating, s.catalog.photo(jpeg).unwrap().rating), (2, 4));
    let before = s.commits();
    let state = call(&mut s, "cull.start", json!({"ids":[jpeg.0,raw.0],"observedOnly":false}));
    assert_eq!(state["counts"]["photos"], 1);
    assert_eq!(state["requiresOriginalChoice"], true);
    assert!(state["plan"].is_null());
    let undo = s.undo.len();
    let problem = s.execute("cull.commit", &json!({"photo":raw.0})).unwrap_err().to_string();
    assert!(problem.contains("Different original decisions"), "{problem}");
    assert_eq!((s.commits(), s.undo.len()), (before, undo));
    assert_eq!(s.cull_run.as_ref().unwrap().staged(), Some(raw.0));
    assert_eq!((flag(&s, raw), flag(&s, jpeg)), (Flag::None, Flag::None));
    assert_eq!((s.catalog.photo(raw).unwrap().rating, s.catalog.photo(jpeg).unwrap().rating), (2, 4));
    call(&mut s, "photo.rate", json!({"ids":[raw.0,jpeg.0],"rating":3}));
    let before = s.commits();
    let state = call(&mut s, "cull.start", json!({"ids":[jpeg.0,raw.0],"observedOnly":false,"restart":true}));
    assert_eq!(state["counts"]["photos"], 1);
    assert_eq!(s.commits(), before);
    call(&mut s, "cull.commit", json!({"photo":raw.0}));
    assert_eq!((flag(&s, raw), flag(&s, jpeg)), (Flag::Pick, Flag::Pick));
    assert_eq!(s.commits(), before + 1);
    call(&mut s, "edit.undo", json!({}));
    assert_eq!((flag(&s, raw), flag(&s, jpeg)), (Flag::None, Flag::None));
    assert_eq!((s.catalog.photo(raw).unwrap().rating, s.catalog.photo(jpeg).unwrap().rating), (3, 3));
}

#[test]
fn unlinked_paired_exposures_are_left_open_by_implicit_stage_and_board_rejects() {
    use lightcraft_catalog::MediaKind;
    let (mut s, [a, b, c, _]) = fixture();
    let raw = s.catalog.alloc_photo_id();
    let mut p = Photo::new(raw, Source::File { path: "/nowhere/IMG_0002.NEF".into() }, "IMG_0002.NEF", "NEF", 40, 30, "2026-05-01T10:00:01");
    p.kind = MediaKind::Raw;
    p.captured = Some("2026-05-01T10:00:01".into());
    s.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
    assert!(!s.catalog.settings().pairs);
    assert_eq!(s.catalog.companion_of(b), Some(raw));
    let state = call(&mut s, "cull.start", json!({"ids":[a.0,b.0,c.0]}));
    assert_eq!(state["plan"]["rejected"], json!([c.0]));
    assert_eq!(state["plan"]["leftOut"], json!([raw.0]));
    let result = call(&mut s, "cull.commit", json!({"photo":a.0}));
    assert_eq!(result["rejected"], json!([c.0]));
    assert_eq!((flag(&s, raw), flag(&s, b)), (Flag::None, Flag::None));
    assert_eq!(result["counts"]["rejected"], 1);
    call(&mut s, "edit.undo", json!({}));
    call(&mut s, "cull.start", json!({"ids":[a.0,b.0,c.0],"restart":true}));
    let board = call(&mut s, "cull.board", json!({"rows":1}));
    let frames = board["rows"][0]["frames"].clone();
    call(&mut s, "cull.boardSeen", json!({"stop":0,"frames":frames}));
    call(&mut s, "cull.boardCommit", json!({"rows":[{"stop":0,"keep":[a.0]}]}));
    assert_eq!((flag(&s, a), flag(&s, c)), (Flag::Pick, Flag::Reject));
    assert_eq!((flag(&s, raw), flag(&s, b)), (Flag::None, Flag::None));
    assert_eq!(call(&mut s, "cull.state", json!({}))["counts"]["rejected"], 1);
}

#[test]
fn late_hidden_companion_pick_is_synced_and_not_rejected_by_sibling_commit() {
    use lightcraft_catalog::{LibrarySettings, MediaKind};
    let (mut s, [a, b, c, _]) = fixture();
    let raw = s.catalog.alloc_photo_id();
    let mut photo = Photo::new(raw, Source::File { path: "/nowhere/IMG_0002.NEF".into() }, "IMG_0002.NEF", "NEF", 40, 30, "2026-05-01T10:00:01");
    photo.kind = MediaKind::Raw;
    photo.captured = Some("2026-05-01T10:00:01".into());
    s.catalog
        .apply(Op::Batch {
            ops: vec![
                Op::SetLibrarySettings { settings: LibrarySettings { pairs: true, ..Default::default() } },
                Op::AddPhoto { photo: Box::new(photo) },
            ],
        })
        .unwrap();
    assert_eq!(s.catalog.companion_of(b), Some(raw));
    let state = call(&mut s, "cull.start", json!({"ids":[a.0,b.0,c.0]}));
    assert_eq!(state["counts"]["photos"], 3);
    assert_eq!(state["photo"], a.0);
    // A file-level update (e.g. sidecar/replay) only names the hidden JPEG.
    s.commit("External companion pick", Op::SetFlag { id: b, flag: Flag::Pick }).unwrap();
    let state = call(&mut s, "cull.state", json!({}));
    assert_eq!(state["plan"]["alsoKept"], json!([raw.0]));
    let result = call(&mut s, "cull.commit", json!({"photo":a.0}));
    assert_eq!(result["rejected"], json!([c.0]));
    assert_eq!((flag(&s, raw), flag(&s, b)), (Flag::None, Flag::Pick));
    call(&mut s, "edit.undo", json!({}));
    assert_eq!((flag(&s, a), flag(&s, c)), (Flag::None, Flag::None));
    assert_eq!((flag(&s, raw), flag(&s, b)), (Flag::None, Flag::Pick));
    call(&mut s, "edit.undo", json!({}));
    assert_eq!(flag(&s, b), Flag::None);
    assert_eq!(call(&mut s, "cull.state", json!({}))["counts"]["picked"], 0);
    call(&mut s, "edit.redo", json!({}));
    assert_eq!(call(&mut s, "cull.state", json!({}))["counts"]["picked"], 1);

    // Mixed Reject + None is undecided, not permission to overwrite either
    // file on an implicit stage or board decision.
    call(&mut s, "edit.undo", json!({}));
    s.commit("External raw reject", Op::SetFlag { id: raw, flag: Flag::Reject }).unwrap();
    let state = call(&mut s, "cull.state", json!({}));
    assert_eq!(state["plan"]["rejected"], json!([c.0]));
    assert_eq!(state["plan"]["leftOut"], json!([raw.0]));
    call(&mut s, "cull.commit", json!({"photo":a.0}));
    assert_eq!((flag(&s, raw), flag(&s, b)), (Flag::Reject, Flag::None));
    call(&mut s, "edit.undo", json!({}));
    call(&mut s, "cull.start", json!({"ids":[a.0,b.0,c.0],"restart":true}));
    let board = call(&mut s, "cull.board", json!({"rows":1}));
    let frames = board["rows"][0]["frames"].clone();
    call(&mut s, "cull.boardSeen", json!({"stop":0,"frames":frames}));
    let outcome = call(&mut s, "cull.boardCommit", json!({"rows":[{"stop":0,"keep":[raw.0]}]}));
    assert_eq!(outcome["leftAlone"], json!([0]));
    assert_eq!((flag(&s, a), flag(&s, c)), (Flag::None, Flag::None));
    call(&mut s, "cull.boardSeen", json!({"stop":0,"frames":frames}));
    call(&mut s, "cull.boardCommit", json!({"rows":[{"stop":0,"keep":[a.0]}]}));
    assert_eq!((flag(&s, a), flag(&s, c)), (Flag::Pick, Flag::Reject));
    assert_eq!((flag(&s, raw), flag(&s, b)), (Flag::Reject, Flag::None));
    call(&mut s, "edit.undo", json!({}));
    assert_eq!((flag(&s, a), flag(&s, c)), (Flag::None, Flag::None));
    assert_eq!((flag(&s, raw), flag(&s, b)), (Flag::Reject, Flag::None));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn late_raw_cannot_expand_frozen_jpeg_scope_even_after_reopen() {
    use lightcraft_catalog::MediaKind;
    let dir = crate::tests_xmp::temp_dir("late-raw-cull");
    let (jpeg, raw, serial);
    {
        let mut s = Session::new().with_fs();
        s.open_library(&dir, false).unwrap();
        call(&mut s, "library.pairs", json!({"on":true}));
        jpeg = add_persisted(&mut s, 1, "2026-05-01T10:00:00");
        let state = call(&mut s, "cull.start", json!({"sourceOnly":true}));
        assert_eq!(state["photo"], jpeg.0);
        serial = state["run"].clone();
        raw = s.catalog.alloc_photo_id();
        let mut p = Photo::new(raw, Source::File { path: "/nowhere/IMG_0001.NEF".into() }, "IMG_0001.NEF", "NEF", 40, 30, "2026-05-01T10:00:00");
        p.kind = MediaKind::Raw;
        p.captured = Some("2026-05-01T10:00:00".into());
        s.commit("Import matching RAW", Op::AddPhoto { photo: Box::new(p) }).unwrap();
        assert_eq!(s.catalog.companion_of(jpeg), Some(raw));
        assert_eq!(call(&mut s, "cull.state", json!({}))["active"], false);
        assert!(s.execute("cull.commit", &json!({"run":serial,"photo":jpeg.0})).is_err());
        assert!(s.execute("cull.reject", &json!({"run":serial,"photo":jpeg.0})).is_err());
        assert_eq!((flag(&s, jpeg), flag(&s, raw)), (Flag::None, Flag::None));
        assert!(s.execute("cull.start", &json!({"sourceOnly":true})).is_err());
        s.close_library().unwrap();
        s.release_library_lock();
    }
    let mut s = Session::new().with_fs();
    s.open_library(&dir, false).unwrap();
    assert_eq!(call(&mut s, "cull.state", json!({}))["active"], false);
    assert!(s.execute("cull.commit", &json!({"run":serial,"photo":jpeg.0})).is_err());
    assert_eq!((flag(&s, jpeg), flag(&s, raw)), (Flag::None, Flag::None));
    let fresh = call(&mut s, "cull.start", json!({"sourceOnly":true,"restart":true}));
    assert_ne!(fresh["run"], serial);
    assert_eq!(fresh["photo"], raw.0);
    assert_eq!(fresh["counts"]["photos"], 1);
    assert!(s.execute("cull.reject", &json!({"run":serial,"photo":jpeg.0})).is_err());
    call(&mut s, "cull.commit", json!({"run":fresh["run"],"photo":raw.0}));
    assert_eq!((flag(&s, jpeg), flag(&s, raw)), (Flag::Pick, Flag::Pick));
    s.close_library().unwrap();
    drop(s);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn late_jpeg_cannot_join_existing_frozen_raw_decision_scope() {
    use lightcraft_catalog::MediaKind;
    let mut s = Session::new();
    call(&mut s, "library.pairs", json!({"on":true}));
    let raw = s.catalog.alloc_photo_id();
    let mut p = Photo::new(raw, Source::File { path: "/nowhere/IMG_0001.NEF".into() }, "IMG_0001.NEF", "NEF", 40, 30, "2026-05-01T10:00:00");
    p.kind = MediaKind::Raw;
    p.captured = Some("2026-05-01T10:00:00".into());
    s.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
    let old = call(&mut s, "cull.start", json!({"ids":[raw.0]}));
    let jpeg = add(&mut s, 1, "2026-05-01T10:00:00");
    assert_eq!(s.catalog.companion_of(jpeg), Some(raw));
    assert_eq!(call(&mut s, "cull.state", json!({}))["active"], false);
    assert!(s.execute("cull.commit", &json!({"run":old["run"],"photo":raw.0})).is_err());
    assert!(s.execute("cull.reject", &json!({"run":old["run"],"photo":raw.0})).is_err());
    assert_eq!((flag(&s, jpeg), flag(&s, raw)), (Flag::None, Flag::None));
    let fresh = call(&mut s, "cull.start", json!({"ids":[raw.0],"restart":true}));
    assert_eq!(fresh["counts"]["photos"], 1);
    call(&mut s, "cull.reject", json!({"run":fresh["run"],"photo":raw.0}));
    assert_eq!((flag(&s, jpeg), flag(&s, raw)), (Flag::Reject, Flag::Reject));
}

#[test]
fn sitting_and_legacy_named_runs_refuse_stale_pairing_commands() {
    let (mut s, [a, _, _, _]) = fixture();
    call(&mut s, "backlog.sitting", json!({"minutes":30.0}));
    let state = call(&mut s, "cull.state", json!({}));
    assert_eq!(state["active"], true);
    let serial = state["run"].clone();
    call(&mut s, "library.pairs", json!({"on":true}));
    assert_eq!(call(&mut s, "cull.state", json!({}))["active"], false);
    assert!(s.execute("cull.reject", &json!({"run":serial})).is_err());
    call(&mut s, "backlog.sitting", json!({"minutes":30.0}));
    let state = call(&mut s, "cull.state", json!({}));
    assert_eq!(state["active"], true);
    assert_ne!(state["run"], serial);
    assert!(s.execute("cull.reject", &json!({"run":serial})).is_err());
    // Previously saved named runs did not persist their pairing mode. Refuse
    // mutations rather than guessing the membership's mode in either setting.
    s.cull_run.as_mut().unwrap().source = "sitting:30".into();
    assert_eq!(call(&mut s, "cull.state", json!({}))["active"], false);
    assert!(s.execute("cull.reject", &json!({})).is_err());
    call(&mut s, "library.pairs", json!({"on":false}));
    assert!(s.execute("cull.reject", &json!({})).is_err());
    assert_eq!(flag(&s, a), Flag::None);
}

#[test]
fn board_manual_keeps_do_not_write_flags_before_commit() {
    let (mut s, [a, b, c, d]) = fixture();
    call(&mut s, "cull.start", json!({"ids":[a.0,b.0,c.0,d.0]}));
    call(&mut s, "cull.board", json!({}));
    let count = s.commits();
    let r = call(&mut s, "cull.boardKeepOnly", json!({"photo":b.0}));
    assert_eq!(r["rows"][0]["keep"], json!([b.0]));
    assert_eq!(r["rows"][0]["chosen"], true);
    let r = call(&mut s, "cull.boardToggle", json!({"photo":c.0}));
    assert_eq!(r["rows"][0]["keep"], json!([b.0, c.0]));
    assert!(s.execute("cull.boardToggle", &json!({"photo":d.0})).is_err());
    assert_eq!(s.commits(), count);
    assert_eq!([flag(&s, a), flag(&s, b), flag(&s, c)], [Flag::None; 3]);
}

#[test]
fn end_card_left_scope_excludes_unseen_and_skipped() {
    let (mut s, [a, b, c, d]) = fixture();
    call(&mut s, "cull.start", json!({"ids":[a.0,b.0,c.0,d.0]}));
    // a is seen but undecided; b is skipped; d is never seen.
    call(&mut s, "cull.go", json!({"photo":b.0}));
    call(&mut s, "cull.skip", json!({}));
    let r = call(&mut s, "cull.scope", json!({"scope":"left","fromStart":true}));
    assert_eq!(r["photo"], a.0);
    assert_eq!(r["shown"], 2); // a and the frame skip landed on, c
    assert!(!s.cull_run.as_ref().unwrap().run().shows(b.0));
    assert!(s.cull_run.as_ref().unwrap().run().shows(c.0));
    assert!(!s.cull_run.as_ref().unwrap().run().shows(d.0));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_checkpoint_ahead_of_the_catalog_revisits_open_photos_without_inventing_flags() {
    let dir = crate::tests::TestDir::new("cull-ahead-of-catalog");
    let (a, b, serial);
    {
        let mut s = Session::new().with_fs();
        s.open_library(&*dir, false).unwrap();
        a = add_persisted(&mut s, 1, "2026-05-01T10:00:00");
        b = add_persisted(&mut s, 2, "2026-05-01T11:00:00");
        s.persist().unwrap();
        let start = call(&mut s, "cull.start", json!({"ids":[a.0,b.0]}));
        serial = start["run"].as_u64().unwrap();
        call(&mut s, "cull.skip", json!({}));
        assert_eq!(call(&mut s, "cull.state", json!({}))["photo"], b.0);
        s.close_library().unwrap();
    }
    // A genuine no-flag skip leaves the cursor advanced, and is durable on its own.
    {
        let mut s = Session::new().with_fs();
        s.open_library(&*dir, false).unwrap();
        let current = call(&mut s, "cull.state", json!({}));
        assert_eq!(current["photo"], b.0);
        assert_eq!(current["counts"]["skipped"], 1);
        s.close_library().unwrap();
    }
    // Emulate a run checkpoint from a journal sequence not present after recovery.
    let path = dir.join("cull-runs").join(format!("run-{serial}.state.json"));
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    saved["catalog_sequence"] = json!(u64::MAX);
    lightcraft_catalog::safe_file::write_atomic(&path, &serde_json::to_vec(&saved).unwrap()).unwrap();
    let mut s = Session::new().with_fs();
    s.open_library(&*dir, false).unwrap();
    let recovered = call(&mut s, "cull.state", json!({}));
    assert_eq!(recovered["scope"], "undecided");
    assert_eq!(recovered["counts"]["skipped"], 1, "the intentional skip remains recorded");
    assert_eq!(recovered["photo"], a.0, "revisit the open membership from the start");
    assert_eq!([flag(&s, a), flag(&s, b)], [Flag::None; 2]);
    s.close_library().unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn an_unsavable_cull_place_does_not_prevent_the_catalog_from_saving() {
    let dir = crate::tests::TestDir::new("cull-place-unsavable");
    let a;
    {
        let mut s = Session::new().with_fs();
        s.open_library(&*dir, false).unwrap();
        a = add_persisted(&mut s, 1, "2026-05-01T10:00:00");
        s.persist().unwrap();
        // Deliberately make optional cull metadata unwritable, not the catalog.
        std::fs::write(dir.join("cull-runs"), "not a directory").unwrap();
        call(&mut s, "cull.start", json!({"ids":[a.0]}));
        s.commit("pick", Op::SetFlag { id: a, flag: Flag::Pick }).unwrap();
        assert!(s.close_library().is_err(), "the optional place failure is still reported");
    }
    let mut s = Session::new().with_fs();
    s.open_library(&*dir, false).unwrap();
    assert_eq!(flag(&s, a), Flag::Pick, "catalog decisions survived the run-only writer failure");
    assert!(s.cull_run.is_none(), "a damaged optional run must not prevent the library reopening");
    s.close_library().unwrap();
}

fn comparison_plan_fixture(linked: bool) -> (Session, [PhotoId; 4], PhotoId) {
    use lightcraft_catalog::{LibrarySettings, MediaKind};
    let (mut s, ids) = fixture();
    let raw = s.catalog.alloc_photo_id();
    let mut p = Photo::new(raw, Source::File { path: "/nowhere/IMG_0002.NEF".into() }, "IMG_0002.NEF", "NEF", 40, 30, "2026-05-01T10:00:01");
    p.kind = MediaKind::Raw;
    p.captured = Some("2026-05-01T10:00:01".into());
    s.catalog
        .apply(Op::Batch {
            ops: vec![
                Op::SetLibrarySettings { settings: LibrarySettings { pairs: linked, ..Default::default() } },
                Op::AddPhoto { photo: Box::new(p) },
            ],
        })
        .unwrap();
    assert_eq!(s.catalog.companion_of(ids[1]), Some(raw));
    if linked {
        // Independent raw reject + undecided JPEG is mixed, not an
        // implicit permission to overwrite either physical file.
        s.commit("External raw reject", Op::SetFlag { id: raw, flag: Flag::Reject }).unwrap();
    }
    (s, ids, raw)
}

fn assert_exact_comparison_plan(linked: bool) {
    let (mut s, [a, b, c, d], raw) = comparison_plan_fixture(linked);
    call(&mut s, "cull.start", json!({"ids":[a.0,b.0,c.0,d.0]}));
    let before = s.commits();
    let undo_before = s.undo.len();
    let physical = (flag(&s, a), flag(&s, b), flag(&s, raw), flag(&s, c), flag(&s, d));
    let run = s.cull_run.as_ref().unwrap();
    let stage = run.staged();
    assert_eq!(stage, Some(a.0));
    let plan = run.plan_for(&s.catalog, c.0).expect("visible candidate in this stop");
    let active_plan = run.plan(&s.catalog).expect("current staged plan");
    let marks = [a, raw, c, d].map(|id| run.run().mark(id.0));
    assert_eq!(plan.keep, c.0);
    assert_eq!(plan.reject, vec![a.0]);
    assert!(plan.left_out.contains(&raw.0));
    assert!(run.plan_for(&s.catalog, b.0).is_none(), "hidden JPEG is not an exposed comparison candidate");
    assert!(run.plan_for(&s.catalog, d.0).is_none(), "another stop cannot enter comparison");
    assert_eq!(run.plan_for(&s.catalog, a.0), run.plan(&s.catalog));
    assert_eq!(run.staged(), stage);
    assert_eq!(s.commits(), before);
    assert_eq!((flag(&s, a), flag(&s, b), flag(&s, raw), flag(&s, c), flag(&s, d)), physical);
    let expected = json!(plan);
    let mut wrong = expected.clone();
    wrong["reject"] = json!([d.0]);
    assert!(s.execute("cull.keep", &json!({"left":c.0,"expectedPlan":wrong})).is_err());
    assert_eq!(s.cull_run.as_ref().unwrap().staged(), stage);
    assert_eq!(s.commits(), before);
    let mut stale_active = json!(active_plan);
    stale_active["reject"] = json!([d.0]);
    // Same staged keep ID, wrong exact rejection scope. The canonical
    // engine refresh happens before this commit-path refusal.
    assert!(s.execute("cull.commit", &json!({"photo":a.0,"expectedPlan":stale_active})).is_err());
    assert_eq!(s.commits(), before);
    assert_eq!(s.undo.len(), undo_before);
    assert_eq!(s.cull_run.as_ref().unwrap().staged(), stage);
    assert_eq!([a, raw, c, d].map(|id| s.cull_run.as_ref().unwrap().run().mark(id.0)), marks);
    assert_eq!((flag(&s, a), flag(&s, b), flag(&s, raw), flag(&s, c), flag(&s, d)), physical);
    let actual = call(&mut s, "cull.keep", json!({"left":c.0,"expectedPlan":expected}));
    assert_eq!(actual["kept"], json!(plan.keep));
    assert_eq!(actual["rejected"], json!(plan.reject));
    assert_eq!(actual["exposures"], json!(plan.exposures));
    assert_eq!(actual["alsoKept"], json!(plan.also_kept));
    assert_eq!(actual["leftOut"], json!(plan.left_out));
    assert_eq!((flag(&s, a), flag(&s, c)), (Flag::Reject, Flag::Pick));
    assert_eq!((flag(&s, b), flag(&s, raw), flag(&s, d)), (physical.1, physical.2, physical.4));
    call(&mut s, "edit.undo", json!({}));
    assert_eq!((flag(&s, a), flag(&s, b), flag(&s, raw), flag(&s, c), flag(&s, d)), physical);
}

#[test]
fn exact_comparison_plan_for_key_is_read_only_and_preserves_protected_physical_siblings() {
    for linked in [false, true] {
        assert_exact_comparison_plan(linked);
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn durable_cull_pair(dir: &std::path::Path) -> (Session, PhotoId, PhotoId) {
    let mut s = Session::new().with_fs();
    s.open_library(dir, false).unwrap();
    let a = add_persisted(&mut s, 1, "2026-05-01T10:00:00");
    let b = add_persisted(&mut s, 2, "2026-05-01T10:00:01");
    s.persist().unwrap();
    s.flush_log().unwrap();
    call(&mut s, "cull.start", json!({"ids":[a.0,b.0]}));
    s.flush_cull().unwrap();
    (s, a, b)
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn durable_cull_marks_only_undo_recovers_once_after_reopen() {
    let dir = crate::tests::TestDir::new("durable-cull-once");
    let (mut s, a, b) = durable_cull_pair(&dir);
    call(&mut s, "cull.commit", json!({"photo":a.0}));
    assert_eq!([flag(&s, a), flag(&s, b)], [Flag::Pick, Flag::Reject]);
    assert!(s.catalog.last_cull_receipt().is_some());
    assert_eq!(call(&mut s, "cull.undoLastInfo", json!({}))["available"], false, "normal Undo owns this session's cursor/taste");
    s.close_library().unwrap();
    drop(s);
    let mut s = Session::new().with_fs();
    s.open_library(&*dir, false).unwrap();
    let info = call(&mut s, "cull.undoLastInfo", json!({}));
    assert_eq!(info["available"], true);
    let ticket = info["ticket"].clone();
    let mut wrong = ticket.clone();
    wrong["decisionSequence"] = json!(u64::MAX);
    assert!(s.execute("cull.undoLast", &wrong).is_err());
    assert_eq!([flag(&s, a), flag(&s, b)], [Flag::Pick, Flag::Reject]);
    let result = call(&mut s, "cull.undoLast", ticket.clone());
    assert_eq!(result["marksRestored"], 2);
    assert_eq!(result["positionRestored"], false);
    assert_eq!([flag(&s, a), flag(&s, b)], [Flag::None, Flag::None]);
    assert!(s.execute("cull.undoLast", &ticket).is_err());
    s.close_library().unwrap();
    drop(s);
    let mut s = Session::new().with_fs();
    s.open_library(&*dir, false).unwrap();
    assert_eq!(call(&mut s, "cull.undoLastInfo", json!({}))["available"], false);
    assert_eq!([flag(&s, a), flag(&s, b)], [Flag::None, Flag::None]);
    s.close_library().unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn durable_cull_old_ticket_cannot_cross_an_open_even_for_the_same_run() {
    let dir = crate::tests::TestDir::new("durable-cull-open-nonce");
    let (mut s, a, b) = durable_cull_pair(&dir);
    call(&mut s, "cull.commit", json!({"photo":a.0}));
    s.close_library().unwrap();
    drop(s);
    let mut s = Session::new().with_fs();
    s.open_library(&*dir, false).unwrap();
    let old = call(&mut s, "cull.undoLastInfo", json!({}))["ticket"].clone();
    s.close_library().unwrap();
    drop(s);
    let mut s = Session::new().with_fs();
    s.open_library(&*dir, false).unwrap();
    let fresh = call(&mut s, "cull.undoLastInfo", json!({}))["ticket"].clone();
    assert_ne!(old["nonce"], fresh["nonce"]);
    let mut forged = fresh.clone();
    forged["nonce"] = old["nonce"].clone();
    assert!(s.execute("cull.undoLast", &forged).is_err());
    assert_eq!([flag(&s, a), flag(&s, b)], [Flag::Pick, Flag::Reject]);
    call(&mut s, "cull.undoLast", fresh);
    s.close_library().unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn durable_cull_authority_retires_on_generic_undo_and_new_run() {
    let dir = crate::tests::TestDir::new("durable-cull-retire");
    let (mut s, a, b) = durable_cull_pair(&dir);
    call(&mut s, "cull.commit", json!({"photo":a.0}));
    assert!(s.catalog.last_cull_receipt().is_some());
    call(&mut s, "edit.undo", json!({}));
    assert!(s.catalog.last_cull_receipt().is_none());
    call(&mut s, "edit.redo", json!({}));
    assert!(s.catalog.last_cull_receipt().is_none(), "redo is not new cold recovery authority");
    call(&mut s, "cull.go", json!({"photo":a.0}));
    call(&mut s, "cull.clear", json!({"photo":a.0}));
    assert!(s.catalog.last_cull_receipt().is_some());
    call(&mut s, "cull.start", json!({"ids":[a.0,b.0],"restart":true}));
    assert!(s.catalog.last_cull_receipt().is_none());
    s.close_library().unwrap();
    drop(s);
    let mut s = Session::new().with_fs();
    s.open_library(&*dir, false).unwrap();
    assert_eq!(call(&mut s, "cull.undoLastInfo", json!({}))["available"], false);
    s.close_library().unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn durable_cull_old_checkpoint_recovers_marks_but_ahead_checkpoint_retires() {
    for ahead in [false, true] {
        let dir = crate::tests::TestDir::new(if ahead { "durable-cull-ahead" } else { "durable-cull-behind" });
        let (mut s, a, b) = durable_cull_pair(&dir);
        let serial = call(&mut s, "cull.state", json!({}))["run"].as_u64().unwrap();
        let path = dir.join("cull-runs").join(format!("run-{serial}.state.json"));
        let old = std::fs::read(&path).unwrap();
        call(&mut s, "cull.commit", json!({"photo":a.0}));
        s.close_library().unwrap();
        drop(s);
        let mut restored: Value = serde_json::from_slice(&old).unwrap();
        if ahead {
            restored["catalog_sequence"] = json!(u64::MAX);
        }
        lightcraft_catalog::safe_file::write_atomic(&path, &serde_json::to_vec(&restored).unwrap()).unwrap();
        let mut s = Session::new().with_fs();
        s.open_library(&*dir, false).unwrap();
        let info = call(&mut s, "cull.undoLastInfo", json!({}));
        assert_eq!(info["available"], !ahead);
        if !ahead {
            call(&mut s, "cull.undoLast", info["ticket"].clone());
        }
        assert_eq!([flag(&s, a), flag(&s, b)], if ahead { [Flag::Pick, Flag::Reject] } else { [Flag::None, Flag::None] });
        s.close_library().unwrap();
        drop(s);
        let mut s = Session::new().with_fs();
        s.open_library(&*dir, false).unwrap();
        assert_eq!(call(&mut s, "cull.undoLastInfo", json!({}))["available"], false);
        s.close_library().unwrap();
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn durable_cull_inverse_sync_failure_never_reports_success_or_reapplies() {
    use lightcraft_catalog::fault::{self, Step};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let dir = crate::tests::TestDir::new("durable-cull-inverse-sync");
    let (mut s, a, b) = durable_cull_pair(&dir);
    call(&mut s, "cull.commit", json!({"photo":a.0}));
    s.close_library().unwrap();
    drop(s);
    let mut s = Session::new().with_fs();
    s.open_library(&*dir, false).unwrap();
    let ticket = call(&mut s, "cull.undoLastInfo", json!({}))["ticket"].clone();
    let hook_path = s.library.as_ref().unwrap().dir.clone();
    let fail = Arc::new(AtomicBool::new(true));
    let held = fail.clone();
    fault::install(
        &hook_path,
        Arc::new(move |step| {
            if step == Step::Sync && held.load(Ordering::SeqCst) {
                return Err(std::io::Error::other("test inverse sync failed"));
            }
            Ok(())
        }),
    );
    let err = s.execute("cull.undoLast", &ticket).unwrap_err();
    assert!(matches!(err, crate::EngineError::NotSaved(_)), "{err:?}");
    assert_eq!([flag(&s, a), flag(&s, b)], [Flag::None, Flag::None]);
    assert!(s.execute("cull.undoLast", &ticket).is_err());
    fail.store(false, Ordering::SeqCst);
    fault::remove(&hook_path);
    s.persist().unwrap();
    s.flush_log().unwrap();
    s.close_library().unwrap();
    drop(s);
    let mut s = Session::new().with_fs();
    s.open_library(&*dir, false).unwrap();
    assert_eq!(call(&mut s, "cull.undoLastInfo", json!({}))["available"], false);
    assert_eq!([flag(&s, a), flag(&s, b)], [Flag::None, Flag::None]);
    s.close_library().unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn durable_cull_physical_mixed_pair_and_excluded_sibling_restore_exact() {
    use lightcraft_catalog::{LibrarySettings, MediaKind};
    let dir = crate::tests::TestDir::new("durable-cull-physical");
    let mut s = Session::new().with_fs();
    s.open_library(&*dir, false).unwrap();
    let jpeg = add_persisted(&mut s, 1, "2026-05-01T10:00:00");
    let b = add_persisted(&mut s, 2, "2026-05-01T10:00:01");
    let outside = add_persisted(&mut s, 3, "2026-05-01T10:00:02");
    let raw = s.catalog.alloc_photo_id();
    let mut original = Photo::new(raw, Source::File { path: "/nowhere/IMG_0001.NEF".into() }, "IMG_0001.NEF", "NEF", 40, 30, "2026-05-01T10:00:00");
    original.kind = MediaKind::Raw;
    original.captured = Some("2026-05-01T10:00:00".into());
    original.flag = Flag::Reject;
    s.commit(
        "fixture",
        Op::Batch {
            ops: vec![
                Op::SetLibrarySettings { settings: LibrarySettings { pairs: true, ..Default::default() } },
                Op::AddPhoto { photo: Box::new(original) },
            ],
        },
    )
    .unwrap();
    s.persist().unwrap();
    s.flush_log().unwrap();
    assert_eq!(s.catalog.companion_of(jpeg), Some(raw));
    call(&mut s, "cull.start", json!({"ids":[raw.0,b.0]}));
    call(&mut s, "cull.go", json!({"photo":raw.0}));
    forbid(&mut s, "cull.commit", &json!({"photo":raw.0}));
    assert_eq!([flag(&s, raw), flag(&s, jpeg), flag(&s, b), flag(&s, outside)], [Flag::Reject, Flag::None, Flag::None, Flag::None]);
    assert!(s.catalog.last_cull_receipt().is_none());
    call(&mut s, "library.pairs", json!({"on":false}));
    call(&mut s, "cull.start", json!({"ids":[raw.0,b.0],"restart":true}));
    call(&mut s, "cull.go", json!({"photo":raw.0}));
    call(&mut s, "cull.commit", json!({"photo":raw.0}));
    assert_eq!([flag(&s, raw), flag(&s, jpeg), flag(&s, b), flag(&s, outside)], [Flag::Pick, Flag::None, Flag::Reject, Flag::None]);
    let receipt = s.catalog.last_cull_receipt().unwrap();
    assert_eq!(receipt.outside_run, vec![outside]);
    assert_eq!(receipt.marks.len(), 4);
    s.close_library().unwrap();
    drop(s);
    let mut s = Session::new().with_fs();
    s.open_library(&*dir, false).unwrap();
    let info = call(&mut s, "cull.undoLastInfo", json!({}));
    assert_eq!(info["available"], true);
    assert_eq!(info["marks"], 2);
    call(&mut s, "cull.undoLast", info["ticket"].clone());
    assert_eq!([flag(&s, raw), flag(&s, jpeg), flag(&s, b), flag(&s, outside)], [Flag::Reject, Flag::None, Flag::None, Flag::None]);
    s.close_library().unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn durable_cull_inverse_preappend_failure_recovers_old_receipt_from_older_checkpoint() {
    use lightcraft_catalog::fault::{self, Step};
    use std::sync::Arc;
    let dir = crate::tests::TestDir::new("durable-cull-preappend");
    let hook_path = std::fs::canonicalize(&*dir).unwrap();
    fault::write_on_caller(&hook_path, true);
    let (mut s, a, b) = durable_cull_pair(&dir);
    let serial = call(&mut s, "cull.state", json!({}))["run"].as_u64().unwrap();
    call(&mut s, "cull.commit", json!({"photo":a.0}));
    s.close_library().unwrap();
    drop(s);
    let mut s = Session::new().with_fs();
    s.open_library(&*dir, false).unwrap();
    s.flush_cull().unwrap();
    let path = dir.join("cull-runs").join(format!("run-{serial}.state.json"));
    let old_checkpoint = std::fs::read(&path).unwrap();
    let ticket = call(&mut s, "cull.undoLastInfo", json!({}))["ticket"].clone();
    fault::install(
        &hook_path,
        Arc::new(move |step| {
            if step == Step::Write {
                return Err(std::io::Error::other("test inverse preappend failed"));
            }
            Ok(())
        }),
    );
    assert!(matches!(s.execute("cull.undoLast", &ticket), Err(crate::EngineError::NotSaved(_))));
    assert!(s.catalog.last_cull_receipt().is_none());
    s.flush_cull().unwrap();
    drop(s); // intentionally no clean catalog close or retry
    fault::remove(&hook_path);
    fault::write_on_caller(&hook_path, false);
    // Crash before asynchronous checkpoint update persisted: use that exact older fixture state.
    lightcraft_catalog::safe_file::write_atomic(&path, &old_checkpoint).unwrap();
    let mut s = Session::new().with_fs();
    s.open_library(&*dir, false).unwrap();
    assert_eq!([flag(&s, a), flag(&s, b)], [Flag::Pick, Flag::Reject]);
    let new_ticket = call(&mut s, "cull.undoLastInfo", json!({}))["ticket"].clone();
    assert!(new_ticket.is_object());
    assert!(s.execute("cull.undoLast", &ticket).is_err());
    call(&mut s, "cull.undoLast", new_ticket);
    s.close_library().unwrap();
    drop(s);
    let mut s = Session::new().with_fs();
    s.open_library(&*dir, false).unwrap();
    assert_eq!([flag(&s, a), flag(&s, b)], [Flag::None, Flag::None]);
    assert_eq!(call(&mut s, "cull.undoLastInfo", json!({}))["available"], false);
    s.close_library().unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn durable_cull_mixed_membership_checkpoint_epoch_never_recovers() {
    let dir = crate::tests::TestDir::new("durable-cull-epoch-mismatch");
    let (mut s, a, b) = durable_cull_pair(&dir);
    let serial = call(&mut s, "cull.state", json!({}))["run"].as_u64().unwrap();
    call(&mut s, "cull.commit", json!({"photo":a.0}));
    s.close_library().unwrap();
    drop(s);
    let path = dir.join("cull-runs").join(format!("run-{serial}.state.json"));
    let mut checkpoint: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    checkpoint["partition_epoch"] = json!(99);
    lightcraft_catalog::safe_file::write_atomic(&path, &serde_json::to_vec(&checkpoint).unwrap()).unwrap();
    let mut s = Session::new().with_fs();
    s.open_library(&*dir, false).unwrap();
    assert_eq!(call(&mut s, "cull.undoLastInfo", json!({}))["available"], false);
    assert!(s.catalog.last_cull_receipt().is_none());
    assert_eq!([flag(&s, a), flag(&s, b)], [Flag::Pick, Flag::Reject]);
    s.close_library().unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn durable_cull_outbox_generation_is_atomic_for_decision_and_recovered_inverse() {
    let dir = crate::tests::TestDir::new("durable-cull-xmp-outbox");
    let mut s = Session::new().with_fs();
    s.open_library(&*dir, false).unwrap();
    // Intentionally offline originals owned by the disposable fixture. The
    // canonical source check fails before any sidecar can be written.
    let id = s.catalog.alloc_photo_id();
    let path = dir.join("never-created").join("offline.jpg");
    let mut photo = Photo::new(id, Source::File { path: path.to_string_lossy().into_owned() }, "offline.jpg", "JPEG", 40, 30, "2026-05-01T10:00:00");
    photo.captured = Some("2026-05-01T10:00:00".into());
    s.commit("fixture", Op::AddPhoto { photo: Box::new(photo) }).unwrap();
    s.persist().unwrap();
    s.flush_log().unwrap();
    call(&mut s, "library.xmpPreferences", json!({"autoWrite":true}));
    call(&mut s, "cull.start", json!({"ids":[id.0]}));
    s.flush_cull().unwrap();
    call(&mut s, "cull.pick", json!({"photo":id.0}));
    assert_eq!(flag(&s, id), Flag::Pick);
    assert_eq!(s.catalog.xmp_pending(id), Some(1));
    assert!(s.catalog.last_cull_receipt().is_some());
    s.close_library().unwrap();
    drop(s);
    let mut s = Session::new().with_fs();
    s.open_library(&*dir, false).unwrap();
    assert_eq!(s.catalog.xmp_pending(id), Some(1));
    let info = call(&mut s, "cull.undoLastInfo", json!({}));
    assert_eq!(info["available"], true);
    call(&mut s, "cull.undoLast", info["ticket"].clone());
    assert_eq!(flag(&s, id), Flag::None);
    assert_eq!(s.catalog.xmp_pending(id), Some(2));
    assert!(s.catalog.last_cull_receipt().is_none());
    assert!(!path.exists());
    s.close_library().unwrap();
    drop(s);
    let mut s = Session::new().with_fs();
    s.open_library(&*dir, false).unwrap();
    assert_eq!(flag(&s, id), Flag::None);
    assert_eq!(s.catalog.xmp_pending(id), Some(2));
    assert_eq!(call(&mut s, "cull.undoLastInfo", json!({}))["available"], false);
    s.close_library().unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn durable_cull_refresh_retries_retirement_before_ancillary_success() {
    use lightcraft_catalog::fault::{self, Step};
    use std::sync::Arc;

    for caller_write in [true, false] {
        let dir = crate::tests::TestDir::new(if caller_write { "cull-retire-preappend" } else { "cull-retire-sync" });
        fault::write_on_caller(&dir, caller_write);
        let (mut s, a, b) = durable_cull_pair(&dir);
        let serial = call(&mut s, "cull.state", json!({}))["run"].as_u64().unwrap();
        call(&mut s, "cull.commit", json!({"photo":a.0}));
        s.close_library().unwrap();
        drop(s);

        let mut s = Session::new().with_fs();
        s.open_library(&*dir, false).unwrap();
        let info = call(&mut s, "cull.undoLastInfo", json!({}));
        assert_eq!(info["available"], true);
        let ticket = info["ticket"].clone();
        // This is a no-op refresh of the same partition. An old durable
        // receipt would still match it exactly if the clear stayed unwritten.
        fault::install(
            &dir,
            Arc::new(move |step| {
                if step == if caller_write { Step::Write } else { Step::Sync } {
                    return Err(std::io::Error::other("test retirement write failed"));
                }
                Ok(())
            }),
        );
        for attempt in 0..2 {
            let err = s.execute("cull.refreshStacks", &json!({})).unwrap_err();
            assert!(matches!(err, crate::EngineError::NotSaved(_)), "attempt {attempt}: {err:?}");
            assert!(s.catalog.last_cull_receipt().is_none());
            assert_eq!([flag(&s, a), flag(&s, b)], [Flag::Pick, Flag::Reject]);
        }

        fault::remove(&dir);
        let refreshed = call(&mut s, "cull.refreshStacks", json!({}));
        assert_eq!(refreshed["run"], serial);
        assert!(s.catalog.last_cull_receipt().is_none());
        assert!(s.execute("cull.undoLast", &ticket).is_err());
        s.flush_cull().unwrap();
        drop(s); // deliberately no closing catalog snapshot
        fault::write_on_caller(&dir, false);

        let mut s = Session::new().with_fs();
        s.open_library(&*dir, false).unwrap();
        assert!(s.catalog.last_cull_receipt().is_none());
        assert_eq!(call(&mut s, "cull.undoLastInfo", json!({}))["available"], false);
        assert_eq!([flag(&s, a), flag(&s, b)], [Flag::Pick, Flag::Reject]);
        s.close_library().unwrap();
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn durable_cull_successful_close_revokes_only_this_open_ticket() {
    let dir = crate::tests::TestDir::new("cull-recovery-close");
    let (mut s, a, b) = durable_cull_pair(&dir);
    call(&mut s, "cull.commit", json!({"photo":a.0}));
    s.close_library().unwrap();
    drop(s);

    let mut s = Session::new().with_fs();
    s.open_library(&*dir, false).unwrap();
    let info = call(&mut s, "cull.undoLastInfo", json!({}));
    assert_eq!(info["available"], true);
    let old = info["ticket"].clone();
    assert!(s.cull_persistence_attached());
    s.close_library().unwrap();
    assert!(!s.cull_persistence_attached());
    // close_library flushes-for-quit but deliberately still retains the
    // Session object, run, lock and numeric generation. It must not retain
    // this opening's recovery authority if the caller continues using it.
    assert_eq!(call(&mut s, "cull.undoLastInfo", json!({}))["available"], false);
    assert!(s.execute("cull.undoLast", &old).is_err());
    assert!(!s.cull_persistence_attached(), "stale ticket must not restart the flushed checkpoint writer");
    assert!(s.catalog.last_cull_receipt().is_some(), "close is not a durable receipt cancellation");
    assert_eq!([flag(&s, a), flag(&s, b)], [Flag::Pick, Flag::Reject]);
    drop(s);

    let mut s = Session::new().with_fs();
    s.open_library(&*dir, false).unwrap();
    let info = call(&mut s, "cull.undoLastInfo", json!({}));
    assert_eq!(info["available"], true);
    assert_ne!(old["nonce"], info["ticket"]["nonce"]);
    assert!(s.execute("cull.undoLast", &old).is_err());
    call(&mut s, "cull.undoLast", info["ticket"].clone());
    assert_eq!([flag(&s, a), flag(&s, b)], [Flag::None, Flag::None]);
    s.close_library().unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn durable_cull_failed_close_retains_writer_and_open_ticket() {
    let dir = crate::tests::TestDir::new("cull-recovery-failed-close");
    let (mut s, a, b) = durable_cull_pair(&dir);
    call(&mut s, "cull.commit", json!({"photo":a.0}));
    s.close_library().unwrap();
    drop(s);

    let mut s = Session::new().with_fs();
    s.open_library(&*dir, false).unwrap();
    let info = call(&mut s, "cull.undoLastInfo", json!({}));
    assert_eq!(info["available"], true);
    let old = info["ticket"].clone();
    assert!(s.cull_persistence_attached());
    // A blocked ancillary directory makes the close's checkpoint flush fail.
    // The successful-close retirement must not run in that case.
    let runs = dir.join("cull-runs");
    let held = dir.join("held-cull-runs");
    std::fs::rename(&runs, &held).unwrap();
    std::fs::write(&runs, b"blocked").unwrap();
    assert!(s.close_library().is_err());
    assert!(s.cull_persistence_attached());
    assert!(s.catalog.last_cull_receipt().is_some());
    assert_eq!([flag(&s, a), flag(&s, b)], [Flag::Pick, Flag::Reject]);
    std::fs::remove_file(&runs).unwrap();
    std::fs::rename(&held, &runs).unwrap();
    s.flush_cull().unwrap();
    assert_eq!(call(&mut s, "cull.undoLastInfo", json!({}))["ticket"], old);
    call(&mut s, "cull.undoLast", old);
    assert_eq!([flag(&s, a), flag(&s, b)], [Flag::None, Flag::None]);
    s.close_library().unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn durable_cull_scope_transition_cannot_aba_but_noop_preserves_ticket() {
    let dir = crate::tests::TestDir::new("cull-recovery-scope");
    let (mut s, a, b) = durable_cull_pair(&dir);
    call(&mut s, "cull.commit", json!({"photo":a.0}));
    s.close_library().unwrap();
    drop(s);

    let mut s = Session::new().with_fs();
    s.open_library(&*dir, false).unwrap();
    let info = call(&mut s, "cull.undoLastInfo", json!({}));
    assert_eq!(info["available"], true);
    let old = info["ticket"].clone();
    let previous = call(&mut s, "cull.state", json!({}))["scope"].clone();
    assert_eq!(call(&mut s, "cull.scope", json!({"scope":previous.clone()}))["scope"], previous);
    assert_eq!(call(&mut s, "cull.undoLastInfo", json!({}))["ticket"], old, "same-scope no-op preserves receipt");
    let different = if previous == "picks" { json!("all") } else { json!("picks") };
    assert_eq!(call(&mut s, "cull.scope", json!({"scope":different.clone()}))["scope"], different);
    assert_eq!(call(&mut s, "cull.undoLastInfo", json!({}))["available"], false);
    assert_eq!(call(&mut s, "cull.scope", json!({"scope":previous.clone()}))["scope"], previous);
    assert!(s.execute("cull.undoLast", &old).is_err());
    assert!(s.catalog.last_cull_receipt().is_none());
    assert_eq!([flag(&s, a), flag(&s, b)], [Flag::Pick, Flag::Reject]);
    s.flush_cull().unwrap();
    drop(s); // no closing catalog snapshot

    let mut s = Session::new().with_fs();
    s.open_library(&*dir, false).unwrap();
    assert_eq!(call(&mut s, "cull.state", json!({}))["scope"], previous);
    assert_eq!(call(&mut s, "cull.undoLastInfo", json!({}))["available"], false);
    assert_eq!([flag(&s, a), flag(&s, b)], [Flag::Pick, Flag::Reject]);
    s.close_library().unwrap();
}

// Use the actual persisted catalog and old Review ticket; never touch original files.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn recorded_subsecond_split_revokes_frozen_pair_scope_across_reopen() {
    use lightcraft_catalog::{CaptureProvenance, MediaKind};
    let dir = super::TestDir::new("precise-pair-cull-reopen");
    let (raw, jpeg, old_ticket, inverse);
    {
        let mut s = Session::new().with_fs();
        s.open_library(&*dir, false).unwrap();
        call(&mut s, "library.pairs", json!({"on":true}));
        raw = s.catalog.alloc_photo_id();
        jpeg = s.catalog.alloc_photo_id();
        let make = |id, name: &str, format, kind, flag, rating| {
            let date = "2016-05-14T10:00:00.123";
            let mut p = Photo::new(id, Source::File { path: format!("/nowhere/{name}") }, name, format, 6000, 4000, date);
            p.kind = kind;
            p.captured = Some(date.into());
            p.capture_provenance = CaptureProvenance::RecordedMetadata;
            p.flag = flag;
            p.rating = rating;
            p
        };
        s.commit(
            "Precise pair",
            Op::Batch {
                ops: vec![
                    Op::AddPhoto { photo: Box::new(make(raw, "SAME.NEF", "NEF", MediaKind::Raw, Flag::Reject, 4)) },
                    Op::AddPhoto { photo: Box::new(make(jpeg, "SAME.JPG", "JPEG", MediaKind::Image, Flag::Pick, 3)) },
                ],
            },
        )
        .unwrap();
        assert_eq!(s.catalog.companion_of(jpeg), Some(raw));
        let old = call(&mut s, "cull.start", json!({"sourceOnly":true}));
        assert_eq!(old["counts"]["photos"], 1);
        old_ticket = old["run"].clone();
        s.flush_cull().unwrap();
        s.commit(
            "Recorded timestamp correction",
            Op::capture_with_provenance(jpeg, Some("2016-05-14T10:00:00.956".into()), CaptureProvenance::RecordedMetadata),
        )
        .unwrap();
        inverse = s.undo.last().unwrap().op.clone();
        assert_eq!(s.catalog.companion_of(jpeg), None);
        assert_eq!(call(&mut s, "cull.state", json!({}))["active"], false);
        assert!(s.execute("cull.commit", &json!({"run":old_ticket,"photo":raw.0})).is_err());
        assert_exact_precise_pair_marks(&s, raw, jpeg);
        s.close_library().unwrap();
    }

    let mut s = Session::new().with_fs();
    s.open_library(&*dir, false).unwrap();
    assert_eq!(s.catalog.companion_of(jpeg), None);
    assert_eq!(call(&mut s, "cull.state", json!({}))["active"], false);
    assert!(s.execute("cull.commit", &json!({"run":old_ticket,"photo":raw.0})).is_err());
    assert_exact_precise_pair_marks(&s, raw, jpeg);
    let fresh = call(&mut s, "cull.start", json!({"sourceOnly":true,"restart":true}));
    assert_ne!(fresh["run"], old_ticket);
    assert_eq!(fresh["counts"]["photos"], 2);
    // Current-session replay of the exact returned inverse proves a refold does
    // not resurrect either old decision scope or rewrite the physical marks.
    s.commit("Restore precise timestamp", inverse).unwrap();
    assert_eq!(s.catalog.companion_of(jpeg), Some(raw));
    assert_eq!(call(&mut s, "cull.state", json!({}))["active"], false);
    for ticket in [old_ticket, fresh["run"].clone()] {
        assert!(s.execute("cull.commit", &json!({"run":ticket,"photo":raw.0})).is_err());
    }
    assert_exact_precise_pair_marks(&s, raw, jpeg);
    s.close_library().unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
fn assert_exact_precise_pair_marks(s: &Session, raw: PhotoId, jpeg: PhotoId) {
    assert_eq!(s.catalog.photo(raw).map(|p| (p.flag, p.rating, p.deleted)), Some((Flag::Reject, 4, false)));
    assert_eq!(s.catalog.photo(jpeg).map(|p| (p.flag, p.rating, p.deleted)), Some((Flag::Pick, 3, false)));
}

#[test]
fn rating_or_label_only_mixed_companions_protect_stage_ab_and_board_plans() {
    use lightcraft_catalog::{ColorLabel, LibrarySettings, MediaKind};
    for rating_only in [true, false] {
        let (mut s, [a, b, c, _]) = fixture();
        let raw = s.catalog.alloc_photo_id();
        let mut p = Photo::new(raw, Source::File { path: "/nowhere/IMG_0002.NEF".into() }, "IMG_0002.NEF", "NEF", 40, 30, "2026-05-01T10:00:01");
        p.kind = MediaKind::Raw;
        p.captured = Some("2026-05-01T10:00:01".into());
        s.catalog
            .apply(Op::Batch {
                ops: vec![
                    Op::SetLibrarySettings { settings: LibrarySettings { pairs: true, ..Default::default() } },
                    Op::AddPhoto { photo: Box::new(p) },
                ],
            })
            .unwrap();
        assert_eq!(s.catalog.companion_of(b), Some(raw));
        let state = call(&mut s, "cull.start", json!({"ids":[a.0,b.0,c.0],"observedOnly":false}));
        let old_plan = serde_json::to_value(s.cull_run.as_ref().unwrap().plan(&s.catalog).unwrap()).unwrap();
        let rejects = state["plan"]["rejected"].as_array().unwrap();
        assert_eq!(rejects.len(), 2);
        assert!(rejects.contains(&json!(raw.0)) && rejects.contains(&json!(c.0)));
        let view = board_window(&mut s, &state, Some(0), Some(6));
        let chosen = window_choice(&mut s, &state, &view, false, a);
        let seen = call(&mut s, "cull.boardSeen", window_seen_args(&state, &chosen, false, 0));
        let old_row = window_commit_args(&state, &seen, false, 0);
        // Aggregate exposure Flag is unchanged; this is independent file
        // evidence, and a prior Board paint or staged plan cannot authorize
        // an implicit overwrite after it arrives.
        s.commit(
            "Independent JPEG mark",
            if rating_only { Op::SetRating { id: b, rating: 4 } } else { Op::SetLabel { id: b, label: Some(ColorLabel::Blue) } },
        )
        .unwrap();
        assert_eq!(crate::cull_run::mark(&s.catalog, raw.0), lightcraft_cull::run::Mark::None);
        let next = board_window(&mut s, &state, None, None);
        assert_ne!(next["window"], seen["window"]);
        assert_eq!(current_row(&next, 0)["keep"], current_row(&seen, 0)["keep"]);
        assert_eq!(current_row(&next, 0)["onScreen"], false);
        forbid(&mut s, "cull.boardCommitRow", &old_row);
        forbid(&mut s, "cull.commit", &json!({"photo":a.0,"expectedPlan":old_plan}));
        let current = call(&mut s, "cull.state", json!({}));
        assert_eq!(current["plan"]["rejected"], json!([c.0]));
        assert_eq!(current["plan"]["leftOut"], json!([raw.0]));
        let ab = s.cull_run.as_ref().unwrap().plan_for(&s.catalog, c.0).unwrap();
        assert!(ab.left_out.contains(&raw.0));
        assert!(!ab.reject.contains(&raw.0));
        let unchanged = |s: &Session| {
            assert_eq!([flag(s, raw), flag(s, b)], [Flag::None; 2]);
            assert_eq!(s.catalog.photo(raw).unwrap().rating, 0);
            assert_eq!(s.catalog.photo(b).unwrap().rating, if rating_only { 4 } else { 0 });
            assert_eq!(s.catalog.photo(raw).unwrap().label, None);
            assert_eq!(s.catalog.photo(b).unwrap().label, if rating_only { None } else { Some(ColorLabel::Blue) });
        };
        unchanged(&s);
        // Even an explicit Board keep choice isn't the staged physical-file
        // scope; no confirmed keep may imply a rejection here.
        let chosen = window_choice(&mut s, &state, &next, false, raw);
        let seen = call(&mut s, "cull.boardSeen", window_seen_args(&state, &chosen, false, 0));
        let n = s.commits();
        let result = call(&mut s, "cull.boardCommitRow", window_commit_args(&state, &seen, false, 0));
        assert_eq!(result["leftAlone"], json!([0]));
        assert_eq!(s.commits(), n);
        unchanged(&s);
        assert_eq!([flag(&s, a), flag(&s, c)], [Flag::None; 2]);
        let view = board_window(&mut s, &state, None, None);
        let chosen = window_choice(&mut s, &state, &view, false, a);
        let seen = call(&mut s, "cull.boardSeen", window_seen_args(&state, &chosen, false, 0));
        call(&mut s, "cull.boardCommitRow", window_commit_args(&state, &seen, false, 0));
        assert_eq!([flag(&s, a), flag(&s, c)], [Flag::Pick, Flag::Reject]);
        unchanged(&s);
        call(&mut s, "edit.undo", json!({}));
        assert_eq!([flag(&s, a), flag(&s, c)], [Flag::None; 2]);
        unchanged(&s);
        call(&mut s, "cull.start", json!({"ids":[a.0,b.0,c.0],"restart":true,"observedOnly":false}));
        call(&mut s, "cull.go", json!({"photo":a.0}));
        let plan = serde_json::to_value(s.cull_run.as_ref().unwrap().plan(&s.catalog).unwrap()).unwrap();
        call(&mut s, "cull.commit", json!({"photo":a.0,"expectedPlan":plan}));
        assert_eq!([flag(&s, a), flag(&s, c)], [Flag::Pick, Flag::Reject]);
        unchanged(&s);
        call(&mut s, "edit.undo", json!({}));
        assert_eq!([flag(&s, a), flag(&s, c)], [Flag::None; 2]);
        unchanged(&s);
        call(&mut s, "cull.start", json!({"ids":[a.0,b.0,c.0],"restart":true,"observedOnly":false}));
        let plan = serde_json::to_value(s.cull_run.as_ref().unwrap().plan_for(&s.catalog, c.0).unwrap()).unwrap();
        call(&mut s, "cull.keep", json!({"right":c.0,"expectedPlan":plan}));
        assert_eq!([flag(&s, a), flag(&s, c)], [Flag::Reject, Flag::Pick]);
        unchanged(&s);
        call(&mut s, "edit.undo", json!({}));
        assert_eq!([flag(&s, a), flag(&s, c)], [Flag::None; 2]);
        unchanged(&s);
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn observed_mixed_peer_is_not_a_taste_loser_and_keep_marks_recover_cold() {
    use lightcraft_catalog::{LibrarySettings, MediaKind};
    let dir = super::TestDir::new("observed-mixed-peer");
    let media = dir.join("authored");
    std::fs::create_dir_all(&media).unwrap();
    let mut s = Session::new().with_fs();
    let lib_path = dir.join("catalog");
    s.open_library(&lib_path, false).unwrap();
    call(&mut s, "library.xmpPreferences", json!({"autoWrite":false}));
    let (w, h) = (1728usize, 1152usize);
    let scene = lightcraft_scenes::render_srgb_linear(lightcraft_scenes::Kind::MistyForest, 17, w, h);
    let add_file = |s: &mut Session, name: &str, kind: MediaKind, format: &str, time: &str, bytes: &[u8]| {
        let path = media.join(name);
        std::fs::write(&path, bytes).unwrap();
        let id = s.catalog.alloc_photo_id();
        let mut p = Photo::new(id, Source::File { path: path.to_string_lossy().into_owned() }, name, format, w as u32, h as u32, time);
        p.kind = kind;
        p.captured = Some(time.into());
        s.commit("Authored fixture", Op::AddPhoto { photo: Box::new(p) }).unwrap();
        id
    };
    let image = MediaKind::Image;
    let a = add_file(&mut s, "A.JPG", image, "JPEG", "2026-05-01T10:00:00", &lightcraft_preview::encode_jpeg(&scene.clone().to_srgb8()).unwrap());
    let data: Vec<u16> = (0..w * h).map(|i| 256 + ((i % w * 13 + i / w * 7 + (i % w / 32) * 127) % 15000) as u16).collect();
    let dng = crate::tests_xmp::synthetic_dng_of(w, h, "RGGB", data, None, Default::default());
    let raw = add_file(&mut s, "B.DNG", MediaKind::Raw, "DNG", "2026-05-01T10:00:01", &dng);
    let jpeg = add_file(
        &mut s,
        "B.JPG",
        image,
        "JPEG",
        "2026-05-01T10:00:01",
        &lightcraft_preview::encode_jpeg(&lightcraft_raster::blur::gaussian(&scene, 5.0).to_srgb8()).unwrap(),
    );
    let c = add_file(
        &mut s,
        "C.JPG",
        image,
        "JPEG",
        "2026-05-01T10:00:02",
        &lightcraft_preview::encode_jpeg(&lightcraft_raster::blur::gaussian(&scene, 9.0).to_srgb8()).unwrap(),
    );
    s.commit("Link exposure files", Op::SetLibrarySettings { settings: LibrarySettings { pairs: true, ..Default::default() } }).unwrap();
    assert_eq!(s.catalog.companion_of(jpeg), Some(raw));
    let state = call(&mut s, "cull.start", json!({"ids":[a.0,raw.0,jpeg.0,c.0],"observedOnly":true}));
    call(&mut s, "cull.go", json!({"photo":a.0}));
    let leads = [a, raw, c];
    await_pictures(&mut s, &leads);
    for id in leads {
        ack(&mut s, id, &state);
    }
    let traits: Vec<_> = leads.iter().map(|id| s.cull_traits(*id).unwrap()).collect();
    let _ = s.cull_taste_inputs(a, &leads, traits.clone(), vec![0, 1, 2]);
    let ordinary = s.cull_run.as_ref().unwrap().plan(&s.catalog).unwrap();
    let valid = s.cull_lesson(&ordinary, true).expect("actual presented and measured ordinary frames can teach");
    assert_eq!(valid.frames.len(), 3);
    let before_report = serde_json::to_value(s.cull_taste.report()).unwrap();
    s.commit("Independent JPEG rating", Op::SetRating { id: jpeg, rating: 4 }).unwrap();
    let state = call(&mut s, "cull.state", json!({}));
    assert_eq!(state["photo"], a.0);
    assert!(leads.iter().all(|id| s.cull_seen_decision(*id)));
    let _ = s.cull_taste_inputs(a, &leads, traits, vec![0, 1, 2]);
    let plan = s.cull_run.as_ref().unwrap().plan(&s.catalog).unwrap();
    assert!(plan.left_out.contains(&raw.0));
    assert!(s.cull_lesson(&plan, true).is_none(), "observed protected peer is not a negative Taste example");
    let p = json!({"photo":a.0,"run":state["run"],"libraryGeneration":state["libraryGeneration"],"requireDecisionQuality":true,"expectedPlan":plan});
    call(&mut s, "cull.commit", p.clone());
    assert_eq!([flag(&s, a), flag(&s, raw), flag(&s, jpeg), flag(&s, c)], [Flag::Pick, Flag::None, Flag::None, Flag::Reject]);
    assert_eq!(s.catalog.photo(jpeg).unwrap().rating, 4);
    let seq = s.commits();
    assert!(!s.cull_taste.take_back(seq), "no pending learned lesson");
    call(&mut s, "edit.undo", json!({}));
    assert_eq!([flag(&s, a), flag(&s, raw), flag(&s, jpeg), flag(&s, c)], [Flag::None; 4]);
    assert_eq!(s.catalog.photo(jpeg).unwrap().rating, 4);
    assert_eq!(serde_json::to_value(s.cull_taste.report()).unwrap(), before_report);
    // A fresh actual observed run can persist the mark-only receipt and
    // restore only its chosen ordinary files on cold reopen.
    let state = call(&mut s, "cull.start", json!({"ids":[a.0,raw.0,jpeg.0,c.0],"observedOnly":true,"restart":true}));
    call(&mut s, "cull.go", json!({"photo":a.0}));
    await_pictures(&mut s, &leads);
    for id in leads {
        ack(&mut s, id, &state);
    }
    let plan = s.cull_run.as_ref().unwrap().plan(&s.catalog).unwrap();
    call(
        &mut s,
        "cull.commit",
        json!({"photo":a.0,"run":state["run"],"libraryGeneration":state["libraryGeneration"],"requireDecisionQuality":true,"expectedPlan":plan}),
    );
    assert_eq!([flag(&s, a), flag(&s, raw), flag(&s, jpeg), flag(&s, c)], [Flag::Pick, Flag::None, Flag::None, Flag::Reject]);
    s.close_library().unwrap();
    drop(s);
    let mut s = Session::new().with_fs();
    s.open_library(&lib_path, false).unwrap();
    assert_eq!(serde_json::to_value(s.cull_taste.report()).unwrap(), before_report);
    let ticket = call(&mut s, "cull.undoLastInfo", json!({}));
    assert_eq!(ticket["available"], true);
    assert_eq!(ticket["marks"], 2);
    call(&mut s, "cull.undoLast", ticket["ticket"].clone());
    assert_eq!([flag(&s, a), flag(&s, raw), flag(&s, jpeg), flag(&s, c)], [Flag::None; 4]);
    assert_eq!(s.catalog.photo(jpeg).unwrap().rating, 4);
    s.close_library().unwrap();
}

fn exposure_variant_photos(canon: bool) -> [Photo; 3] {
    std::array::from_fn(|i| {
        let name = format!("IMG_{:04}.CR3", 9814 + i);
        let times = if canon {
            ["2023-09-13T07:07:46.330-05:00", "2023-09-13T07:07:46.650-05:00", "2023-09-13T07:07:46.840-05:00"]
        } else {
            ["2021-11-20T14:17:52.121", "2021-11-20T14:17:52.251", "2021-11-20T14:17:52.381"]
        };
        let mut p = Photo::new(PhotoId(i as u64 + 1), Source::File { path: format!("/nowhere/{name}") }, &name, "CR3", 4000, 6000, times[i]);
        p.kind = lightcraft_catalog::MediaKind::Raw;
        p.captured = Some(times[i].into());
        p.capture_provenance = lightcraft_catalog::CaptureProvenance::RecordedMetadata;
        p.meta.make = "Camera".into();
        p.meta.camera = "Camera example".into();
        p.meta.serial_number = "test body".into();
        p.meta.focal_mm = Some(33.);
        p.meta.flash = Some(false);
        p.meta.iso = Some(if canon { 100 } else { 200 });
        p.meta.aperture = Some(if canon { 11. } else { 2.8 });
        p.meta.exposure_time = Some(if canon { [0.2, 0.05, 0.8][i] } else { [1. / 6400., 1. / 3200., 1. / 1600.][i] });
        p.meta.shutter = lightcraft_meta::format_exposure_time(p.meta.exposure_time.unwrap()).unwrap();
        p.meta.exposure_bias = Some(if canon { 0. } else { [-1.66, -0.66, 0.33][i] });
        p
    })
}

fn exposure_variant_catalog(photos: [Photo; 3]) -> (Session, [PhotoId; 3]) {
    let mut s = Session::new();
    let ids = photos.map(|mut p| {
        p.id = s.catalog.alloc_photo_id();
        let id = p.id;
        s.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
        id
    });
    (s, ids)
}

#[test]
fn exposure_variation_keeps_only_explicit_choice_without_reclassifying_the_burst() {
    let (mut s, ids) = exposure_variant_catalog(exposure_variant_photos(true));
    let state = call(&mut s, "cull.start", json!({"ids":ids.map(|id|id.0)}));
    assert_eq!(state["why"], "burst");
    for id in ids {
        let cull = s.cull_run.as_ref().unwrap();
        let plan = cull.plan_for(&s.catalog, id.0).unwrap();
        let siblings: Vec<_> = ids.iter().filter(|&&p| p != id).map(|p| p.0).collect();
        assert!(plan.exposure_variation);
        assert!(plan.reject.is_empty() && plan.exposures.is_empty());
        assert_eq!(plan.left_out, siblings);
        let state = call(&mut s, "cull.go", json!({"photo":id.0}));
        assert_eq!(state["plan"]["exposureVariation"], true);
        assert_eq!(state["plan"]["rejected"], json!([]));
        assert_eq!(state["plan"]["exposures"], json!([]));
    }
    s.cull_recommend(ids[0], Some(ids[1]));
    assert!(s.cull_run.as_ref().unwrap().run().best(0).is_none());
    let result = call(&mut s, "cull.commit", json!({"photo":ids[2].0}));
    assert_eq!(result["rejected"], json!([]));
    assert_eq!(result["exposureVariation"], true);
    assert_eq!(ids.map(|id| flag(&s, id)), [Flag::None, Flag::None, Flag::Pick]);
    call(&mut s, "edit.undo", json!({}));
    assert_eq!(ids.map(|id| flag(&s, id)), [Flag::None; 3]);
}

#[test]
fn known_compensation_bracket_keeps_all_exposures_unchanged() {
    let (mut s, ids) = exposure_variant_catalog(exposure_variant_photos(false));
    let state = call(&mut s, "cull.start", json!({"ids":ids.map(|id|id.0)}));
    assert_eq!(state["why"], "bracket");
    assert_eq!(state["plan"]["rejected"], json!([]));
    assert_eq!(state["plan"]["exposures"].as_array().unwrap().len(), 2);
    assert_ne!(state["plan"]["exposureVariation"], true);
}

#[test]
fn exposure_variation_legacy_and_continuous_board_keep_selected_only() {
    for continuous in [false, true] {
        let (mut s, ids) = exposure_variant_catalog(exposure_variant_photos(true));
        let state = call(&mut s, "cull.start", json!({"ids":ids.map(|id|id.0)}));
        if continuous {
            let view = board_window(&mut s, &state, Some(0), Some(2));
            assert_eq!(current_row(&view, 0)["exposureVariation"], true);
            let chosen = window_choice(&mut s, &state, &view, false, ids[1]);
            let seen = call(&mut s, "cull.boardSeen", window_seen_args(&state, &chosen, false, 0));
            let args = window_commit_args(&state, &seen, false, 0);
            call(&mut s, "cull.boardCommitRow", args);
        } else {
            let view = call(&mut s, "cull.board", json!({"rows":2}));
            assert_eq!(view["rows"][0]["exposureVariation"], true);
            call(&mut s, "cull.boardSeen", json!({"stop":0,"frames":ids.map(|id|id.0)}));
            call(&mut s, "cull.boardCommit", json!({"rows":[{"stop":0,"keep":[ids[1].0]}]}));
        }
        assert_eq!(ids.map(|id| flag(&s, id)), [Flag::None, Flag::Pick, Flag::None]);
        call(&mut s, "edit.undo", json!({}));
        assert_eq!(ids.map(|id| flag(&s, id)), [Flag::None; 3]);
    }
}

#[test]
fn exposure_variation_metadata_retirement_cannot_turn_old_keep_into_bulk_reject() {
    let (mut s, ids) = exposure_variant_catalog(exposure_variant_photos(true));
    let state = call(&mut s, "cull.start", json!({"ids":ids.map(|id|id.0)}));
    let view = board_window(&mut s, &state, Some(0), Some(2));
    let chosen = window_choice(&mut s, &state, &view, false, ids[1]);
    let seen = call(&mut s, "cull.boardSeen", window_seen_args(&state, &chosen, false, 0));
    let old = window_commit_args(&state, &seen, false, 0);
    let mut meta = s.catalog.photo(ids[1]).unwrap().meta.clone();
    meta.exposure_time = Some(0.2);
    s.commit("metadata", Op::SetMeta { id: ids[1], meta: Box::new(meta) }).unwrap();
    assert!(s.execute("cull.boardCommitRow", &old).is_err());
    assert_eq!(ids.map(|id| flag(&s, id)), [Flag::None; 3]);
    // During this exact open sitting, formerly protected siblings remain
    // protected even if the metadata evidence no longer establishes variation.
    assert!(s.cull_run.as_ref().unwrap().plan_for(&s.catalog, ids[0].0).unwrap().reject.is_empty());
}

#[test]
fn exposure_variation_manual_join_and_explicit_reject_keep_existing_authority() {
    use lightcraft_catalog::StopHint;
    let mut photos = exposure_variant_photos(true);
    photos[1].stop_hint = StopHint::Join;
    let (mut s, ids) = exposure_variant_catalog(photos);
    call(&mut s, "cull.start", json!({"ids":ids.map(|id|id.0)}));
    assert!(!s.cull_run.as_ref().unwrap().plan_for(&s.catalog, ids[0].0).unwrap().exposure_variation);
    let (mut s, ids) = exposure_variant_catalog(exposure_variant_photos(true));
    call(&mut s, "cull.start", json!({"ids":ids.map(|id|id.0)}));
    call(&mut s, "cull.reject", json!({"photo":ids[0].0}));
    assert_eq!(ids.map(|id| flag(&s, id)), [Flag::Reject, Flag::None, Flag::None]);
}

#[test]
fn exposure_variation_linked_raw_jpeg_keep_and_undo_exact_physical_marks() {
    use lightcraft_catalog::{LibrarySettings, MediaKind};
    let (mut s, ids) = exposure_variant_catalog(exposure_variant_photos(true));
    s.catalog.apply(Op::SetLibrarySettings { settings: LibrarySettings { pairs: true, ..Default::default() } }).unwrap();
    let jpeg: [PhotoId; 3] = std::array::from_fn(|i| {
        let id = s.catalog.alloc_photo_id();
        let raw = s.catalog.photo(ids[i]).unwrap();
        let name = format!("IMG_{:04}.JPG", 9814 + i);
        let when = raw.captured.as_deref().unwrap();
        let mut p = Photo::new(id, Source::File { path: format!("/nowhere/{name}") }, &name, "JPEG", 4000, 6000, when);
        p.kind = MediaKind::Image;
        p.captured = raw.captured.clone();
        p.capture_provenance = raw.capture_provenance;
        p.meta = raw.meta.clone();
        s.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
        assert_eq!(s.catalog.companion_of(id), Some(ids[i]));
        id
    });
    let state = call(&mut s, "cull.start", json!({"ids":ids.map(|id|id.0)}));
    assert_eq!(state["counts"]["photos"], 3);
    assert_eq!(state["plan"]["exposureVariation"], true);
    call(&mut s, "cull.commit", json!({"photo":ids[0].0}));
    assert_eq!(ids.map(|id| flag(&s, id)), [Flag::Pick, Flag::None, Flag::None]);
    assert_eq!(jpeg.map(|id| flag(&s, id)), [Flag::Pick, Flag::None, Flag::None]);
    call(&mut s, "edit.undo", json!({}));
    assert_eq!(ids.map(|id| flag(&s, id)), [Flag::None; 3]);
    assert_eq!(jpeg.map(|id| flag(&s, id)), [Flag::None; 3]);
}

#[test]
fn exposure_variation_preserves_siblings_left_open_in_a_restricted_sitting() {
    let (mut s, ids) = exposure_variant_catalog(exposure_variant_photos(true));
    let state = call(&mut s, "cull.start", json!({"ids":[ids[0].0,ids[1].0]}));
    assert_eq!(state["plan"]["rejected"], json!([]));
    assert_eq!(state["plan"]["exposureVariation"], true);
    call(&mut s, "cull.commit", json!({"photo":ids[0].0}));
    assert_eq!(ids.map(|id| flag(&s, id)), [Flag::Pick, Flag::None, Flag::None]);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn exposure_variation_freshly_recomputed_on_cold_resume_and_exact_marks_persist() {
    let dir = super::TestDir::new("exposure-variation-cold");
    let root = &*dir;
    let ids;
    {
        let mut s = Session::new().with_fs();
        s.open_library(root, false).unwrap();
        ids = exposure_variant_photos(true).map(|mut p| {
            p.id = s.catalog.alloc_photo_id();
            let id = p.id;
            s.commit("fixture", Op::AddPhoto { photo: Box::new(p) }).unwrap();
            id
        });
        s.persist().unwrap();
        call(&mut s, "cull.start", json!({"ids":ids.map(|id|id.0)}));
        assert_eq!(call(&mut s, "cull.go", json!({"photo":ids[1].0}))["plan"]["exposureVariation"], true);
        s.close_library().unwrap();
        s.release_library_lock();
    }
    {
        let mut s = Session::new().with_fs();
        s.open_library(root, false).unwrap();
        let state = call(&mut s, "cull.state", json!({}));
        assert_eq!(state["photo"], ids[1].0);
        assert_eq!(state["plan"]["exposureVariation"], true);
        call(&mut s, "cull.commit", json!({"photo":ids[1].0}));
        assert_eq!(ids.map(|id| flag(&s, id)), [Flag::None, Flag::Pick, Flag::None]);
        s.close_library().unwrap();
        s.release_library_lock();
    }
    let mut s = Session::new().with_fs();
    s.open_library(root, false).unwrap();
    assert_eq!(ids.map(|id| flag(&s, id)), [Flag::None, Flag::Pick, Flag::None]);
    s.close_library().unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
fn cold_exposure_session(dir: &std::path::Path, ordinary: bool) -> (Session, [PhotoId; 3]) {
    let mut s = Session::new().with_fs();
    s.open_library(dir, false).unwrap();
    let ids = exposure_variant_photos(true).map(|mut p| {
        p.id = s.catalog.alloc_photo_id();
        if ordinary {
            p.meta.exposure_time = Some(0.2);
            p.meta.shutter = "1/5".into();
            // Authored fixture token only: no original file contents are
            // read or hashed. Mirror the existing preview-only operation.
            p.file_size = 1234;
            p.content_hash = Some("authored-fixture-content-token".into());
        }
        let id = p.id;
        s.commit("fixture", Op::AddPhoto { photo: Box::new(p) }).unwrap();
        id
    });
    s.persist().unwrap();
    s.flush_log().unwrap();
    call(&mut s, "cull.start", json!({"ids":ids.map(|id|id.0)}));
    s.flush_cull().unwrap();
    (s, ids)
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn exposure_guard_survives_metadata_edit_cold_reopen_and_old_ab_and_board_authority_is_refused() {
    let dir = super::TestDir::new("exposure-guard-cold-edit");
    let (mut s, ids) = cold_exposure_session(&dir, false);
    let state = call(&mut s, "cull.state", json!({}));
    assert_eq!(state["plan"]["exposureVariation"], true);
    let old_plan = json!(s.cull_run.as_ref().unwrap().plan_for(&s.catalog, ids[1].0).unwrap());
    let view = board_window(&mut s, &state, Some(0), Some(2));
    let chosen = window_choice(&mut s, &state, &view, false, ids[1]);
    let seen = call(&mut s, "cull.boardSeen", window_seen_args(&state, &chosen, false, 0));
    let old_board = window_commit_args(&state, &seen, false, 0);
    // Change the authoritative shutter display only: the old exact tag now contradicts it.
    let mut meta = s.catalog.photo(ids[1]).unwrap().meta.clone();
    meta.shutter = "1/5".into();
    s.commit("shutter edit", Op::SetMeta { id: ids[1], meta: Box::new(meta) }).unwrap();
    assert_eq!(call(&mut s, "cull.state", json!({}))["plan"]["exposureProtectionUncertain"], true);
    s.close_library().unwrap();
    drop(s);
    let mut s = Session::new().with_fs();
    s.open_library(&*dir, false).unwrap();
    let state = call(&mut s, "cull.state", json!({}));
    assert_eq!(state["why"], "burst");
    assert_eq!(state["plan"]["exposureProtectionUncertain"], true);
    assert_eq!(state["plan"]["rejected"], json!([]));
    assert!(s.execute("cull.keep", &json!({"left":ids[1].0,"expectedPlan":old_plan})).is_err());
    // Deliberately reacquire the same board row. Rebind only the public
    // run and library generation, never the stale protected opening ticket.
    let view = board_window(&mut s, &state, Some(0), Some(2));
    let chosen = window_choice(&mut s, &state, &view, false, ids[1]);
    let seen = call(&mut s, "cull.boardSeen", window_seen_args(&state, &chosen, false, 0));
    let mut old = old_board;
    old["run"] = state["run"].clone();
    old["libraryGeneration"] = state["libraryGeneration"].clone();
    old["window"] = seen["window"].clone(); // same-looking row is not authority
    assert!(s.execute("cull.boardCommitRow", &old).is_err());
    assert_eq!(ids.map(|id| flag(&s, id)), [Flag::None; 3]);
    let new_plan = json!(s.cull_run.as_ref().unwrap().plan_for(&s.catalog, ids[1].0).unwrap());
    assert_ne!(old_plan.get("protectionTicket"), new_plan.get("protectionTicket"));
    let result = call(&mut s, "cull.keep", json!({"left":ids[1].0,"expectedPlan":new_plan}));
    assert_eq!(result["rejected"], json!([]));
    assert_eq!(ids.map(|id| flag(&s, id)), [Flag::None, Flag::Pick, Flag::None]);
    s.close_library().unwrap();
    drop(s);
    let mut s = Session::new().with_fs();
    s.open_library(&*dir, false).unwrap();
    let info = call(&mut s, "cull.undoLastInfo", json!({}));
    assert_eq!(info["available"], true);
    let undo = info["ticket"].clone();
    call(&mut s, "cull.undoLast", undo.clone());
    assert!(s.execute("cull.undoLast", &undo).is_err());
    assert_eq!(ids.map(|id| flag(&s, id)), [Flag::None; 3]);
    s.close_library().unwrap();
    drop(s);
    let mut s = Session::new().with_fs();
    s.open_library(&*dir, false).unwrap();
    assert_eq!(ids.map(|id| flag(&s, id)), [Flag::None; 3]);
    assert_eq!(call(&mut s, "cull.undoLastInfo", json!({}))["available"], false);
    s.close_library().unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn trusted_ordinary_cold_triplet_retains_bulk_reject_but_missing_or_stale_guard_fails_closed() {
    for mode in ["trusted", "missing", "behind", "ahead", "mixed", "overlarge", "wrong_members", "version"] {
        let dir = super::TestDir::new("exposure-ordinary-cold-envelope");
        let (mut s, ids) = cold_exposure_session(&dir, true);
        let run = call(&mut s, "cull.state", json!({}))["run"].as_u64().unwrap();
        let mut meta = s.catalog.photo(ids[0]).unwrap().meta.clone();
        meta.title = "benign catalog metadata edit".into();
        s.commit("benign metadata", Op::SetMeta { id: ids[0], meta: Box::new(meta) }).unwrap();
        let p = s.catalog.photo(ids[0]).unwrap().clone();
        s.apply_system(Op::SetContent {
            id: p.id,
            width: p.width,
            height: p.height,
            file_size: p.file_size,
            content_hash: p.content_hash.clone(),
            preview_only: p.preview_only.clone(),
            preview_checked: "authored-preview-refresh".into(),
        })
        .unwrap();
        call(&mut s, "cull.state", json!({}));
        s.close_library().unwrap();
        drop(s);
        let path = dir.join("cull-runs").join(format!("run-{run}.state.json"));
        if mode != "trusted" {
            let mut checkpoint: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            match mode {
                "missing" => {
                    checkpoint.as_object_mut().unwrap().remove("exposure_guards");
                }
                "behind" => {
                    checkpoint["catalog_sequence"] = json!(checkpoint["catalog_sequence"].as_u64().unwrap() - 1);
                }
                "ahead" => {
                    checkpoint["catalog_sequence"] = json!(checkpoint["catalog_sequence"].as_u64().unwrap() + 1);
                }
                "mixed" => {
                    checkpoint["partition_epoch"] = json!(checkpoint["partition_epoch"].as_u64().unwrap() + 1);
                }
                "overlarge" => {
                    checkpoint["exposure_guards"]["trios"] = json!(vec![[ids[0].0, ids[1].0, ids[2].0]; 4097]);
                }
                "wrong_members" => {
                    checkpoint["exposure_guards"]["trios"] = json!([[ids[0].0, ids[1].0, u64::MAX]]);
                }
                "version" => {
                    checkpoint["exposure_guards"]["version"] = json!(255);
                }
                _ => panic!("unknown checkpoint fixture mode: {mode}"),
            }
            lightcraft_catalog::safe_file::write_atomic(&path, &serde_json::to_vec(&checkpoint).unwrap()).unwrap();
        }
        let mut s = Session::new().with_fs();
        s.open_library(&*dir, false).unwrap();
        let state = call(&mut s, "cull.state", json!({}));
        assert_eq!(state["why"], "burst");
        if mode == "trusted" {
            assert_eq!(state["plan"]["rejected"].as_array().unwrap().len(), 2);
            assert_ne!(state["plan"]["exposureVariation"], true);
        } else {
            assert_eq!(state["plan"]["rejected"], json!([]), "{mode}");
            assert_eq!(state["plan"]["exposureProtectionUncertain"], true, "{mode}");
            // Both real row commit routes preserve open siblings; no guessing
            // from absent authority. Explicit new sitting can re-evaluate.
            let before = ids.map(|id| flag(&s, id));
            assert_eq!(before, [Flag::None; 3]);
            call(&mut s, "cull.start", json!({"ids":ids.map(|id|id.0),"restart":true}));
            assert_eq!(call(&mut s, "cull.state", json!({}))["plan"]["rejected"].as_array().unwrap().len(), 2);
        }
        s.close_library().unwrap();
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn saved_uncertain_guard_applies_to_both_board_routes_and_multiple_explicit_keeps() {
    for continuous in [false, true] {
        let dir = super::TestDir::new("exposure-cold-board");
        let (mut s, ids) = cold_exposure_session(&dir, false);
        call(&mut s, "cull.state", json!({}));
        let mut meta = s.catalog.photo(ids[1]).unwrap().meta.clone();
        meta.shutter = "1/5".into();
        s.commit("changed shutter", Op::SetMeta { id: ids[1], meta: Box::new(meta) }).unwrap();
        s.close_library().unwrap();
        drop(s);
        let mut s = Session::new().with_fs();
        s.open_library(&*dir, false).unwrap();
        let state = call(&mut s, "cull.state", json!({}));
        if continuous {
            let view = board_window(&mut s, &state, Some(0), Some(2));
            assert_eq!(current_row(&view, 0)["exposureProtectionUncertain"], true);
            let a = window_choice(&mut s, &state, &view, false, ids[0]);
            let b = call(&mut s, "cull.boardToggle", window_context(&state, &a, false, json!({"photo":ids[2].0})));
            let seen = call(&mut s, "cull.boardSeen", window_seen_args(&state, &b, false, 0));
            call(&mut s, "cull.boardCommitRow", window_commit_args(&state, &seen, false, 0));
        } else {
            let view = call(&mut s, "cull.board", json!({"rows":2}));
            assert_eq!(view["rows"][0]["exposureProtectionUncertain"], true);
            call(&mut s, "cull.boardSeen", json!({"stop":0,"frames":ids.map(|id|id.0)}));
            call(&mut s, "cull.boardCommit", json!({"rows":[{"stop":0,"keep":[ids[0].0,ids[2].0]}]}));
        }
        assert_eq!(ids.map(|id| flag(&s, id)), [Flag::Pick, Flag::None, Flag::Pick]);
        s.close_library().unwrap();
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn same_measured_guard_across_native_reopen_needs_fresh_protected_ab_ticket() {
    let dir = super::TestDir::new("exposure-same-guard-opening");
    let (mut s, ids) = cold_exposure_session(&dir, false);
    let old = json!(s.cull_run.as_ref().unwrap().plan_for(&s.catalog, ids[1].0).unwrap());
    assert_eq!(old["exposureVariation"], true);
    s.close_library().unwrap();
    drop(s);
    let mut s = Session::new().with_fs();
    s.open_library(&*dir, false).unwrap();
    let current = json!(s.cull_run.as_ref().unwrap().plan_for(&s.catalog, ids[1].0).unwrap());
    assert_eq!(current["reject"], old["reject"]);
    assert_eq!(current["leftOut"], old["leftOut"]);
    assert_eq!(current["exposureVariation"], old["exposureVariation"]);
    assert_ne!(old["protectionTicket"], current["protectionTicket"]);
    assert!(s.execute("cull.keep", &json!({"left":ids[1].0,"expectedPlan":old})).is_err());
    assert_eq!(ids.map(|id| flag(&s, id)), [Flag::None; 3]);
    call(&mut s, "cull.keep", json!({"left":ids[1].0,"expectedPlan":current}));
    assert_eq!(ids.map(|id| flag(&s, id)), [Flag::None, Flag::Pick, Flag::None]);
    s.close_library().unwrap();
}

#[test]
fn structure_undo_redo_cannot_erase_previous_guard_after_metadata_loss() {
    let (mut s, ids) = exposure_variant_catalog(exposure_variant_photos(true));
    call(&mut s, "cull.start", json!({"ids":ids.map(|id|id.0)}));
    assert_eq!(call(&mut s, "cull.state", json!({}))["plan"]["exposureVariation"], true);
    let mut meta = s.catalog.photo(ids[1]).unwrap().meta.clone();
    meta.shutter = "1/5".into();
    s.commit("changed shutter", Op::SetMeta { id: ids[1], meta: Box::new(meta) }).unwrap();
    // The manual split explicitly replaces grouping; Undo restores the prior
    // automatic triplet, but its old guard evidence cannot be silently lost.
    call(&mut s, "cull.go", json!({"photo":ids[1].0}));
    call(&mut s, "cull.splitStack", json!({"photo":ids[1].0}));
    call(&mut s, "edit.undo", json!({}));
    let state = call(&mut s, "cull.go", json!({"photo":ids[0].0}));
    assert_eq!(state["why"], "burst");
    assert_eq!(state["plan"]["exposureProtectionUncertain"], true);
    assert_eq!(state["plan"]["rejected"], json!([]));
    call(&mut s, "edit.redo", json!({}));
    call(&mut s, "edit.undo", json!({}));
    let state = call(&mut s, "cull.go", json!({"photo":ids[0].0}));
    assert_eq!(state["plan"]["rejected"], json!([]));
    assert_eq!(ids.map(|id| flag(&s, id)), [Flag::None; 3]);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn exposure_guard_durable_undo_restores_independent_mixed_physical_companions() {
    use lightcraft_catalog::{LibrarySettings, MediaKind};
    let dir = super::TestDir::new("exposure-genuine-mixed-undo");
    let mut s = Session::new().with_fs();
    s.open_library(&*dir, false).unwrap();
    s.commit("linked", Op::SetLibrarySettings { settings: LibrarySettings { pairs: true, ..Default::default() } }).unwrap();
    let mut raw = [PhotoId(0); 3];
    let mut jpeg = [PhotoId(0); 3];
    for (i, mut p) in exposure_variant_photos(true).into_iter().enumerate() {
        p.id = s.catalog.alloc_photo_id();
        raw[i] = p.id;
        p.flag = [Flag::Reject, Flag::Pick, Flag::None][i];
        let mut q = p.clone();
        q.id = s.catalog.alloc_photo_id();
        jpeg[i] = q.id;
        q.file_name = format!("IMG_{:04}.JPG", 9814 + i);
        q.source = Source::File { path: format!("/nowhere/{}", q.file_name) };
        q.kind = MediaKind::Image;
        q.format = "JPEG".into();
        q.flag = [Flag::None, Flag::Reject, Flag::None][i];
        s.commit("fixture", Op::Batch { ops: vec![Op::AddPhoto { photo: Box::new(p) }, Op::AddPhoto { photo: Box::new(q) }] }).unwrap();
        assert_eq!(s.catalog.companion_of(jpeg[i]), Some(raw[i]));
    }
    s.persist().unwrap();
    s.flush_log().unwrap();
    call(&mut s, "cull.start", json!({"ids":raw.map(|id|id.0)}));
    call(&mut s, "cull.go", json!({"photo":raw[0].0}));
    forbid(&mut s, "cull.keep", &json!({"left":raw[0].0}));
    assert_eq!(raw.map(|id| flag(&s, id)), [Flag::Reject, Flag::Pick, Flag::None]);
    assert_eq!(jpeg.map(|id| flag(&s, id)), [Flag::None, Flag::Reject, Flag::None]);
    assert!(s.catalog.last_cull_receipt().is_none());
    call(&mut s, "library.pairs", json!({"on":false}));
    call(&mut s, "cull.start", json!({"ids":raw.map(|id|id.0),"restart":true}));
    call(&mut s, "cull.go", json!({"photo":raw[0].0}));
    let expected = json!(s.cull_run.as_ref().unwrap().plan_for(&s.catalog, raw[0].0).unwrap());
    assert_eq!(expected["exposureVariation"], true);
    let result = call(&mut s, "cull.keep", json!({"left":raw[0].0,"expectedPlan":expected}));
    assert_eq!(result["rejected"], json!([]));
    assert_eq!(raw.map(|id| flag(&s, id)), [Flag::Pick, Flag::Pick, Flag::None]);
    assert_eq!(jpeg.map(|id| flag(&s, id)), [Flag::None, Flag::Reject, Flag::None]);
    s.close_library().unwrap();
    drop(s);
    let mut s = Session::new().with_fs();
    s.open_library(&*dir, false).unwrap();
    let info = call(&mut s, "cull.undoLastInfo", json!({}));
    assert_eq!(info["available"], true);
    let ticket = info["ticket"].clone();
    call(&mut s, "cull.undoLast", ticket.clone());
    assert_eq!(raw.map(|id| flag(&s, id)), [Flag::Reject, Flag::Pick, Flag::None]);
    assert_eq!(jpeg.map(|id| flag(&s, id)), [Flag::None, Flag::Reject, Flag::None]);
    assert!(s.execute("cull.undoLast", &ticket).is_err());
    s.close_library().unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn malformed_optional_guard_keeps_native_saved_sitting_and_marks_only_receipt() {
    for invalid in [
        json!("broken optional envelope"),
        json!({"version":1,"partition_epoch":1,"trios":"bad","uncertain":false}),
        json!({"version":1,"partition_epoch":1,"trios":[[1,2,"bad"]],"uncertain":false}),
    ] {
        let dir = super::TestDir::new("malformed-hdr-guard-saved-receipt");
        let (mut s, ids) = cold_exposure_session(&dir, false);
        let state = call(&mut s, "cull.state", json!({}));
        let serial = state["run"].as_u64().unwrap();
        let result = call(&mut s, "cull.commit", json!({"photo":ids[0].0}));
        assert_eq!(result["rejected"], json!([]));
        assert!(s.catalog.last_cull_receipt().is_some());
        s.close_library().unwrap();
        drop(s);
        let path = dir.join("cull-runs").join(format!("run-{serial}.state.json"));
        let mut checkpoint: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        checkpoint["exposure_guards"] = invalid;
        lightcraft_catalog::safe_file::write_atomic(&path, &serde_json::to_vec(&checkpoint).unwrap()).unwrap();
        let mut s = Session::new().with_fs();
        s.open_library(&*dir, false).unwrap();
        let state = call(&mut s, "cull.state", json!({}));
        assert_eq!(state["active"], true);
        assert_eq!(state["run"], serial);
        assert_eq!(state["counts"]["photos"], 3);
        assert_eq!(ids.map(|id| flag(&s, id)), [Flag::Pick, Flag::None, Flag::None]);
        let info = call(&mut s, "cull.undoLastInfo", json!({}));
        assert_eq!(info["available"], true);
        let ticket = info["ticket"].clone();
        call(&mut s, "cull.undoLast", ticket.clone());
        assert!(s.execute("cull.undoLast", &ticket).is_err());
        assert_eq!(ids.map(|id| flag(&s, id)), [Flag::None; 3]);
        s.close_library().unwrap();
    }
}

#[test]
fn same_partition_refresh_retires_old_legacy_board_paint_before_guard_reset() {
    let (mut s, ids) = exposure_variant_catalog(exposure_variant_photos(true));
    call(&mut s, "cull.start", json!({"ids":ids.map(|id|id.0)}));
    let view = call(&mut s, "cull.board", json!({"rows":2}));
    assert_eq!(view["rows"][0]["exposureVariation"], true);
    call(&mut s, "cull.boardKeepOnly", json!({"photo":ids[0].0}));
    call(&mut s, "cull.boardSeen", json!({"stop":0,"frames":ids.map(|id|id.0)}));
    let old = json!({"rows":[{"stop":0,"keep":[ids[0].0]}]});
    let mut meta = s.catalog.photo(ids[1]).unwrap().meta.clone();
    meta.shutter = "1/5".into();
    s.commit("manual shutter", Op::SetMeta { id: ids[1], meta: Box::new(meta) }).unwrap();
    assert_eq!(call(&mut s, "cull.state", json!({}))["plan"]["exposureProtectionUncertain"], true);
    // Group IDs and Why::Burst are unchanged, but the photographer explicitly
    // chose to re-evaluate. The old painted protected row is not authority.
    let refreshed = call(&mut s, "cull.refreshStacks", json!({}));
    assert_eq!(refreshed["why"], "burst");
    assert_eq!(refreshed["plan"]["rejected"], json!([ids[1].0, ids[2].0]));
    assert!(s.execute("cull.boardCommit", &old).is_err());
    assert_eq!(ids.map(|id| flag(&s, id)), [Flag::None; 3]);
    let fresh = call(&mut s, "cull.board", json!({"rows":2}));
    assert_ne!(fresh["rows"][0]["exposureVariation"], true);
    let ticket = fresh["legacyPresentationTicket"].clone();
    assert!(ticket.is_string());
    // The old row tuple is identical in the new board. It may not arm it.
    let old_seen = json!({"stop":0,"frames":ids.map(|id|id.0)});
    assert!(s.execute("cull.boardSeen", &old_seen).is_err());
    assert!(s.execute("cull.boardCommit", &old).is_err());
    assert_eq!(ids.map(|id| flag(&s, id)), [Flag::None; 3]);
    call(&mut s, "cull.boardKeepOnly", json!({"photo":ids[0].0,"legacyPresentationTicket":ticket}));
    assert!(s.execute("cull.boardCommit", &old).is_err());
    call(&mut s, "cull.boardSeen", json!({"stop":0,"frames":ids.map(|id|id.0),"legacyPresentationTicket":ticket}));
    let mut fresh_commit = old.clone();
    fresh_commit["legacyPresentationTicket"] = ticket;
    call(&mut s, "cull.boardCommit", fresh_commit);
    assert_eq!(ids.map(|id| flag(&s, id)), [Flag::Pick, Flag::Reject, Flag::Reject]);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn legacy_hdr_reauthorization_survives_clean_reopen_and_fresh_multi_keep() {
    let dir = super::TestDir::new("legacy-hdr-reauth-cold");
    let (mut s, ids) = cold_exposure_session(&dir, false);
    call(&mut s, "cull.state", json!({}));
    let mut meta = s.catalog.photo(ids[1]).unwrap().meta.clone();
    meta.shutter = "1/5".into();
    s.commit("shutter changed", Op::SetMeta { id: ids[1], meta: Box::new(meta) }).unwrap();
    call(&mut s, "cull.refreshStacks", json!({}));
    let view = call(&mut s, "cull.board", json!({"rows":2}));
    let old = view["legacyPresentationTicket"].clone();
    assert!(old.is_string());
    s.close_library().unwrap();
    drop(s);
    let mut s = Session::new().with_fs();
    s.open_library(&*dir, false).unwrap();
    let view = call(&mut s, "cull.board", json!({"rows":2}));
    let ticket = view["legacyPresentationTicket"].clone();
    assert!(ticket.is_string());
    assert_ne!(ticket, old);
    let seen = json!({"stop":0,"frames":ids.map(|id|id.0),"legacyPresentationTicket":old});
    let commit = json!({"rows":[{"stop":0,"keep":[ids[0].0,ids[2].0]}],"legacyPresentationTicket":old});
    assert!(s.execute("cull.boardSeen", &seen).is_err());
    assert!(s.execute("cull.boardCommit", &commit).is_err());
    assert_eq!(ids.map(|id| flag(&s, id)), [Flag::None; 3]);
    call(&mut s, "cull.boardKeepOnly", json!({"photo":ids[0].0,"legacyPresentationTicket":ticket}));
    call(&mut s, "cull.boardToggle", json!({"photo":ids[2].0,"legacyPresentationTicket":ticket}));
    call(&mut s, "cull.boardSeen", json!({"stop":0,"frames":ids.map(|id|id.0),"legacyPresentationTicket":ticket}));
    call(&mut s, "cull.boardCommit", json!({"rows":[{"stop":0,"keep":[ids[0].0,ids[2].0]}],"legacyPresentationTicket":ticket}));
    assert_eq!(ids.map(|id| flag(&s, id)), [Flag::Pick, Flag::Reject, Flag::Pick]);
    s.close_library().unwrap();
}

#[test]
fn legacy_hdr_reauthorization_does_not_change_ordinary_nontrio_row_contract() {
    let (mut s, ids) = exposure_variant_catalog(exposure_variant_photos(true));
    let a = add(&mut s, 100, "2023-09-15T10:00:00");
    let b = add(&mut s, 101, "2023-09-15T10:00:01");
    call(&mut s, "cull.start", json!({"ids":[ids[0].0,ids[1].0,ids[2].0,a.0,b.0]}));
    call(&mut s, "cull.go", json!({"photo":ids[0].0}));
    let mut meta = s.catalog.photo(ids[1]).unwrap().meta.clone();
    meta.shutter = "1/5".into();
    s.commit("changed exact duration", Op::SetMeta { id: ids[1], meta: Box::new(meta) }).unwrap();
    call(&mut s, "cull.refreshStacks", json!({}));
    let view = call(&mut s, "cull.board", json!({"rows":3}));
    let row = view["rows"].as_array().unwrap().iter().find(|r| r["frames"] == json!([a.0, b.0])).unwrap();
    let stop = row["stop"].as_u64().unwrap();
    // Unrelated two-frame burst remains a legacy metadata-only row.
    call(&mut s, "cull.boardKeepOnly", json!({"photo":a.0}));
    call(&mut s, "cull.boardSeen", json!({"stop":stop,"frames":[a.0,b.0]}));
    call(&mut s, "cull.boardCommit", json!({"rows":[{"stop":stop,"keep":[a.0]}]}));
    assert_eq!([flag(&s, a), flag(&s, b)], [Flag::Pick, Flag::Reject]);
    assert_eq!(ids.map(|id| flag(&s, id)), [Flag::None; 3]);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn ambiguous_duplicate_or_numeric_overflow_checkpoint_fails_closed_without_altering_marks() {
    for invalid in [
        r#","exposure_guards":null,"exposure_guards":null"#,
        r#","exposure_guards":{"version":1e999,"partition_epoch":1,"trios":[],"uncertain":false,"legacy_reauth":false}"#,
    ] {
        let dir = super::TestDir::new("ambiguous-hdr-checkpoint");
        let (mut s, ids) = cold_exposure_session(&dir, false);
        let serial = call(&mut s, "cull.state", json!({}))["run"].as_u64().unwrap();
        call(&mut s, "cull.commit", json!({"photo":ids[0].0}));
        s.close_library().unwrap();
        drop(s);
        let path = dir.join("cull-runs").join(format!("run-{serial}.state.json"));
        let mut checkpoint: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        checkpoint.as_object_mut().unwrap().remove("exposure_guards");
        let base = serde_json::to_string(&checkpoint).unwrap();
        let raw = format!("{}{}{}", base.strip_suffix('}').unwrap(), invalid, "}");
        lightcraft_catalog::safe_file::write_atomic(&path, raw.as_bytes()).unwrap();
        let mut s = Session::new().with_fs();
        s.open_library(&*dir, false).unwrap();
        assert_eq!(call(&mut s, "cull.state", json!({}))["active"], false);
        assert_eq!(call(&mut s, "cull.undoLastInfo", json!({}))["available"], false);
        assert_eq!(ids.map(|id| flag(&s, id)), [Flag::Pick, Flag::None, Flag::None]);
        s.close_library().unwrap();
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn legacy_exposure_ticket_rotates_on_repeated_refresh_even_with_old_zero_partition_epoch() {
    let dir = super::TestDir::new("legacy-hdr-zero-epoch");
    let (mut s, ids) = cold_exposure_session(&dir, false);
    let serial = call(&mut s, "cull.state", json!({}))["run"].as_u64().unwrap();
    s.close_library().unwrap();
    drop(s);
    let path = dir.join("cull-runs").join(format!("run-{serial}.state.json"));
    let mut checkpoint: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    checkpoint["partition_epoch"] = json!(0);
    lightcraft_catalog::safe_file::write_atomic(&path, &serde_json::to_vec(&checkpoint).unwrap()).unwrap();
    let mut s = Session::new().with_fs();
    s.open_library(&*dir, false).unwrap();
    let restored = call(&mut s, "cull.state", json!({}));
    assert_eq!(restored["active"], true);
    // The zero-epoch fixture now also invalidates the persisted clock scope.
    // Refresh can clear current uncertainty, but it must retire its authority.
    assert_eq!(restored["plan"]["clockProtection"], "uncertainScope");
    // Exact current measured evidence keeps protecting after each explicit
    // refresh; authority must still rotate within this same opening/epoch.
    assert_eq!(call(&mut s, "cull.refreshStacks", json!({}))["plan"]["exposureVariation"], true);
    let first = call(&mut s, "cull.board", json!({"rows":2}));
    let old = first["legacyPresentationTicket"].clone();
    assert!(old.is_string());
    call(&mut s, "cull.boardKeepOnly", json!({"photo":ids[0].0,"legacyPresentationTicket":old}));
    call(&mut s, "cull.boardSeen", json!({"stop":0,"frames":ids.map(|id|id.0),"legacyPresentationTicket":old}));
    assert_eq!(call(&mut s, "cull.refreshStacks", json!({}))["plan"]["exposureVariation"], true);
    let second = call(&mut s, "cull.board", json!({"rows":2}));
    let fresh = second["legacyPresentationTicket"].clone();
    assert!(fresh.is_string());
    assert_ne!(old, fresh);
    assert!(s.execute("cull.boardSeen", &json!({"stop":0,"frames":ids.map(|id|id.0),"legacyPresentationTicket":old})).is_err());
    assert!(s.execute("cull.boardCommit", &json!({"rows":[{"stop":0,"keep":[ids[0].0]}],"legacyPresentationTicket":old})).is_err());
    call(&mut s, "cull.boardSeen", json!({"stop":0,"frames":ids.map(|id|id.0),"legacyPresentationTicket":fresh}));
    // A fresh seen receipt alone cannot invent an explicit keep choice.
    let fresh_commit = json!({"rows":[{"stop":0,"keep":[ids[0].0]}],"legacyPresentationTicket":fresh});
    forbid(&mut s, "cull.boardCommit", &fresh_commit);
    assert_eq!(ids.map(|id| flag(&s, id)), [Flag::None; 3]);
    call(&mut s, "cull.boardKeepOnly", json!({"photo":ids[0].0,"legacyPresentationTicket":fresh}));
    call(&mut s, "cull.boardSeen", json!({"stop":0,"frames":ids.map(|id|id.0),"legacyPresentationTicket":fresh}));
    // Once current choice and presentation exist, stale authority still fails.
    forbid(&mut s, "cull.boardCommit", &json!({"rows":[{"stop":0,"keep":[ids[0].0]}],"legacyPresentationTicket":old}));
    assert_eq!(ids.map(|id| flag(&s, id)), [Flag::None; 3]);
    call(&mut s, "cull.boardCommit", fresh_commit);
    assert_eq!(ids.map(|id| flag(&s, id)), [Flag::Pick, Flag::None, Flag::None]);
    s.close_library().unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn hdr_refresh_and_cold_recovery_keep_independent_mixed_file_marks_protected() {
    hdr_refresh_and_cold_case(true);
    hdr_refresh_and_cold_case(false);
}

#[cfg(not(target_arch = "wasm32"))]
fn hdr_refresh_and_cold_case(rating_only: bool) {
    use lightcraft_catalog::{ColorLabel, LibrarySettings, MediaKind};
    let dir = super::TestDir::new(if rating_only { "hdr-mixed-rating" } else { "hdr-mixed-label" });
    let mut s = Session::new().with_fs();
    s.open_library(&*dir, false).unwrap();
    s.commit("fixture pairing", Op::SetLibrarySettings { settings: LibrarySettings { pairs: true, ..Default::default() } }).unwrap();
    let ids = exposure_variant_photos(true).map(|mut p| {
        p.id = s.catalog.alloc_photo_id();
        let id = p.id;
        s.commit("fixture exposure", Op::AddPhoto { photo: Box::new(p) }).unwrap();
        id
    });
    let jpeg = s.catalog.alloc_photo_id();
    let raw = s.catalog.photo(ids[1]).unwrap();
    let when = raw.captured.as_deref().unwrap();
    let mut p = Photo::new(jpeg, Source::File { path: "/nowhere/IMG_9815.JPG".into() }, "IMG_9815.JPG", "JPEG", 4000, 6000, when);
    p.kind = MediaKind::Image;
    p.captured = raw.captured.clone();
    p.capture_provenance = raw.capture_provenance;
    p.meta = raw.meta.clone();
    s.commit("fixture companion", Op::AddPhoto { photo: Box::new(p) }).unwrap();
    assert_eq!(s.catalog.companion_of(jpeg), Some(ids[1]));
    s.commit(
        "Independent JPEG mark",
        if rating_only { Op::SetRating { id: jpeg, rating: 4 } } else { Op::SetLabel { id: jpeg, label: Some(ColorLabel::Blue) } },
    )
    .unwrap();
    let check_pair = |s: &Session| {
        let r = s.catalog.photo(ids[1]).unwrap();
        let j = s.catalog.photo(jpeg).unwrap();
        assert_eq!((r.flag, r.rating, r.label), (Flag::None, 0, None));
        assert_eq!(
            (j.flag, j.rating, j.label),
            (Flag::None, if rating_only { 4 } else { 0 }, if rating_only { None } else { Some(ColorLabel::Blue) })
        );
    };
    let state = call(&mut s, "cull.start", json!({"ids":ids.map(|id|id.0)}));
    assert_eq!(state["why"], "burst");
    assert_eq!(state["plan"]["exposureVariation"], true);
    assert_eq!(state["plan"]["rejected"], json!([]));
    let old_plan = json!(s.cull_run.as_ref().unwrap().plan_for(&s.catalog, ids[0].0).unwrap());
    let view = call(&mut s, "cull.board", json!({"rows":2}));
    assert!(view.get("legacyPresentationTicket").is_none());
    let old_seen = json!({"stop":0,"frames":ids.map(|id|id.0)});
    call(&mut s, "cull.boardSeen", old_seen.clone());
    let old_board = json!({"rows":[{"stop":0,"keep":[ids[0].0]}]});
    let mut meta = s.catalog.photo(ids[1]).unwrap().meta.clone();
    meta.shutter = "1/5".into();
    s.commit("shutter changed", Op::SetMeta { id: ids[1], meta: Box::new(meta) }).unwrap();
    assert_eq!(call(&mut s, "cull.state", json!({}))["plan"]["exposureProtectionUncertain"], true);
    check_pair(&s);
    s.close_library().unwrap();
    drop(s);
    let mut s = Session::new().with_fs();
    s.open_library(&*dir, false).unwrap();
    let state = call(&mut s, "cull.state", json!({}));
    assert_eq!(state["plan"]["exposureProtectionUncertain"], true);
    assert_eq!(state["plan"]["rejected"], json!([]));
    assert!(s.execute("cull.keep", &json!({"left":ids[0].0,"expectedPlan":old_plan})).is_err());
    assert!(s.execute("cull.boardCommit", &old_board).is_err());
    check_pair(&s);
    call(&mut s, "cull.go", json!({"photo":ids[0].0}));
    let protected_plan = json!(s.cull_run.as_ref().unwrap().plan_for(&s.catalog, ids[0].0).unwrap());
    let kept = call(&mut s, "cull.commit", json!({"photo":ids[0].0,"expectedPlan":protected_plan}));
    assert_eq!(kept["rejected"], json!([]));
    assert_eq!(ids.map(|id| flag(&s, id)), [Flag::Pick, Flag::None, Flag::None]);
    check_pair(&s);
    call(&mut s, "edit.undo", json!({}));
    assert_eq!(ids.map(|id| flag(&s, id)), [Flag::None; 3]);
    check_pair(&s);
    let refreshed = call(&mut s, "cull.refreshStacks", json!({}));
    assert_eq!(refreshed["why"], "burst");
    assert_ne!(refreshed["plan"]["exposureVariation"], true);
    assert_eq!(refreshed["plan"]["rejected"], json!([ids[2].0]));
    assert_eq!(refreshed["plan"]["leftOut"], json!([ids[1].0]));
    assert!(s.execute("cull.commit", &json!({"photo":ids[0].0,"expectedPlan":old_plan})).is_err());
    let fresh_legacy = call(&mut s, "cull.board", json!({"rows":2}));
    let ticket = fresh_legacy["legacyPresentationTicket"].clone();
    assert!(ticket.is_string());
    assert!(s.execute("cull.boardSeen", &old_seen).is_err());
    call(&mut s, "cull.boardKeepOnly", json!({"photo":ids[0].0,"legacyPresentationTicket":ticket}));
    call(&mut s, "cull.boardSeen", json!({"stop":0,"frames":ids.map(|id|id.0),"legacyPresentationTicket":ticket}));
    // The same row is freshly visible now; the old presentation is still not authority.
    assert!(s.execute("cull.boardCommit", &old_board).is_err());
    hdr_mixed_apply_fresh(&mut s, ids, rating_only);
    assert_eq!(ids.map(|id| flag(&s, id)), [Flag::Pick, Flag::None, Flag::Reject]);
    check_pair(&s);
    hdr_mixed_finish_history(s, &dir, ids, rating_only, check_pair);
}

#[cfg(not(target_arch = "wasm32"))]
fn hdr_mixed_apply_fresh(s: &mut Session, ids: [PhotoId; 3], rating_only: bool) {
    if rating_only {
        call(s, "cull.go", json!({"photo":ids[0].0}));
        let plan = json!(s.cull_run.as_ref().unwrap().plan_for(&s.catalog, ids[0].0).unwrap());
        call(s, "cull.commit", json!({"photo":ids[0].0,"expectedPlan":plan}));
    } else {
        let state = call(s, "cull.state", json!({}));
        let view = board_window(s, &state, Some(0), Some(2));
        let chosen = window_choice(s, &state, &view, false, ids[0]);
        let seen = call(s, "cull.boardSeen", window_seen_args(&state, &chosen, false, 0));
        call(s, "cull.boardCommitRow", window_commit_args(&state, &seen, false, 0));
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn hdr_mixed_finish_history(mut s: Session, dir: &std::path::Path, ids: [PhotoId; 3], rating_only: bool, check_pair: impl Fn(&Session)) {
    if !rating_only {
        // Board uses ordinary history, not the durable staged Keep receipt.
        call(&mut s, "edit.undo", json!({}));
        assert_eq!(ids.map(|id| flag(&s, id)), [Flag::None; 3]);
        check_pair(&s);
        s.close_library().unwrap();
        drop(s);
        let mut s = Session::new().with_fs();
        s.open_library(dir, false).unwrap();
        assert_eq!(ids.map(|id| flag(&s, id)), [Flag::None; 3]);
        assert_eq!(call(&mut s, "cull.undoLastInfo", json!({}))["available"], false);
        check_pair(&s);
        s.close_library().unwrap();
        return;
    }
    s.close_library().unwrap();
    drop(s);
    let mut s = Session::new().with_fs();
    s.open_library(dir, false).unwrap();
    let info = call(&mut s, "cull.undoLastInfo", json!({}));
    assert_eq!(info["available"], true);
    let undo = info["ticket"].clone();
    call(&mut s, "cull.undoLast", undo.clone());
    assert!(s.execute("cull.undoLast", &undo).is_err());
    assert_eq!(ids.map(|id| flag(&s, id)), [Flag::None; 3]);
    check_pair(&s);
    s.close_library().unwrap();
}

#[test]
fn staged_mixed_originals_refuse_keep_and_all_marks_without_cursor_or_history_change() {
    use lightcraft_catalog::ColorLabel;
    let (mut s, [a, jpeg, c, d], raw) = comparison_plan_fixture(false);
    call(&mut s, "library.pairs", json!({"on":true}));
    let state = call(&mut s, "cull.start", json!({"ids":[a.0,jpeg.0,c.0,d.0],"observedOnly":false}));
    let old_plan = json!(s.cull_run.as_ref().unwrap().plan_for(&s.catalog, raw.0).unwrap());
    assert_eq!(state["photo"], a.0);
    s.commit(
        "Independent file marks",
        Op::Batch {
            ops: vec![
                Op::SetFlag { id: raw, flag: Flag::Reject },
                Op::SetRating { id: raw, rating: 4 },
                Op::SetFlag { id: jpeg, flag: Flag::Pick },
                Op::SetRating { id: jpeg, rating: 3 },
                Op::SetLabel { id: jpeg, label: Some(ColorLabel::Blue) },
            ],
        },
    )
    .unwrap();
    let physical = |s: &Session| {
        [a, raw, jpeg, c, d].map(|id| {
            let p = s.catalog.photo(id).unwrap();
            (p.flag, p.rating, p.label)
        })
    };
    let original = physical(&s);
    let n = s.commits();
    let u = s.undo.len();
    forbid(&mut s, "cull.keep", &json!({"left":raw.0,"expectedPlan":old_plan}));
    assert_eq!(s.cull_run.as_ref().unwrap().staged(), Some(a.0));
    forbid(&mut s, "cull.keep", &json!({"right":raw.0}));
    assert_eq!(s.cull_run.as_ref().unwrap().staged(), Some(a.0));
    assert_eq!(physical(&s), original);
    assert!(s.cull_run.as_ref().unwrap().plan_for(&s.catalog, raw.0).is_none());
    call(&mut s, "cull.scope", json!({"scope":"all"}));
    call(&mut s, "cull.go", json!({"photo":raw.0}));
    let blocked = call(&mut s, "cull.state", json!({}));
    assert_eq!(blocked["requiresOriginalChoice"], true);
    assert!(blocked["plan"].is_null());
    for (command, params) in [
        ("cull.commit", json!({"photo":raw.0,"expectedPlan":old_plan})),
        ("cull.commit", json!({"photo":raw.0})),
        ("cull.pick", json!({"photo":raw.0})),
        ("cull.reject", json!({"photo":raw.0})),
        ("cull.clear", json!({"photo":raw.0})),
        ("cull.rate", json!({"photo":raw.0,"rating":5})),
        ("cull.label", json!({"photo":raw.0,"label":"red"})),
    ] {
        let e = s.execute(command, &params).expect_err(command).to_string();
        assert!(e.contains("Different original decisions"), "{command}: {e}");
        assert_eq!(physical(&s), original);
        assert_eq!(s.cull_run.as_ref().unwrap().staged(), Some(raw.0));
        assert_eq!(s.commits(), n);
        assert_eq!(s.undo.len(), u);
    }
    // Deliberate link-off decision preserves one logical exposure but is exact-file.
    call(&mut s, "library.pairs", json!({"on":false}));
    call(&mut s, "cull.start", json!({"ids":[a.0,jpeg.0,c.0,d.0],"restart":true}));
    call(&mut s, "cull.scope", json!({"scope":"all"}));
    call(&mut s, "cull.go", json!({"photo":raw.0}));
    call(&mut s, "cull.pick", json!({"photo":raw.0}));
    assert_eq!(physical(&s)[1].0, Flag::Pick);
    assert_eq!(physical(&s)[2], original[2]);
    call(&mut s, "edit.undo", json!({}));
    assert_eq!(physical(&s), original);
}

// A true command-layer A -> B -> A restores the old facts, but not the
// live Run navigation epoch. This does not authenticate an original mark.
#[test]
fn review_navigation_epoch_retires_aba_without_marks_or_receipt() {
    let (mut s, [a, jpeg, c, d], raw) = comparison_plan_fixture(true);
    call(&mut s, "library.select", json!({"ids":[raw.0],"active":raw.0}));
    call(&mut s, "cull.start", json!({"ids":[a.0,raw.0,jpeg.0,c.0,d.0],"observedOnly":false}));
    call(&mut s, "cull.scope", json!({"scope":"all"}));
    call(&mut s, "cull.go", json!({"photo":a.0}));
    call(&mut s, "cull.go", json!({"photo":raw.0}));
    let facts = |s: &Session| {
        let run = s.cull_run.as_ref().unwrap();
        (
            s.library_generation(),
            s.catalog.revision,
            s.selection.ids.generation(),
            s.cull_cursor(),
            run.run().save_position(),
            run.exposure_protection_ticket(),
            [a, raw, jpeg, c, d].map(|id| flag(s, id)),
        )
    };
    let epoch = |s: &Session| s.cull_run.as_ref().unwrap().run().navigation_epoch().unwrap();
    let saved = facts(&s);
    let opening = epoch(&s);
    let undo = s.undo.len();
    let commits = s.commits();
    call(&mut s, "cull.go", json!({"photo":a.0}));
    let away = epoch(&s);
    assert!(away > opening);
    call(&mut s, "cull.go", json!({"photo":raw.0}));
    let back = epoch(&s);
    assert!(back > away);
    assert_eq!(facts(&s), saved);
    call(&mut s, "cull.state", json!({}));
    assert_eq!(epoch(&s), back);
    call(&mut s, "cull.go", json!({"photo":raw.0}));
    assert_eq!(epoch(&s), back, "same photo is not a changed stage");
    assert_eq!(s.undo.len(), undo);
    assert_eq!(s.commits(), commits);
    assert_eq!(call(&mut s, "cull.undoLastInfo", json!({}))["available"], false);
}

// Repeated wall-clock snapshots were confirmed on emitted JPEG EXIF at 46ec:
// an absolute 3600.450s pause looked like 450ms. Freeze an ordinary stop
// first, so this test remains a saved-sitting safety test even after the
// separate fresh catalog grouping algorithm learns to split clock bases.
fn frozen_clock_fixture(s: &mut Session) -> [PhotoId; 4] {
    use lightcraft_catalog::CaptureProvenance;
    let ids = [(1, 100), (2, 200), (3, 650), (4, 750)].map(|(n, ms)| {
        let id = s.catalog.alloc_photo_id();
        let name = format!("IMG_{n:04}.jpg");
        let captured = format!("2026-11-01T01:30:00.{ms:03}-07:00");
        let mut photo = Photo::new(id, Source::File { path: format!("/nowhere/{name}") }, &name, "JPEG", 960, 640, &captured);
        photo.captured = Some(captured);
        photo.capture_provenance = CaptureProvenance::RecordedMetadata;
        photo.meta.make = "Authored fixture".into();
        photo.meta.camera = "DST camera".into();
        photo.meta.serial_number = "AUTHORED-DST-01".into();
        s.commit("clock fixture", Op::AddPhoto { photo: Box::new(photo) }).unwrap();
        id
    });
    assert_eq!(s.catalog.stops().frames(0), &ids.map(|id| id.0));
    ids
}

fn clock_capture(s: &mut Session, id: PhotoId, value: &str, provenance: lightcraft_catalog::CaptureProvenance) {
    s.commit("recorded clock correction", Op::capture_with_provenance(id, Some(value.into()), provenance)).unwrap();
}

fn contradict_frozen_clock(s: &mut Session, ids: [PhotoId; 4]) {
    use lightcraft_catalog::CaptureProvenance::RecordedMetadata;
    // Positive contradictory offsets cannot be bridged by missing offsets.
    clock_capture(s, ids[1], "2026-11-01T01:30:00.200", RecordedMetadata);
    clock_capture(s, ids[2], "2026-11-01T01:30:00.650", RecordedMetadata);
    clock_capture(s, ids[3], "2026-11-01T01:30:00.750-08:00", RecordedMetadata);
}

fn assert_clock_marks(s: &Session, ids: [PhotoId; 4], expected: [Flag; 4]) {
    assert_eq!(ids.map(|id| flag(s, id)), expected);
    for id in ids {
        let p = s.catalog.photo(id).unwrap();
        assert_eq!((p.rating, p.label, p.deleted), (0, None, false));
    }
}

// Keep the reason honest; this is not a detected exposure variation or bracket.
fn assert_clock_keep_only(state: &Value, selected: PhotoId) {
    assert_eq!(state["why"], "burst");
    assert_eq!(state["photo"], selected.0);
    assert_eq!(state["plan"]["kept"], selected.0);
    assert_eq!(state["plan"]["rejected"], json!([]));
    assert_ne!(state["plan"]["exposureVariation"], true);
}

#[test]
fn contradictory_recorded_offsets_block_stage_and_ab_without_restructuring_frozen_group() {
    use lightcraft_catalog::CaptureProvenance::RecordedMetadata;
    let mut s = Session::new();
    let ids = frozen_clock_fixture(&mut s);
    let start = call(&mut s, "cull.start", json!({"ids":ids.map(|id|id.0)}));
    assert_eq!(start["why"], "burst");
    assert_eq!(start["plan"]["rejected"], json!([ids[1].0, ids[2].0, ids[3].0]));
    let old_plan = json!(s.cull_run.as_ref().unwrap().plan_for(&s.catalog, ids[0].0).unwrap());
    clock_capture(&mut s, ids[2], "2026-11-01T01:30:00.650-08:00", RecordedMetadata);
    clock_capture(&mut s, ids[3], "2026-11-01T01:30:00.750-08:00", RecordedMetadata);
    let current = call(&mut s, "cull.state", json!({}));
    assert_eq!(current["run"], start["run"]);
    assert_eq!(s.cull_run.as_ref().unwrap().run().stops().frames(0), &ids.map(|id| id.0));
    assert_clock_marks(&s, ids, [Flag::None; 4]);
    assert_clock_keep_only(&current, ids[0]);
    assert_eq!(current["plan"]["leftOut"], json!([ids[1].0, ids[2].0, ids[3].0]));
    s.cull_recommend(ids[0], Some(ids[3]));
    assert!(s.cull_run.as_ref().unwrap().run().best(0).is_none());
    forbid(&mut s, "cull.keep", &json!({"left":ids[0].0,"expectedPlan":old_plan}));
    assert_clock_marks(&s, ids, [Flag::None; 4]);
    let kept = call(&mut s, "cull.commit", json!({"photo":ids[0].0}));
    assert_eq!(kept["rejected"], json!([]));
    assert_clock_marks(&s, ids, [Flag::Pick, Flag::None, Flag::None, Flag::None]);
    call(&mut s, "edit.undo", json!({}));
    assert_clock_marks(&s, ids, [Flag::None; 4]);
}

#[test]
fn contradictory_offset_in_omitted_frozen_member_blocks_continuous_board() {
    contradictory_offset_in_omitted_frozen_member_blocks_board(true);
}

#[test]
fn contradictory_offset_in_omitted_frozen_member_blocks_legacy_board() {
    contradictory_offset_in_omitted_frozen_member_blocks_board(false);
}

fn contradictory_offset_in_omitted_frozen_member_blocks_board(continuous: bool) {
    let mut s = Session::new();
    let ids = frozen_clock_fixture(&mut s);
    let shown = [ids[0].0, ids[1].0, ids[2].0];
    let start = call(&mut s, "cull.start", json!({"ids":shown}));
    assert_eq!(start["plan"]["rejected"], json!([ids[1].0, ids[2].0]));
    let run = s.cull_run.as_ref().unwrap().run().stops();
    assert_eq!(run.left_out(0).collect::<Vec<_>>(), vec![ids[3].0]);
    contradict_frozen_clock(&mut s, ids);
    let state = call(&mut s, "cull.state", json!({}));
    assert_eq!(state["run"], start["run"]);
    assert_eq!(s.cull_run.as_ref().unwrap().run().stops().frames(0), &shown);
    assert_clock_marks(&s, ids, [Flag::None; 4]);
    if continuous {
        let view = board_window(&mut s, &state, Some(0), Some(2));
        assert_eq!(current_row(&view, 0)["frames"], json!(shown));
        assert_ne!(current_row(&view, 0)["exposureVariation"], true);
        let chosen = window_choice(&mut s, &state, &view, false, ids[0]);
        let seen = call(&mut s, "cull.boardSeen", window_seen_args(&state, &chosen, false, 0));
        call(&mut s, "cull.boardCommitRow", window_commit_args(&state, &seen, false, 0));
    } else {
        let view = call(&mut s, "cull.board", json!({"rows":2}));
        assert_eq!(view["rows"][0]["frames"], json!(shown));
        assert_ne!(view["rows"][0]["exposureVariation"], true);
        let mut choose = json!({"photo":ids[0].0});
        let mut seen = json!({"stop":0,"frames":shown});
        let mut commit = json!({"rows":[{"stop":0,"keep":[ids[0].0]}]});
        if let Some(ticket) = view.get("legacyPresentationTicket") {
            choose["legacyPresentationTicket"] = ticket.clone();
            seen["legacyPresentationTicket"] = ticket.clone();
            commit["legacyPresentationTicket"] = ticket.clone();
        }
        call(&mut s, "cull.boardKeepOnly", choose);
        call(&mut s, "cull.boardSeen", seen);
        call(&mut s, "cull.boardCommit", commit);
    }
    assert_clock_marks(&s, ids, [Flag::Pick, Flag::None, Flag::None, Flag::None]);
    call(&mut s, "edit.undo", json!({}));
    assert_clock_marks(&s, ids, [Flag::None; 4]);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn cold_frozen_conflicting_clock_group_stays_intact_but_has_keep_only_plan() {
    let dir = super::TestDir::new("cull-clock-offset-cold");
    let (ids, serial);
    {
        let mut s = Session::new().with_fs();
        s.open_library(&*dir, false).unwrap();
        ids = frozen_clock_fixture(&mut s);
        s.persist().unwrap();
        let state = call(&mut s, "cull.start", json!({"ids":ids.map(|id|id.0)}));
        serial = state["run"].clone();
        call(&mut s, "cull.go", json!({"photo":ids[2].0}));
        contradict_frozen_clock(&mut s, ids);
        // Do not query the post-edit plan before closing; restored group must
        // be protected from authoritative current records, not painted state.
        s.close_library().unwrap();
    }
    let mut s = Session::new().with_fs();
    s.open_library(&*dir, false).unwrap();
    let state = call(&mut s, "cull.state", json!({}));
    assert_eq!(state["run"], serial);
    assert_eq!(s.cull_run.as_ref().unwrap().run().stops().frames(0), &ids.map(|id| id.0));
    assert_clock_marks(&s, ids, [Flag::None; 4]);
    assert_clock_keep_only(&state, ids[2]);
    let result = call(&mut s, "cull.commit", json!({"photo":ids[2].0}));
    assert_eq!(result["rejected"], json!([]));
    assert_clock_marks(&s, ids, [Flag::None, Flag::None, Flag::Pick, Flag::None]);
    s.close_library().unwrap();
}

#[test]
fn absent_unknown_invalid_or_equivalent_offset_is_not_positive_disagreement() {
    use lightcraft_catalog::CaptureProvenance::{RecordedMetadata, Unknown};
    for (first, last, provenance) in [
        ("2026-11-01T01:30:00.100-07:00", "2026-11-01T01:30:00.750", RecordedMetadata),
        ("2026-11-01T01:30:00.100-07:00", "2026-11-01T01:30:00.750-00:00", RecordedMetadata),
        ("2026-11-01T01:30:00.100-07:00", "2026-11-01T01:30:00.750-24:00", RecordedMetadata),
        ("2026-11-01T01:30:00.100-07:00", "2026-02-30T01:30:00.750-08:00", RecordedMetadata),
        ("2026-11-01T01:30:00.100-07:00", "2026-11-01T01:30:00.750-08:00", Unknown),
        ("2026-11-01T01:30:00.100Z", "2026-11-01T01:30:00.750+00:00", RecordedMetadata),
    ] {
        let mut s = Session::new();
        let ids = frozen_clock_fixture(&mut s);
        let start = call(&mut s, "cull.start", json!({"ids":ids.map(|id|id.0)}));
        clock_capture(&mut s, ids[0], first, RecordedMetadata);
        clock_capture(&mut s, ids[1], "2026-11-01T01:30:00.200", RecordedMetadata);
        clock_capture(&mut s, ids[2], "2026-11-01T01:30:00.650", RecordedMetadata);
        clock_capture(&mut s, ids[3], last, provenance);
        let current = call(&mut s, "cull.state", json!({}));
        assert_eq!(current["run"], start["run"]);
        assert_eq!(current["plan"]["rejected"], json!([ids[1].0, ids[2].0, ids[3].0]), "{first} / {last} / {provenance:?}");
        assert_clock_marks(&s, ids, [Flag::None; 4]);
    }
}

#[test]
fn manual_stack_can_keep_explicit_group_authority_despite_conflicting_offsets() {
    let mut s = Session::new();
    let ids = frozen_clock_fixture(&mut s);
    contradict_frozen_clock(&mut s, ids);
    call(&mut s, "library.select", json!({"ids":ids.map(|id|id.0),"active":ids[0].0}));
    call(&mut s, "stack.group", json!({"ids":ids.map(|id|id.0),"top":ids[0].0,"collapsed":false}));
    let state = call(&mut s, "cull.start", json!({"ids":ids.map(|id|id.0)}));
    assert_eq!(state["why"], "byHand");
    assert_eq!(state["plan"]["rejected"], json!([ids[1].0, ids[2].0, ids[3].0]));
    assert_clock_marks(&s, ids, [Flag::None; 4]);
}

#[test]
fn recorded_offset_on_folded_companion_blocks_automatic_sibling_rejection() {
    use lightcraft_catalog::{CaptureProvenance::RecordedMetadata, MediaKind};
    let mut s = Session::new();
    let ids = frozen_clock_fixture(&mut s);
    call(&mut s, "library.pairs", json!({"on":true}));
    let raw = s.catalog.alloc_photo_id();
    let jpeg = ids[3];
    let p = s.catalog.photo(jpeg).unwrap();
    let when = p.captured.as_deref().unwrap();
    let mut photo = Photo::new(raw, Source::File { path: "/nowhere/IMG_0004.NEF".into() }, "IMG_0004.NEF", "NEF", 960, 640, when);
    photo.kind = MediaKind::Raw;
    photo.meta = p.meta.clone();
    photo.captured = Some(when.into());
    photo.capture_provenance = RecordedMetadata;
    s.commit("companion fixture", Op::AddPhoto { photo: Box::new(photo) }).unwrap();
    assert_eq!(s.catalog.companion_of(jpeg), Some(raw));
    let shown = [ids[0].0, ids[1].0, ids[2].0, raw.0];
    let start = call(&mut s, "cull.start", json!({"ids":shown}));
    assert_eq!(start["why"], "burst");
    assert_eq!(start["plan"]["rejected"], json!([ids[1].0, ids[2].0, raw.0]));
    // The local fraction stays exactly equal. Current pairing is still
    // authoritative, but the folded physical record contradicts the lead.
    clock_capture(&mut s, jpeg, "2026-11-01T01:30:00.750-08:00", RecordedMetadata);
    assert_eq!(s.catalog.companion_of(jpeg), Some(raw));
    let state = call(&mut s, "cull.state", json!({}));
    assert_eq!(state["run"], start["run"]);
    assert_eq!(s.cull_run.as_ref().unwrap().run().stops().frames(0), &shown);
    assert_clock_keep_only(&state, ids[0]);
    assert_clock_marks(&s, ids, [Flag::None; 4]);
    assert_eq!(flag(&s, raw), Flag::None);
    call(&mut s, "cull.commit", json!({"photo":ids[0].0}));
    assert_clock_marks(&s, ids, [Flag::Pick, Flag::None, Flag::None, Flag::None]);
    assert_eq!(flag(&s, raw), Flag::None);
}

fn restore_same_clock_basis(s: &mut Session, ids: [PhotoId; 4]) {
    use lightcraft_catalog::CaptureProvenance::RecordedMetadata;
    for (id, ms) in ids.into_iter().zip([100, 200, 650, 750]) {
        clock_capture(s, id, &format!("2026-11-01T01:30:00.{ms:03}-07:00"), RecordedMetadata);
    }
}

#[test]
fn removing_offset_evidence_does_not_expand_frozen_keep_until_explicit_refresh() {
    let mut s = Session::new();
    let ids = frozen_clock_fixture(&mut s);
    let start = call(&mut s, "cull.start", json!({"ids":ids.map(|id|id.0)}));
    contradict_frozen_clock(&mut s, ids);
    assert_clock_keep_only(&call(&mut s, "cull.state", json!({})), ids[0]);
    restore_same_clock_basis(&mut s, ids);
    let state = call(&mut s, "cull.state", json!({}));
    assert_eq!(state["run"], start["run"]);
    assert_clock_keep_only(&state, ids[0]);
    let old = json!(s.cull_run.as_ref().unwrap().plan_for(&s.catalog, ids[0].0).unwrap());
    let refreshed = call(&mut s, "cull.refreshStacks", json!({}));
    assert_eq!(refreshed["run"], start["run"]);
    assert_eq!(refreshed["photo"], ids[0].0);
    assert_eq!(refreshed["plan"]["rejected"], json!([ids[1].0, ids[2].0, ids[3].0]));
    forbid(&mut s, "cull.keep", &json!({"left":ids[0].0,"expectedPlan":old}));
    assert_clock_marks(&s, ids, [Flag::None; 4]);
    let fresh = json!(s.cull_run.as_ref().unwrap().plan_for(&s.catalog, ids[0].0).unwrap());
    call(&mut s, "cull.keep", json!({"left":ids[0].0,"expectedPlan":fresh}));
    assert_clock_marks(&s, ids, [Flag::Pick, Flag::Reject, Flag::Reject, Flag::Reject]);
    call(&mut s, "edit.undo", json!({}));
    assert_clock_marks(&s, ids, [Flag::None; 4]);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn removed_offset_evidence_cold_restore_preserves_keep_only_and_retires_old_ab_receipt() {
    let dir = super::TestDir::new("cull-clock-protected-old-plan");
    let (ids, serial, old);
    {
        let mut s = Session::new().with_fs();
        s.open_library(&*dir, false).unwrap();
        ids = frozen_clock_fixture(&mut s);
        s.persist().unwrap();
        serial = call(&mut s, "cull.start", json!({"ids":ids.map(|id|id.0)}))["run"].clone();
        call(&mut s, "cull.go", json!({"photo":ids[2].0}));
        contradict_frozen_clock(&mut s, ids);
        assert_clock_keep_only(&call(&mut s, "cull.state", json!({})), ids[2]);
        old = json!(s.cull_run.as_ref().unwrap().plan_for(&s.catalog, ids[2].0).unwrap());
        restore_same_clock_basis(&mut s, ids);
        // Persist the recorded protection; do not ask for another plan here.
        s.close_library().unwrap();
    }
    let mut s = Session::new().with_fs();
    s.open_library(&*dir, false).unwrap();
    let state = call(&mut s, "cull.state", json!({}));
    assert_eq!(state["run"], serial);
    assert_eq!(s.cull_run.as_ref().unwrap().run().stops().frames(0), &ids.map(|id| id.0));
    assert_clock_keep_only(&state, ids[2]);
    forbid(&mut s, "cull.keep", &json!({"left":ids[2].0,"expectedPlan":old}));
    assert_clock_marks(&s, ids, [Flag::None; 4]);
    let fresh = json!(s.cull_run.as_ref().unwrap().plan_for(&s.catalog, ids[2].0).unwrap());
    call(&mut s, "cull.keep", json!({"left":ids[2].0,"expectedPlan":fresh}));
    assert_clock_marks(&s, ids, [Flag::None, Flag::None, Flag::Pick, Flag::None]);
    s.close_library().unwrap();
    drop(s);
    let mut s = Session::new().with_fs();
    s.open_library(&*dir, false).unwrap();
    let info = call(&mut s, "cull.undoLastInfo", json!({}));
    assert_eq!(info["available"], true);
    assert_eq!(info["marks"], 1);
    call(&mut s, "cull.undoLast", info["ticket"].clone());
    assert_clock_marks(&s, ids, [Flag::None; 4]);
    s.close_library().unwrap();
}

#[test]
fn protected_clock_continuous_receipt_cannot_authorize_same_tuple_after_refresh() {
    let mut s = Session::new();
    let ids = frozen_clock_fixture(&mut s);
    let start = call(&mut s, "cull.start", json!({"ids":ids.map(|id|id.0),"observedOnly":false}));
    contradict_frozen_clock(&mut s, ids);
    assert_clock_keep_only(&call(&mut s, "cull.state", json!({})), ids[0]);
    let view = board_window(&mut s, &start, Some(0), Some(2));
    assert_eq!(current_row(&view, 0)["frames"], json!(ids.map(|id| id.0)));
    let chosen = window_choice(&mut s, &start, &view, false, ids[0]);
    let seen = call(&mut s, "cull.boardSeen", window_seen_args(&start, &chosen, false, 0));
    let old = window_commit_args(&start, &seen, false, 0);
    restore_same_clock_basis(&mut s, ids);
    assert_clock_keep_only(&call(&mut s, "cull.state", json!({})), ids[0]);
    forbid(&mut s, "cull.boardCommitRow", &old);
    let refreshed = call(&mut s, "cull.refreshStacks", json!({}));
    assert_eq!(refreshed["run"], start["run"]);
    assert_eq!(refreshed["plan"]["rejected"], json!([ids[1].0, ids[2].0, ids[3].0]));
    let fresh = board_window(&mut s, &refreshed, Some(0), Some(2));
    assert_ne!(fresh["window"], seen["window"]);
    assert_eq!(current_row(&fresh, 0)["frames"], current_row(&seen, 0)["frames"]);
    forbid(&mut s, "cull.boardSeen", &window_seen_args(&start, &seen, false, 0));
    forbid(&mut s, "cull.boardCommitRow", &old);
    assert_clock_marks(&s, ids, [Flag::None; 4]);
    let chosen = window_choice(&mut s, &refreshed, &fresh, false, ids[0]);
    let seen = call(&mut s, "cull.boardSeen", window_seen_args(&refreshed, &chosen, false, 0));
    call(&mut s, "cull.boardCommitRow", window_commit_args(&refreshed, &seen, false, 0));
    assert_clock_marks(&s, ids, [Flag::Pick, Flag::Reject, Flag::Reject, Flag::Reject]);
    call(&mut s, "edit.undo", json!({}));
    assert_clock_marks(&s, ids, [Flag::None; 4]);
}

fn clock_legacy_choice_and_seen(s: &mut Session, ids: [PhotoId; 4], view: &Value) -> (Value, Value) {
    let mut choose = json!({"photo":ids[0].0});
    let mut seen = json!({"stop":0,"frames":ids.map(|id|id.0)});
    let mut commit = json!({"rows":[{"stop":0,"keep":[ids[0].0]}]});
    if let Some(ticket) = view.get("legacyPresentationTicket") {
        assert!(ticket.is_string());
        choose["legacyPresentationTicket"] = ticket.clone();
        seen["legacyPresentationTicket"] = ticket.clone();
        commit["legacyPresentationTicket"] = ticket.clone();
    }
    call(s, "cull.boardKeepOnly", choose);
    call(s, "cull.boardSeen", seen.clone());
    (seen, commit)
}

// Prospective contract: reuse the existing legacyPresentationTicket after an
// explicit re-evaluation of a formerly protected clock row. No new JSON
// field is assumed. The prior row tuple is not itself a presentation ticket.
#[test]
fn protected_clock_legacy_receipt_needs_current_reauthorization_after_refresh() {
    let mut s = Session::new();
    let ids = frozen_clock_fixture(&mut s);
    let start = call(&mut s, "cull.start", json!({"ids":ids.map(|id|id.0)}));
    contradict_frozen_clock(&mut s, ids);
    assert_clock_keep_only(&call(&mut s, "cull.state", json!({})), ids[0]);
    let view = call(&mut s, "cull.board", json!({"rows":2}));
    assert_eq!(view["rows"][0]["frames"], json!(ids.map(|id| id.0)));
    let (old_seen, old_commit) = clock_legacy_choice_and_seen(&mut s, ids, &view);
    restore_same_clock_basis(&mut s, ids);
    assert_clock_keep_only(&call(&mut s, "cull.state", json!({})), ids[0]);
    let refreshed = call(&mut s, "cull.refreshStacks", json!({}));
    assert_eq!(refreshed["run"], start["run"]);
    assert_eq!(refreshed["plan"]["rejected"], json!([ids[1].0, ids[2].0, ids[3].0]));
    forbid(&mut s, "cull.boardCommit", &old_commit);
    let fresh = call(&mut s, "cull.board", json!({"rows":2}));
    assert_eq!(fresh["rows"][0]["frames"], view["rows"][0]["frames"]);
    assert!(fresh["legacyPresentationTicket"].is_string());
    assert_ne!(fresh["legacyPresentationTicket"], view["legacyPresentationTicket"]);
    forbid(&mut s, "cull.boardSeen", &old_seen);
    forbid(&mut s, "cull.boardCommit", &old_commit);
    assert_clock_marks(&s, ids, [Flag::None; 4]);
    let (_, commit) = clock_legacy_choice_and_seen(&mut s, ids, &fresh);
    forbid(&mut s, "cull.boardCommit", &old_commit);
    call(&mut s, "cull.boardCommit", commit);
    assert_clock_marks(&s, ids, [Flag::Pick, Flag::Reject, Flag::Reject, Flag::Reject]);
    call(&mut s, "edit.undo", json!({}));
    assert_clock_marks(&s, ids, [Flag::None; 4]);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn actual_observed_clock_protection_does_not_teach_taste_and_undo_restores_marks() {
    use lightcraft_catalog::CaptureProvenance::RecordedMetadata;
    let (mut s, ids, dir) = survey_fixture("cull-clock-protected-taste");
    for (id, ms) in ids.into_iter().zip([100, 200, 750]) {
        clock_capture(&mut s, id, &format!("2026-11-01T01:30:00.{ms:03}-07:00"), RecordedMetadata);
    }
    assert_eq!(s.catalog.stops().frames(0), &ids.map(|id| id.0));
    let state = call(&mut s, "cull.start", json!({"ids":ids.map(|id|id.0),"observedOnly":true}));
    await_pictures(&mut s, &ids);
    for id in ids {
        ack(&mut s, id, &state);
    }
    let traits: Vec<_> = ids.iter().map(|id| s.cull_traits(*id).unwrap()).collect();
    let _ = s.cull_taste_inputs(ids[0], &ids, traits, vec![0, 1, 2]);
    let ordinary = s.cull_run.as_ref().unwrap().plan(&s.catalog).unwrap();
    let valid = s.cull_lesson(&ordinary, true).expect("actual presented and measured ordinary frames can teach");
    assert_eq!(valid.frames.len(), 3);
    assert_eq!(ordinary.reject, vec![ids[1].0, ids[2].0]);

    let before = serde_json::to_value(s.cull_taste.report()).unwrap();
    clock_capture(&mut s, ids[2], "2026-11-01T01:30:00.750-08:00", RecordedMetadata);
    await_pictures(&mut s, &ids);
    let state = call(&mut s, "cull.state", json!({}));
    for id in ids {
        ack(&mut s, id, &state);
    }
    assert!(ids.iter().all(|id| s.cull_seen_decision(*id)));
    let traits: Vec<_> = ids.iter().map(|id| s.cull_traits(*id).unwrap()).collect();
    let _ = s.cull_taste_inputs(ids[0], &ids, traits, vec![0, 1, 2]);
    let plan = s.cull_run.as_ref().unwrap().plan(&s.catalog).unwrap();
    assert!(plan.reject.is_empty());
    assert!(s.cull_lesson(&plan, true).is_none(), "protected observed peers cannot be negative Taste examples");
    call(
        &mut s,
        "cull.commit",
        json!({"photo":ids[0].0,"run":state["run"],"libraryGeneration":state["libraryGeneration"],
        "requireDecisionQuality":true,"expectedPlan":plan}),
    );
    assert_eq!(ids.map(|id| flag(&s, id)), [Flag::Pick, Flag::None, Flag::None]);
    let seq = s.commits();
    assert!(!s.cull_taste.take_back(seq), "no pending learned lesson");
    call(&mut s, "edit.undo", json!({}));
    assert_eq!(ids.map(|id| flag(&s, id)), [Flag::None; 3]);
    assert_eq!(serde_json::to_value(s.cull_taste.report()).unwrap(), before);
    drop(s);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn ordinary_stage_and_ab_receipts_cannot_reauthorize_same_tuple_after_clock_protection_aba() {
    let mut s = Session::new();
    let ids = frozen_clock_fixture(&mut s);
    let start = call(&mut s, "cull.start", json!({"ids":ids.map(|id|id.0)}));
    let original = call(&mut s, "cull.go", json!({"photo":ids[2].0}));
    assert_eq!(original["photo"], ids[2].0);
    assert_eq!(original["plan"]["rejected"], json!([ids[0].0, ids[1].0, ids[3].0]));
    let old = json!(s.cull_run.as_ref().unwrap().plan_for(&s.catalog, ids[2].0).unwrap());
    assert!(old.get("protectionTicket").is_none());
    let ab_old = json!({"left":ids[2].0,"run":start["run"],"libraryGeneration":start["libraryGeneration"],"expectedPlan":old});
    let stage_old = json!({"photo":ids[2].0,"run":start["run"],"libraryGeneration":start["libraryGeneration"],"expectedPlan":old});
    contradict_frozen_clock(&mut s, ids);
    assert_clock_keep_only(&call(&mut s, "cull.state", json!({})), ids[2]);
    restore_same_clock_basis(&mut s, ids);
    assert_clock_keep_only(&call(&mut s, "cull.state", json!({})), ids[2]);

    // Explicit re-evaluation is allowed to clear the protection, not to
    // resurrect the pre-protection decision authority, even on the same
    // exact frame tuple, cursor and reject set in the same run.
    let refreshed = call(&mut s, "cull.refreshStacks", json!({}));
    assert_eq!(refreshed["run"], start["run"]);
    assert_eq!(refreshed["libraryGeneration"], start["libraryGeneration"]);
    assert_eq!(refreshed["photo"], ids[2].0);
    assert_eq!(refreshed["why"], original["why"]);
    assert_eq!(refreshed["plan"]["rejected"], original["plan"]["rejected"]);
    assert_eq!(refreshed["plan"]["leftOut"], original["plan"]["leftOut"]);
    assert_eq!(s.cull_run.as_ref().unwrap().run().stops().frames(0), &ids.map(|id| id.0));
    forbid(&mut s, "cull.keep", &ab_old);
    forbid(&mut s, "cull.commit", &stage_old);
    // Metadata-only routes must not bypass fresh reauthorization by simply
    // omitting the now-required receipt; neither may navigate or mark.
    forbid(&mut s, "cull.commit", &json!({"photo":ids[2].0}));
    forbid(&mut s, "cull.keep", &json!({"left":ids[1].0}));
    assert_clock_marks(&s, ids, [Flag::None; 4]);
    assert_eq!(call(&mut s, "cull.state", json!({}))["photo"], ids[2].0);
    let fresh = json!(s.cull_run.as_ref().unwrap().plan_for(&s.catalog, ids[2].0).unwrap());
    assert!(fresh["protectionTicket"].is_string());
    assert_ne!(fresh, old, "same decision scope needs newly issued authority");
    call(
        &mut s,
        "cull.keep",
        json!({"left":ids[2].0,"run":refreshed["run"],"libraryGeneration":refreshed["libraryGeneration"],"expectedPlan":fresh}),
    );
    assert_clock_marks(&s, ids, [Flag::Reject, Flag::Reject, Flag::Pick, Flag::Reject]);
    call(&mut s, "edit.undo", json!({}));
    assert_clock_marks(&s, ids, [Flag::None; 4]);
    assert_eq!(call(&mut s, "cull.state", json!({}))["photo"], ids[2].0);
    let stage_fresh = json!(s.cull_run.as_ref().unwrap().plan(&s.catalog).unwrap());
    assert!(stage_fresh["protectionTicket"].is_string());
    call(&mut s, "cull.commit", json!({"photo":ids[2].0,"expectedPlan":stage_fresh}));
    assert_clock_marks(&s, ids, [Flag::Reject, Flag::Reject, Flag::Pick, Flag::Reject]);
    call(&mut s, "edit.undo", json!({}));
    assert_clock_marks(&s, ids, [Flag::None; 4]);
}

// Prospective reuse of the existing legacyPresentationTicket: a prior
// ordinary same-tuple Board gesture predating *any* clock protection never
// gains authority from a later explicit Refresh and new row acknowledgment.
#[test]
fn ordinary_legacy_board_receipt_cannot_reauthorize_same_tuple_after_clock_protection_aba() {
    let mut s = Session::new();
    let ids = frozen_clock_fixture(&mut s);
    let start = call(&mut s, "cull.start", json!({"ids":ids.map(|id|id.0)}));
    let original = call(&mut s, "cull.state", json!({}));
    let view = call(&mut s, "cull.board", json!({"rows":2}));
    assert_eq!(view["rows"][0]["frames"], json!(ids.map(|id| id.0)));
    assert!(view.get("legacyPresentationTicket").is_none());
    let (old_seen, old_commit) = clock_legacy_choice_and_seen(&mut s, ids, &view);
    assert_clock_marks(&s, ids, [Flag::None; 4]);
    contradict_frozen_clock(&mut s, ids);
    assert_clock_keep_only(&call(&mut s, "cull.state", json!({})), ids[0]);
    restore_same_clock_basis(&mut s, ids);
    assert_clock_keep_only(&call(&mut s, "cull.state", json!({})), ids[0]);
    let refreshed = call(&mut s, "cull.refreshStacks", json!({}));
    assert_eq!(refreshed["run"], start["run"]);
    assert_eq!(refreshed["photo"], original["photo"]);
    assert_eq!(refreshed["plan"]["rejected"], original["plan"]["rejected"]);
    let fresh = call(&mut s, "cull.board", json!({"rows":2}));
    assert_eq!(fresh["rows"][0]["frames"], view["rows"][0]["frames"]);
    forbid(&mut s, "cull.boardSeen", &old_seen);
    forbid(&mut s, "cull.boardCommit", &old_commit);
    assert_clock_marks(&s, ids, [Flag::None; 4]);
    assert!(fresh["legacyPresentationTicket"].is_string(), "the returning row needs present authority");
    let (_, commit) = clock_legacy_choice_and_seen(&mut s, ids, &fresh);
    // The identical tuple has just been acknowledged, but that must not
    // arm the ordinary command captured before the first disagreement.
    forbid(&mut s, "cull.boardCommit", &old_commit);
    assert_clock_marks(&s, ids, [Flag::None; 4]);
    call(&mut s, "cull.boardCommit", commit);
    assert_clock_marks(&s, ids, [Flag::Pick, Flag::Reject, Flag::Reject, Flag::Reject]);
    call(&mut s, "edit.undo", json!({}));
    assert_clock_marks(&s, ids, [Flag::None; 4]);
    assert_eq!(call(&mut s, "cull.state", json!({}))["photo"], original["photo"]);
}

#[test]
fn protected_clock_same_tuple_metadata_aba_retires_stage_and_ab_ticket() {
    use lightcraft_catalog::CaptureProvenance::RecordedMetadata;
    let mut s = Session::new();
    let ids = frozen_clock_fixture(&mut s);
    let start = call(&mut s, "cull.start", json!({"ids":ids.map(|id|id.0)}));
    contradict_frozen_clock(&mut s, ids);
    let before = call(&mut s, "cull.state", json!({}));
    assert_clock_keep_only(&before, ids[0]);
    let old = json!(s.cull_run.as_ref().unwrap().plan_for(&s.catalog, ids[0].0).unwrap());
    clock_capture(&mut s, ids[3], "2026-11-01T01:30:00.750-09:00", RecordedMetadata);
    clock_capture(&mut s, ids[3], "2026-11-01T01:30:00.750-08:00", RecordedMetadata);
    let current = call(&mut s, "cull.state", json!({}));
    assert_clock_keep_only(&current, ids[0]);
    assert_eq!(current["run"], start["run"]);
    assert_eq!(current["plan"]["clockProtection"], before["plan"]["clockProtection"]);
    let fresh = json!(s.cull_run.as_ref().unwrap().plan_for(&s.catalog, ids[0].0).unwrap());
    assert_ne!(fresh["protectionTicket"], old["protectionTicket"]);
    forbid(&mut s, "cull.keep", &json!({"left":ids[0].0,"expectedPlan":old}));
    forbid(&mut s, "cull.commit", &json!({"photo":ids[0].0,"expectedPlan":old}));
    assert_clock_marks(&s, ids, [Flag::None; 4]);
    call(&mut s, "cull.keep", json!({"left":ids[0].0,"expectedPlan":fresh}));
    assert_clock_marks(&s, ids, [Flag::Pick, Flag::None, Flag::None, Flag::None]);
    call(&mut s, "edit.undo", json!({}));
    assert_clock_marks(&s, ids, [Flag::None; 4]);
}

#[test]
fn protected_clock_legacy_requires_current_exact_explicit_choice() {
    let mut s = Session::new();
    let ids = frozen_clock_fixture(&mut s);
    call(&mut s, "cull.start", json!({"ids":ids.map(|id|id.0)}));
    contradict_frozen_clock(&mut s, ids);
    let view = call(&mut s, "cull.board", json!({"rows":2}));
    let ticket = view["legacyPresentationTicket"].clone();
    assert!(ticket.is_string());
    call(&mut s, "cull.boardSeen", json!({"stop":0,"frames":ids.map(|id|id.0),"legacyPresentationTicket":ticket}));
    let chosen_only = |id: PhotoId| json!({"rows":[{"stop":0,"keep":[id.0]}],"legacyPresentationTicket":ticket});
    forbid(&mut s, "cull.boardCommit", &chosen_only(ids[0]));
    let (_, fresh) = clock_legacy_choice_and_seen(&mut s, ids, &view);
    forbid(&mut s, "cull.boardCommit", &chosen_only(ids[1]));
    assert_clock_marks(&s, ids, [Flag::None; 4]);
    call(&mut s, "cull.boardCommit", fresh);
    assert_clock_marks(&s, ids, [Flag::Pick, Flag::None, Flag::None, Flag::None]);
    call(&mut s, "edit.undo", json!({}));
    assert_clock_marks(&s, ids, [Flag::None; 4]);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn clock_ancillary_missing_legacy_and_present_invalid_are_distinct_across_reopen() {
    for mode in ["legacy", "invalid_marker", "invalid_envelope"] {
        let dir = super::TestDir::new("clock-guard-format");
        let (ids, serial);
        {
            let mut s = Session::new().with_fs();
            s.open_library(&*dir, false).unwrap();
            ids = frozen_clock_fixture(&mut s);
            s.persist().unwrap();
            let state = call(&mut s, "cull.start", json!({"ids":ids.map(|id|id.0)}));
            serial = state["run"].as_u64().unwrap();
            call(&mut s, "cull.go", json!({"photo":ids[2].0}));
            s.close_library().unwrap();
        }
        let members = dir.join("cull-runs").join(format!("run-{serial}.members.json"));
        let checkpoint = dir.join("cull-runs").join(format!("run-{serial}.state.json"));
        let mut m: Value = serde_json::from_slice(&std::fs::read(&members).unwrap()).unwrap();
        let mut c: Value = serde_json::from_slice(&std::fs::read(&checkpoint).unwrap()).unwrap();
        if mode == "invalid_marker" {
            m["clock_guard_version"] = json!("invalid");
        } else {
            m.as_object_mut().unwrap().remove("clock_guard_version");
        }
        if mode == "invalid_envelope" {
            c["clock_guards"] = json!(null);
        } else {
            c.as_object_mut().unwrap().remove("clock_guards");
        }
        std::fs::write(&members, serde_json::to_vec(&m).unwrap()).unwrap();
        std::fs::write(&checkpoint, serde_json::to_vec(&c).unwrap()).unwrap();
        let mut s = Session::new().with_fs();
        s.open_library(&*dir, false).unwrap();
        let state = call(&mut s, "cull.state", json!({}));
        assert_eq!(state["run"], serial);
        assert_eq!(state["photo"], ids[2].0);
        assert_eq!(s.cull_run.as_ref().unwrap().run().stops().frames(0), &ids.map(|id| id.0));
        if mode == "legacy" {
            assert_eq!(state["plan"]["rejected"], json!([ids[0].0, ids[1].0, ids[3].0]));
            assert!(state["plan"].get("clockProtection").is_none());
        } else {
            assert_clock_keep_only(&state, ids[2]);
            assert_eq!(state["plan"]["clockProtection"], "uncertainScope");
        }
        assert_clock_marks(&s, ids, [Flag::None; 4]);
        s.close_library().unwrap();
    }
}

#[test]
fn clock_refresh_reauthorizes_affected_rows_not_unrelated_ordinary_group() {
    let mut s = Session::new();
    let ids = frozen_clock_fixture(&mut s);
    let later = [add(&mut s, 5, "2026-11-01T01:35:00"), add(&mut s, 6, "2026-11-01T01:35:01")];
    let all: Vec<_> = ids.into_iter().chain(later).map(|id| id.0).collect();
    call(&mut s, "cull.start", json!({"ids":all}));
    contradict_frozen_clock(&mut s, ids);
    assert_clock_keep_only(&call(&mut s, "cull.state", json!({})), ids[0]);
    restore_same_clock_basis(&mut s, ids);
    assert_clock_keep_only(&call(&mut s, "cull.state", json!({})), ids[0]);
    let refreshed = call(&mut s, "cull.refreshStacks", json!({}));
    assert!(refreshed["plan"]["protectionTicket"].is_string());
    let ordinary = call(&mut s, "cull.go", json!({"photo":later[0].0}));
    assert_eq!(ordinary["plan"]["rejected"], json!([later[1].0]));
    assert!(ordinary["plan"].get("protectionTicket").is_none());
    assert!(ordinary["plan"].get("clockProtection").is_none());
    assert_clock_marks(&s, ids, [Flag::None; 4]);
    assert_eq!(later.map(|id| flag(&s, id)), [Flag::None; 2]);
}

#[test]
fn protected_clock_legacy_same_tuple_metadata_aba_retires_page_presentation() {
    use lightcraft_catalog::CaptureProvenance::RecordedMetadata;
    let mut s = Session::new();
    let ids = frozen_clock_fixture(&mut s);
    call(&mut s, "cull.start", json!({"ids":ids.map(|id|id.0)}));
    contradict_frozen_clock(&mut s, ids);
    let old = call(&mut s, "cull.board", json!({"rows":2}));
    let (old_seen, old_commit) = clock_legacy_choice_and_seen(&mut s, ids, &old);
    clock_capture(&mut s, ids[3], "2026-11-01T01:30:00.750-09:00", RecordedMetadata);
    clock_capture(&mut s, ids[3], "2026-11-01T01:30:00.750-08:00", RecordedMetadata);
    let fresh = call(&mut s, "cull.board", json!({"rows":2}));
    assert_eq!(fresh["rows"][0]["frames"], old["rows"][0]["frames"]);
    assert_eq!(fresh["rows"][0]["clockProtection"], old["rows"][0]["clockProtection"]);
    assert_ne!(fresh["legacyPresentationTicket"], old["legacyPresentationTicket"]);
    forbid(&mut s, "cull.boardSeen", &old_seen);
    forbid(&mut s, "cull.boardCommit", &old_commit);
    let (_, commit) = clock_legacy_choice_and_seen(&mut s, ids, &fresh);
    forbid(&mut s, "cull.boardCommit", &old_commit);
    assert_clock_marks(&s, ids, [Flag::None; 4]);
    call(&mut s, "cull.boardCommit", commit);
    assert_clock_marks(&s, ids, [Flag::Pick, Flag::None, Flag::None, Flag::None]);
    call(&mut s, "edit.undo", json!({}));
    assert_clock_marks(&s, ids, [Flag::None; 4]);
}
