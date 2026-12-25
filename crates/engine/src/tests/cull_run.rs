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

#[test]
fn backlog_sitting_starts_only_an_open_run_and_counts_stay_consistent() {
    let (mut s, [a, b, c, d]) = fixture();
    s.commit("pick elsewhere", Op::SetFlag { id: d, flag: Flag::Pick }).unwrap();
    let summary = call(&mut s, "backlog.summary", json!({}));
    assert_eq!(summary["undecided"], 3);
    let result = call(&mut s, "backlog.sitting", json!({"minutes":1}));
    assert_eq!(result["sitting"]["photos"], 3);
    assert_eq!(call(&mut s, "cull.state", json!({}))["counts"]["photos"], 3);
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
