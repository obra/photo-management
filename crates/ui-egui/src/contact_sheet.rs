//! A transient contact-sheet place. The saved place is the viewport, never the
//! selection or the frozen Review cursor. Only a completed main-window grid can
//! witness a place; neither overscan nor an abandoned measuring pass can enter it.
use crate::{LightcraftApp, state::ViewMode};
use lightcraft_catalog::{Filter, PhotoId, RuleSet, Sort};
use lightcraft_engine::{Browse, LibrarySource, Session};
use std::sync::Arc;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Anchor {
    pub id: PhotoId,
    pub rank: usize,
    pub y: f64,
}

/// Scope is typed: the import source in Filter is deliberately not serialized.
/// Ordered selection has an allocation generation, so even away-and-back
/// selection changes cannot make old paint authoritative.
#[derive(Clone)]
pub(crate) struct Scope {
    library: u64,
    source: LibrarySource,
    folder: Option<String>,
    browse: Option<Browse>,
    filter: Filter,
    narrow: Option<RuleSet>,
    smart: Option<Filter>,
    sort: Sort,
    hold: bool,
    pairs: bool,
    selection_generation: u64,
    active: Option<PhotoId>,
}
impl Scope {
    fn smart(s: &Session) -> Option<&Filter> {
        if let LibrarySource::Album(id) = s.source { s.catalog.album(id)?.smart.as_deref() } else { None }
    }
    pub(crate) fn new(s: &Session) -> Self {
        Self {
            library: s.library_generation(),
            source: s.source,
            folder: s.library_folder.clone(),
            browse: s.browse.clone(),
            filter: s.filter.clone(),
            narrow: s.narrow().cloned(),
            smart: Self::smart(s).cloned(),
            sort: s.sort,
            hold: s.hold_view,
            pairs: s.catalog.settings().pairs,
            selection_generation: s.selection.ids.generation(),
            active: s.selection.active,
        }
    }
    pub(crate) fn matches(&self, s: &Session) -> bool {
        self.library == s.library_generation()
            && self.source == s.source
            && self.folder == s.library_folder
            && self.browse == s.browse
            && self.filter == s.filter
            && self.narrow.as_ref() == s.narrow()
            && self.smart.as_ref() == Self::smart(s)
            && self.sort == s.sort
            && self.hold == s.hold_view
            && self.pairs == s.catalog.settings().pairs
            && self.selection_generation == s.selection.ids.generation()
            && self.active == s.selection.active
    }
}

#[derive(Clone)]
pub(crate) struct Presentation {
    scope: Arc<Scope>,
    view: ViewMode,
    revision: u64,
    generation: u64,
    /// Size of the actual completed gallery, not a pending or measuring pass.
    thumb_size: f32,
    anchor: Option<Anchor>,
    visible_active: bool,
    attempted: bool,
    /// A deliberate date destination may not follow a different layout the
    /// way an ordinary Review return can resolve its previous visible ID.
    exact_destination: bool,
    attempts: u8,
}

#[derive(Default)]
pub(crate) struct State {
    pass: Option<Presentation>,
    accepted: Option<Presentation>,
    excursion: Option<Presentation>,
    pending: Option<Presentation>,
}

pub(crate) enum Restore {
    None,
    /// A valid ticket is waiting for the current grid geometry. Retain the
    /// viewport until the first live pass; do not consume the ticket.
    Deferred,
    /// The photographer scrolled on the returned contact sheet. Do not jump
    /// to the active photo before applying that input.
    UserInput,
    Anchor(Anchor),
}

pub(crate) fn unobstructed(app: &LightcraftApp) -> bool {
    app.ui.dialog.is_none()
        && !crate::library_open::blocks_input(app)
        && !crate::panels::library_problem::blocks_dialog_input(app)
        && !crate::panels::notices::blocks_input(app)
}

pub(crate) fn begin_draw(app: &mut LightcraftApp) {
    app.contact_sheet.pass = None;
}

pub(crate) fn begin_grid(app: &mut LightcraftApp, ui: &egui::Ui, generation: u64, ids: &Arc<[PhotoId]>) {
    if !app.ui.view.is_grid()
        || ui.is_sizing_pass()
        || craft::ui::runtime::measure::active(ui.ctx())
        || ui.ctx().viewport_id() != egui::ViewportId::ROOT
        || !unobstructed(app)
        || app.session.view_updating()
    {
        return;
    }
    // The header can have executed a command since the grid acquired this
    // order. A stale list must not be stamped with the new view's scope.
    let (now, current) = app.session.visible_layout_shared();
    if now != generation || !Arc::ptr_eq(ids, &current) || app.session.view_updating() {
        return;
    }
    let scope = app
        .contact_sheet
        .accepted
        .as_ref()
        .filter(|p| p.scope.matches(&app.session))
        .map_or_else(|| Arc::new(Scope::new(&app.session)), |p| p.scope.clone());
    app.contact_sheet.pass = Some(Presentation {
        scope,
        view: app.ui.view,
        revision: app.ui.workstation_revision,
        generation,
        thumb_size: app.ui.thumb_size,
        anchor: None,
        visible_active: false,
        attempted: false,
        exact_destination: false,
        attempts: 0,
    });
}

pub(crate) fn record_cell(app: &mut LightcraftApp, id: PhotoId, rank: usize, y: f64, visible: bool) {
    if !visible || !y.is_finite() {
        return;
    }
    if let Some(p) = &mut app.contact_sheet.pass {
        if p.anchor.is_none_or(|a| rank < a.rank) {
            p.anchor = Some(Anchor { id, rank, y });
        }
        p.visible_active |= p.scope.active == Some(id);
    }
}

pub(crate) fn capture(app: &mut LightcraftApp) -> Option<Presentation> {
    app.contact_sheet.pass.take()
}

pub(crate) fn complete(app: &mut LightcraftApp, ctx: &egui::Context, mut paint: Option<Presentation>, hidden: bool) {
    if hidden || !app.ui.view.is_grid() {
        app.contact_sheet.accepted = None;
        return;
    }
    let Some(p) = paint.as_mut().filter(|p| {
        p.view == app.ui.view && p.revision == app.ui.workstation_revision && p.scope.matches(&app.session) && !app.session.view_updating()
    }) else {
        app.contact_sheet.accepted = None;
        return;
    };
    if !unobstructed(app) {
        app.contact_sheet.accepted = None;
        return;
    }
    // WidgetHit is the same-pass clipped egui interaction rectangle, not a
    // prefetched raw rectangle. An explicit selected-card entry must own a
    // genuinely presented point, also respecting foreground layers.
    let visible = |id: PhotoId| {
        let name = format!("thumb:{}", id.0);
        let Some(hit) = crate::control::widget_hit(app, &name) else { return false };
        let Some(viewport) = crate::control::widget_rect(app, "grid:scroll") else { return false };
        let r = hit.interact_rect.intersect(viewport);
        hit.enabled && r.is_positive() && crate::control::widget_target_visible(ctx, Some(hit), r.center())
    };
    p.visible_active &= p.scope.active.is_some_and(visible);
    p.anchor = p.anchor.filter(|anchor| visible(anchor.id));
    if p.attempted {
        let date_not_visible = app
            .contact_sheet
            .pending
            .as_ref()
            .is_some_and(|pending| pending.exact_destination && pending.anchor.is_some_and(|anchor| !visible(anchor.id)));
        if date_not_visible {
            // The closing popup can still obscure its destination for one
            // accepted pass. Retry only a bounded number of real paints.
            if let Some(pending) = &mut app.contact_sheet.pending {
                pending.attempts += 1;
                if pending.attempts >= 3 {
                    anchor_unavailable(app);
                } else {
                    ctx.request_repaint();
                }
            }
        } else {
            app.contact_sheet.pending = None;
        }
    }
    let old = app.contact_sheet.accepted.as_ref().and_then(|p| p.anchor).map(|a| a.id);
    app.contact_sheet.accepted = paint.filter(|p| p.anchor.is_some());
    if app.ui.view == ViewMode::PhotoGrid && old != app.contact_sheet.accepted.as_ref().and_then(|p| p.anchor).map(|a| a.id) {
        ctx.request_repaint();
    }
}

/// A ribbon indication follows only the accepted, unobstructed viewport.
pub(crate) fn presented_anchor(app: &LightcraftApp, generation: u64) -> Option<Anchor> {
    let p = app.contact_sheet.accepted.as_ref()?;
    if p.view == app.ui.view
        && p.revision == app.ui.workstation_revision
        && p.generation == generation
        && p.scope.matches(&app.session)
        && !app.session.view_updating()
        && unobstructed(app)
    {
        p.anchor
    } else {
        None
    }
}

/// A size change is not a new sort order. Retain the selected exposure only
/// if it was visibly presented in the last completed pass of this exact
/// source and selection. A previously offscreen selection owns no reveal.
pub(crate) fn active_before_thumbnail_reflow(app: &LightcraftApp, generation: u64) -> bool {
    app.contact_sheet.accepted.as_ref().is_some_and(|p| {
        p.view == app.ui.view
            && p.revision == app.ui.workstation_revision
            && p.generation == generation
            && p.scope.matches(&app.session)
            && p.visible_active
            && p.thumb_size != app.ui.thumb_size
            && !app.session.view_updating()
            && unobstructed(app)
    })
}

/// Save a place before entering Review; after any command, the same live
/// scope/selection must still own it. No route ever changes that selection.
pub(crate) fn entry(app: &mut LightcraftApp) -> Option<Presentation> {
    if !app.ui.view.is_grid() || !unobstructed(app) || app.session.view_updating() {
        return None;
    }
    let (generation, _) = app.session.visible_layout_shared();
    if app.session.view_updating() {
        return None;
    }
    app.contact_sheet
        .accepted
        .as_ref()
        .filter(|p| p.view == app.ui.view && p.revision == app.ui.workstation_revision && p.generation == generation && p.scope.matches(&app.session))
        .cloned()
}

pub(crate) fn entered(app: &mut LightcraftApp, place: Option<Presentation>) {
    app.contact_sheet.pending = None;
    app.contact_sheet.excursion = place.filter(|p| p.scope.matches(&app.session));
}

pub(crate) fn selected_entry(app: &LightcraftApp) -> Option<PhotoId> {
    let p = app.contact_sheet.excursion.as_ref()?;
    if p.visible_active && p.scope.matches(&app.session) { p.scope.active } else { None }
}

pub(crate) fn queue_return(app: &mut LightcraftApp) {
    let place = app.contact_sheet.excursion.take();
    app.contact_sheet.pending = place.filter(|p| p.scope.matches(&app.session));
}

/// Queue an explicit non-filtering viewport destination from a live date
/// picker. Never accept an ambiguous rank or a published replacement list.
pub(crate) fn queue_destination(app: &mut LightcraftApp, generation: u64, anchor: Anchor) -> bool {
    if !app.ui.view.is_grid() || !unobstructed(app) || app.session.view_updating() || !anchor.y.is_finite() {
        return false;
    }
    let (now, ids) = app.session.visible_layout_shared();
    if now != generation || ids.get(anchor.rank) != Some(&anchor.id) || app.session.view_updating() {
        return false;
    }
    app.contact_sheet.accepted = None;
    app.contact_sheet.excursion = None;
    app.contact_sheet.pending = Some(Presentation {
        scope: Arc::new(Scope::new(&app.session)),
        view: app.ui.view,
        revision: app.ui.workstation_revision,
        generation,
        thumb_size: app.ui.thumb_size,
        anchor: Some(anchor),
        visible_active: false,
        attempted: false,
        exact_destination: true,
        attempts: 0,
    });
    true
}

pub(crate) fn restore(app: &mut LightcraftApp, user_input: bool) -> Restore {
    let Some(p) = app.contact_sheet.pending.as_ref() else { return Restore::None };
    if p.view != app.ui.view || !p.scope.matches(&app.session) || (p.exact_destination && p.revision != app.ui.workstation_revision) {
        app.contact_sheet.pending = None;
        return Restore::None;
    }
    if user_input {
        app.contact_sheet.pending = None;
        return Restore::UserInput;
    }
    if let Some(pass) = &mut app.contact_sheet.pass
        && let Some(anchor) = p.anchor
    {
        if p.exact_destination && pass.generation != p.generation {
            app.contact_sheet.pending = None;
            return Restore::UserInput;
        }
        pass.attempted = true;
        return Restore::Anchor(anchor);
    }
    Restore::Deferred
}

pub(crate) fn cancel_restore(app: &mut LightcraftApp) {
    app.contact_sheet.pending = None;
    if let Some(p) = &mut app.contact_sheet.pass {
        p.attempted = false;
    }
}

/// The photo no longer belongs to this exact visible source. Fall back to
/// normal navigation rather than revealing a missing/hidden member.
pub(crate) fn anchor_unavailable(app: &mut LightcraftApp) {
    let date = app.contact_sheet.pending.as_ref().is_some_and(|p| p.exact_destination);
    cancel_restore(app);
    if let Some(ctx) = app.tasks.repaint.clone() {
        app.toast(
            &ctx,
            crate::i18n::tr(if date {
                "The date destination is no longer visible."
            } else {
                "The previous contact-sheet photo is no longer visible."
            }),
        );
    }
}

/// A route/filter/selection command can change away and back before any
/// paint. Reconcile both before and after each command, not just on a frame.
pub(crate) fn reconcile(app: &mut LightcraftApp) {
    let blocked = !unobstructed(app);
    app.caches.grid.reconcile_date_jump(&app.session, app.ui.view, app.ui.workstation_revision, blocked);
    app.caches.grid.reconcile_keyboard_reveal(&app.session, app.ui.view, app.ui.workstation_revision, blocked || app.ui.fullscreen);
    let state = &mut app.contact_sheet;
    if state.pending.as_ref().is_some_and(|p| p.exact_destination && (p.view != app.ui.view || p.revision != app.ui.workstation_revision)) {
        state.pending = None;
    }
    for place in [&mut state.pass, &mut state.accepted, &mut state.excursion, &mut state.pending] {
        if place.as_ref().is_some_and(|p| !p.scope.matches(&app.session)) {
            *place = None;
        }
    }
    if app.ui.view.is_grid() {
        // A different Library command returned without requesting this ticket.
        state.excursion = None;
        if app.ui.dialog.is_some() {
            state.pending = None;
        }
    } else if app.ui.view != ViewMode::Cull {
        state.excursion = None;
        state.pending = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Services;

    #[test]
    fn a_return_waiting_for_live_paint_never_follows_the_selection_before_input() {
        let mut app = LightcraftApp::new(Session::with_demo(), Services::default());
        let p = Presentation {
            scope: Arc::new(Scope::new(&app.session)),
            view: app.ui.view,
            revision: app.ui.workstation_revision,
            generation: 1,
            thumb_size: app.ui.thumb_size,
            anchor: Some(Anchor { id: PhotoId(1), rank: 0, y: 20.0 }),
            visible_active: false,
            attempted: false,
            exact_destination: false,
            attempts: 0,
        };
        // The return was queued, but the new view is waiting for its first
        // accepted grid pass (e.g. a worker still owns current layout).
        app.contact_sheet.pending = Some(p.clone());
        assert!(app.contact_sheet.pass.is_none());
        assert!(
            !matches!(restore(&mut app, false), Restore::None),
            "a deferred valid return must suppress automatic selection-follow, without consuming the ticket"
        );
        assert!(app.contact_sheet.pending.is_some());
        assert!(matches!(restore(&mut app, true), Restore::UserInput));
        assert!(app.contact_sheet.pending.is_none(), "real input cancels the postponed return");

        // Even before another paint, a source change away and back revokes
        // the old ticket; it cannot unexpectedly scroll a newer source.
        app.contact_sheet.pending = Some(p);
        app.run("library.source", serde_json::json!({"kind":"picks"})).unwrap();
        app.run("library.source", serde_json::json!({"kind":"all"})).unwrap();
        assert!(app.contact_sheet.pending.is_none());
        assert!(matches!(restore(&mut app, false), Restore::None));
    }
}
