//! The saved sitting card exposes one explicit marks-only recovery. Never
//! reinterpret the normal in-session Undo or expose a reusable action.
use super::{Mode, Target, ab, release_pointer_focus, source_mismatch};
use crate::{LightcraftApp, i18n::tr, state::ViewMode};
use egui::{Context, Id, Rect, Ui};
use serde_json::{Value, json};

#[derive(Clone, PartialEq)]
pub(super) struct Offer {
    ticket: Value,
    marks: u64,
    target: Target,
    workstation: u64,
}

#[derive(Clone, PartialEq)]
pub(super) struct Proof {
    offer: Offer,
    revision: u64,
    viewport: [u32; 3],
    host: HostViewport,
    id: Id,
    hit: Rect,
}

/// The SDK refreshes these native viewport fields even in run_logic,
/// while its last painted content rectangle and effective DPI are frozen.
#[derive(Clone, Copy, PartialEq, Eq)]
struct HostViewport {
    inner: Option<[u32; 2]>,
    outer: Option<[u32; 2]>,
    native_scale: Option<u32>,
    focused: bool,
}

#[derive(Clone, Copy)]
struct NativeHit {
    id: Id,
    hit: Rect,
}

impl From<&Proof> for NativeHit {
    fn from(proof: &Proof) -> Self {
        Self { id: proof.id, hit: proof.hit }
    }
}

#[derive(Default)]
pub(super) struct State {
    revision: u64,
    exhausted: bool,
    offer: Option<Offer>,
    displayed: Option<Proof>,
    press: Option<Proof>,
    retired_hit: Option<Rect>,
    // Only native routing metadata, never a reusable ticket. Remember the
    // most recent retired node and any still-focused earlier retired node.
    retired: Option<NativeHit>,
    retired_focus: Option<Id>,
}

impl State {
    pub(super) fn retire(&mut self) {
        if let Some(press) = self.press.take() {
            self.retired_hit = Some(press.hit);
        }
        let had_offer = self.offer.take().is_some();
        let had_display = self.displayed.take();
        if let Some(proof) = had_display.as_ref() {
            self.retired = Some(NativeHit::from(proof));
        }
        if had_offer || had_display.is_some() {
            match self.revision.checked_add(1) {
                Some(next) => self.revision = next,
                None => self.exhausted = true,
            }
        }
    }

    /// State replacements must not recycle old accessibility IDs in the
    /// same saved run when a user leaves and re-enters before another draw.
    pub(super) fn retired(&mut self) -> Self {
        self.retire();
        std::mem::take(self)
    }
}

fn viewport(ctx: &Context) -> [u32; 3] {
    let size = ctx.content_rect().size();
    [size.x.to_bits(), size.y.to_bits(), ctx.pixels_per_point().to_bits()]
}

fn host_viewport(ctx: &Context) -> Option<(HostViewport, bool)> {
    ctx.input(|i| {
        if i.raw.viewport_id != egui::ViewportId::ROOT {
            return None;
        }
        let info = i.viewport();
        let size = |rect: Rect| [rect.width().to_bits(), rect.height().to_bits()];
        Some((
            HostViewport {
                inner: info.inner_rect.map(size),
                outer: info.outer_rect.map(size),
                native_scale: info.native_pixels_per_point.map(f32::to_bits),
                focused: i.raw.focused,
            },
            info.visible() != Some(false),
        ))
    })
}

// No egui UI input is needed to validate the application route. This is
// also used on logic-only ticks where events/focus/paint geometry are stale.
fn route_context(app: &LightcraftApp) -> Option<(Target, u64)> {
    if app.ui.view != ViewMode::Cull
        || app.cull_view.mode != Mode::Start
        || !app.cull_view.resumed
        || app.session.hold_view
        || app.session.view_updating()
        || ab::covered(app)
        || source_mismatch(app)
    {
        return None;
    }
    let run = app.session.cull_run.as_ref()?;
    Some((Target { generation: app.session.library_generation(), run: run.serial, photo: run.staged().unwrap_or(0) }, app.ui.workstation_revision))
}

fn context(app: &LightcraftApp, ctx: &Context) -> Option<(Target, u64)> {
    if !host_viewport(ctx).is_some_and(|(_, visible)| visible) || crate::shortcuts::popup_open(app, ctx) {
        return None;
    }
    route_context(app)
}

/// Called after draining the renderer completions on every app logic tick.
/// run_logic only refreshes raw viewport metadata; never read its stale
/// UI events, pointer, focus, content_rect or pixels_per_point here.
pub(super) fn logic_boundary(app: &mut LightcraftApp, ctx: &Context) {
    let Some((host, visible)) = host_viewport(ctx) else { return }; // root only
    let Some(offer) = app.cull_view.recovery.offer.as_ref() else { return };
    let route = route_context(app);
    let recovery = &app.cull_view.recovery;
    if !visible
        || route != Some((offer.target, offer.workstation))
        || recovery.displayed.as_ref().is_some_and(|proof| proof.host != host)
        || recovery.press.as_ref().is_some_and(|proof| proof.host != host)
    {
        app.cull_view.recovery.retire();
        if visible {
            ctx.request_repaint();
        }
    }
}

/// Issue the actual read-only command only on the resumed Start card. A
/// malformed, unavailable, stale or failed response does not advertise Undo.
/// Keep the ticket opaque; the engine revalidates it when consumed.
fn read_offer(app: &mut LightcraftApp, ctx: &Context) -> Option<Offer> {
    let (target, workstation) = context(app, ctx)?;
    let reply = app.session.execute("cull.undoLastInfo", &json!({})).ok()?;
    if context(app, ctx) != Some((target, workstation)) || reply["available"] != true || reply["positionRestored"] != false {
        return None;
    }
    let marks = reply["marks"].as_u64().filter(|n| *n > 0)?;
    let ticket = reply.get("ticket").filter(|v| v.is_object())?.clone();
    Some(Offer { ticket, marks, target, workstation })
}

pub(super) fn prepare(app: &mut LightcraftApp, ctx: &Context) -> Option<Offer> {
    let next = read_offer(app, ctx);
    let recovery = &mut app.cull_view.recovery;
    if recovery.offer != next {
        recovery.retire();
        recovery.offer = next;
    }
    if recovery.exhausted { None } else { recovery.offer.clone() }
}

fn valid(app: &LightcraftApp, ctx: &Context, proof: &Proof) -> bool {
    !app.cull_view.recovery.exhausted
        && proof.revision == app.cull_view.recovery.revision
        && app.cull_view.recovery.offer.as_ref() == Some(&proof.offer)
        && context(app, ctx) == Some((proof.offer.target, proof.offer.workstation))
        && proof.viewport == viewport(ctx)
        && host_viewport(ctx) == Some((proof.host, true))
}

/// Accept only a completed, currently owned renderer body. Discarded,
/// hidden, covered and prior-route paints cannot authorize a later click.
pub(super) fn complete(app: &mut LightcraftApp, ctx: &Context, shown: Option<Proof>, hidden: bool) {
    if let Some(proof) = shown
        && !hidden
        && valid(app, ctx, &proof)
    {
        app.cull_view.recovery.displayed = Some(proof);
    } else {
        app.cull_view.recovery.retire();
    }
    // A focused retired ID may outlive several later paint/route changes.
    // Remember only that exact still-focused ID; keep the most recent
    // retired hit separately to arbitrate stale native events.
    let focus = ctx.memory(|m| m.focused());
    let recovery = &mut app.cull_view.recovery;
    recovery.retired_focus = focus.filter(|id| recovery.retired_focus == Some(*id) || recovery.retired.is_some_and(|hit| hit.id == *id));
}

/// Common command boundary. Even two commands before any paint can revoke
/// the old gesture. The three ordinary observations cannot change its
/// authority, and the direct read above already rechecks engine scope.
pub(super) fn before_command(app: &mut LightcraftApp, id: &str) {
    if !matches!(id, "cull.state" | "cull.summary" | "cull.undoLastInfo") {
        app.cull_view.recovery.retire();
    }
}

/// Reserve Enter/Space for the native widget when the real input batch
/// can activate a recovery control, including a retired native owner.
/// This is only arbitration; it never turns a retired hit into authority.
pub(super) fn owns_native_activation(app: &LightcraftApp, ctx: &Context, events: &[egui::Event]) -> bool {
    if app.ui.view != ViewMode::Cull || app.cull_view.mode != Mode::Start {
        return false;
    }
    let state = &app.cull_view.recovery;
    let current = state.displayed.as_ref().map(NativeHit::from);
    let retired = state.retired;
    if current.is_none() && retired.is_none() && state.retired_focus.is_none() {
        return false;
    }
    let is_node = |id: Id| current.is_some_and(|h| h.id == id) || retired.is_some_and(|h| h.id == id) || state.retired_focus == Some(id);
    let in_hit = |pos| current.is_some_and(|h| h.hit.contains(pos)) || retired.is_some_and(|h| h.hit.contains(pos));
    if ctx.memory(|m| m.focused()).is_some_and(is_node) {
        return true;
    }
    if ctx.input(|i| i.pointer.primary_down() && (state.press.is_some() || i.pointer.interact_pos().is_some_and(in_hit))) {
        return true;
    }
    events.iter().any(|event| match event {
        // Native Tab can move focus in this same batch; the old layout
        // cannot tell which real control will receive its Enter/Space.
        egui::Event::Key { key: egui::Key::Tab, pressed: true, .. } => true,
        // A complete pointer down+up batch leaves primary_down false by
        // keyboard dispatch. Exact real hit ownership still applies.
        egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, .. } => in_hit(*pos),
        egui::Event::AccessKitActionRequest(request)
            if request.target_tree == egui::accesskit::TreeId::ROOT
                && matches!(request.action, egui::accesskit::Action::Focus | egui::accesskit::Action::Click) =>
        {
            current.is_some_and(|h| h.id.accesskit_id() == request.target_node)
                || retired.is_some_and(|h| h.id.accesskit_id() == request.target_node)
                || state.retired_focus.is_some_and(|id| id.accesskit_id() == request.target_node)
        }
        _ => false,
    })
}

fn refused(app: &mut LightcraftApp, ctx: &Context) {
    app.toast_error(ctx, tr("Review changed. Undo last review marks was not applied."));
    ctx.request_repaint();
}

fn retired_release(app: &mut LightcraftApp, ctx: &Context) {
    if ctx.input(|i| i.pointer.primary_released())
        && let Some(old) = app.cull_view.recovery.retired_hit.take()
        && ctx.input(|i| i.pointer.interact_pos().is_some_and(|at| old.contains(at)))
    {
        refused(app, ctx);
    }
}

pub(super) fn draw(app: &mut LightcraftApp, ui: &mut Ui, offer: Option<Offer>) {
    retired_release(app, ui.ctx());
    let Some(offer) = offer.filter(|offer| {
        !app.cull_view.recovery.exhausted
            && app.cull_view.recovery.offer.as_ref() == Some(offer)
            && context(app, ui.ctx()) == Some((offer.target, offer.workstation))
    }) else {
        return;
    };
    let revision = app.cull_view.recovery.revision;
    let label = tr("Undo last review marks");
    let spoken = format!("{label}. {}", tr("Restore marks only; does not restore the earlier position or learning."));
    // Real button, exact view-local identity; the ticket never goes into a
    // key, widget name, tooltip, log, parameter editor or visible text.
    let response = ui
        .push_id(("cull-cold-marks", revision, offer.target.generation, offer.target.run, offer.workstation), |ui| {
            ui.add(egui::Button::new(label).min_size(egui::vec2(0.0, 30.0)))
        })
        .inner
        .on_hover_text(&spoken);
    crate::widgets::screen_reader_name(ui.ctx(), response.id, &spoken);
    crate::widgets::register_response("cull:undo-last-marks", response.rect, &response);
    let Some((host, true)) = host_viewport(ui.ctx()) else {
        app.cull_view.recovery.retire();
        return;
    };
    let proof = Proof { offer, revision, viewport: viewport(ui.ctx()), host, id: response.id, hit: response.interact_rect };
    if !response.enabled() || !proof.hit.is_positive() || !crate::widgets::on_live_layer(&response) {
        app.cull_view.recovery.retire();
        return;
    }
    if app.cull_view.recovery.displayed.as_ref().is_some_and(|prior| *prior != proof) {
        // A resize, scale change, or different hit cannot reuse the old one.
        app.cull_view.recovery.retire();
        if response.clicked() {
            refused(app, ui.ctx());
        }
        ui.ctx().request_repaint();
        return;
    }
    app.cull_view.presentation.recovery = Some(proof.clone());
    if app.cull_view.recovery.displayed.as_ref() != Some(&proof) || !valid(app, ui.ctx(), &proof) || ui.ctx().will_discard() {
        if response.clicked() {
            refused(app, ui.ctx());
        }
        return;
    }
    let pressed = ui.ctx().input(|i| i.pointer.primary_pressed());
    if pressed && !response.clicked() && response.is_pointer_button_down_on() {
        app.cull_view.recovery.press = Some(proof.clone());
    }
    if !release_pointer_focus(&response).clicked() {
        if ui.ctx().input(|i| i.pointer.primary_released()) {
            app.cull_view.recovery.press = None;
        }
        return;
    }
    let owns = if crate::widgets::pointer_clicked(&response) {
        app.cull_view.recovery.press.as_ref() == Some(&proof) || ab::ordered_pointer_click(&response)
    } else {
        !ui.ctx().input(|i| i.pointer.primary_down())
    };
    if !owns {
        refused(app, ui.ctx());
        return;
    }
    app.cull_view.recovery.press = None;
    app.cull_view.recovery.retire();
    app.cull_view.armed = None;
    match app.run("cull.undoLast", proof.offer.ticket) {
        Ok(reply) if reply["marksRestored"].as_u64() == Some(proof.offer.marks) && reply["positionRestored"] == false => {
            app.toast(ui.ctx(), tr("Marks restored · position not rewound · learning unchanged"));
        }
        Ok(_) => app.toast_error(ui.ctx(), tr("Recovery result unavailable. Check the current marks.")),
        Err(error) => app.toast_error(ui.ctx(), error),
    }
    ui.ctx().request_repaint();
}
