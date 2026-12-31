//! Actual two-photo comparison surface: no result from unrendered or retired
//! pair, no incidental Review rails, and exact single-pick/Keep semantics.
use super::Mode;
use crate::{headless::Headless, tests::fixtures::SyntheticLibrary};
use lightcraft_catalog::{Flag, PhotoId};
use serde_json::{Value, json};
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(20);

fn ask(h: &mut Headless, method: &str, params: Value) {
    let r = h.request(method, params, WAIT);
    assert_eq!(r["ok"], true, "{method}: {r}");
}
fn key(h: &mut Headless, key: &str) {
    ask(h, "ui.key", json!({"key":key}));
}
fn rect(h: &Headless, name: &str) -> egui::Rect {
    crate::control::widget_rect(&h.app, name).unwrap_or_else(|| panic!("missing actual {name}"))
}
fn opened(name: &str) -> (SyntheticLibrary, Headless, Vec<PhotoId>) {
    opened_with(SyntheticLibrary::with_photos(name, 4))
}
fn opened_with(lib: SyntheticLibrary) -> (SyntheticLibrary, Headless, Vec<PhotoId>) {
    let mut app = lib.on_disk_app();
    let mut ids = app.session.visible_cloned();
    ids.sort_unstable();
    app.run("stack.group", json!({"ids":ids,"top":ids[0],"collapsed":false})).unwrap();
    let mut h = Headless::new(app, [1440.0, 900.0], 1.0);
    h.view.ctx.enable_accesskit();
    h.app.run("view.cull", json!({"ids":ids,"name":"Authored comparison"})).unwrap();
    key(&mut h, "Enter");
    key(&mut h, "B");
    assert!(
        h.step_until(WAIT, |h| {
            h.app.cull_view.mode == Mode::AB && crate::control::widget_hit(&h.app, "cull:ab-pick-active").is_some_and(|hit| hit.enabled)
        }),
        "two actual decision-quality pictures must finish presenting"
    );
    (lib, h, ids)
}

fn staged(h: &Headless) -> PhotoId {
    PhotoId(h.app.session.cull_run.as_ref().unwrap().staged().unwrap())
}
fn all_open(h: &Headless, ids: &[PhotoId]) -> bool {
    ids.iter().all(|id| h.app.session.catalog.photo(*id).unwrap().flag == Flag::None)
}
fn enabled(h: &Headless, id: &str) -> bool {
    crate::control::widget_hit(&h.app, id).is_some_and(|hit| hit.enabled)
}

#[test]
fn paired_compare_has_real_fitted_photos_explicit_roles_and_one_safe_decision_bar() {
    let (_lib, mut h, ids) = opened("compare-pair-geometry");
    let active = staged(&h);
    let candidate = PhotoId(super::snapshot(&h.app).unwrap().frames.iter().find(|f| f.id != active.0).unwrap().id);
    let selection = h.app.session.selection.clone();
    for [w, height] in [[1440.0, 900.0], [1100.0, 700.0], [1025.0, 700.0]] {
        h.size = egui::vec2(w, height);
        h.step();
        assert!(h.step_until(WAIT, |h| enabled(h, "cull:ab-pick-active")));
        let l = rect(&h, &format!("cull:ab-image:{}", candidate.0));
        let r = rect(&h, &format!("cull:ab-image:{}", active.0));
        assert!(l.is_positive() && r.is_positive() && l.right() < r.left());
        assert!((l.center().y - r.center().y).abs() <= 1.0);
        assert!(l.width() + r.width() > w * 0.70, "photographs dominate the body: {l:?} {r:?}");
        let pick = rect(&h, "cull:ab-pick-active");
        assert!(pick.top() >= l.bottom() && pick.top() >= r.bottom() && pick.height() >= 38.0);
        assert!(h.app.widgets.iter().all(|(id, _)| !id.starts_with("cull:frame:") && !id.starts_with("cull:stop:")));
        assert!(!h.painted_text().iter().any(|s| s == "CURRENT STACK" || s == "Faces"));
        assert!(h.painted_text().iter().any(|s| s.contains("Candidate")));
        assert!(h.painted_text().iter().any(|s| s.contains("Active frame")));
    }
    let tree = h.view.accesskit.as_ref().expect("actual AX tree");
    for role in ["Candidate", "Active frame", "Pick active", "Return to frame"] {
        assert!(tree.nodes.iter().any(|(_, n)| n.label().or(n.value()).is_some_and(|s| s.contains(role))), "missing accessible {role}");
    }
    ask(&mut h, "ui.clickWidget", json!({"id":"cull:ab-stage-candidate"}));
    assert_eq!(staged(&h), candidate);
    assert!(all_open(&h, &ids));
    assert_eq!(h.app.session.selection, selection);
    ask(&mut h, "ui.clickWidget", json!({"id":"cull:ab-return"}));
    assert_eq!(h.app.cull_view.mode, Mode::Stage);
    assert_eq!(staged(&h), candidate);
}

fn pointer(h: &mut Headless, at: egui::Pos2, pressed: bool) {
    h.events.push(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
    h.step();
}

#[test]
fn pair_aba_retires_pressed_keep_and_fresh_pick_only_marks_active() {
    let (_lib, mut h, ids) = opened("compare-pair-press");
    let active = staged(&h);
    let candidate = PhotoId(super::snapshot(&h.app).unwrap().frames.iter().find(|f| f.id != active.0).unwrap().id);
    let selection = h.app.session.selection.clone();
    let at = rect(&h, "cull:ab-keep").center();
    h.events.push(egui::Event::PointerMoved(at));
    h.step();
    pointer(&mut h, at, true);
    assert!(all_open(&h, &ids));
    // Real command roundtrip in the same native event interval, without a
    // new completed pair draw, must revoke the old down even at an exact hit.
    h.app.run("cull.go", json!({"photo":candidate.0})).unwrap();
    h.app.run("cull.go", json!({"photo":active.0})).unwrap();
    pointer(&mut h, at, false);
    assert!(all_open(&h, &ids));
    assert_eq!(staged(&h), active);
    assert!(h.step_until(WAIT, |h| enabled(h, "cull:ab-keep")));
    let at = rect(&h, "cull:ab-keep").center();
    h.events.push(egui::Event::PointerMoved(at));
    h.step();
    pointer(&mut h, at, true);
    h.app.run("cullView.ab", json!({})).unwrap();
    h.app.run("cullView.ab", json!({})).unwrap();
    assert_eq!(h.app.cull_view.mode, Mode::AB);
    pointer(&mut h, at, false);
    assert!(all_open(&h, &ids));
    assert!(h.step_until(WAIT, |h| enabled(h, "cull:ab-pick-active")));
    ask(&mut h, "ui.clickWidget", json!({"id":"cull:ab-pick-active"}));
    assert!(h.step_until(WAIT, |h| h.app.session.catalog.photo(active).unwrap().flag == Flag::Pick));
    assert!(ids.iter().filter(|id| **id != active).all(|id| h.app.session.catalog.photo(*id).unwrap().flag == Flag::None));
    assert_eq!(h.app.session.selection, selection);
    key(&mut h, "Backspace");
    assert!(h.step_until(WAIT, |h| all_open(h, &ids)));
}

fn ax_id(h: &Headless, widget: &str) -> egui::accesskit::NodeId {
    let hit = crate::control::widget_hit(&h.app, widget).expect("actual real response");
    let id = hit.id.accesskit_id();
    let tree = craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).unwrap();
    let node = tree.update().nodes.iter().find(|(key, _)| *key == id).expect("real response in native tree").1.clone();
    assert_eq!(node.role(), egui::accesskit::Role::Button);
    assert!(node.supports_action(egui::accesskit::Action::Click));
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
fn exact_group_kept(h: &Headless, ids: &[PhotoId], keep: PhotoId) -> bool {
    ids.iter().all(|id| h.app.session.catalog.photo(*id).unwrap().flag == if *id == keep { Flag::Pick } else { Flag::Reject })
}

#[test]
fn retired_ax_pair_id_cannot_commit_but_current_keep_remains_real() {
    let (_lib, mut h, ids) = opened("compare-ax-pair");
    let active = staged(&h);
    let old_id = ax_id(&h, "cull:ab-keep");
    key(&mut h, "Escape");
    assert_eq!(h.app.cull_view.mode, Mode::Stage);
    assert_eq!(staged(&h), active);
    key(&mut h, "B");
    assert!(h.step_until(WAIT, |h| enabled(h, "cull:ab-keep")));
    let current_id = ax_id(&h, "cull:ab-keep");
    assert_ne!(current_id, old_id);
    ax_click(&mut h, old_id);
    assert!(all_open(&h, &ids));
    ax_click(&mut h, current_id);
    assert!(h.step_until(WAIT, |h| exact_group_kept(h, &ids, active)));
    key(&mut h, "Backspace");
    assert!(h.step_until(WAIT, |h| all_open(h, &ids)));
}

#[test]
fn left_keep_binding_applies_the_actual_candidate_group_not_a_single_pick() {
    let (_lib, mut h, ids) = opened("compare-exact-left-keep");
    let active = staged(&h);
    let candidate = PhotoId(super::snapshot(&h.app).unwrap().frames.iter().find(|f| f.id != active.0).unwrap().id);
    key(&mut h, ",");
    assert!(h.step_until(WAIT, |h| exact_group_kept(h, &ids, candidate)));
    key(&mut h, "Backspace");
    assert!(h.step_until(WAIT, |h| all_open(h, &ids)));
}

fn enter_event() -> egui::Event {
    egui::Event::Key { key: egui::Key::Enter, physical_key: Some(egui::Key::Enter), pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }
}
fn focus_ab(h: &mut Headless, widget: &str) {
    let hit = crate::control::widget_hit(&h.app, widget).expect("actual native widget");
    h.events.push(egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
        action: egui::accesskit::Action::Focus,
        target_tree: egui::accesskit::TreeId::ROOT,
        target_node: hit.id.accesskit_id(),
        data: None,
    }));
    h.step();
    assert_eq!(h.view.ctx.memory(|m| m.focused()), Some(hit.id), "AX Focus must reach the actual AB button");
}
fn active_only(h: &Headless, ids: &[PhotoId], active: PhotoId) -> bool {
    ids.iter().all(|id| h.app.session.catalog.photo(*id).unwrap().flag == if *id == active { Flag::Pick } else { Flag::None })
}

#[test]
fn ab_authority_focused_pick_and_stage_enter_never_become_group_keep() {
    let (_lib, mut h, ids) = opened("ab-focused-enter");
    let active = staged(&h);
    let selection = h.app.session.selection.clone();
    focus_ab(&mut h, "cull:ab-pick-active");
    key(&mut h, "Enter");
    assert!(h.step_until(WAIT, |h| active_only(h, &ids, active)), "focused Pick must not reject any sibling");
    key(&mut h, "Backspace");
    assert!(h.step_until(WAIT, |h| all_open(h, &ids)));
    key(&mut h, "B");
    assert!(h.step_until(WAIT, |h| enabled(h, "cull:ab-stage-candidate")));
    let active = staged(&h);
    let candidate = PhotoId(super::snapshot(&h.app).unwrap().frames.iter().find(|f| f.id != active.0).unwrap().id);
    focus_ab(&mut h, "cull:ab-stage-candidate");
    key(&mut h, "Enter");
    assert!(h.step_until(WAIT, |h| staged(h) == candidate));
    assert!(all_open(&h, &ids), "focused Stage is nondecision");
    assert_eq!(h.app.session.selection, selection);
    key(&mut h, "Escape");
    key(&mut h, "B");
    assert!(h.step_until(WAIT, |h| enabled(h, "cull:ab-keep")));
    assert_eq!(staged(&h), candidate);
    // A separate real fresh pair with no focused widget retains unowned
    // Enter as a group Keep. No synthetic focus-clearing or mock action.
    let (_tab_lib, mut tab, tab_ids) = opened("ab-tab-enter-batch");
    assert!(tab.view.ctx.memory(|m| m.focused().is_none()));
    tab.events.push(egui::Event::Key {
        key: egui::Key::Tab,
        physical_key: Some(egui::Key::Tab),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    tab.events.push(enter_event());
    tab.step();
    assert!(
        tab_ids.iter().all(|id| tab.app.session.catalog.photo(*id).unwrap().flag != Flag::Reject),
        "Tab+Enter must defer to native focus, not globally reject siblings"
    );
    let (_fresh_lib, mut fresh, fresh_ids) = opened("ab-unowned-enter");
    let active = staged(&fresh);
    assert!(fresh.view.ctx.memory(|m| m.focused().is_none()));
    key(&mut fresh, "Enter");
    assert!(fresh.step_until(WAIT, |h| exact_group_kept(h, &fresh_ids, active)));
}

#[test]
fn ab_authority_simultaneous_pointer_or_ax_click_and_enter_only_owns_the_clicked_button() {
    let (_lib, mut h, ids) = opened("ab-input-batch");
    let active = staged(&h);
    let at = rect(&h, "cull:ab-pick-active").center();
    h.events.push(egui::Event::PointerMoved(at));
    h.events.push(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
    h.events.push(enter_event());
    h.step();
    assert!(all_open(&h, &ids), "Enter cannot decide a group while the pointer is choosing a real button");
    pointer(&mut h, at, false);
    assert!(h.step_until(WAIT, |h| active_only(h, &ids, active)));
    key(&mut h, "Backspace");
    assert!(h.step_until(WAIT, |h| all_open(h, &ids)));
    key(&mut h, "B");
    assert!(h.step_until(WAIT, |h| enabled(h, "cull:ab-pick-active")));
    let active = staged(&h);
    let node = ax_id(&h, "cull:ab-pick-active");
    h.events.push(egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
        action: egui::accesskit::Action::Click,
        target_tree: egui::accesskit::TreeId::ROOT,
        target_node: node,
        data: None,
    }));
    h.events.push(enter_event());
    h.step();
    assert!(h.step_until(WAIT, |h| active_only(h, &ids, active)), "same-batch AX Pick must not become Keep");
}

#[test]
fn ab_authority_modal_aba_and_stale_release_then_fresh_down_do_not_commit() {
    let (_lib, mut h, ids) = opened("ab-modal-aba");
    let at = rect(&h, "cull:ab-keep").center();
    let prior_ax = ax_id(&h, "cull:ab-keep");
    let prior_revision = super::ab::revision(&h.app);
    let active = staged(&h);
    let selection = h.app.session.selection.clone();
    h.events.push(egui::Event::PointerMoved(at));
    h.step();
    pointer(&mut h, at, true);
    assert!(super::ab::ready(&h.app));
    h.app.run("app.settings", json!({"tab":"general"})).unwrap();
    assert!(h.app.ui.dialog.is_some());
    assert!(!super::ab::ready(&h.app), "opening Settings retires the completed pair before another paint");
    assert_ne!(prior_revision, super::ab::revision(&h.app));
    // Actual control cancel dispatched before a paint; route returns to the
    // same mode, pair, and source, not an artificial mutation of a dialog.
    let (req, _) = crate::control::ControlRequest::new("ui.dialog.cancel", json!({}));
    let ctx = h.view.ctx.clone();
    assert!(matches!(crate::control::handle(&mut h.app,&ctx,&req),crate::control::Outcome::Done(reply) if reply["ok"] == true));
    assert!(h.app.ui.dialog.is_none());
    assert_eq!(h.app.cull_view.mode, Mode::AB);
    assert!(!super::ab::ready(&h.app), "closing Settings cannot revive the retired pair");
    // The geometry registry still describes the last completed paint:
    // step_until tests its predicate before stepping. Wait for a new
    // genuinely completed picture pair and its enabled native decision.
    // A real shortcut in this interval must not decide or arm the pair.
    h.app.run("cullView.start", json!({})).unwrap();
    assert!(all_open(&h, &ids));
    assert!(h.app.cull_view.armed.is_none());
    assert!(h.step_until(WAIT, |h| super::ab::ready(&h.app) && enabled(h, "cull:ab-keep")));
    let current_ax = ax_id(&h, "cull:ab-keep");
    assert_ne!(prior_ax, current_ax, "modal ABA retires exact native button identity");
    // A stale release followed by a new down is not an ordered same-pass
    // click. Only a later genuine release can own the new press.
    h.events.push(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
    h.events.push(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
    h.step();
    assert!(all_open(&h, &ids));
    pointer(&mut h, egui::pos2(5.0, 5.0), false);
    assert!(all_open(&h, &ids));
    ax_click(&mut h, prior_ax);
    assert!(all_open(&h, &ids), "retired modal button's AX click is not the current pair");
    assert_eq!(staged(&h), active);
    assert_eq!(h.app.session.selection, selection);
    ax_click(&mut h, current_ax);
    assert!(h.step_until(WAIT, |h| exact_group_kept(h, &ids, active)), "current native Keep still owns its group");
    key(&mut h, "Backspace");
    assert!(h.step_until(WAIT, |h| all_open(h, &ids)));
}

#[test]
fn ab_authority_pending_library_open_retires_pair_and_held_press_even_on_refusal() {
    let (_lib, mut h, ids) = opened("ab-library-open-aba");
    // Real different authored destination, held locked so the attempted
    // open returns to the exact same old library, not a new generation.
    let other = SyntheticLibrary::new("ab-locked-library-destination");
    let blocked = other.paths()[0].parent().unwrap().join("blocked-library");
    lightcraft_engine::Session::new().with_fs().open_library(&blocked, false).unwrap();
    let _held = lightcraft_catalog::LibraryLock::acquire(&blocked, "another test library owner").unwrap();
    let active = staged(&h);
    let generation = h.app.session.library_generation();
    let run = h.app.session.cull_run.as_ref().unwrap().serial;
    let selection = h.app.session.selection.clone();
    let at = rect(&h, "cull:ab-keep").center();
    let prior_ax = ax_id(&h, "cull:ab-keep");
    h.events.push(egui::Event::PointerMoved(at));
    h.step();
    pointer(&mut h, at, true);
    assert!(super::ab::ready(&h.app));
    let open = crate::menus::menubar::run_item(&mut h.app, "app.openLibrary", json!({"path":blocked.to_string_lossy()}));
    assert_eq!(open, Ok(Value::Null));
    assert!(crate::library_open::blocks_input(&h.app));
    // The real menu and cull command routes must refuse before any new
    // frame can retire the old button or present the Opening message.
    assert!(crate::menus::menubar::run_item(&mut h.app, "photo.pick", json!({})).is_err());
    h.app.run("cullView.start", json!({})).unwrap();
    assert!(all_open(&h, &ids), "a waiting library open must own the old pair's input");
    pointer(&mut h, at, false);
    assert!(h.step_until(WAIT, |h| !crate::library_open::blocks_input(&h.app)));
    assert_eq!(h.app.session.library_generation(), generation, "the locked destination must be refused");
    assert_eq!(h.app.session.cull_run.as_ref().unwrap().serial, run);
    assert_eq!(h.app.cull_view.mode, Mode::AB);
    assert_eq!(staged(&h), active);
    assert_eq!(h.app.session.selection, selection);
    assert!(all_open(&h, &ids), "old held press did not Keep when the opening failed");
    assert!(h.step_until(WAIT, |h| enabled(h, "cull:ab-keep")));
    let current_ax = ax_id(&h, "cull:ab-keep");
    assert_ne!(prior_ax, current_ax, "actual pending-open ABA retires the previous native identity");
    ax_click(&mut h, prior_ax);
    assert!(all_open(&h, &ids));
    ax_click(&mut h, current_ax);
    assert!(h.step_until(WAIT, |h| exact_group_kept(h, &ids, active)));
    key(&mut h, "Backspace");
    assert!(h.step_until(WAIT, |h| all_open(h, &ids)));
}

#[test]
fn ab_authority_hidden_completion_and_tiny_resize_retire_previously_visible_pair() {
    let (_lib, mut h, ids) = opened("ab-hidden-resize");
    let active = staged(&h);
    // Reuse only a real completed proof from this authored actual pair,
    // simulate host rejecting it as hidden, then use public shortcut route.
    let p = super::ab::test_completed_presentation(&h.app).expect("actual completed pair");
    let ctx = h.view.ctx.clone();
    super::apply_presentation(&mut h.app, &ctx, p, true);
    h.app.run("cullView.left", json!({})).unwrap();
    assert!(all_open(&h, &ids), "hidden host completion cannot authorize comparison Keep");
    assert!(h.step_until(WAIT, |h| enabled(h, "cull:ab-keep")));
    let (req, _) = crate::control::ControlRequest::new("ui.resize", json!({"width":400,"height":300}));
    let ctx = h.view.ctx.clone();
    assert!(matches!(crate::control::handle(&mut h.app,&ctx,&req),crate::control::Outcome::Done(reply) if reply["ok"] == true));
    h.app.run("cullView.start", json!({})).unwrap();
    assert!(all_open(&h, &ids), "accepted host resize retires the pair before a following raw command");
    h.size = egui::vec2(400.0, 300.0);
    h.events.push(enter_event());
    h.step();
    assert!(all_open(&h, &ids), "resize and Enter before new tiny body cannot use old presentation");
    assert_eq!(staged(&h), active);
    assert!(!enabled(&h, "cull:ab-keep"));
    h.size = egui::vec2(1440.0, 900.0);
    assert!(h.step_until(WAIT, |h| enabled(h, "cull:ab-keep")));
    assert!(all_open(&h, &ids));
}

#[test]
fn ab_authority_missing_exact_plan_receipt_cannot_authorize_group_keep() {
    let (_lib, mut h, ids) = opened("ab-missing-plan");
    // Adversarial *receipt* fixture derived from an actually rendered pair,
    // not a claim this is an engine-produced valid unknown plan. Keep must
    // refuse and render disabled until a real exact scope completes again.
    super::ab::test_forget_group_plan(&mut h.app);
    h.events.push(enter_event());
    h.step();
    assert!(all_open(&h, &ids));
    assert!(!enabled(&h, "cull:ab-keep"));
    assert!(h.step_until(WAIT, |h| enabled(h, "cull:ab-keep")));
    // The original input was a real down-only event. Egui derives repeat
    // from its held-key state, so another down cannot become a fresh Keep
    // merely because the exact plan has now returned.
    assert!(h.view.ctx.input(|i| i.key_down(egui::Key::Enter)));
    assert!(h.view.ctx.memory(|m| m.focused().is_none()));
    h.events.push(enter_event());
    h.step();
    assert!(all_open(&h, &ids), "a held Enter must not commit the newly completed plan");
    ask(&mut h, "ui.key", json!({"key":"Enter","action":"up"}));
    assert!(!h.view.ctx.input(|i| i.key_down(egui::Key::Enter)));
    assert!(h.view.ctx.memory(|m| m.focused().is_none()));
    assert!(enabled(&h, "cull:ab-keep"));
    assert!(all_open(&h, &ids));
    let active = staged(&h);
    key(&mut h, "Enter");
    assert!(h.step_until(WAIT, |h| exact_group_kept(h, &ids, active)));
}

#[test]
fn ab_authority_singleton_legacy_left_and_right_remain_exact_explicit_keep() {
    let lib = SyntheticLibrary::with_photos("ab-singleton-key", 1);
    let mut app = lib.on_disk_app();
    let id = app.session.visible_cloned()[0];
    let mut h = Headless::new(app, [1025.0, 700.0], 1.0);
    h.app.run("view.cull", json!({"ids":[id],"name":"Singleton"})).unwrap();
    key(&mut h, "Enter");
    key(&mut h, "B");
    assert!(h.step_until(WAIT, |h| h.app.cull_view.displayed_ready));
    assert!(super::snapshot(&h.app).is_some_and(|s| super::ab::pair(&h.app, &s).is_none()));
    key(&mut h, ",");
    assert!(h.step_until(WAIT, |h| h.app.session.catalog.photo(id).unwrap().flag == Flag::Pick));
    key(&mut h, "Backspace");
    assert!(h.step_until(WAIT, |h| h.app.session.catalog.photo(id).unwrap().flag == Flag::None));
    key(&mut h, "B");
    assert!(h.step_until(WAIT, |h| h.app.cull_view.mode == Mode::AB && h.app.cull_view.displayed_ready));
    key(&mut h, ".");
    assert!(h.step_until(WAIT, |h| h.app.session.catalog.photo(id).unwrap().flag == Flag::Pick));
}

/// Read the actual image mesh from the last native paint. Its texture ID and
/// UVs prove what was drawn, not merely the state a command requested.
fn painted_image(h: &Headless, name: &str) -> (egui::TextureId, egui::Rect) {
    let wanted = rect(h, name);
    h.view
        .painted_shapes()
        .into_iter()
        .find_map(|shape| match shape {
            egui::epaint::Shape::Mesh(mesh) if mesh.calc_bounds() == wanted => {
                let uv = mesh.vertices.iter().fold(egui::Rect::NOTHING, |r, v| r.union(egui::Rect::from_min_max(v.uv, v.uv)));
                Some((mesh.texture_id, uv))
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("No painted image for {name} at {wanted:?}"))
}
fn paint_pair(h: &Headless, ids: [PhotoId; 2], kind: &str) -> [(egui::TextureId, egui::Rect); 2] {
    ids.map(|id| painted_image(h, &format!("cull:ab-{kind}:{}", id.0)))
}

#[test]
fn linked_compare_paints_matching_real_regions_and_both_panes_respond_to_input() {
    let (_lib, mut h, ids) = opened_with(SyntheticLibrary::with_dimensions("ab-linked-regions", 4, [1194, 958]));
    let active = staged(&h);
    let candidate = PhotoId(super::snapshot(&h.app).unwrap().frames.iter().find(|f| f.id != active.0).unwrap().id);
    let pair = [candidate, active];
    let selection = h.app.session.selection.clone();
    let full = paint_pair(&h, pair, "image");
    let original = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
    assert_eq!(full[0].1, original);
    assert_eq!(full[1].1, original);
    let initial = paint_pair(&h, pair, "region");
    assert_ne!(initial[0].0, initial[1].0, "candidate and active must use different actual textures");
    assert_eq!(initial[0].0, full[0].0);
    assert_eq!(initial[1].0, full[1].0);
    assert_eq!(initial[0].1, initial[1].1);
    assert!(initial[0].1.width() < 0.5 && initial[0].1.height() < 0.5);

    // A real pointer click on the candidate sets the matching region in
    // both panes, without staging it or changing the fitted composition.
    let left = rect(&h, &format!("cull:ab-image:{}", candidate.0));
    let at = left.min + left.size() * 0.28;
    ask(&mut h, "ui.click", json!({"x":at.x,"y":at.y}));
    assert!(h.step_until(WAIT, |h| enabled(h, "cull:ab-keep")));
    let moved = paint_pair(&h, pair, "region");
    assert_eq!(moved[0].1, moved[1].1);
    assert_ne!(initial[0].1, moved[0].1);
    assert_eq!(paint_pair(&h, pair, "image")[0].1, original);
    assert_eq!(staged(&h), active);
    assert!(all_open(&h, &ids));

    // The existing accessible button/shortcut must zoom both actual
    // pictures to the same UVs; a real held drag on the active image
    // then moves both, rather than quietly selecting another frame.
    ask(&mut h, "ui.clickWidget", json!({"id":"cull:ab-zoom"}));
    assert!(h.step_until(WAIT, |h| enabled(h, "cull:ab-keep")));
    let zoomed = paint_pair(&h, pair, "image");
    assert_eq!(zoomed[0].1, zoomed[1].1);
    assert!(zoomed[0].1.width() < 0.9 && zoomed[0].1.height() < 0.9);
    let right = rect(&h, &format!("cull:ab-image:{}", active.0));
    let start = right.center();
    h.events.push(egui::Event::PointerMoved(start));
    h.step();
    pointer(&mut h, start, true);
    let end = start - egui::vec2(90.0, 65.0);
    h.events.push(egui::Event::PointerMoved(end));
    h.step();
    pointer(&mut h, end, false);
    assert!(h.step_until(WAIT, |h| enabled(h, "cull:ab-keep")));
    let panned = paint_pair(&h, pair, "image");
    assert_eq!(panned[0].1, panned[1].1);
    assert!(panned[0].1.center().distance(zoomed[0].1.center()) > 0.03);
    let region = paint_pair(&h, pair, "region");
    assert_eq!(region[0].1, region[1].1);
    assert_eq!(region[0].0, panned[0].0);
    assert_eq!(region[1].0, panned[1].0);
    assert!(region[0].1.center().distance(panned[0].1.center()) < 0.001);

    key(&mut h, "Z");
    assert!(h.step_until(WAIT, |h| enabled(h, "cull:ab-keep")));
    assert_eq!(paint_pair(&h, pair, "image")[1].1, original);
    assert_eq!(staged(&h), active);
    assert_eq!(h.app.session.selection, selection);
    assert!(all_open(&h, &ids));
}

#[test]
fn linked_inspection_has_real_native_keyboard_and_ax_controls_at_compact_size() {
    let (_lib, mut h, ids) = opened_with(SyntheticLibrary::with_dimensions("ab-linked-keyboard", 4, [1194, 958]));
    let active = staged(&h);
    let candidate = PhotoId(super::snapshot(&h.app).unwrap().frames.iter().find(|f| f.id != active.0).unwrap().id);
    let pair = [candidate, active];
    h.size = egui::vec2(1025.0, 700.0);
    h.step();
    assert!(h.step_until(WAIT, |h| enabled(h, "cull:ab-keep")));
    assert!(pair.iter().all(|id| crate::control::widget_rect(&h.app, &format!("cull:ab-region:{}", id.0)).is_none()));
    let tree = craft::ui::runtime::windows::WindowHost::of(&h.view.ctx).access_tree(egui::ViewportId::ROOT).unwrap();
    let update = tree.update();
    let nodes: Vec<_> = update
        .nodes
        .iter()
        .filter(|(_, node)| {
            node.role() == egui::accesskit::Role::Button
                && node.label().is_some_and(|name| name == "Inspect matching region")
                && node.supports_action(egui::accesskit::Action::Click)
        })
        .map(|(id, _)| *id)
        .collect();
    assert_eq!(nodes.len(), 2, "each real painted pane has a native inspection action");
    ax_click(&mut h, nodes[0]);
    assert!(h.step_until(WAIT, |h| enabled(h, "cull:ab-keep")));
    let zoomed = paint_pair(&h, pair, "image");
    assert_eq!(zoomed[0].1, zoomed[1].1);
    assert!(zoomed[0].1.width() < 0.9);
    // Focus and Enter belong to the actual pane; they toggle linked fit
    // rather than silently applying a Keep to the group's active member.
    h.events.push(egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
        action: egui::accesskit::Action::Focus,
        target_tree: egui::accesskit::TreeId::ROOT,
        target_node: nodes[1],
        data: None,
    }));
    h.step();
    key(&mut h, "Enter");
    assert!(h.step_until(WAIT, |h| enabled(h, "cull:ab-keep")));
    let full = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
    assert_eq!(paint_pair(&h, pair, "image")[0].1, full);
    assert_eq!(paint_pair(&h, pair, "image")[1].1, full);
    assert_eq!(staged(&h), active);
    assert!(all_open(&h, &ids));
}

fn assert_ab_reference_rect(h: &Headless, name: &str, at: [f32; 4]) {
    let r = rect(h, name);
    let actual = [r.left(), r.top(), r.width(), r.height()];
    assert!(actual.iter().zip(at).all(|(a, b)| (*a - b).abs() <= 2.0), "{name}: actual {actual:?}, expected {at:?}");
}

fn assert_ab_reference_paint(h: &Headless) {
    let shapes = h.view.painted_shapes();
    let near = |a: f32, b: f32| (a - b).abs() <= 1.0;
    let p = crate::theme::ShellPalette::current(&h.view.ctx);
    assert!(
        shapes.iter().any(|s| matches!(s, egui::epaint::Shape::LineSegment { points, stroke }
            if near(points[0].y, 786.0) && near(points[1].y, 786.0)
                && (points[1].x - points[0].x).abs() >= 1380.0 && stroke.color == p.divider)),
        "actual full-width decision divider"
    );
    assert!(
        shapes.iter().any(|s| matches!(s, egui::epaint::Shape::Rect(r)
            if near(r.rect.left(), 730.0) && near(r.rect.right(), 1412.0)
                && near(r.rect.top(), 178.0) && near(r.rect.bottom(), 662.0)
                && near(r.stroke.width, 2.0) && r.stroke.color == p.accent)),
        "actual active photo border"
    );
    for (label, y) in [("Compare two frames", 74.0), ("Authored comparison", 111.0)] {
        let text = shapes
            .iter()
            .find_map(|s| match s {
                egui::epaint::Shape::Text(t) if t.galley.text() == label => Some(t),
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing actual painted {label}"));
        assert!(near(text.pos.x, 28.0) && near(text.pos.y, y), "{label}: actual anchor {:?}", text.pos);
    }
}

#[test]
fn wide_compare_matches_reference_photographs_regions_and_decision_anchors() {
    let (_lib, mut h, ids) = opened_with(SyntheticLibrary::with_dimensions("ab-reference-wide", 4, [1194, 958]));
    let active = staged(&h);
    let candidate = PhotoId(super::snapshot(&h.app).unwrap().frames.iter().find(|f| f.id != active.0).unwrap().id);
    let selection = h.app.session.selection.clone();
    for (id, photo_x, region_x) in [(candidate, 70.0, 36.0), (active, 772.0, 738.0)] {
        assert_ab_reference_rect(&h, &format!("cull:ab-image:{}", id.0), [photo_x, 181.0, 597.0, 479.0]);
        assert_ab_reference_rect(&h, &format!("cull:ab-region:{}", id.0), [region_x, 674.0, 90.0, 90.0]);
    }
    for (name, expected) in [
        ("cull:ab-stage-candidate", [925.0, 804.0, 125.0, 44.0]),
        ("cull:ab-pick-active", [1061.0, 804.0, 125.0, 44.0]),
        ("cull:ab-keep", [1197.0, 804.0, 215.0, 44.0]),
        ("cull:ab-return", [1241.0, 13.0, 169.0, 34.0]),
    ] {
        assert_ab_reference_rect(&h, name, expected);
        assert!(enabled(&h, name), "{name} must be a real enabled control");
    }
    assert_ab_reference_paint(&h);
    assert!(h.painted_text().iter().any(|s| s == "Stage candidate"));
    assert!(h.painted_text().iter().any(|s| s == "Pick active"));
    assert!(h.painted_text().iter().all(|s| !s.contains("100%")));
    // Compact body retains its old control geometry and actual linked UVs.
    h.size = egui::vec2(1025.0, 700.0);
    h.step();
    assert!(h.step_until(WAIT, |h| enabled(h, "cull:ab-keep")));
    assert_ab_reference_rect(&h, "cull:ab-keep", [797.0, 638.0, 212.0, 42.0]);
    assert_eq!(paint_pair(&h, [candidate, active], "image")[0].1, paint_pair(&h, [candidate, active], "image")[1].1);
    assert!(all_open(&h, &ids));
    assert_eq!(staged(&h), active);
    assert_eq!(h.app.session.selection, selection);
}

fn assert_wide_title_return(h: &Headless) {
    let name = "cull:ab-return";
    let control = rect(h, name);
    assert!(control.top() >= 0.0 && control.bottom() <= 60.0, "actual Return is in the real shared title: {control:?}");
    assert_eq!(h.app.widgets.iter().filter(|(id, _)| id == name).count(), 1);
    assert!(crate::control::widget_rect(&h.app, "review:finish").is_none());
    assert!(enabled(h, name));
    ax_id(h, name);
}

fn reopen_pair(h: &mut Headless) {
    key(h, "B");
    assert!(h.step_until(WAIT, |h| enabled(h, "cull:ab-keep")));
    assert_wide_title_return(h);
}

#[test]
fn wide_title_return_uses_real_pointer_ax_and_focused_enter_without_decisions() {
    let (_lib, mut h, ids) = opened("ab-title-navigation");
    let active = staged(&h);
    let selection = h.app.session.selection.clone();
    let serial = h.app.session.cull_run.as_ref().unwrap().serial;
    assert_wide_title_return(&h);
    ask(&mut h, "ui.clickWidget", json!({"id":"cull:ab-return"}));
    assert_eq!(h.app.cull_view.mode, Mode::Stage);
    assert!(h.step_until(WAIT, |h| enabled(h, "review:finish")));
    reopen_pair(&mut h);
    let node = ax_id(&h, "cull:ab-return");
    ax_click(&mut h, node);
    assert_eq!(h.app.cull_view.mode, Mode::Stage);
    reopen_pair(&mut h);
    focus_ab(&mut h, "cull:ab-return");
    key(&mut h, "Enter");
    assert_eq!(h.app.cull_view.mode, Mode::Stage);
    assert_eq!(staged(&h), active);
    assert_eq!(h.app.session.cull_run.as_ref().unwrap().serial, serial);
    assert_eq!(h.app.session.selection, selection);
    assert!(all_open(&h, &ids));
}

#[test]
fn wide_title_return_retires_stale_pointer_and_ax_on_modal_and_compact_aba() {
    let (_lib, mut h, ids) = opened("ab-title-aba");
    let active = staged(&h);
    let selection = h.app.session.selection.clone();
    let at = rect(&h, "cull:ab-return").center();
    let old_ax = ax_id(&h, "cull:ab-return");
    h.events.push(egui::Event::PointerMoved(at));
    h.step();
    pointer(&mut h, at, true);
    h.app.run("app.settings", json!({"tab":"general"})).unwrap();
    let (req, _) = crate::control::ControlRequest::new("ui.dialog.cancel", json!({}));
    let ctx = h.view.ctx.clone();
    assert!(matches!(crate::control::handle(&mut h.app,&ctx,&req),crate::control::Outcome::Done(reply) if reply["ok"] == true));
    pointer(&mut h, at, false);
    assert_eq!(h.app.cull_view.mode, Mode::AB);
    assert!(h.step_until(WAIT, |h| super::ab::ready(&h.app) && enabled(h, "cull:ab-keep")));
    let current = ax_id(&h, "cull:ab-return");
    assert_ne!(old_ax, current);
    ax_click(&mut h, old_ax);
    assert_eq!(h.app.cull_view.mode, Mode::AB);
    // Title and body both use the same command, never the same input owner.
    let at = rect(&h, "cull:ab-return").center();
    h.events.push(egui::Event::PointerMoved(at));
    h.step();
    pointer(&mut h, at, true);
    h.size = egui::vec2(1025.0, 700.0);
    h.step();
    let body = rect(&h, "cull:ab-return");
    assert!(body.top() >= 60.0 && body.right() <= 1025.0);
    assert_eq!(h.app.widgets.iter().filter(|(id, _)| id == "cull:ab-return").count(), 1);
    pointer(&mut h, body.center(), false);
    assert_eq!(h.app.cull_view.mode, Mode::AB);
    ax_click(&mut h, current);
    assert_eq!(h.app.cull_view.mode, Mode::AB);
    ask(&mut h, "ui.clickWidget", json!({"id":"cull:ab-return"}));
    assert_eq!(h.app.cull_view.mode, Mode::Stage);
    assert_eq!(staged(&h), active);
    assert_eq!(h.app.session.selection, selection);
    assert!(all_open(&h, &ids));
}

fn mixed_ab_raw() -> Vec<u8> {
    use lightcraft_raw::*;
    let (w, h) = (32usize, 24usize);
    let data: Vec<u16> = (0..w * h).map(|i| 256 + ((i % w) * 300 + (i / w) * 200) as u16).collect();
    let raw = RawImage {
        format: RawFormat::Dng,
        width: w,
        height: h,
        cpp: 1,
        data: RawData::U16(data),
        cfa: Some(Cfa::bayer("RGGB").unwrap()),
        bits: 14,
        black: BlackLevel::uniform(256.0),
        white: vec![16000.0],
        active_area: Rect::new(0, 0, w, h),
        crop: Rect::new(0, 0, w, h),
        orientation: Orientation::Normal,
        color: ColorData {
            illuminant: [17, 21],
            color_matrix: [
                Some(lightcraft_color::Mat3([[0.9, 0.2, -0.15], [-0.3, 1.25, 0.08], [0.02, -0.12, 0.85]])),
                Some(lightcraft_color::Mat3([[0.7, 0.3, -0.1], [-0.35, 1.3, 0.1], [0.05, -0.2, 1.0]])),
            ],
            as_shot_neutral: Some([0.5, 1.0, 0.7]),
            ..Default::default()
        },
        wb_multipliers: None,
        linearized: false,
        pixel_aspect: 1.0,
        opcodes: OpcodeLists::default(),
        metadata: Default::default(),
        lens_metadata: Default::default(),
    };
    write_dng(&raw, &DngWriteOptions::default()).unwrap()
}

#[test]
fn mixed_ab_keep_refusal_is_actionable_without_decision_authority() {
    use lightcraft_catalog::{MediaKind, Op, Photo, Source};
    let lib = SyntheticLibrary::with_photos("ab-mixed-original-refusal", 2);
    let mut app = lib.on_disk_app();
    let mut ordinary = app.session.visible_cloned();
    ordinary.sort_unstable();
    let path = lib.paths()[0].parent().unwrap().join("mix.DNG");
    std::fs::write(&path, mixed_ab_raw()).unwrap();
    let result = app.session.execute("library.import", &json!({"paths":[path]})).unwrap();
    let raw = PhotoId(result["imported"][0].as_u64().unwrap());
    let p = app.session.catalog.photo(raw).unwrap().clone();
    let jpeg_path = path.with_extension("JPG");
    let jpeg = app.session.catalog.alloc_photo_id();
    // The hidden variant only supplies physical decision state in this native
    // test. Both *presented* comparison images come from real fixture files.
    let mut companion = Photo::new(
        jpeg,
        Source::File { path: jpeg_path.to_string_lossy().into_owned() },
        "mix.JPG",
        "JPEG",
        p.width,
        p.height,
        "2026-01-01T10:00:00",
    );
    companion.captured = p.captured.clone();
    companion.capture_provenance = p.capture_provenance;
    companion.meta = p.meta.clone();
    companion.kind = MediaKind::Image;
    companion.flag = Flag::Pick;
    companion.rating = 3;
    app.session
        .commit(
            "Mixed file choice",
            Op::Batch {
                ops: vec![
                    Op::AddPhoto { photo: Box::new(companion) },
                    Op::SetFlag { id: raw, flag: Flag::Reject },
                    Op::SetRating { id: raw, rating: 4 },
                ],
            },
        )
        .unwrap();
    app.run("library.pairs", json!({"on":true})).unwrap();
    assert_eq!(app.session.catalog.companion_of(jpeg), Some(raw));
    app.run("stack.group", json!({"ids":[raw.0,ordinary[0].0],"top":raw.0,"collapsed":false})).unwrap();
    let mut h = Headless::new(app, [1440.0, 900.0], 1.0);
    h.app.run("view.cull", json!({"ids":[raw.0,ordinary[0].0]})).unwrap();
    key(&mut h, "Enter");
    super::action(&mut h.app, "cull.scope", json!({"scope":"all"}));
    super::action(&mut h.app, "cull.go", json!({"photo":raw.0}));
    key(&mut h, "B");
    assert!(h.step_until(WAIT, |h| super::ab::ready(&h.app)));
    let physical = |h: &Headless| {
        [raw, jpeg, ordinary[0]].map(|id| {
            let p = h.app.session.catalog.photo(id).unwrap();
            (p.flag, p.rating)
        })
    };
    let before = physical(&h);
    h.events.push(egui::Event::PointerGone);
    h.step();
    let palette = crate::theme::ShellPalette::current(&h.view.ctx);
    let blocked = super::tests::assert_keep_fill(&h, "cull:ab-keep", palette.control, palette.accent, true);
    assert_eq!(blocked, rect(&h, "cull:keep"));
    assert!((blocked.width() - 215.0).abs() <= 1.0 && (blocked.height() - 44.0).abs() <= 1.0, "{blocked:?}");
    assert!(h.painted_text().iter().any(|s| s == "Keep blocked"));
    for route in ["pointer", "right-key", "pick-key"] {
        h.app.ui.toast = None;
        if route == "pointer" {
            ask(&mut h, "ui.clickWidget", json!({"id":"cull:ab-keep"}));
        } else {
            key(&mut h, if route == "right-key" { "." } else { "P" });
        }
        h.step();
        assert!(
            h.app.ui.toast.as_ref().is_some_and(|(text, _, _)| text.contains("Different original decisions") && text.contains("linked actions off")),
            "{route}"
        );
        assert!(h.painted_text().iter().any(|text| text.contains("Different original decisions")), "{route}");
        assert_eq!(physical(&h), before);
        assert_eq!(staged(&h), raw);
        assert!(h.app.cull_view.armed.is_none());
    }
    // Pick the safe frame's side of this pair, then ask to Keep the now-left
    // mixed candidate. That candidate's absent plan is a refusal, not waiting.
    ask(&mut h, "ui.clickWidget", json!({"id":"cull:ab-stage-candidate"}));
    assert_eq!(staged(&h), ordinary[0]);
    assert!(h.step_until(WAIT, |h| super::ab::ready(&h.app)));
    h.events.push(egui::Event::PointerGone);
    h.step();
    let keep = super::tests::assert_keep_fill(&h, "cull:ab-keep", palette.control, palette.accent, false);
    assert_eq!(keep, rect(&h, "cull:keep"));
    assert!(keep.width() + 1.0 >= 215.0 && (keep.height() - 44.0).abs() <= 1.0, "{keep:?}");
    h.app.ui.toast = None;
    key(&mut h, ",");
    h.step();
    assert!(h.app.ui.toast.as_ref().is_some_and(|(text, _, _)| text.contains("Different original decisions")));
    assert_eq!(staged(&h), ordinary[0]);
    assert_eq!(physical(&h), before);
    assert!(h.app.cull_view.armed.is_none());
}
