//! This key layer belongs only to Cull; ordinary grid/develop keys never fall
//! through from an unrecognized culling key. The keymap stores cull-specific IDs.
use super::{Mode, action, back, command, commit_return, mode, pictures, reads};
use crate::{LightcraftApp, state::ViewMode};
use egui::{Key, Modifiers};
use serde_json::{Value, json};

pub(crate) const BINDINGS: &[(&str, &str, &str)] = &[
    ("cullView.start", "Start / keep", "Enter"),
    ("cullView.nextStop", "Next cull stop", "Right"),
    ("cullView.previousStop", "Previous cull stop", "Left"),
    ("cullView.nextFrame", "Next cull frame", "Down"),
    ("cullView.previousFrame", "Previous cull frame", "Up"),
    ("cullView.skip", "Skip cull frame", "Space"),
    ("cullView.pick", "Pick cull frame", "P"),
    ("cullView.reject", "Reject cull frame", "X"),
    ("cullView.clear", "Clear cull flag", "U"),
    ("cullView.rate0", "Clear cull rating", "0"),
    ("cullView.rate1", "One star in Cull", "1"),
    ("cullView.rate2", "Two stars in Cull", "2"),
    ("cullView.rate3", "Three stars in Cull", "3"),
    ("cullView.rate4", "Four stars in Cull", "4"),
    ("cullView.rate5", "Five stars in Cull", "5"),
    ("cullView.red", "Red label in Cull", "6"),
    ("cullView.yellow", "Yellow label in Cull", "7"),
    ("cullView.green", "Green label in Cull", "8"),
    ("cullView.blue", "Blue label in Cull", "9"),
    ("cullView.purple", "Purple label in Cull", "V"),
    ("cullView.clearLabel", "Clear cull label", "-"),
    ("cullView.zoom", "Zoom cull photo", "Z"),
    ("cullView.nextFace", "Next cull face", "Shift+Z"),
    ("cullView.details", "Cull photo details", "I"),
    ("cullView.reads", "Show cull reads", "/"),
    ("cullView.backgroundFaces", "Show background faces", "F"),
    ("cullView.auto", "Cull auto-advance", "A"),
    ("cullView.scope", "Change cull scope", "S"),
    ("cullView.grid", "Cull grid", "G"),
    ("cullView.compare", "Cull compare", "C"),
    ("cullView.ab", "Cull side by side", "B"),
    ("cullView.left", "Keep left cull photo", ","),
    ("cullView.right", "Keep right cull photo", "."),
    ("cullView.board", "Review cull board", "R"),
    ("cullView.undo", "Undo cull decision", "Backspace"),
    ("cullView.hints", "Toggle cull key hints", "?"),
    ("cullView.back", "Back from Cull", "Escape"),
];
pub(crate) fn default_key(id: &str) -> Option<&'static str> {
    BINDINGS.iter().find(|b| b.0 == id).map(|b| b.2)
}

fn toggle(app: &mut LightcraftApp, id: &str) -> bool {
    match id {
        "cullView.zoom" => {
            let zoom = !app.cull_view.zoom;
            super::set_stage_zoom(app, zoom);
            if app.cull_view.mode == Mode::AB {
                super::ab::retire(app);
            }
        }
        "cullView.nextFace" => reads::next_face(app),
        "cullView.details" => {
            app.cull_view.details = !app.cull_view.details;
        }
        "cullView.reads" => {
            if app.cull_view.mode == Mode::AB && super::snapshot(app).is_some_and(|s| super::ab::pair(app, &s).is_some()) {
                app.cull_view.ab.reads = !app.cull_view.ab.reads;
                super::ab::retire(app);
            } else {
                app.cull_view.reads = !app.cull_view.reads;
                app.cull_view.reads_explicit = true;
            }
        }
        "cullView.backgroundFaces" => {
            app.cull_view.background_faces = !app.cull_view.background_faces;
        }
        "cullView.hints" => {
            app.cull_view.hints = !app.cull_view.hints;
            app.ui.settings.cull_key_hints = app.cull_view.hints;
        }
        "cullView.grid" => mode(app, Mode::Grid),
        "cullView.compare" => mode(app, Mode::Compare),
        "cullView.ab" => mode(app, Mode::AB),
        "cullView.board" => mode(app, Mode::Board),
        "cullView.back" => back(app),
        _ => return false,
    }
    true
}
pub(crate) fn run(app: &mut LightcraftApp, id: &str) -> Result<Value, String> {
    if app.ui.view != ViewMode::Cull {
        return Err("Open Cull first".into());
    }
    if super::pending_saved_choice(app) {
        if id == "cullView.back" {
            back(app);
        }
        return Ok(Value::Null);
    }
    // A second Return may leave the same armed intention in place; every
    // other action, including a mode change, disarms.
    if id != "cullView.start" {
        app.cull_view.armed = None;
    }
    if app.cull_view.mode == Mode::Start && !matches!(id, "cullView.start" | "cullView.back" | "cullView.scope" | "cullView.auto" | "cullView.hints")
    {
        return Ok(Value::Null);
    }
    if app.cull_view.mode == Mode::Board && !matches!(id, "cullView.start" | "cullView.back" | "cullView.board" | "cullView.undo" | "cullView.hints")
    {
        return Ok(Value::Null); // a stage shortcut must not decide a hidden staged photo
    }
    if app.cull_view.mode == Mode::End
        && let Some(scope) = match id {
            "cullView.rate1" => Some("picks"),
            "cullView.rate2" => Some("rejects"),
            "cullView.rate3" => Some("left"),
            "cullView.rate4" => Some("skipped"),
            "cullView.rate5" => Some("neverSeen"),
            _ => None,
        }
    {
        app.cull_view.mode = Mode::Stage;
        action(app, "cull.scope", json!({"scope":scope,"fromStart":true}));
        return Ok(Value::Null);
    }
    if toggle(app, id) {
        return Ok(Value::Null);
    }
    match id {
        "cullView.start" => commit_return(app),
        "cullView.nextStop" => action(app, "cull.nextStop", json!({})),
        "cullView.previousStop" => action(app, "cull.previousStop", json!({})),
        "cullView.nextFrame" => action(app, "cull.nextFrame", json!({})),
        "cullView.previousFrame" => action(app, "cull.previousFrame", json!({})),
        "cullView.skip" => action(app, "cull.skip", json!({})),
        "cullView.pick" => action(app, "cull.pick", json!({})),
        "cullView.reject" => action(app, "cull.reject", json!({})),
        "cullView.clear" => action(app, "cull.clear", json!({})),
        "cullView.scope" => action(app, "cull.scope", json!({})),
        "cullView.auto" => {
            if let Some(r) = app.session.cull_run.as_ref() {
                let on = !r.run().auto_advance();
                action(app, "cull.option", json!({"autoAdvance":on}));
            }
        }
        "cullView.left" | "cullView.right" => {
            if app.cull_view.mode == Mode::AB {
                pictures::ab_keep(app, id == "cullView.left");
            }
        }
        "cullView.undo" => {
            command(app, "edit.undo", json!({}));
            if app.cull_view.mode == Mode::Board {
                app.cull_view.board_viewport.invalidate();
            } else {
                app.cull_view.mode = Mode::Stage;
            }
        }
        "cullView.red" | "cullView.yellow" | "cullView.green" | "cullView.blue" | "cullView.purple" => {
            action(app, "cull.label", json!({"label":id.trim_start_matches("cullView.")}));
        }
        "cullView.clearLabel" => action(app, "cull.label", json!({"label":null})),
        id if id.starts_with("cullView.rate") => {
            if let Ok(rating) = id.trim_start_matches("cullView.rate").parse::<u8>() {
                action(app, "cull.rate", json!({"rating":rating}));
            }
        }
        _ => return Err("Unknown Cull shortcut".into()),
    }
    Ok(Value::Null)
}
fn matched(app: &LightcraftApp, key: Key, physical: Option<Key>, modifiers: Modifiers) -> Option<&'static str> {
    let map = &app.ui.settings.keymap;
    for &(id, _, default) in BINDINGS {
        if let Some(shortcut) = crate::shortcuts::binding(map, id, Some(default))
            && let Some((m, k)) = crate::shortcuts::parse(shortcut)
            && crate::shortcuts::key_matches(key, physical, modifiers, m, k)
        {
            return Some(id);
        }
    }
    if modifiers.is_none() {
        let (id, default) = match key {
            Key::L => ("cullView.nextStop", "Right"),
            Key::H => ("cullView.previousStop", "Left"),
            Key::J => ("cullView.nextFrame", "Down"),
            Key::K => ("cullView.previousFrame", "Up"),
            _ => return None,
        };
        // Aliases remain only while the corresponding binding is at default.
        if crate::shortcuts::binding(map, id, Some(default)) == Some(default) {
            return Some(id);
        }
    }
    None
}
pub(crate) fn handle_keys(app: &mut LightcraftApp, ctx: &egui::Context) -> bool {
    if app.ui.view != ViewMode::Cull {
        return false;
    }
    if crate::text_field::typing(ctx) || app.text_focus || app.ui.name_edit.is_some() || app.recording_shortcut.is_some() {
        app.cull_view.armed = None;
        return true;
    }
    // Cull owns the application's shortcut layer before the ordinary window
    // commands run. An unclaimed Escape arrives as the framework's Cancel
    // intent rather than a raw key; use the same popup/focus boundary as Back
    // elsewhere, and let the cull keymap decide what it means.
    let popup = crate::shortcuts::popup_open(app, ctx);
    let window_cancel = !popup && craft::ui::runtime::keys::with_window_intents(ctx, false, |w| w.take(craft::ui::runtime::keys::Intent::Cancel));
    let mut spent = false;
    if window_cancel && let Some(rec) = craft::ui::runtime::focus::focused_rec(ctx) {
        ctx.memory_mut(|m| m.surrender_focus(rec.stop.root));
        ctx.request_repaint();
        spent = crate::panels::scroll_focus::focus_by_keys(ctx);
    }
    let mut events = ctx.input(|i| i.events.clone());
    let recovery_native = super::recovery::owns_native_activation(app, ctx, &events);
    // The actual pointer target is resolved by this frame's widgets, after
    // keyboard dispatch. A simultaneous key must not apply or choose the
    // prior focused Board row. Preserve the normal pointer Apply gesture by
    // leaving its completed paint proof intact (scroll/resize revokes it).
    let board_pointer = app.cull_view.mode == Mode::Board
        && (ctx.input(|i| i.pointer.primary_down())
            || events.iter().any(|event| matches!(event, egui::Event::PointerButton { button: egui::PointerButton::Primary, .. })));
    // egui routes Enter/Space on a real focused widget to that widget's
    // click. Do not also dispatch a Board row gesture to its logical
    // keyboard cursor (possibly a different, previously painted row).
    // An AX focus/click request in this same batch has the same ownership.
    let board_native_focus = app.cull_view.mode == Mode::Board
        && (ctx.memory(|m| m.focused().is_some())
            || events.iter().any(|event| {
                matches!(event, egui::Event::AccessKitActionRequest(request)
                if matches!(request.action, egui::accesskit::Action::Focus | egui::accesskit::Action::Click))
            }));
    if app.cull_view.mode == Mode::Board {
        super::board::revoke_for_input(app, ctx, &events);
    }
    // AB's real native controls own Enter/Space when focused, or when a
    // pointer/AX gesture resolves in this same batch. The global group
    // shortcut must not run before the actual selected button's click.
    let ab_pointer = app.cull_view.mode == Mode::AB
        && (ctx.input(|i| i.pointer.primary_down())
            || events.iter().any(|event| matches!(event, egui::Event::PointerButton { button: egui::PointerButton::Primary, .. })));
    let ab_native_focus = app.cull_view.mode == Mode::AB
        && (ctx.memory(|m| m.focused().is_some())
            || events.iter().any(|event| {
                if matches!(event, egui::Event::Key { key: Key::Tab, pressed: true, .. }) {
                    return true;
                }
                matches!(event, egui::Event::AccessKitActionRequest(request)
                if matches!(request.action, egui::accesskit::Action::Focus | egui::accesskit::Action::Click))
            }));
    if app.cull_view.mode == Mode::AB {
        super::ab::revoke_for_input(app, ctx);
    }
    let escape = |event: &egui::Event| matches!(event, egui::Event::Key { key: Key::Escape, pressed: true, .. });
    if popup || spent {
        events.retain(|event| !escape(event));
    } else if window_cancel && !events.iter().any(escape) {
        events.push(egui::Event::Key { key: Key::Escape, physical_key: Some(Key::Escape), pressed: true, repeat: false, modifiers: Modifiers::NONE });
    }
    if super::pending_saved_choice(app) {
        app.cull_view.armed = None;
        // Enter/Space belong to the native focused choice controls. Never
        // dispatch the legacy mismatch Return (which starts a new run).
        if events.iter().any(escape) {
            back(app);
        }
        return true;
    }
    if super::source_mismatch(app) {
        app.cull_view.armed = None;
        // A retired recovery gesture is not consent to replace the saved
        // sitting and retire its marks-only receipt.
        if !recovery_native && ctx.input(|i| i.key_pressed(Key::Enter)) {
            let _ = app.run("view.cull", json!({"sourceOnly":true,"restart":true}));
        } else if events.iter().any(escape) {
            app.cull_view.mode = Mode::Stage;
            super::back(app);
        }
        return true;
    }
    for event in events {
        match event {
            egui::Event::Key { key, physical_key, pressed: true, repeat, modifiers } => {
                if modifiers.command && !modifiers.shift && !modifiers.alt {
                    let lens = match key {
                        Key::Num1 => Some("lens.cull"),
                        Key::Num2 => Some("lens.grid"),
                        Key::Num3 => Some("lens.loupe"),
                        Key::Num4 => Some("lens.compare"),
                        Key::Num5 => Some("lens.map"),
                        Key::Num6 => Some("lens.people"),
                        _ => None,
                    };
                    if let Some(lens) = lens {
                        app.cull_view.armed = None;
                        let _ = app.run(lens, json!({}));
                        continue;
                    }
                }
                if key == Key::Tab {
                    app.cull_view.armed = None;
                    continue;
                }
                if modifiers.is_none() && app.cull_view.mode == Mode::Backlog && super::calendar::key(app, key) {
                    app.cull_view.armed = None;
                    continue;
                }
                if !board_pointer
                    && !board_native_focus
                    && !modifiers.command
                    && !modifiers.ctrl
                    && !modifiers.alt
                    && app.cull_view.mode == Mode::Board
                    && super::board::key(app, key)
                {
                    app.cull_view.armed = None;
                    continue;
                }
                let id = if modifiers.command && key == Key::Z && !modifiers.shift {
                    Some("cullView.undo")
                } else {
                    matched(app, key, physical_key, modifiers)
                };
                if let Some(id) = id {
                    if app.cull_view.mode == Mode::Start && recovery_native && matches!(key, Key::Enter | Key::Space) {
                        continue; // native activation owns this batch, not global Resume/Skip
                    }
                    if (board_pointer || board_native_focus) && app.cull_view.mode == Mode::Board && id == "cullView.start" {
                        continue;
                    }
                    if app.cull_view.mode == Mode::AB
                        && (ab_pointer || ab_native_focus)
                        && (matches!(key, Key::Enter | Key::Space) || matches!(id, "cullView.start" | "cullView.skip"))
                    {
                        // Leave the native event for its focused widget; do
                        // not globally Keep or Skip before the actual click.
                        continue;
                    }
                    if repeat && !matches!(id, "cullView.nextStop" | "cullView.previousStop" | "cullView.nextFrame" | "cullView.previousFrame") {
                        continue;
                    }
                    let _ = app.run(id, json!({}));
                } else {
                    app.cull_view.armed = None;
                }
                if app.ui.view != ViewMode::Cull {
                    break;
                }
            }
            egui::Event::PointerMoved(_) | egui::Event::PointerButton { pressed: true, .. } | egui::Event::MouseWheel { .. } => {
                app.cull_view.armed = None
            }
            _ => {}
        }
    }
    true
}
