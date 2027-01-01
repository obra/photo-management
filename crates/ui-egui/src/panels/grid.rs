//! Photo Grid (justified rows) and Square Grid. Virtualized: only visible cells request thumbnails.

mod date_jump;
#[cfg(test)]
mod date_jump_flow_tests;
mod editorial;
#[cfg(test)]
mod folder_header_boundary_flow_tests;
#[cfg(test)]
mod folder_header_flow_tests;
#[cfg(test)]
mod folder_header_sdk_flow_tests;
#[cfg(test)]
mod header_tests;
#[cfg(test)]
mod library_fidelity_tests;
mod selection_summary;
mod virtual_grid;
mod virtual_layout;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft::theme::{TypeRole, Variant};
use craft::ui::buttons::Button;
use craft::ui::contract::{Props as _, Show as _};
use craft::ui::display::Divider;
use craft::ui::menu::{Menu, MenuItem};
use egui::{Align2, Color32, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use lightcraft_catalog::{Catalog, ColorLabel, DateRun, GroupBy, PhotoId, SortKey, StackId};
use serde_json::{Value, json};

use crate::LightcraftApp;
use crate::icons::{Icon, paint};
use crate::render::Slot;
use crate::state::ViewMode;
use crate::theme::Tokens;
use crate::widgets::register;

use super::detail::host;

/// Thumbnail render size (pixels, long edge) for a cell of `pts` points.
pub(crate) fn thumb_px(pts: f32, ppp: f32) -> usize {
    let px = (pts * ppp).ceil() as usize;
    if px <= 256 {
        256
    } else if px <= 384 {
        384
    } else {
        512
    }
}

/// Counters of the grid's work, cumulative over frames (benchmarks and tests: an unchanged frame
/// must not rebuild the view, its layout or its indexes, and visits only the cells near the screen).
#[derive(Clone, Debug, Default)]
pub struct GridStats {
    /// Frames the grid was drawn.
    pub frames: u64,
    /// Cells looked at (tested against the viewport or drawn).
    pub cells_visited: u64,
    /// Layouts computed.
    pub layout_builds: u64,
    /// Per-view data (date runs, row index) built.
    pub view_builds: u64,
    /// Photos whose date and shape were read from the catalog (every photo of a list read whole;
    /// only the photos an edit touched of one followed: [`GridCache`]).
    pub photos_read: u64,
    /// Stack indexes built.
    pub stack_index_builds: u64,
    /// Wall-clock time of the last [`show`].
    pub last_show: web_time::Duration,
}

pub fn show(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    let t0 = web_time::Instant::now();
    let ribbon = app.ui.view == ViewMode::PhotoGrid && ui.available_width() >= 640.0 && ui.available_height() >= 440.0;
    // A roomy editorial footer owns the real calendar button. Narrow
    // fallback and SquareGrid headers keep their existing date popover.
    let ribbon_jump = ribbon
        && ((ui.available_width() >= 1000.0 && ui.ctx().content_rect().width() >= 1240.0)
            || (ui.ctx().content_rect().width() < crate::panels::topbar::LIBRARY_REFERENCE_MIN_WIDTH
                && ui.available_width() >= crate::panels::topbar::LIBRARY_COMPACT_BODY_MIN_WIDTH
                && crate::panels::topbar::library_reference(app, ui.ctx())))
        && !(app.session.browse.is_some() && app.session.source == lightcraft_engine::LibrarySource::Folder);
    if ribbon {
        egui::Panel::bottom("library-time-ribbon").exact_size(66.0).frame(egui::Frame::NONE).show(ui, |ui| editorial::ribbon(app, ui, ribbon_jump));
    }
    show_inner(app, ui, ribbon_jump);
    app.caches.grid_stats.frames += 1;
    app.caches.grid_stats.last_show = t0.elapsed();
}

/// Photo → (stack, position in the stack).
type StackIndex = HashMap<PhotoId, (StackId, usize)>;

/// What the date runs depend on: the visible list's generation, the date the grid groups by
/// (`None`: no headers) and the grouping.
type RunsKey = (u64, Option<SortKey>, GroupBy);

/// The most photos an edit may touch for the grid to read only those again (each costs a lookup
/// and a date parse; past this, reading the whole list is as quick).
const MAX_FOLLOWED: usize = 4096;

/// A one-shot, view-scoped request from the actual keyboard dispatcher.
struct KeyboardReveal {
    scope: crate::contact_sheet::Scope,
    view: ViewMode,
    revision: u64,
    issued_pass: u64,
}

impl KeyboardReveal {
    fn matches(&self, session: &lightcraft_engine::Session, view: ViewMode, revision: u64) -> bool {
        self.view == view && self.revision == revision && self.scope.matches(session)
    }
}

pub(crate) fn queue_keyboard_reveal(app: &mut LightcraftApp, ctx: &egui::Context) {
    if ctx.viewport_id() != egui::ViewportId::ROOT
        || ctx.input(|i| i.viewport().visible() == Some(false))
        || app.session.view_updating()
        || !app.ui.view.is_grid()
        || app.ui.fullscreen
        || !crate::contact_sheet::unobstructed(app)
    {
        return;
    }
    app.caches.grid.keyboard_reveal = Some(KeyboardReveal {
        scope: crate::contact_sheet::Scope::new(&app.session),
        view: app.ui.view,
        revision: app.ui.workstation_revision,
        issued_pass: ctx.cumulative_pass_nr(),
    });
}

/// What the grid derives from the visible photos, kept across frames. Everything is keyed by the
/// session's layout generation ([`lightcraft_engine::Session::visible_layout_shared`]), which
/// changes when order, crops, orientation, dates or stacks change, not when unrelated flags or
/// ratings change. An unchanged frame neither copies nor hashes the ids.
#[derive(Default)]
pub struct GridCache {
    runs: Option<(RunsKey, Arc<Vec<DateRun>>)>,
    /// Layout by (runs key, inner width, thumbnail size, square, inset).
    layout: Option<((RunsKey, u32, u32, bool, u32, GalleryStyle), Arc<GridLayout>)>,
    /// Stack index by generation.
    stacks: Option<(u64, Arc<StackIndex>)>,
    /// How many of the photos are browsed (Local) ones, by generation.
    local: Option<(u64, u64, usize, usize)>,
    /// What was read of each photo of the list last shown.
    read: Option<ListRead>,
    large: Option<virtual_grid::VirtualGrid>,
    selection_summary: selection_summary::Cache,
    date_jump: date_jump::Cache,
    keyboard_reveal: Option<KeyboardReveal>,
    editorial_ribbon: editorial::Ribbon,
    stop_badges: HashMap<PhotoId, Option<StopBadge>>,
    stop_badge_key: Option<(u64, u64, u64)>,
    editorial_date_counts: HashMap<usize, Option<(usize, usize)>>,
    editorial_date_key: Option<(u64, u64, u64, String)>,
    editorial_date_scope: Option<crate::contact_sheet::Scope>,
}

impl GridCache {
    pub(crate) fn reconcile_keyboard_reveal(&mut self, session: &lightcraft_engine::Session, view: ViewMode, revision: u64, blocked: bool) {
        if self.keyboard_reveal.as_ref().is_some_and(|ticket| blocked || !ticket.matches(session, view, revision)) {
            self.keyboard_reveal = None;
        }
    }

    fn take_keyboard_reveal(&mut self, session: &lightcraft_engine::Session, view: ViewMode, revision: u64, pass: u64) -> bool {
        self.keyboard_reveal
            .take()
            .is_some_and(|ticket| pass >= ticket.issued_pass && pass - ticket.issued_pass <= 2 && ticket.matches(session, view, revision))
    }

    pub(crate) fn reconcile_date_jump(&mut self, session: &lightcraft_engine::Session, view: ViewMode, revision: u64, blocked: bool) {
        if blocked {
            self.date_jump.invalidate();
        } else {
            self.date_jump.reconcile(session, view, revision);
        }
    }
}

/// What the grid read of each photo of a list, position by position: its own date group (a
/// stack's members take their first photo's when the runs are made) and its cell's shape. A new
/// list that differs from this one by the photos an edit touched (an import's batch, a capture
/// time, a crop) is read again only for those: at 180,000 photos, reading every photo again took
/// most of a 100 ms frame for each batch an import added.
struct ListRead {
    ids: Arc<[PhotoId]>,
    /// The catalog revision it was read at.
    revision: u64,
    /// The date and grouping of the groups (`None`: the list has no date runs, no group is read).
    dates: Option<(SortKey, GroupBy)>,
    /// Each photo's group, an index into `names`.
    groups: Vec<u32>,
    names: Vec<String>,
    named: HashMap<String, u32>,
    /// Each photo's shape; `None` for the square grid, whose cells are all alike.
    shapes: Option<Vec<f32>>,
}

impl ListRead {
    fn new(ids: Arc<[PhotoId]>, revision: u64, dates: Option<(SortKey, GroupBy)>, shaped: bool) -> ListRead {
        let n = ids.len();
        let groups = Vec::with_capacity(if dates.is_some() { n } else { 0 });
        ListRead { ids, revision, dates, groups, names: Vec::new(), named: HashMap::new(), shapes: shaped.then(|| Vec::with_capacity(n)) }
    }

    /// Read photo `id` from the catalog and put it next.
    fn read(&mut self, cat: &Catalog, id: PhotoId) {
        if let Some((key, by)) = self.dates {
            let name = cat.date_group(id, key, by);
            let next = u32::try_from(self.names.len()).unwrap_or(u32::MAX);
            let g = match self.named.get(&name) {
                Some(g) => *g,
                None => {
                    self.named.insert(name.clone(), next);
                    self.names.push(name);
                    next
                }
            };
            self.groups.push(g);
        }
        if let Some(shapes) = self.shapes.as_mut() {
            shapes.push(shape_of(cat, id));
        }
    }

    /// Read every photo of `ids`.
    fn whole(stats: &mut GridStats, cat: &Catalog, ids: &Arc<[PhotoId]>, dates: Option<(SortKey, GroupBy)>, shaped: bool) -> ListRead {
        let mut r = ListRead::new(ids.clone(), cat.revision, dates, shaped);
        if r.dates.is_some() || shaped {
            for id in ids.iter() {
                r.read(cat, *id);
            }
            stats.photos_read += ids.len() as u64;
        }
        r
    }

    /// `ids` from what was read of the list before it: the photos the catalog says changed since
    /// are read again, the others are taken over. `None` when the list is not this one with
    /// those photos changed, added or removed (another view, order or grouping; an edit to more
    /// than photos of its own, such as a stack): read it whole then.
    fn follow(self, stats: &mut GridStats, cat: &Catalog, ids: &Arc<[PhotoId]>, dates: Option<(SortKey, GroupBy)>, shaped: bool) -> Option<ListRead> {
        if self.dates != dates || self.shapes.is_some() != shaped {
            // (a switch between the photo grid and the square grid reads every photo once, on
            // purpose: the other mode's data was never read, so there is nothing to follow)
            return None;
        }
        let touched: HashSet<PhotoId> = cat.touched_since(self.revision)?.into_iter().collect();
        if touched.len() > MAX_FOLLOWED {
            return None;
        }
        let mut r = ListRead::new(ids.clone(), cat.revision, dates, shaped);
        // (the groups' names go on, unpruned: pruning would renumber every photo's group; they are
        // only reset by a whole read, and grow by a short string per day or month an edit puts a
        // photo in that no photo was in before)
        r.names = self.names;
        r.named = self.named;
        let mut was = 0;
        let mut fresh = 0u64;
        for id in ids.iter() {
            if touched.contains(id) {
                r.read(cat, *id);
                fresh += 1;
                continue;
            }
            // (the photos touched are read again wherever they are now)
            while self.ids.get(was).is_some_and(|w| touched.contains(w)) {
                was += 1;
            }
            // an untouched photo is where it was, among the others: else this is another list
            if self.ids.get(was) != Some(id) {
                return None;
            }
            if dates.is_some() {
                r.groups.push(*self.groups.get(was)?);
            }
            if let (Some(to), Some(from)) = (r.shapes.as_mut(), self.shapes.as_ref()) {
                to.push(*from.get(was)?);
            }
            was += 1;
        }
        // no untouched photo left the list
        if self.ids.get(was..).is_some_and(|rest| rest.iter().any(|w| !touched.contains(w))) {
            return None;
        }
        stats.photos_read += fresh;
        Some(r)
    }
}

impl GridCache {
    /// The date runs of `ids`, reading what has to be read of them (`square`: the cells' shapes
    /// are not wanted).
    fn runs(&mut self, stats: &mut GridStats, cat: &Catalog, ids: &Arc<[PhotoId]>, key: RunsKey, square: bool) -> Arc<Vec<DateRun>> {
        let shaped = !square;
        match &self.runs {
            Some((k, r)) if *k == key && self.read.as_ref().is_some_and(|read| read.shapes.is_some() == shaped) => r.clone(),
            _ => {
                stats.view_builds += 1;
                // (each photo's own group is the same for Automatic and Day, so the read follows the
                // list across the two; only the folding below differs)
                let read_by = if key.2 == GroupBy::Auto { GroupBy::Day } else { key.2 };
                let dates = key.1.map(|sort| (sort, read_by)).filter(|(sort, by)| lightcraft_catalog::dates::groups_by_date(*sort, *by));
                let read = match self.read.take() {
                    // (the same list, read at this revision)
                    Some(r) if Arc::ptr_eq(&r.ids, ids) && r.revision == cat.revision && r.dates == dates && r.shapes.is_some() == shaped => r,
                    Some(r) => r.follow(stats, cat, ids, dates, shaped).unwrap_or_else(|| ListRead::whole(stats, cat, ids, dates, shaped)),
                    None => ListRead::whole(stats, cat, ids, dates, shaped),
                };
                let r = Arc::new(match dates {
                    Some(_) if !ids.is_empty() => {
                        let stacks = self.stacks(stats, cat, key.0);
                        let group = |i: usize, _: PhotoId| read.groups.get(i).and_then(|g| read.names.get(*g as usize)).map_or("", String::as_str);
                        lightcraft_catalog::dates::date_runs_of(ids, &stacks, key.2, group)
                    }
                    _ => Vec::new(),
                });
                self.read = Some(read);
                self.runs = Some((key, r.clone()));
                r
            }
        }
    }

    /// The shape of each cell of the list last shown (width / height), in list order; empty for
    /// the square grid.
    fn shapes(&self) -> &[f32] {
        self.read.as_ref().and_then(|r| r.shapes.as_deref()).unwrap_or(&[])
    }

    /// The date runs and the cell shapes the grid shows now (tests compare them with a grid made
    /// afresh).
    #[cfg(test)]
    pub(crate) fn runs_and_shapes(&self) -> Option<(Arc<Vec<DateRun>>, Vec<f32>)> {
        Some((self.runs.as_ref()?.1.clone(), self.shapes().to_vec()))
    }

    fn stacks(&mut self, stats: &mut GridStats, cat: &Catalog, generation: u64) -> Arc<StackIndex> {
        match &self.stacks {
            Some((g, s)) if *g == generation => s.clone(),
            _ => {
                stats.stack_index_builds += 1;
                let s = Arc::new(cat.stack_index());
                self.stacks = Some((generation, s.clone()));
                s
            }
        }
    }

    fn local(&mut self, cat: &Catalog, ids: &[PhotoId], generation: u64) -> Option<usize> {
        let (mut next, mut count) = self
            .local
            .filter(|(g, r, _, _)| {
                *g == generation && (*r == cat.revision || cat.aspects_since(*r).is_some_and(|a| !a.any_of(lightcraft_catalog::Aspects::PRESENCE)))
            })
            .map(|(_, _, i, n)| (i, n))
            .unwrap_or((0, 0));
        let end = if ids.len() <= 4096 { ids.len() } else { (next + 1024).min(ids.len()) };
        count += ids[next..end].iter().filter(|id| cat.photo(**id).is_some_and(|p| p.local)).count();
        next = end;
        self.local = Some((generation, cat.revision, next, count));
        (next == ids.len()).then_some(count)
    }
}

/// The empty view's way in: the sentence, and Import Photos' shortcut as this platform writes it
/// and as it is bound (the menu bar's own text), `None` when it is unbound.
pub(crate) fn import_way_in(keymap: &crate::shortcuts::Keymap, mac: bool) -> (&'static str, Option<String>) {
    let way = crate::i18n::tr("Import photos with File → Import Photos…, or drop them here");
    (way, crate::shortcuts::shortcut_of(keymap, "file.addPhotos").map(|sc| crate::menubar::shortcut_text(sc, mac)))
}

/// [`photo_aspect`] of photo `id` of the catalog.
pub(crate) fn shape_of(cat: &Catalog, id: PhotoId) -> f32 {
    photo_aspect(cat.photo(id).map(|p| &**p))
}

/// Width / height of a photo's cell: its cropped, oriented shape.
pub(crate) fn photo_aspect(p: Option<&lightcraft_catalog::Photo>) -> f32 {
    let (w, h) = p.map(|p| (p.width.max(1) as f32, p.height.max(1) as f32)).unwrap_or((3.0, 2.0));
    let swap = p.is_some_and(|p| p.develop.orientation.swaps_axes());
    let crop = p.map(|p| p.develop.crop.geometry.rect).unwrap_or(lightcraft_geom::Rect::UNIT);
    let (w, h) = if swap { (h, w) } else { (w, h) };
    (w * crop.width() as f32) / (h * crop.height() as f32).max(1e-3)
}

/// The rows (of a layout's `rows`, top to bottom) that meet the y range `top..=bottom`, found by
/// binary search.
pub fn rows_between(rows: &[GridRow], top: f32, bottom: f32) -> &[GridRow] {
    let first = rows.partition_point(|r| r.bottom < top);
    let rest = rows.get(first..).unwrap_or(&[]);
    let n = rest.partition_point(|r| r.top <= bottom);
    rest.get(..n).unwrap_or(&[])
}

/// Resolve the pending visible-card return against the ordinary grid's measured
/// layout. A user input wins over it and cancels any stale active-follow glide.
fn restore_contact_sheet(
    app: &mut LightcraftApp,
    ids: &[PhotoId],
    cells: &[Rect],
    limit: f32,
    restore: crate::contact_sheet::Restore,
) -> (Option<f32>, bool) {
    match restore {
        crate::contact_sheet::Restore::None => (None, false),
        crate::contact_sheet::Restore::UserInput | crate::contact_sheet::Restore::Deferred | crate::contact_sheet::Restore::ExpandedAnchor(_) => {
            (None, true)
        }
        crate::contact_sheet::Restore::Anchor(anchor) => {
            // A rank hint alone may point at a different photo. This ordinary
            // layout has at most 4096 cells; resolve only an exact visible ID.
            let rank = if ids.get(anchor.rank) == Some(&anchor.id) { Some(anchor.rank) } else { ids.iter().position(|id| *id == anchor.id) };
            let offset = rank
                .and_then(|i| cells.get(i))
                .filter(|r| r.is_finite() && anchor.y.is_finite() && limit.is_finite())
                .map(|r| (f64::from(r.top()) - anchor.y).clamp(0.0, f64::from(limit)) as f32);
            if offset.is_none() {
                crate::contact_sheet::anchor_unavailable(app);
            }
            (offset, false)
        }
    }
}

/// Resolve only the exact expanded member in this ordinary layout; an
/// unavailable cell releases the one-use destination to normal follow.
fn expanded_member_cell(app: &mut LightcraftApp, ids: &[PhotoId], cells: &[Rect], restore: &mut crate::contact_sheet::Restore) -> Option<Rect> {
    let crate::contact_sheet::Restore::ExpandedAnchor(anchor) = &*restore else { return None };
    let cell = (ids.get(anchor.rank) == Some(&anchor.id)).then(|| cells.get(anchor.rank).copied()).flatten();
    if cell.is_none() {
        crate::contact_sheet::anchor_unavailable(app);
        *restore = crate::contact_sheet::Restore::None;
    }
    cell
}

/// Only the live ordinary ScrollArea's exact viewport and inherited clip
/// can attest that an expanded member already fits. Do not shift a fully
/// visible card; otherwise move only as far as needed (top-align too tall).
fn expanded_member_scroll_delta(cell: Rect, clip: Rect, offset: f32, limit: f32) -> f32 {
    if !cell.is_finite()
        || !cell.is_positive()
        || !clip.is_finite()
        || !clip.is_positive()
        || !offset.is_finite()
        || !limit.is_finite()
        || limit < 0.0
        || cell.left() < clip.left()
        || cell.right() > clip.right()
    {
        return 0.0;
    }
    let correction = if cell.height() > clip.height() || cell.top() < clip.top() {
        cell.top() - clip.top()
    } else if cell.bottom() > clip.bottom() {
        cell.bottom() - clip.bottom()
    } else {
        return 0.0;
    };
    offset - (offset + correction).clamp(0.0, limit)
}

/// The local y-position shared by painted sticky headers and automatic
/// reveal. The next group's header pushes the old one up; at an exact date
/// boundary the natural header is already in the flow, not pinned.
fn sticky_header_position(headers: &[Rect], top: f32) -> Option<(usize, f32)> {
    let g = headers.partition_point(|h| h.top() <= top).checked_sub(1)?;
    let head = headers.get(g)?;
    if head.top() >= top {
        return None;
    }
    let next_top = headers.get(g + 1).map(|h| h.top()).unwrap_or(f32::INFINITY);
    Some((g, top.min(next_top - HEADER_H)))
}

/// A pinned header is painted over the scrolling photos, clipped by the next
/// group's header. Its exact occupied screen pixels cannot witness an anchor.
fn sticky_contact_header<'a>(headers: &[Rect], runs: &'a [DateRun], viewport: Rect, area: Rect) -> Option<(&'a DateRun, Rect)> {
    let (g, y) = sticky_header_position(headers, viewport.top())?;
    let run = runs.get(g)?;
    let hr = Rect::from_min_size(pos2(0.0, y), vec2(area.width(), HEADER_H)).translate(area.min.to_vec2());
    Some((run, hr))
}

/// If the ordinary auto-follow destination would paint a header over the
/// requested photograph, choose a nearby *real* scroll offset instead.
/// All rectangles are in unscrolled grid coordinates and clip is the actual
/// usable scroll viewport before the sticky header is painted. Retain the
/// regular ScrollArea alignment/spacing when no pinned pixels occlude it.
fn sticky_active_reveal_offset(headers: &[Rect], cell: Rect, viewport: Rect, clip: Rect, limit: f32, spacing: f32) -> Option<f32> {
    if headers.is_empty()
        || !cell.is_finite()
        || !viewport.is_finite()
        || !clip.is_finite()
        || !viewport.is_positive()
        || clip.height() <= HEADER_H
        || !limit.is_finite()
        || limit < 0.0
    {
        return None;
    }

    // Match ScrollArea's existing Align=None vertical range policy (a
    // cell bigger than the viewport may straddle both edges). Predict
    // where the ordinary request would land before considering the
    // header at that destination, not a stale header at today's scroll.
    let delta = if cell.top() < clip.top() && cell.bottom() < clip.bottom() {
        -(clip.top() - cell.top() + spacing).min(clip.bottom() - cell.bottom() - spacing)
    } else if cell.bottom() > clip.bottom() && cell.top() > clip.top() {
        (cell.bottom() - clip.bottom() + spacing).min(cell.top() - clip.top() - spacing)
    } else {
        0.0
    };
    let ordinary = (viewport.top() + delta).clamp(0.0, limit);
    let shift = ordinary - viewport.top();
    let predicted_clip = clip.translate(vec2(0.0, shift));
    let (_, pinned_y) = sticky_header_position(headers, ordinary)?;
    let pinned_bottom = pinned_y + HEADER_H;
    if pinned_bottom <= predicted_clip.top() || cell.bottom() <= predicted_clip.top() || cell.top() >= pinned_bottom {
        return None;
    }

    // A cell lies below its own natural header. At cell.top−HEADER_H,
    // either that natural heading is in flow or the pinned heading ends
    // no lower than the cell. A partially pushed-off previous heading
    // cannot uncover a previous-group cell by scrolling further downward.
    // A too-tall cell deliberately shows its top and only the part that
    // physically fits; a zero corrected delta may suppress a bad ordinary
    // bottomward realignment, so keep Some even when we're already there.
    let top_inset = (clip.top() - viewport.top()).max(0.0);
    let corrected = (cell.top() - HEADER_H.max(top_inset)).clamp(0.0, limit);
    (corrected <= ordinary).then_some(corrected)
}

fn draw_source_header(app: &mut LightcraftApp, ui: &mut egui::Ui, cnt: &str, generation: u64, ids: &Arc<[PhotoId]>, ribbon_jump: bool) {
    match app.session.browse.clone().filter(|_| app.session.source == lightcraft_engine::LibrarySource::Folder) {
        Some(b) => {
            if host::live(ui) && !ui.ctx().will_discard() {
                app.caches.grid.date_jump.dismiss(ui.ctx());
            }
            let local = app.caches.grid.local(&app.session.catalog, ids, generation);
            if let Some(n) = local {
                folder_header(app, ui, &b, ids, n, cnt);
            } else {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(16));
                folder_header(app, ui, &b, ids, 0, &format!("{cnt} · Counting folder photos…"));
            }
        }
        None => {
            if let Some(date) =
                date_jump::date_key(&app.session).filter(|_| !ids.is_empty() && !app.session.view_updating() && ui.available_width() >= 340.0)
            {
                if ribbon_jump {
                    library_header(app, ui, cnt);
                } else {
                    library_header_date(app, ui, cnt, generation, ids, date);
                }
            } else {
                if host::live(ui) && !ui.ctx().will_discard() {
                    app.caches.grid.date_jump.dismiss(ui.ctx());
                }
                library_header(app, ui, cnt);
            }
        }
    }
}

fn show_inner(app: &mut LightcraftApp, ui: &mut egui::Ui, ribbon_jump: bool) {
    let (generation, ids) = app.session.visible_layout_shared();
    // header: source title + count
    let chips = lightcraft_engine::filter_chips(&app.session.filter, &app.session.catalog);
    let total = app.session.source_total();
    let counted = super::chips::count_text(ids.len(), total, !chips.is_empty());
    let cnt = if app.session.view_updating() {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(40));
        crate::i18n::tr_format!("{counted} · Updating…", counted = counted)
    } else {
        app.caches.grid.selection_summary.text(&app.session, ui.ctx(), &ids, &counted)
    };
    draw_source_header(app, ui, &cnt, generation, &ids, ribbon_jump);
    if !app.ui.view.is_grid() {
        return;
    }
    super::chips::show(app, ui, &chips);
    if editorial::resume(app, ui) {
        return;
    }
    if app.ui.filter_bar {
        super::filterbar::show(app, ui);
        if let Some(by) = app.ui.timeline {
            super::filterbar::timeline::show(app, ui, by);
        }
    }
    let pages = ui.ctx().data_mut(|d| d.remove_temp::<Vec<f32>>(egui::Id::unique("grid-page-scroll"))).unwrap_or_default();
    app.canvas_rect = Some(ui.max_rect());
    if ids.is_empty() {
        // an album on a loop is empty because of the loop, whatever filters are on
        let loop_note = match app.session.source {
            lightcraft_engine::LibrarySource::Album(id) => crate::i18n::album_loop_note(&app.session.catalog, id),
            _ => None,
        };
        if let Some((title, body)) = loop_note {
            super::empty_message(ui, ui.max_rect(), &title, &body);
        } else if !chips.is_empty() {
            let body = match total {
                Some(n) if n > 0 => {
                    crate::i18n::tr_format!("{n} photos in {} are hidden by the filters above", crate::i18n::source_title(&app.session), n = n)
                }
                _ => "Remove a filter above, or choose Clear all".to_string(),
            };
            super::empty_message(ui, ui.max_rect(), "No photos match the active filters", &body);
        } else if app.session.filter != Default::default() {
            super::empty_message(
                ui,
                ui.max_rect(),
                "No matching photos",
                "A filter is hiding this view's photos: change it, or clear it (View → Clear Filters)",
            );
        } else if app.session.source == lightcraft_engine::LibrarySource::Folder {
            super::empty_message(ui, ui.max_rect(), "No photos in this folder", empty_folder_hint(app.session.browse.as_ref()));
        } else if super::empty_library::shown(&app.session) {
            super::empty_library::show(app, ui, ui.max_rect());
        } else {
            let mac = ui.ctx().os() == egui::os::OperatingSystem::Mac;
            // wrapped to the grid's width, the shortcut on its own line under it
            let (way, key) = import_way_in(&app.ui.settings.keymap, mac);
            super::empty_state(ui, ui.max_rect(), "No photos", way, &[], key.as_deref());
        }
        return;
    }
    crate::contact_sheet::begin_grid(app, ui, generation, &ids);
    // The virtual grid already reveals the active card directly in f64
    // geometry. Consume the same ticket there, without changing its scroll.
    let keyboard_reveal = if app.caches.grid.keyboard_reveal.is_some()
        && host::live(ui)
        && !ui.ctx().will_discard()
        && ui.ctx().viewport_id() == egui::ViewportId::ROOT
        && !ui.ctx().input(|i| i.viewport().visible() == Some(false))
        && !app.ui.fullscreen
        && !app.session.view_updating()
        && crate::contact_sheet::unobstructed(app)
    {
        // Like contact_sheet::begin_grid, trust only the actual current list,
        // not an order acquired before a header command in the same pass.
        let (current_generation, current_ids) = app.session.visible_layout_shared();
        current_generation == generation
            && Arc::ptr_eq(&current_ids, &ids)
            && !app.session.view_updating()
            && app.caches.grid.take_keyboard_reveal(&app.session, app.ui.view, app.ui.workstation_revision, ui.ctx().cumulative_pass_nr())
    } else {
        false
    };
    let ppp = ui.ctx().pixels_per_point();
    let square = app.ui.view == ViewMode::SquareGrid;
    let target = app.ui.thumb_size;
    let style = gallery_style(app, ui, square);
    let inset = gallery_inset(ui.ctx(), square);
    let avail_w = (ui.available_width() - 2.0 * inset).max(1.0);
    let by = resolve_group(app.session.sort.group, target);
    // (a Custom Order left over from an album groups as the capture date it sorts by elsewhere)
    let group_key = app.session.source.group_key(app.session.view_sort().key);
    // The ordinary layout is useful for small collections and preserves their exact row
    // packing. Larger lists never allocate absolute f32 rectangles or rebuild every cell
    // on a resize: their section geometry is refined around the viewport.
    if ids.len() > 4096 {
        let mut large = app.caches.grid.large.take().unwrap_or_default();
        large.show(app, ui, virtual_grid::GridFrame { generation, ids, square, style, target, date: group_key, by, pages: &pages });
        app.caches.grid.large = Some(large);
        return;
    }
    app.caches.grid.large = None;
    let runs_key = (generation, group_key, by);
    let stats = &mut app.caches.grid_stats;
    let runs = app.caches.grid.runs(stats, &app.session.catalog, &ids, runs_key, square);
    // the layout only changes with the photos (and their shapes), the grouping, the width and
    // the thumbnail size
    let lay_key = (runs_key, avail_w.to_bits(), target.to_bits(), square, inset.to_bits(), style);
    let lay = match &app.caches.grid.layout {
        Some((k, l)) if *k == lay_key => l.clone(),
        _ => {
            stats.layout_builds += 1;
            let ones;
            let shapes = if square {
                ones = vec![1.0; ids.len()];
                &ones[..]
            } else {
                app.caches.grid.shapes()
            };
            let spans: Vec<(usize, usize)> = runs.iter().map(|r| (r.start, r.count)).collect();
            let l = Arc::new(layout_with_style(shapes, &spans, avail_w, target, square, inset, style));
            app.caches.grid.layout = Some((lay_key, l.clone()));
            l
        }
    };
    let stacks = app.caches.grid.stacks(stats, &app.session.catalog, generation);
    let total_h = lay.height + 12.0;
    // bring the active photo into view when it changes (keyboard, click, command) or the grid
    // comes back on screen; a new order (sort, reshuffle, grouping) keeps it in view if it was, else
    // starts at the top; otherwise the scroll position is the user's
    let seen_key = egui::Id::unique("grid-active-seen");
    let (was_seen, settle_until) = ui.ctx().data(|d| d.get_temp::<(bool, f64)>(seen_key)).unwrap_or((false, 0.0));
    let was_in_view = was_seen || ui.ctx().input(|i| i.time) < settle_until;
    // Keep the usual Seen record current even when a one-shot Review return
    // wins this pass; the next ordinary selection/order change still follows.
    let follow = follow_active(ui.ctx(), egui::Id::unique("grid-follow-active"), Seen::grid(app));
    // A wheel or page input on this viewport is already an explicit choice.
    // Resolve it before the pending anchor can consume the first live pass.
    let scroll_rect = ui.available_rect_before_wrap();
    crate::widgets::register(ui, "grid:scroll", scroll_rect);
    let wheel = wheel_step(ui, egui::Id::unique("grid-wheel"), scroll_rect, scroll_rect.height(), false);
    let limit = (total_h - scroll_rect.height()).max(0.0);
    let mut restore = crate::contact_sheet::restore_grid(app, ui, generation, &ids, wheel != egui::Vec2::ZERO || !pages.is_empty());
    let expanded_cell = expanded_member_cell(app, &ids, &lay.cells, &mut restore);
    let (restore_offset, user_won) = restore_contact_sheet(app, &ids, &lay.cells, limit, restore);
    let returned = restore_offset.is_some() || user_won;
    // A small grid's column count can change while the numeric scroll offset
    // stays put, sending the previously visible selection far out of view.
    // A completed exact presentation, not a raw or prefetched rectangle,
    // proves this is a size reflow of a visible selection.
    let reflow = host::live(ui)
        && !ui.ctx().will_discard()
        && ui.ctx().viewport_id() == egui::ViewportId::ROOT
        && !ui.ctx().input(|i| i.viewport().visible() == Some(false))
        && !app.ui.fullscreen
        && crate::contact_sheet::active_before_thumbnail_reflow(app, generation);
    // A scrollbar/touch gesture in the gallery takes precedence. A press
    // on the size slider below it is not such a gesture.
    let reflow_input = reflow
        && (wheel != egui::Vec2::ZERO
            || !pages.is_empty()
            || ui.input(|i| (i.pointer.any_down() || i.pointer.any_released()) && i.pointer.press_origin().is_some_and(|p| scroll_rect.contains(p))));
    let reflow_reveal = reflow && !reflow_input;
    // A concurrent wheel/page/touch/scrollbar gesture owns the viewport,
    // not a pending active-card reveal. No keyboard ticket survives it.
    let manual = keyboard_reveal && (wheel != egui::Vec2::ZERO || !pages.is_empty() || ui.input(|i| i.pointer.any_down()));
    let follow = if returned || manual || reflow_input {
        Follow::Stay
    } else if (keyboard_reveal || reflow_reveal) && follow == Follow::Stay {
        // A measuring/discarded pass may already have recorded Seen. The
        // live exact input or previous presentation still owns this reveal.
        Follow::Active
    } else {
        follow
    };
    let may_build_rank =
        follow != Follow::Stay && wheel == egui::Vec2::ZERO && pages.is_empty() && !ui.input(|i| i.pointer.any_down() || i.pointer.any_released());
    let active = grid_follow_photo(app, generation, &ids, may_build_rank);
    let active_cell = match follow {
        Follow::Stay => None,
        Follow::Active | Follow::NewOrder => active.and_then(|a| ids.iter().position(|x| *x == a)).and_then(|i| lay.cells.get(i).copied()),
    };
    let scroll_to: Option<Rect> = match follow {
        Follow::Active => active_cell,
        Follow::NewOrder if was_in_view => active_cell,
        Follow::NewOrder | Follow::Stay => None,
    };
    let to_top = follow == Follow::NewOrder && scroll_to.is_none();
    let snap = (keyboard_reveal || reflow_reveal) && follow == Follow::Active && scroll_to.is_some();
    // The existing one-shot contacts return and explicit user scroll
    // continue to own the viewport. Only a real automatic active reveal
    // may correct a sticky-header occlusion.
    let sticky_reveal = scroll_to.is_some()
        && !returned
        && !manual
        && !reflow_input
        && pages.is_empty()
        && wheel == egui::Vec2::ZERO
        && !ui.input(|i| i.pointer.any_down() && i.pointer.press_origin().is_some_and(|p| scroll_rect.contains(p)));
    // Retire an old glide at the last actually painted offset before a
    // new grouped follow. egui builds its viewport before advancing old
    // motion, but applies this pass's scroll delta to that *advanced*
    // position. Preflighting only a predicted sticky correction can miss
    // that mismatch or leave an obsolete target alive when the new card
    // was clear at the previous offset. This does not snap the new follow:
    // its ordinary animation still applies unless the input already snaps.
    let sticky_replaces_glide = sticky_reveal && !lay.headers.is_empty() && app.grid_scroll.is_some();
    let mut active_seen = false;
    let mut visible_ids = HashSet::new();
    let mut visited = 0u64;
    let mut scroll_area = egui::ScrollArea::vertical().id_salt("grid-scroll").auto_shrink([false, false]).scroll_source(WHEEL_OFF);
    if let Some(offset) = restore_offset {
        // Set an explicit offset before layout. A delta/scroll_to_rect could
        // preserve an old animated target or choose a different alignment.
        scroll_area = scroll_area.vertical_scroll_offset(offset);
    } else if user_won || manual || reflow_input || snap || sticky_replaces_glide || follow == Follow::NewOrder {
        // A previous glide targets rectangles in the old order or an older
        // active card. A discrete keyboard reveal must not inherit it. If the new active
        // cell is already visible, egui's scroll_to_rect produces zero delta and
        // leaves that old animation running. Cancel its target at the last painted
        // offset before applying the user's wheel/pages or asking the new
        // layout to follow the active photo.
        scroll_area = scroll_area.vertical_scroll_offset(app.grid_scroll.unwrap_or(0.0).clamp(0.0, limit));
    }
    scroll_area.show_viewport(ui, |ui, viewport| {
        let limit = (total_h - viewport.height()).max(0.0);
        let target = pages.iter().fold(viewport.top(), |y, step| (y + step * viewport.height()).clamp(0.0, limit));
        let delta = wheel + vec2(0.0, viewport.top() - target);
        if delta != egui::Vec2::ZERO {
            ui.scroll_with_delta_animation(delta, egui::style::ScrollAnimation::none());
        }
        let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), total_h), Sense::hover());
        let origin = area.min;
        app.grid_scroll = Some(viewport.top());
        if let Some(r) = expanded_cell {
            let clip = ui.clip_rect().intersect(viewport.translate(origin.to_vec2())).translate(-origin.to_vec2());
            let delta = expanded_member_scroll_delta(r, clip, viewport.top(), limit);
            if delta != 0.0 {
                ui.scroll_with_delta_animation(vec2(0.0, delta), egui::style::ScrollAnimation::none());
            }
        } else if let Some(r) = scroll_to {
            let target = r.translate(origin.to_vec2());
            let clip = ui.clip_rect().intersect(viewport.translate(origin.to_vec2())).translate(-origin.to_vec2());
            let correction =
                sticky_reveal.then(|| sticky_active_reveal_offset(&lay.headers, r, viewport, clip, limit, ui.spacing().item_spacing.y)).flatten();
            if let Some(offset) = correction {
                let animation = if snap { egui::style::ScrollAnimation::none() } else { ui.style().scroll_animation };
                ui.scroll_with_delta_animation(vec2(0.0, viewport.top() - offset), animation);
            } else if snap {
                // Same alignment/visibility policy as the usual follow;
                // bypass only this keyboard or size-reflow request's animation.
                ui.scroll_to_rect_animation(target, None, egui::style::ScrollAnimation::none());
            } else {
                ui.scroll_to_rect(target, None);
            }
        } else if to_top {
            ui.scroll_to_rect(Rect::from_min_size(origin, vec2(1.0, 1.0)), Some(egui::Align::Min));
        }
        // The sticky date header is painted on top of the cells. Reuse its
        // actual geometry for the anchor clip so a completely covered cell is
        // not mistaken for a photograph the user could see.
        let sticky = sticky_contact_header(&lay.headers, &runs, viewport, area);
        let mut painted_clip = ui.clip_rect().intersect(viewport.translate(origin.to_vec2()));
        painted_clip.min.y = sticky.map_or(painted_clip.min.y, |(_, hr)| painted_clip.min.y.max(hr.bottom()));
        let record_live = host::live(ui);
        // only the rows on screen and a screen above and below it (their thumbnails are prefetched)
        let prefetch = viewport.expand2(vec2(0.0, viewport.height()));
        for row in rows_between(&lay.rows, prefetch.top(), prefetch.bottom()) {
            for i in row.start..row.end {
                let (Some(&id), Some(&rect)) = (ids.get(i), lay.cells.get(i)) else { continue };
                visited += 1;
                if !rect.intersects(prefetch) {
                    continue;
                }
                visible_ids.insert(id);
                let r = rect.translate(origin.to_vec2());
                let onscreen = rect.intersects(viewport);
                active_seen |= onscreen && Some(id) == active;
                cell(app, ui, id, r, CellView { square, style, onscreen, ppp, stack: stacks.get(&id).copied() });
                // Any registered prefetch-only card is not a painted anchor.
                let painted = record_live && r.intersect(painted_clip).is_positive() && app.session.catalog.photo(id).is_some();
                if painted {
                    crate::contact_sheet::record_cell(app, id, i, f64::from(rect.top()) - f64::from(viewport.top()), true);
                }
            }
        }
        // date headers (top to bottom); the current group's header sticks to the top while its
        // photos scroll by
        let first = lay.headers.partition_point(|h| h.bottom() < viewport.top());
        for (g, hr) in lay.headers.iter().enumerate().skip(first) {
            if hr.top() > viewport.bottom() {
                break;
            }
            if let Some(run) = runs.get(g) {
                group_header(app, ui, run, &ids, hr.translate(origin.to_vec2()), false, generation);
            }
        }
        if let Some((run, hr)) = sticky {
            group_header(app, ui, run, &ids, hr, true, generation);
        }
    });
    // remembered for a new order next pass: the active photo is on screen, or a scroll to it was just asked
    // for and may still be gliding (`SCROLL_SETTLE`)
    let now = ui.ctx().input(|i| i.time);
    let settled = if returned || manual || reflow_input {
        // Do not carry an obsolete active-follow glide into the next reorder.
        (active_seen, 0.0)
    } else if snap {
        // This reveal jumps; it has no pending half-second glide.
        (true, 0.0)
    } else if scroll_to.is_some() {
        (true, now + SCROLL_SETTLE)
    } else if to_top {
        (false, 0.0)
    } else {
        (active_seen || now < settle_until, settle_until)
    };
    ui.ctx().data_mut(|d| d.insert_temp(seen_key, settled));
    app.caches.grid_stats.cells_visited += visited;
    app.renderer.evict_thumbs(&visible_ids);
    // never painted
    let _ = (Color32::BLACK, StrokeKind::Inside, Stroke::NONE);
}

/// The Library lists one card per exposure. A cold view can retain the exact
/// JPEG/HEIF selected by Inspect while its RAW is the only visible card. Map
/// only the scroll geometry to that card, not the selection, ring, marks or
/// any gesture target. The existing membership/rank lookup still refuses a
/// representative outside this view.
fn grid_follow_photo(app: &mut LightcraftApp, generation: u64, ids: &Arc<[PhotoId]>, may_build_rank: bool) -> Option<PhotoId> {
    let physical = app.session.selection.active?;
    let shown = app.session.catalog.shown_for(physical);
    // RAW/JPEG physical companion behavior is the existing first authority.
    if shown != physical {
        return Some(shown);
    }
    Some(collapsed_manual_follow(app, generation, ids, physical, may_build_rank).unwrap_or(shown))
}

const MAX_MANUAL_FOLLOW_MEMBERS: usize = 512;

/// The narrow normal Library scopes where an exact manual representative
/// can make hidden *selection geometry* meaningful. No new selection or
/// gesture authority, automatic stops, Local/special/smart/nested pair.
fn ordinary_manual_follow_scope(session: &lightcraft_engine::Session) -> bool {
    match session.source {
        lightcraft_engine::LibrarySource::All => true,
        lightcraft_engine::LibrarySource::Album(id) => session.catalog.album(id).is_some_and(|a| !a.folder && a.smart.is_none() && !a.quick),
        _ => false,
    }
}

fn standalone_follow_endpoint(cat: &Catalog, id: PhotoId) -> bool {
    // Exposure pairing is display identity, independent of linked file actions.
    cat.photo(id).is_some_and(|p| p.in_library()) && cat.companion_of(id).is_none() && cat.companions(id).is_empty()
}

fn eligible_manual_follow_stack(session: &lightcraft_engine::Session, physical: PhotoId) -> Option<StackId> {
    if !ordinary_manual_follow_scope(session) || session.view_updating() || !standalone_follow_endpoint(&session.catalog, physical) {
        return None;
    }
    let stack = session.catalog.stack_of(physical)?;
    // A known top is already the normal follow. Do not build a rank map
    // merely to discover that the active top has its own cell.
    if stack.photos.len() < 2
        || stack.photos.len() > MAX_MANUAL_FOLLOW_MEMBERS
        || stack.top() == physical
        || !stack.photos.contains(&physical)
        || session.stack_collapsed(stack.id) != Some(true)
        || !session.view_matches(physical)
    {
        return None;
    }
    Some(stack.id)
}

/// Shared exact member admission for the new explicit expansion receipt.
/// Both endpoints must still be ordinary standalone physical exposures.
pub(crate) fn expanded_manual_endpoints(session: &lightcraft_engine::Session, stack: StackId, representative: PhotoId, member: PhotoId) -> bool {
    if !ordinary_manual_follow_scope(session)
        || session.view_updating()
        || member == representative
        || !standalone_follow_endpoint(&session.catalog, member)
        || !standalone_follow_endpoint(&session.catalog, representative)
    {
        return false;
    }
    let Some(st) = session.catalog.stack_of(member) else { return false };
    st.id == stack
        && st.photos.len() >= 2
        && st.photos.len() <= MAX_MANUAL_FOLLOW_MEMBERS
        && st.top() != member
        && st.photos.contains(&member)
        && st.photos.contains(&representative)
        && session.stack_collapsed(stack) == Some(false)
        && session.view_matches(member)
        && session.view_matches(representative)
}

fn current_follow_publication(session: &mut lightcraft_engine::Session, generation: u64, ids: &Arc<[PhotoId]>) -> bool {
    let (current_generation, current_ids) = session.visible_layout_shared();
    current_generation == generation && Arc::ptr_eq(&current_ids, ids) && !session.view_updating()
}

fn collapsed_manual_follow(
    app: &mut LightcraftApp,
    generation: u64,
    ids: &Arc<[PhotoId]>,
    physical: PhotoId,
    may_build_rank: bool,
) -> Option<PhotoId> {
    // No idle or wheel-only rank construction (and no eligibility scan if
    // there is no existing membership index to consult).
    let cached = app.session.cached_visible_positions_for(ids);
    if cached.is_none() && !may_build_rank {
        return None;
    }
    let stack = eligible_manual_follow_stack(&app.session, physical)?;
    if !current_follow_publication(&mut app.session, generation, ids) {
        return None;
    }
    // Idle paints and explicit user scrolling may read an existing exact
    // publication's rank; they never allocate a new large rank index.
    let ranks = cached.or_else(|| may_build_rank.then(|| app.session.visible_positions()))?;
    // visible_positions can call visible() again. A stale membership or
    // layout may never borrow the representative of another publication.
    if !current_follow_publication(&mut app.session, generation, ids) {
        return None;
    }
    let stack = app.session.catalog.stack(stack)?;
    let mut representative = None;
    for &member in &stack.photos {
        if let Some(&at) = ranks.get(&member)
            && (ids.get(at) != Some(&member) || representative.replace(member).is_some())
        {
            return None;
        }
    }
    let shown = representative?;
    if !standalone_follow_endpoint(&app.session.catalog, shown) || !app.session.view_matches(shown) {
        return None;
    }
    Some(shown)
}

/// How long a scroll to the active photo may glide (egui's scroll animation lasts a fraction of a second):
/// until then the photo counts as being on screen for the next new order.
const SCROLL_SETTLE: f64 = 0.5;

/// What a scrolling photo strip (the grid, the filmstrip) showed last pass, to tell what changed.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Seen {
    pub library: u64,
    pub active: Option<PhotoId>,
    pub source: lightcraft_engine::LibrarySource,
    /// Which order the photos were in (key, direction, shuffle seed): see [`arrangement`].
    pub order: (SortKey, bool, u64),
    /// The date grouping chosen, and what it comes to at the thumbnail size (`Auto` is days, months or years).
    pub group: GroupBy,
    pub shown: GroupBy,
}

impl Seen {
    /// What the grid shows: the order and the date headers that lay it out.
    pub(crate) fn grid(app: &LightcraftApp) -> Self {
        Self {
            library: app.session.library_generation(),
            ..Self::of(&app.session.sort, app.session.source, app.session.selection.active, Some(app.ui.thumb_size))
        }
    }

    /// What the filmstrip shows: the order (it has no date headers).
    pub(crate) fn strip(app: &LightcraftApp) -> Self {
        Self { library: app.session.library_generation(), ..Self::of(&app.session.sort, app.session.source, app.session.selection.active, None) }
    }

    /// `thumb_size` is the grid's thumbnail size, which resolves its date grouping; `None` is the filmstrip.
    fn of(sort: &lightcraft_catalog::Sort, source: lightcraft_engine::LibrarySource, active: Option<PhotoId>, thumb_size: Option<f32>) -> Self {
        let (order, group) = arrangement(sort, source, thumb_size.is_some());
        let shown = thumb_size.map_or(group, |size| resolve_group(group, size));
        Seen { library: 0, active, source, order, group, shown }
    }
}

/// What the person chose that moves the photos in this source: the key, the direction and (only for a
/// shuffle) its seed; and, in the grid, the date grouping of a source that shows date headers (a date
/// key, Recently Added; not Recently Deleted), which moves photos around the layout though not in the
/// order. Recently Added is always newest import first, so its sort does not matter. A seed or grouping
/// the view ignores changes nothing the person can see. (`Auto` is compared as `Auto`, not as the day,
/// month or year it comes to at this thumbnail size, so dragging the size slider never counts.)
fn arrangement(sort: &lightcraft_catalog::Sort, source: lightcraft_engine::LibrarySource, grid: bool) -> ((SortKey, bool, u64), GroupBy) {
    use lightcraft_engine::LibrarySource;
    let order = match source {
        LibrarySource::RecentlyAdded => (SortKey::ImportDate, false, 0),
        _ => (sort.key, sort.ascending, if sort.key == SortKey::Random { sort.seed } else { 0 }),
    };
    let dated = match source {
        LibrarySource::RecentlyDeleted => false,
        LibrarySource::RecentlyAdded => true,
        _ => matches!(sort.key, SortKey::CaptureDate | SortKey::ImportDate | SortKey::EditDate),
    };
    (order, if grid && dated { sort.group } else { GroupBy::Auto })
}

/// What a scrolling photo strip does on this pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Follow {
    /// The scroll position is the user's.
    Stay,
    /// Bring the active photo into view.
    Active,
    /// The person asked for another arrangement (a sort, a reshuffle, a date grouping) and nothing
    /// else changed: the photos moved. The grid brings the active photo into view if it was on screen
    /// before, else it starts over at the top. The filmstrip has no start-over: it centres the active
    /// photo when it is outside the strip's view, and does nothing without an active photo.
    NewOrder,
}

/// Should a scrolling photo strip (`key`: the grid, the filmstrip) bring the active photo into
/// view on this pass? Yes when the active photo changed since the strip was last drawn, or when
/// the strip was not drawn on the previous pass (view switch, panel shown again), or when the
/// person asked for another arrangement (sort key, direction, shuffle or date grouping; the grid
/// then brings the photo into view only if it was on screen, else starts at the top, see
/// [`Follow::NewOrder`]). Otherwise the scroll position
/// is the user's: time passing, finished renders, edits to the photo (even one that moves it in
/// the order, a rating under a rating sort) or a released scroll bar never move it (issue #11).
pub(crate) fn follow_active(ctx: &egui::Context, key: egui::Id, now: Seen) -> Follow {
    let pass = ctx.cumulative_pass_nr();
    let last: Option<(Seen, u64)> = ctx.data(|d| d.get_temp(key));
    ctx.data_mut(|d| d.insert_temp(key, (now, pass)));
    match last {
        Some((was, drawn)) => follow_changed(was, drawn, now, pass),
        None => Follow::Active,
    }
}

/// Scroll when the active photo changes, the strip was not drawn last pass, or the same photo
/// sits in a different library source (another album) (#1142); a new order alone is [`Follow::NewOrder`].
pub(crate) fn follow_changed(was: Seen, drawn: u64, now: Seen, pass: u64) -> Follow {
    // another grouping counts when the choice changed and what it comes to at this size did too
    // (`Month` picked while `Auto` already comes to months lays out nothing again; `Day` is not `Auto`
    // at day size, which folds sparse neighbouring days into one header)
    let regrouped = was.group != now.group && was.shown != now.shown;
    if was.library != now.library || was.active != now.active || was.source != now.source || drawn + 1 < pass {
        Follow::Active
    } else if was.order != now.order || regrouped {
        Follow::NewOrder
    } else {
        Follow::Stay
    }
}

/// How far a mouse wheel scrolls a photo strip this frame (`area`: its rect on screen; `span`: its visible height, or
/// width when `sideways`), for `Ui::scroll_with_delta_animation` inside its `ScrollArea`, which reads no wheel itself
/// ([`WHEEL_OFF`]). A notch scrolls [`crate::theme::WHEEL_STRIP_SHARE`] (a third) of `span`, as in Lightroom (about two
/// rows of a six-row grid), instead of the [`crate::theme::WHEEL_LINE_POINTS`] a side panel scrolls. Not whole rows:
/// the photos land somewhere else after each notch, so the move shows. It jumps at once instead of gliding, so the
/// photos stay sharp while scrolling. Trackpads report points and scroll those points. A vertical wheel scrolls a
/// `sideways` strip. A wheel with Cmd, Ctrl or Alt held is no scroll here (it zooms, or is someone else's).
pub(crate) fn wheel_step(ui: &egui::Ui, _key: egui::Id, area: Rect, span: f32, sideways: bool) -> egui::Vec2 {
    if !ui.rect_contains_pointer(area) || !span.is_finite() {
        return egui::Vec2::ZERO;
    }
    let step = span * crate::theme::WHEEL_STRIP_SHARE;
    let delta = ui.input(|i| {
        i.events.iter().fold(egui::Vec2::ZERO, |sum, e| match e {
            egui::Event::MouseWheel { unit, delta, modifiers, .. }
                if delta.is_finite() && !modifiers.command && !modifiers.ctrl && !modifiers.alt && !modifiers.mac_cmd =>
            {
                match unit {
                    egui::MouseWheelUnit::Line if *modifiers == egui::Modifiers::NONE => sum + *delta * step,
                    egui::MouseWheelUnit::Line => sum,
                    egui::MouseWheelUnit::Point => sum + *delta,
                    egui::MouseWheelUnit::Page => sum + *delta * span,
                }
            }
            _ => sum,
        })
    });
    if sideways { egui::vec2(delta.x + delta.y, 0.0) } else { egui::vec2(0.0, delta.y) }
}

/// Have the grid and the filmstrip bring the active photo into view on their next pass, as if it
/// had just changed (Show in Folders, when the photo was already active in a folder already shown).
pub(crate) fn follow_active_again(ctx: &egui::Context) {
    ctx.data_mut(|d| {
        d.remove::<(Seen, u64)>(egui::Id::unique("grid-follow-active"));
        d.remove::<(Seen, u64)>(egui::Id::unique("film-follow-active"));
    });
}

/// The scroll sources of the photo strips' `ScrollArea`s: the bar and touch drags, but not the wheel, which
/// [`wheel_step`] reads (egui's own glide of a notch would add to the notch's third).
pub(crate) const WHEEL_OFF: egui::scroll_area::ScrollSource =
    egui::scroll_area::ScrollSource { scroll_bar: true, drag: egui::scroll_area::DragScroll::OnTouch, mouse_wheel: false };

/// Height of a date header row (points).
pub const HEADER_H: f32 = 40.0;
pub(super) const CAPTION_H: f32 = 20.0;

/// Cell rectangles (one per photo, in order), date-header rectangles (one per group, top to
/// bottom), the rows of cells (top to bottom, for finding the visible ones by binary search) and
/// the total height of the grid content.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GridLayout {
    pub cells: Vec<Rect>,
    pub headers: Vec<Rect>,
    pub rows: Vec<GridRow>,
    pub height: f32,
}

/// The cell straight above (`down` false) or below cell `i`: in the adjacent row, the one whose
/// centre is nearest horizontally (justified rows don't line up in columns). None in the first /
/// last row or for an index outside the layout.
pub fn vertical_neighbor(lay: &GridLayout, i: usize, down: bool) -> Option<usize> {
    let row = lay.rows.partition_point(|r| r.end <= i);
    if !lay.rows.get(row).is_some_and(|r| (r.start..r.end).contains(&i)) {
        return None;
    }
    let next = if down { row.checked_add(1)? } else { row.checked_sub(1)? };
    let target = lay.rows.get(next)?;
    let x = lay.cells.get(i)?.center().x;
    (target.start..target.end).filter_map(|k| Some((k, (lay.cells.get(k)?.center().x - x).abs()))).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(k, _)| k)
}

/// Up / Down in the grids: how many photos `library.up` / `library.down` move to reach the cell
/// above / below the active one in the grid as last laid out; None when the grid isn't laid out
/// for the current photos (the filmstrip then steps one photo).
pub fn row_distance(app: &mut LightcraftApp, down: bool) -> Option<u64> {
    if !matches!(app.ui.view, ViewMode::PhotoGrid | ViewMode::SquareGrid) {
        return None;
    }
    let active = app.session.selection.active?;
    let (generation, ids) = app.session.visible_layout_shared();
    let i = if ids.len() > 4096 {
        let i = app.session.visible_positions().get(&active).copied()?;
        return app.caches.grid.large.as_ref()?.row_distance(generation, i, down);
    } else {
        ids.iter().position(|x| *x == active)?
    };
    let (key, lay) = app.caches.grid.layout.as_ref()?;
    if key.0.0 != generation {
        return None;
    }
    // at the top / bottom row there's no cell to go to: stay put rather than step sideways
    let j = vertical_neighbor(lay, i, down).unwrap_or(i);
    Some(j.abs_diff(i) as u64)
}

/// One row of cells: `cells[start..end]`, between `top` and `bottom`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridRow {
    pub top: f32,
    pub bottom: f32,
    pub start: usize,
    pub end: usize,
}

/// The grouping actually shown: `Auto` is days with large thumbnails (`GroupBy::Auto` itself, which
/// folds neighbouring sparse days of a month under one header), months with medium ones and years
/// when zoomed far out. An explicit day, month or year is never folded.
pub fn resolve_group(by: GroupBy, thumb_size: f32) -> GroupBy {
    match by {
        GroupBy::Auto if thumb_size >= 150.0 => GroupBy::Auto,
        GroupBy::Auto if thumb_size >= 110.0 => GroupBy::Month,
        GroupBy::Auto => GroupBy::Year,
        other => other,
    }
}

pub(super) fn gallery_inset(ctx: &egui::Context, square: bool) -> f32 {
    if square {
        4.0
    } else if ctx.content_rect().width() >= 1240.0 {
        28.0
    } else {
        16.0
    }
}

pub(super) fn gallery_gap(square: bool) -> f32 {
    if square { 1.0 } else { 9.0 }
}

/// The fit/fill choice changes only card geometry and preview UVs. Square
/// and compact grids keep their original natural layout; never mutate a recipe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GalleryStyle {
    Natural,
    EditorialFit,
    EditorialFill,
}

fn gallery_style(app: &LightcraftApp, ui: &egui::Ui, square: bool) -> GalleryStyle {
    if square || ui.ctx().content_rect().width() < 1240.0 || ui.available_width() < 1000.0 {
        GalleryStyle::Natural
    } else if app.ui.grid_fill_cards {
        GalleryStyle::EditorialFill
    } else {
        GalleryStyle::EditorialFit
    }
}

/// Retain conventional 3:2/4:3 captures as they are. Other landscape cards
/// use the 4:3 editorial family if no more than one fifth of width is removed,
/// or 3:2 with the same bound. Portrait, wider panoramas, and non-finite
/// measurements remain Fit. The real oriented/recipe aspect is not changed.
pub(super) fn card_aspect(aspect: f32, style: GalleryStyle) -> f32 {
    if style != GalleryStyle::EditorialFill
        || !aspect.is_finite()
        || aspect <= 4.0 / 3.0
        || (aspect / 1.5 - 1.0).abs() <= 0.02
        || (aspect / (4.0 / 3.0) - 1.0).abs() <= 0.02
    {
        return aspect;
    }
    for target in [4.0 / 3.0, 1.5] {
        if aspect > target && target / aspect >= 0.80 {
            return target;
        }
    }
    aspect
}

/// The explicit local View menu switch retains an actual presented anchor;
/// never derives it from the (possibly offscreen) active selection.
pub(super) fn set_fill_cards(app: &mut LightcraftApp, fill: bool) {
    if app.ui.grid_fill_cards == fill || app.ui.view != ViewMode::PhotoGrid || !crate::contact_sheet::unobstructed(app) {
        return;
    }
    let (generation, _) = app.session.visible_layout_shared();
    let anchor = crate::contact_sheet::presented_anchor(app, generation);
    app.ui.grid_fill_cards = fill;
    if let Some(anchor) = anchor {
        crate::contact_sheet::queue_destination(app, generation, anchor);
    }
}

/// Lay out the grid: `aspects` (width / height per photo; ignored for the square grid) in
/// `groups` (`(start, count)` runs; empty = one group without a header), `avail_w` wide, rows
/// about `target` high (square cells about `target` wide), with symmetric `inset`. Every group starts on a new row
/// below its header. Justified rows fill the width exactly except a group's last row, which keeps
/// the target height.
pub fn layout(aspects: &[f32], groups: &[(usize, usize)], avail_w: f32, target: f32, square: bool, inset: f32) -> GridLayout {
    layout_with_style(aspects, groups, avail_w, target, square, inset, GalleryStyle::Natural)
}

pub(super) fn layout_with_style(
    aspects: &[f32],
    groups: &[(usize, usize)],
    avail_w: f32,
    target: f32,
    square: bool,
    inset: f32,
    style: GalleryStyle,
) -> GridLayout {
    let n = aspects.len();
    let whole = [(0, n)];
    let (groups, headed) = if groups.is_empty() { (&whole[..], false) } else { (groups, true) };
    let gap = gallery_gap(square);
    let mut out = GridLayout { cells: vec![Rect::NOTHING; n], headers: Vec::with_capacity(groups.len()), rows: Vec::new(), height: 0.0 };
    let editorial = style != GalleryStyle::Natural && !square;
    let mut y = if editorial { 0.0f32 } else { 4.0f32 };
    for &(start, count) in groups {
        let end = (start + count).min(n);
        if headed {
            out.headers.push(Rect::from_min_size(pos2(0.0, y), vec2(avail_w + 2.0 * inset, HEADER_H)));
            y += HEADER_H;
        }
        if start >= end {
            continue;
        }
        if square {
            let cols = ((avail_w + gap) / (target + gap)).floor().max(1.0);
            let cw = (avail_w - gap * (cols - 1.0)) / cols;
            for i in start..end {
                let k = (i - start) as f32;
                let (c, r) = (k % cols, (k / cols).floor());
                out.cells[i] = Rect::from_min_size(pos2(inset + c * (cw + gap), y + r * (cw + gap)), vec2(cw, cw));
            }
            let per_row = (cols as usize).max(1);
            for (r, row_start) in (start..end).step_by(per_row).enumerate() {
                let top = y + r as f32 * (cw + gap);
                out.rows.push(GridRow { top, bottom: top + cw, start: row_start, end: (row_start + per_row).min(end) });
            }
            let rows = ((end - start) as f32 / cols).ceil();
            y += rows * (cw + gap);
        } else {
            // justified rows: accumulate aspect ratios until the row is full
            let mut i = start;
            while i < end {
                let mut sum = 0.0;
                let mut j = i;
                while j < end {
                    sum += card_aspect(aspects[j], style).max(0.05);
                    let h = (avail_w - gap * (j - i) as f32) / sum;
                    j += 1;
                    if h <= target {
                        break;
                    }
                }
                let row_h = (avail_w - gap * (j - i - 1) as f32) / sum;
                let near_full = editorial && j - i >= 3 && row_h <= target * 1.10;
                let h = if j < end || row_h <= target || near_full { row_h } else { target };
                let mut x = inset;
                for k in i..j {
                    let w = card_aspect(aspects[k], style).max(0.05) * h;
                    out.cells[k] = Rect::from_min_size(pos2(x, y), vec2(w, h));
                    x += w + gap;
                }
                out.rows.push(GridRow { top: y, bottom: y + h, start: i, end: j });
                // Caption belongs to its row. The next date heading supplies
                // inter-group room; do not insert a redundant row gutter.
                y += h + CAPTION_H + if editorial && headed && j == end { 0.0 } else { gap };
                i = j;
            }
        }
        if headed {
            y += if editorial { 3.0 } else { 8.0 };
        }
    }
    out.height = y;
    out
}

/// The ring round a selected photo, drawn outside `photo`. The active one is 3 pt in
/// [`Tokens::ring_active`] with a 1 pt line in [`Tokens::ring_inner`] over its inner edge, against
/// the photo (so the ring reads on a white photo and on a black one). The others are a single 1.5 pt line in
/// [`Tokens::ring_selected`]; the two are told apart by weight, not by lightness alone.
pub(crate) fn selection_ring(p: &egui::Painter, t: &Tokens, photo: Rect, state: lightcraft_engine::SelectionState) {
    use lightcraft_engine::SelectionState;
    match state {
        SelectionState::Active => {
            // both on the same rect, so no seam opens between them at a fractional scale
            p.rect_stroke(photo, 0.0, Stroke::new(3.0, t.ring_active), StrokeKind::Outside);
            p.rect_stroke(photo, 0.0, Stroke::new(1.0, t.ring_inner), StrokeKind::Outside);
        }
        SelectionState::Selected => {
            p.rect_stroke(photo, 0.0, Stroke::new(1.5, t.ring_selected), StrokeKind::Outside);
        }
        SelectionState::NotSelected => {}
    }
}

fn cell_selection_ring(app: &LightcraftApp, p: &egui::Painter, t: &Tokens, photo: Rect, state: lightcraft_engine::SelectionState) {
    use lightcraft_engine::SelectionState;
    if app.ui.view != ViewMode::PhotoGrid {
        return selection_ring(p, t, photo, state);
    }
    let palette = crate::theme::ShellPalette::current(p.ctx());
    match state {
        SelectionState::Active => {
            p.rect_stroke(photo.expand(2.0), 0.0, Stroke::new(2.0, palette.accent), StrokeKind::Outside);
            p.rect_stroke(photo, 0.0, Stroke::new(1.0, palette.background), StrokeKind::Outside);
        }
        SelectionState::Selected => {
            p.rect_stroke(photo, 0.0, Stroke::new(1.5, palette.accent), StrokeKind::Outside);
        }
        SelectionState::NotSelected => {}
    }
}

fn group_header_count(app: &mut LightcraftApp, ui: &egui::Ui, run: &DateRun, ids: &[PhotoId], generation: u64) -> String {
    let n = run.count;
    if app.ui.view == ViewMode::PhotoGrid {
        (host::live(ui) && !ui.ctx().will_discard())
            .then(|| cached_editorial_date_count(app, generation, run.start, &ids[run.start..(run.start + run.count).min(ids.len())]))
            .flatten()
            .map(|(photos, groups)| {
                let noun = if photos == 1 { "photograph" } else { "photographs" };
                if groups == 0 {
                    format!("· {photos} {noun}")
                } else {
                    format!("· {photos} {noun} · {groups} {}", if groups == 1 { "group" } else { "groups" })
                }
            })
            .unwrap_or_else(|| format!("· {n} cards"))
    } else {
        crate::i18n::tr_format!("· {n} photo{}", if n == 1 { "" } else { "s" }, n = n)
    }
}

/// Keep the full native-locale weekday/date as a description only when the
/// shorter visible editorial label omits it. The actual selectable button's
/// name matches the visible date and real count, for Voice Control.
fn describe_full_group_date(response: Option<&host::HostOutput>, label: &str, full_date: &str) {
    if label != full_date
        && let Some(response) = response
    {
        response.ctx.accesskit_node_builder(response.id, |node| node.set_description(full_date.to_owned()));
    }
}

/// A date header: "Wednesday, 30 September 2026 · 12 photos" (a fold of sparse days reads
/// "September 2026, 1–18 · 5 photos"). Clicking it selects the group (Cmd/Shift: adds to the
/// selection).
fn group_header(app: &mut LightcraftApp, ui: &mut egui::Ui, run: &DateRun, ids: &[PhotoId], r: Rect, pinned: bool, generation: u64) {
    // Name the button with the same date that is painted, and the exact count.
    let full_date = crate::i18n::date_group_label(&run.key, false);
    let count = group_header_count(app, ui, run, ids, generation);
    // sizing and SDK measuring passes only paint: they sense, publish and act on nothing
    let editorial = app.ui.view == ViewMode::PhotoGrid && r.width() >= 640.0;
    let label = if editorial { editorial::date_heading(&run.key) } else { full_date.clone() };
    let action_w = if editorial { 152.0 } else { 66.0 };
    let action = Rect::from_min_max(pos2((r.right() - action_w).max(r.left()), r.top()), r.max);
    let select = Rect::from_min_max(r.min, pos2(action.left(), r.bottom()));
    let owner = (app.session.library_generation(), generation, run.start, pinned);
    let resp = host::live(ui).then(|| host::target(ui, ("group-header", owner), select, host::Target::new(format!("{label} {count}"))));
    describe_full_group_date(resp.as_ref(), &label, &full_date);
    let cull = host::live(ui).then(|| {
        host::target(
            ui,
            ("group-cull", owner),
            action,
            host::Target::new(crate::i18n::tr(if editorial { "Review this date" } else { "Cull this group" })),
        )
    });
    if !pinned && let Some(resp) = &cull {
        crate::widgets::register_response(format!("grid:review-date:{}", if run.key.is_empty() { "unknown" } else { &run.key }), action, resp);
    }
    if !pinned && let Some(resp) = &resp {
        crate::widgets::register_response(format!("group:{}", if run.key.is_empty() { "unknown" } else { &run.key }), r, resp);
    }
    paint_group_heading(
        app,
        ui,
        r,
        GroupHeadingPaint { label, count, select, action, editorial, pinned, hovered: resp.as_ref().is_some_and(|resp| resp.hovered()) },
    );
    if app.session.view_updating() {
        return;
    }
    if cull.is_some_and(|resp| resp.clicked()) {
        let group = eligible_stop_frames(app, &ids[run.start..(run.start + run.count).min(ids.len())]);
        if !group.is_empty() {
            let _ = app.run("view.cull", json!({"ids":group,"name":crate::i18n::date_group_label(&run.key,false)}));
        }
    } else if resp.is_some_and(|resp| resp.clicked()) {
        let group: Vec<u64> = ids[run.start..(run.start + run.count).min(ids.len())].iter().map(|p| p.0).collect();
        let m = ui.input(|i| i.modifiers);
        let mode = if m.command || m.shift { "add" } else { "replace" };
        let _ = app.run("library.select", json!({"ids": group, "mode": mode}));
    }
}

/// Paint only: independent of selection and Cull press routing.
struct GroupHeadingPaint {
    label: String,
    count: String,
    select: Rect,
    action: Rect,
    editorial: bool,
    pinned: bool,
    hovered: bool,
}

fn paint_group_heading(app: &LightcraftApp, ui: &egui::Ui, r: Rect, paint: GroupHeadingPaint) {
    let GroupHeadingPaint { label, count, select, action, editorial, pinned, hovered } = paint;
    let t = Tokens::get(ui.ctx());
    let p = ui.painter();
    if pinned {
        p.rect_filled(r, 0.0, crate::theme::ShellPalette::current(ui.ctx()).background);
    }
    if !editorial {
        p.hline(r.x_range(), r.bottom() - 1.0, Stroke::new(1.0, t.divider));
    }
    let font = if editorial { crate::theme::editorial_font(27.0) } else { Tokens::role(ui, TypeRole::Title) };
    let g = p.layout_no_wrap(label, font, if hovered { t.text } else { t.text_label });
    let x = r.left() + gallery_inset(ui.ctx(), app.ui.view == ViewMode::SquareGrid);
    let gw = g.size().x;
    p.with_clip_rect(select.intersect(ui.clip_rect())).galley(pos2(x, r.center().y - g.size().y / 2.0), g, t.text);
    p.with_clip_rect(select.intersect(ui.clip_rect())).text(
        pos2(x + if editorial { (gw + 10.0).max(215.0) } else { gw + 10.0 }, r.center().y),
        Align2::LEFT_CENTER,
        if editorial { count.strip_prefix("· ").unwrap_or(&count) } else { &count },
        Tokens::role(ui, TypeRole::Label),
        if editorial { crate::theme::ShellPalette::current(ui.ctx()).muted } else { t.text_dim },
    );
    if editorial {
        let palette = crate::theme::ShellPalette::current(ui.ctx());
        let right = action.right() - gallery_inset(ui.ctx(), false);
        let text = format!("{} →", crate::i18n::tr("Review this date"));
        let label = crate::widgets::one_line(p, &text, t.semibold(12.0), palette.accent, (right - action.left() - 2.0).max(1.0));
        p.with_clip_rect(action.intersect(ui.clip_rect())).galley(
            pos2(right - label.size().x, action.center().y - label.size().y / 2.0),
            label,
            palette.accent,
        );
    } else {
        p.text(action.center(), Align2::CENTER_CENTER, crate::i18n::tr("Cull"), Tokens::role(ui, TypeRole::Label), t.accent);
    }
}

/// A large-grid section is only part of a date run. Never caption a partial count as
/// the whole day. This selects or culls the section's displayed photos, not hidden members.
fn section_header(app: &mut LightcraftApp, ui: &mut egui::Ui, run: &DateRun, ids: &[PhotoId], r: Rect, generation: u64) {
    let t = Tokens::get(ui.ctx());
    let label = crate::i18n::date_group_label(&run.key, false);
    let title = format!("{label} · {} cards shown in this section", run.count);
    let p = ui.painter();
    let cut = Rect::from_min_max(r.min, pos2((r.right() - 80.0).max(r.left()), r.bottom()));
    p.hline(r.x_range(), r.bottom() - 1.0, Stroke::new(1.0, t.divider));
    let date = p.layout_no_wrap(label.clone(), Tokens::role(ui, TypeRole::Title), t.text_label);
    let x = r.left() + gallery_inset(ui.ctx(), app.ui.view == ViewMode::SquareGrid);
    let w = date.size().x;
    let h = date.size().y;
    let clip = p.with_clip_rect(cut.intersect(ui.clip_rect()));
    clip.galley(pos2(x, r.center().y - h / 2.0), date, t.text_label);
    clip.text(
        pos2(x + w + 10.0, r.center().y),
        Align2::LEFT_CENTER,
        format!("· {} cards shown in this section", run.count),
        Tokens::role(ui, TypeRole::Caption),
        t.text_dim,
    );
    if host::live(ui) {
        let owner = (app.session.library_generation(), generation, ids.first(), run.start);
        let resp = host::target(ui, ("section-date", owner), cut, host::Target::new(title));
        let action = Rect::from_min_max(pos2(cut.right(), r.top()), r.max);
        let cull = host::target(ui, ("section-cull", owner), action, host::Target::new("Cull these photos"));
        ui.painter().text(action.center(), Align2::CENTER_CENTER, "Cull", Tokens::role(ui, TypeRole::Label), t.accent);
        if !app.session.view_updating() && (resp.clicked() || cull.clicked()) {
            let photos: Vec<u64> = ids[run.start..(run.start + run.count).min(ids.len())].iter().map(|id| id.0).collect();
            if cull.clicked() {
                let eligible = eligible_stop_frames(app, &ids[run.start..(run.start + run.count).min(ids.len())]);
                if !eligible.is_empty() {
                    let _ = app.run("view.cull", json!({"ids":eligible,"name":label}));
                }
            } else {
                let mode = if ui.input(|i| i.modifiers.command || i.modifiers.shift) { "add" } else { "replace" };
                let _ = app.run("library.select", json!({"ids":photos,"mode":mode}));
            }
        }
    }
}

/// Request a grid/filmstrip thumbnail at `priority`. An unedited raw without a thumbnail texture
/// gets its embedded camera preview, and the render of the raw behind it follows in the background
/// — except where that render would only redraw what the embedded JPEG already shows (see
/// [`lightcraft_engine::media::Session::embedded_thumb_is_final`]), which for a folder of raws on a
/// network share is the difference between reading every file whole and reading a preview each.
pub fn request_thumb(app: &mut LightcraftApp, id: PhotoId, size: usize, priority: u32) {
    request_thumb_with(app, id, size, priority, true);
}

/// [`request_thumb`] for the loupe's look-ahead too: with `fallback` false, an unedited raw's camera
/// preview that can't be read is not made good by developing the original (its room was not set
/// aside, see `NeighbourPlan::thumbnail_fallback`), and nothing is recorded as failed: a view that
/// asks for the thumbnail later gets the ordinary fallback.
pub(crate) fn request_thumb_with(app: &mut LightcraftApp, id: PhotoId, size: usize, priority: u32, fallback: bool) {
    // (the grid's trim keeps what any view asked for in this frame or the last, see `evict_thumbs`)
    app.renderer.thumb_asked(id);
    // A slider drag changes the photo every frame: its thumbnail follows once the drag ends, so its
    // renders (a raw decode the first time) don't compete with the loupe's drafts.
    if app.session.interaction.as_ref().is_some_and(|i| i.photo == id) && app.renderer.thumb(id).is_some() {
        return;
    }
    let bucket = lightcraft_engine::media::thumb_bucket(size);
    if let Some(photo) = app.session.catalog.photo(id)
        && app.renderer.thumb_current(photo, bucket, priority)
    {
        return;
    }
    // The camera's embedded preview is this photo's thumbnail (unedited raw): once its quick render
    // has arrived there is nothing left to ask for. Without this the grid would rebuild the render
    // job — and its cache key — on every frame, which is what the embedded-thumbnail record settles.
    if let Some(photo) = app.session.catalog.photo(id)
        && (app.renderer.thumb_quick_is_final(photo, bucket, priority) || app.renderer.thumb_quick_pending(photo, bucket, priority))
    {
        return;
    }
    // Several cells can show one photo at different sizes (a print page's cells). Before any
    // thumbnail arrives, a caller at another bucket would replace the pending request every frame
    // and restart it, so none of them ever gets a picture: keep the request in flight. A higher
    // priority caller may take it over once; the caller it replaced then coalesces behind it.
    if let Some(photo) = app.session.catalog.photo(id)
        && app.renderer.thumb_pending_other_bucket(photo, bucket, priority)
    {
        return;
    }
    let Some(job) = app.session.thumb_job(id, size) else { return };
    #[cfg(test)]
    {
        app.renderer.thumb_jobs_built += 1;
    }
    let mut quick = if app.renderer.textures.contains_key(&Slot::Thumb(id)) { None } else { app.session.quick_thumb_job(&job) };
    // (a thumbnail left behind by an edit undone suppresses the preview request, and the direct render
    // below would develop the original: not for a request made without room for that)
    if !fallback && quick.is_none() && app.session.catalog.photo(id).is_some_and(|p| app.session.embedded_thumb_is_final(p)) {
        return;
    }
    // A cached render is a stand-in for whatever comes next; an embedded camera preview of an
    // unedited raw is the picture itself, so no sensor decode is scheduled behind it.
    let embedded_is_final =
        quick.is_some() && app.session.catalog.photo(id).is_some_and(|p| skips_the_real_render(app.session.embedded_thumb_is_final(p), true));
    let deferred = embedded_is_final && !fallback;
    if deferred && let Some(q) = quick.as_mut() {
        q.small = None;
    }
    if let Some(photo) = app.session.catalog.photo(id) {
        if embedded_is_final {
            app.renderer.remember_embedded_thumb(photo, bucket, job.key, priority);
        } else {
            app.renderer.remember_thumb(photo, bucket, job.key, quick.is_some(), priority);
        }
    }
    match quick {
        Some(q) => {
            let before = app.renderer.request_id(Slot::ThumbQuick(id));
            app.renderer.request_quick(Slot::ThumbQuick(id), q, priority + 1);
            if deferred {
                app.renderer.note_deferred_fallback(Slot::ThumbQuick(id), before);
            }
            if !embedded_is_final && !app.renderer.is_pending(Slot::ThumbQuick(id)) {
                app.renderer.request(Slot::Thumb(id), job, BACKGROUND_THUMB_PRIORITY);
            }
        }
        None => app.renderer.request(Slot::Thumb(id), job, priority),
    }
}

/// Whether a photo's grid thumbnail is already the picture it should show, so the render of the raw
/// behind it is skipped. `embedded_is_final` is the engine's answer
/// ([`lightcraft_engine::media::Session::embedded_thumb_is_final`]: the photo is an unedited raw
/// whose camera JPEG the viewer is showing) and `from_embedded` says the stand-in actually came from
/// the embedded preview rather than a cached render of the file.
///
/// Skipping matters where the file is expensive to read: decoding a 56 MB Fuji RAF to draw a 512 px
/// thumbnail — which the 4 416 × 2 944 embedded JPEG already covers — cost 45 s a photo over a
/// 1.2 MB/s share, and the queue it built delayed the render the user was waiting for.
pub(crate) fn skips_the_real_render(embedded_is_final: bool, from_embedded: bool) -> bool {
    embedded_is_final && from_embedded
}

/// Rendered thumbnails replacing embedded previews: after everything on screen.
pub const BACKGROUND_THUMB_PRIORITY: u32 = 3;

fn cell(app: &mut LightcraftApp, ui: &mut egui::Ui, id: PhotoId, r: Rect, view: CellView) {
    let CellView { square, style, onscreen, ppp, stack } = view;
    let t = Tokens::get(ui.ctx());
    let Some(photo) = app.session.catalog.photo(id).cloned() else { return };
    let state = app.selection_state(id);
    let selected = state != lightcraft_engine::SelectionState::NotSelected;
    let p = ui.painter();
    let img_rect = if square {
        let base = if selected { t.cell_selected } else { t.cell };
        p.rect_filled(r, 0.0, crate::theme::label_background(base, photo.label, selected));
        Rect::from_min_max(r.min + vec2(10.0, 24.0), r.max - vec2(10.0, 10.0))
    } else {
        r
    };
    let flags = ThumbFlags { state, onscreen, ppp, aspect: photo_aspect(Some(&*photo)), fill: style == GalleryStyle::EditorialFill };
    let (photo_rect, failure) = paint_cell_thumbnail(app, p, &t, id, img_rect, flags);
    let mut spoken = photo_spoken(&app.session.catalog, &photo);
    if onscreen && app.offline_keeper_route(id) && app.offline_keeper_drawn(id) {
        spoken.push_str(", ");
        spoken.push_str(crate::i18n::tr("Original offline · cached preview"));
    }
    if thumb_loading(app, id) {
        spoken.push_str(&format!(", {}", crate::i18n::tr("Thumbnail loading")));
    }
    // sizing and SDK measuring passes only paint: they sense, publish and act on nothing. A selectable list item, as
    // the filmstrip's thumbnail (`widgets::announce_cell`)
    let target = host::Target::new(spoken).drag().selected(selected).list_item();
    let resp = host::live(ui).then(|| host::target(ui, ("cell", app.session.library_generation(), id.0), r, target));
    if let Some(resp) = &resp {
        crate::widgets::register_response(format!("thumb:{}", id.0), r, resp);
        super::second::thumbnail(app, id, resp);
    }
    let hovered = resp.as_ref().is_some_and(|resp| resp.hovered());
    let p = ui.painter();
    // labels and badges
    paint_cell_caption(app, p, &t, &photo, r, square);
    if !square && app.ui.show_filenames && onscreen {
        crate::widgets::register_geometry(ui.ctx(), format!("grid:caption:{}", id.0), editorial::caption_rect(r));
    }
    // Stars on hover: the decision marks (flag, colour label) always show; the stars and the edited
    // mark only while the photo is hovered or selected, so a mostly rated library stays clean.
    let engaged = hovered || selected;
    let (show_marks, show_extras) = match app.ui.settings.grid_badges {
        crate::state::GridBadges::Auto => (true, engaged),
        crate::state::GridBadges::Always => (true, true),
        crate::state::GridBadges::Never => (false, false),
    };
    let overlay = crate::thumb::Thumb {
        marks_scale: 1.0,
        surface: crate::thumb::Surface::Grid,
        photo: &photo,
        rect: photo_rect,
        stack,
        marks: show_marks,
        extras: show_extras,
        hot: hovered
            || (selected
                && (square || photo.rating > 0 || photo.label.is_some() || app.session.catalog.exposure_flag(id) != lightcraft_catalog::Flag::None)),
        failure,
        surround: square,
    };
    let badge = crate::thumb::overlay(app, ui, &overlay);
    let auto = if stack.is_none() && onscreen { auto_stop_badge(app, ui, id, photo_rect) } else { None };
    let mut opened_exposure = false;
    if let Some(label) = exposure_label(&app.session.catalog, id).filter(|_| photo_rect.width() > 54.0 && photo_rect.height() > 25.0) {
        let t = Tokens::get(ui.ctx());
        let mixed = exposure_mixed(&app.session.catalog, &photo);
        let left = badge.as_ref().or(auto.as_ref()).map_or(photo_rect.left() + 5.0, |b| b.rect.right() + 5.0);
        let available = photo_rect.right() - 5.0 - left;
        // Pick the first label that fits beside the stack badge. The compact
        // unequal sign is the visible counterpart of the mixed-decision tooltip.
        let candidates = if mixed {
            vec![format!("{label} · {}", crate::i18n::tr("Mixed")), format!("{label} ≠"), "RAW+≠".into(), "≠".into()]
        } else {
            vec![label.into(), "RAW+".into()]
        };
        if let Some(text) =
            candidates.into_iter().map(|s| ui.painter().layout_no_wrap(s, t.semibold(11.0), t.photo_mark)).find(|g| g.size().x + 10.0 <= available)
        {
            let w = text.size().x + 10.0;
            let mark = Rect::from_min_size(pos2(photo_rect.right() - w - 5.0, photo_rect.top() + 5.0), vec2(w, 20.0));
            ui.painter().rect_filled(mark, 4.0, t.shade(170));
            ui.painter().galley(mark.center() - text.size() / 2.0, text, t.photo_mark);
            if resp.is_some() && host::live(ui) && ui.ctx().viewport_id() == egui::ViewportId::ROOT && ui.clip_rect().contains_rect(mark) {
                let badge = ui.interact(
                    mark,
                    ui.scope_id().with((
                        "exposure-disclosure",
                        app.session.library_generation(),
                        app.ui.workstation_revision,
                        app.session.selection.ids.generation(),
                        app.session.catalog.revision,
                        id.0,
                    )),
                    egui::Sense::click(),
                );
                let name = format!("{label} · {}", crate::i18n::tr(if mixed { "Mixed decisions · Exposure files" } else { "Exposure files" }));
                badge.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, badge.enabled(), &name));
                crate::widgets::screen_reader_name(ui.ctx(), badge.id, &name);
                crate::widgets::register_response(format!("exposureBadge{}:{}", if mixed { "Mixed" } else { "" }, id.0), mark, &badge);
                if badge.clicked() && badge.enabled() && badge.interact_rect.contains_rect(mark) && !ui.ctx().will_discard() {
                    opened_exposure = true;
                    begin_exposure_disclosure(app, ui.ctx(), id);
                }
                show_exposure_disclosure(app, &badge.on_hover_text(name), id);
            }
        }
    }
    if let Some(resp) = &resp
        && !opened_exposure
    {
        cell_interaction(app, ui, resp, id, &photo, badge.or(auto));
    }
}

#[derive(Clone, Copy)]
struct StopBadge {
    first: PhotoId,
    position: usize,
    total: usize,
    picked: usize,
    rejected: usize,
}

fn stop_facts(app: &mut LightcraftApp, id: PhotoId) -> Option<StopBadge> {
    let cat = &app.session.catalog;
    let key = (app.session.library_generation(), cat.revision, cat.stops_generation());
    let cache = &mut app.caches.grid;
    if cache.stop_badge_key != Some(key) || cache.stop_badges.len() > 4096 {
        cache.stop_badges.clear();
        cache.stop_badge_key = Some(key);
    }
    if let Some(a) = cache.stop_badges.get(&id) {
        return *a;
    }
    let stops = cat.stops();
    let frames = stops.stop_of(id.0).map(|i| stops.frames(i)).unwrap_or(&[]);
    if frames.len() < 2 {
        cache.stop_badges.insert(id, None);
        return None;
    }
    let first = PhotoId(frames[0]);
    let (picked, rejected) = frames.iter().map(|id| cat.exposure_flag(PhotoId(*id))).fold((0, 0), |(p, r), flag| {
        (p + usize::from(flag == lightcraft_catalog::Flag::Pick), r + usize::from(flag == lightcraft_catalog::Flag::Reject))
    });
    for (position, n) in frames.iter().enumerate() {
        cache.stop_badges.insert(PhotoId(*n), Some(StopBadge { first, position, total: frames.len(), picked, rejected }));
    }
    cache.stop_badges.get(&id).copied().flatten()
}

fn cached_editorial_date_count(app: &mut LightcraftApp, generation: u64, start: usize, ids: &[PhotoId]) -> Option<(usize, usize)> {
    if app.session.view_updating() || app.session.hold_view || ids.len() > 512 {
        return None;
    }
    let now = (app.session.clock)();
    let key = (generation, app.session.catalog.revision, app.session.catalog.stops_generation(), now.get(..16).unwrap_or(&now).to_owned());
    if app.caches.grid.editorial_date_key.as_ref() != Some(&key)
        || app.caches.grid.editorial_date_scope.as_ref().is_none_or(|scope| !scope.matches(&app.session))
    {
        app.caches.grid.editorial_date_counts.clear();
        app.caches.grid.editorial_date_key = Some(key);
        app.caches.grid.editorial_date_scope = Some(crate::contact_sheet::Scope::new(&app.session));
    }
    if let Some(count) = app.caches.grid.editorial_date_counts.get(&start) {
        return *count;
    }
    let count = editorial_date_count(app, ids);
    if app.caches.grid.editorial_date_counts.len() >= 256 {
        app.caches.grid.editorial_date_counts.clear();
    }
    app.caches.grid.editorial_date_counts.insert(start, count);
    count
}

/// Count the actual eligible exposures in a date chapter, rather than its
/// collapsed contact-sheet cards. Large or stale chapters intentionally get
/// the truthful card label instead; never scan an unbounded archive per paint.
fn editorial_date_count(app: &LightcraftApp, ids: &[PhotoId]) -> Option<(usize, usize)> {
    if app.session.view_updating() || app.session.hold_view || ids.len() > 512 {
        return None;
    }
    let stops = app.session.catalog.stops();
    let mut seen_stops = HashSet::new();
    let mut seen = HashSet::new();
    let mut groups = 0;
    let mut inspected = 0usize;
    for id in ids {
        let stop = stops.stop_of(id.0);
        if stop.is_some_and(|s| !seen_stops.insert(s)) {
            continue;
        }
        let frames = stop.map(|n| stops.frames(n)).unwrap_or(std::slice::from_ref(&id.0));
        inspected = inspected.saturating_add(frames.len());
        if inspected > 512 {
            return None;
        }
        let mut eligible = 0;
        for frame in frames {
            if app.session.view_matches(PhotoId(*frame)) && seen.insert(*frame) {
                eligible += 1;
            }
        }
        groups += usize::from(eligible > 1);
    }
    Some((seen.len(), groups))
}

/// Explicit stack/day action: add source-eligible frames, never broaden a filter by using
/// a collapsed visual cell as permission to cull its hidden members.
fn eligible_stop_frames(app: &LightcraftApp, ids: &[PhotoId]) -> Vec<u64> {
    let stops = app.session.catalog.stops();
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for id in ids {
        let frames = stops.stop_of(id.0).map(|n| stops.frames(n)).unwrap_or(std::slice::from_ref(&id.0));
        for frame in frames {
            if seen.insert(*frame) && app.session.view_matches(PhotoId(*frame)) {
                result.push(*frame);
            }
        }
    }
    result
}

fn auto_stop_badge(app: &mut LightcraftApp, ui: &mut egui::Ui, id: PhotoId, rect: Rect) -> Option<egui::Response> {
    let facts = stop_facts(app, id)?;
    let collapsed = app.session.stop_collapsed(id);
    if rect.width() < 28.0 || rect.height() < 24.0 {
        return None;
    }
    let t = Tokens::get(ui.ctx());
    let text = if collapsed && app.ui.view == ViewMode::PhotoGrid && rect.width() >= 120.0 && exposure_label(&app.session.catalog, id).is_none() {
        format!("{} frames", facts.total)
    } else if collapsed {
        format!("{}", facts.total)
    } else {
        format!("{}/{}", facts.position + 1, facts.total)
    };
    let p = ui.painter_at(rect);
    let galley = p.layout_no_wrap(text, t.semibold(12.0), t.photo_mark);
    let w = (galley.size().x + 14.0).max(26.0).min(rect.width() - 4.0);
    let badge = Rect::from_min_size(rect.min + vec2(2.0, 2.0), vec2(w, 24.0f32.min(rect.height() - 4.0)));
    // A subtle deck edge and frame position, with words (not tint alone) for the decision count.
    if collapsed {
        p.line_segment([pos2(rect.right() - 3.0, rect.top() + 5.0), pos2(rect.right() - 3.0, rect.bottom() - 3.0)], Stroke::new(1.5, t.text_dim));
    } else {
        p.line_segment([rect.left_bottom(), rect.right_bottom()], Stroke::new(1.0, t.accent));
    }
    p.rect_filled(badge, 5.0, t.shade(170));
    p.galley(badge.center() - galley.size() / 2.0, galley, t.photo_mark);
    let verb = if collapsed { "Expand stack" } else { "Collapse stack" };
    let decision = if facts.picked + facts.rejected == 0 {
        "none decided".to_owned()
    } else {
        format!("{} kept, {} rejected of {}", facts.picked, facts.rejected, facts.total)
    };
    let resp = ui.interact(badge, egui::Id::unique(("automatic-stop", app.session.library_generation(), id.0)), Sense::click());
    crate::widgets::announce(&resp, format!("{verb}, {} frames, {decision}", facts.total));
    crate::widgets::register(ui, format!("thumb:stop:{}", id.0), badge);
    if resp.clicked() && !resp.double_clicked() {
        toggle_stack(app, ui.ctx(), id);
    }
    if resp.hovered() {
        // Scrub the stack only in the tooltip; never change the selected photo or scroll.
        let stops = app.session.catalog.stops();
        let frames = stops.stop_of(facts.first.0).map(|n| stops.frames(n)).unwrap_or(&[]);
        let fraction = ui.ctx().pointer_hover_pos().map_or(0.0, |q| ((q.x - badge.left()) / badge.width()).clamp(0.0, 0.9999));
        let frame = frames.get((fraction * frames.len() as f32) as usize).copied().map(PhotoId);
        let thumb = frame.filter(|id| app.session.view_matches(*id)).and_then(|id| {
            request_thumb(app, id, 256, 6);
            app.renderer.thumb(id).map(|tex| (tex.id(), tex.size))
        });
        return Some(resp.on_hover_ui(|ui| {
            ui.label(format!("{} frames · {decision}", facts.total));
            ui.label(format!("{verb} (S). Move across to preview."));
            if let Some((tex, [w, h])) = thumb {
                let scale = 140.0 / w.max(h).max(1) as f32;
                ui.add(egui::Image::new((tex, vec2(w as f32 * scale, h as f32 * scale))));
            }
        }));
    }
    Some(resp)
}

/// Compact truthful group label, separate from the surrounding burst stack badge.
pub(crate) fn exposure_label(catalog: &lightcraft_catalog::Catalog, id: PhotoId) -> Option<&'static str> {
    let lead = catalog.shown_for(id);
    let companions = catalog.companions(lead);
    if companions.is_empty() {
        return None;
    }
    let jpeg =
        companions.iter().filter_map(|id| catalog.photo(*id)).any(|p| p.format.eq_ignore_ascii_case("JPEG") || p.format.eq_ignore_ascii_case("JPG"));
    let heif = companions
        .iter()
        .filter_map(|id| catalog.photo(*id))
        .any(|p| ["HEIC", "HEIF", "HIF"].iter().any(|format| p.format.eq_ignore_ascii_case(format)));
    Some(match (jpeg, heif) {
        (true, false) => "RAW+JPEG",
        (false, true) => "RAW+HEIF",
        _ => "RAW+files",
    })
}

/// No new mark or file authority. The only action in the disclosure is
/// existing exact-original inspection. Marks are live physical facts.
pub(crate) struct ExposureDisclosure {
    scope: crate::contact_sheet::Scope,
    library: u64,
    workstation: u64,
    selection: u64,
    opening: u64,
    anchor_pass: u64,
    lead: PhotoId,
    members: Vec<PhotoId>,
    originals: Vec<(lightcraft_catalog::Source, String)>,
    focus_pending: bool,
}
impl ExposureDisclosure {
    fn matches(&self, app: &LightcraftApp) -> bool {
        app.ui.view.is_grid()
            && app.ui.dialog.is_none()
            && !app.session.view_updating()
            && !crate::panels::notices::blocks_input(app)
            && !crate::panels::library_problem::blocks_dialog_input(app)
            && !crate::library_open::blocks_input(app)
            && self.scope.matches(&app.session)
            && app.session.library_generation() == self.library
            && app.ui.workstation_revision == self.workstation
            && app.session.selection.ids.generation() == self.selection
            && app.session.selection.ids.as_slice() == [self.lead]
            && app.session.active() == Some(self.lead)
            && app.session.catalog.shown_for(self.lead) == self.lead
            && self.members.first() == Some(&self.lead)
            && app.session.catalog.companions(self.lead) == &self.members[1..]
            && self.members.iter().zip(&self.originals).all(|(id, (source, name))| {
                app.session.catalog.photo(*id).is_some_and(|p| p.in_library() && &p.source == source && &p.file_name == name)
            })
    }
}
fn disclosure_popup_id() -> egui::Id {
    egui::Id::unique("exposure-file-disclosure")
}
pub(crate) fn disclosure_popup_open(ctx: &egui::Context) -> bool {
    egui::Popup::is_id_open(ctx, disclosure_popup_id())
}
fn dismiss_exposure_disclosure(app: &mut LightcraftApp, ctx: &egui::Context) {
    egui::Popup::close_id(ctx, disclosure_popup_id());
    app.exposure_disclosure = None;
    app.exposure_disclosure_closing = true;
}
pub(crate) fn disclosure_owns_commands(app: &LightcraftApp) -> bool {
    app.exposure_disclosure.is_some() || app.exposure_disclosure_closing || app.exposure_disclosure_press.is_some()
}
pub(crate) fn disclosure_retires_route(id: &str) -> bool {
    matches!(
        id,
        "edit.undo"
            | "edit.redo"
            | "library.open"
            | "library.close"
            | "library.source"
            | "library.filter"
            | "library.clearFilter"
            | "library.toggleFilters"
            | "library.sort"
            | "library.select"
            | "library.selectAll"
            | "library.selectNone"
            | "library.selectBy"
            | "library.browse"
            | "library.narrow"
            | "library.next"
            | "library.previous"
            | "library.up"
            | "library.down"
            | "library.pairs"
    ) || ["lens.", "view.", "workspace.", "archive.", "cull."].iter().any(|prefix| id.starts_with(prefix))
}
pub(crate) fn disclosure_blocks_mark(id: &str) -> bool {
    matches!(
        id,
        "photo.pick"
            | "photo.reject"
            | "photo.unflag"
            | "photo.flag"
            | "photo.cycleFlag"
            | "photo.increaseFlag"
            | "photo.decreaseFlag"
            | "photo.rate"
            | "photo.increaseRating"
            | "photo.decreaseRating"
            | "photo.label"
            | "photo.clearLabel"
            | "photo.delete"
            | "photo.restore"
            | "photo.rename"
            | "dialog.rename"
            | "photo.rejectStack"
            | "photo.deletePermanently"
            | "photo.trashFiles"
    )
}

/// Before any global shortcut, consume this disclosure's keyboard
/// ownership (native focussed row activation still belongs to egui).
/// A click on the already presented badge owns the same input batch.
pub(crate) fn disclosure_owns_input(app: &mut LightcraftApp, ctx: &egui::Context) -> bool {
    // Retain the exact accepted widget press through the physical release.
    // A later frame with only a keyboard shortcut is still owned by it.
    if app.exposure_disclosure_press.is_some() {
        let ended = ctx.input(|i| {
            !i.raw.focused
                || i.viewport().focused == Some(false)
                || i.events.iter().any(|e| {
                    matches!(e, egui::Event::PointerButton { button: egui::PointerButton::Primary, pressed: false, .. } | egui::Event::PointerGone)
                })
        });
        if ended {
            app.exposure_disclosure_press = None;
            // Keep any retired-route tombstone through this draw: the
            // native release can still be delivered to the old badge.
        }
        return true;
    }
    if app.exposure_disclosure_closing {
        egui::Popup::close_id(ctx, disclosure_popup_id());
        return true;
    }
    if disclosure_popup_open(ctx) {
        app.cull_view.armed = None;
        if app.exposure_disclosure.as_ref().is_none_or(|s| !s.matches(app)) || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            dismiss_exposure_disclosure(app, ctx);
            ctx.input_mut(|i| i.events.retain(|e| !matches!(e, egui::Event::Key { key: egui::Key::Escape, .. })));
        }
        return true;
    }
    if app.exposure_disclosure.is_some() {
        // Native dismissal happened in this pass; never hand the same
        // keyboard batch through to the underlying view.
        app.exposure_disclosure = None;
        app.exposure_disclosure_closing = true;
        return true;
    }
    if !disclosure_route_available(app, ctx) {
        return false;
    }
    let focused = ctx.memory(|m| m.focused());
    let events = ctx.input(|i| i.events.clone());
    let mut press = None;
    let mut owned = false;
    for event in &events {
        owned |= {
            app.widget_hits.iter().any(|(id, hit)| {
                if !id.starts_with("exposureBadge") || !hit.enabled {
                    return false;
                }
                let rect = ctx.layer_transform_to_global(hit.layer_id).map_or(hit.interact_rect, |t| t * hit.interact_rect);
                let owns = |point| {
                    rect.contains(point)
                        && ctx.layer_id_at(point) == Some(hit.layer_id)
                        && crate::control::widget_target_visible(ctx, Some(*hit), point)
                };
                match event {
                    egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, .. } => {
                        let accepted = owns(*pos);
                        if accepted && *pressed {
                            press = Some(hit.id);
                        }
                        accepted
                    }
                    egui::Event::AccessKitActionRequest(req) => {
                        req.action == egui::accesskit::Action::Click
                            && req.target_tree == egui::accesskit::TreeId::ROOT
                            && req.target_node == hit.id.accesskit_id()
                            && owns(rect.center())
                    }
                    egui::Event::Key { key: egui::Key::Enter | egui::Key::Space, pressed: true, .. } => {
                        focused == Some(hit.id) && owns(rect.center())
                    }
                    _ => false,
                }
            })
        };
    }
    if ctx.input(|i| i.pointer.primary_down()) {
        app.exposure_disclosure_press = press;
    }
    owned
}

/// Called after a completed main-window drawing pass. A virtualized or
/// clipped anchor cannot carry a popup forward. Retain close ownership
/// through this input batch before permitting fresh commands.
pub(crate) fn finish_disclosure(app: &mut LightcraftApp, ctx: &egui::Context) -> bool {
    if !(disclosure_owns_commands(app) || disclosure_popup_open(ctx)) {
        return false;
    }
    if app.exposure_disclosure.as_ref().is_some_and(|s| !s.matches(app) || s.anchor_pass != ctx.cumulative_pass_nr()) {
        dismiss_exposure_disclosure(app, ctx);
    }
    if !disclosure_popup_open(ctx) {
        app.exposure_disclosure = None;
        if app.exposure_disclosure_press.is_none() {
            app.exposure_disclosure_closing = false;
        }
    }
    true
}

fn disclosure_route_available(app: &LightcraftApp, ctx: &egui::Context) -> bool {
    app.ui.view.is_grid()
        && ctx.viewport_id() == egui::ViewportId::ROOT
        && app.ui.dialog.is_none()
        && !app.session.view_updating()
        && !crate::widgets::carrying(ctx)
        && !crate::panels::notices::blocks_input(app)
        && !crate::panels::library_problem::blocks_dialog_input(app)
        && !crate::library_open::blocks_input(app)
}

fn begin_exposure_disclosure(app: &mut LightcraftApp, ctx: &egui::Context, lead: PhotoId) {
    if app.exposure_disclosure_closing
        || !disclosure_route_available(app, ctx)
        || app.session.catalog.shown_for(lead) != lead
        || app.session.catalog.companions(lead).is_empty()
        || !app.session.visible_positions().contains_key(&lead)
    {
        return;
    }
    if app.exposure_disclosure.as_ref().is_some_and(|s| s.lead == lead && s.matches(app)) && disclosure_popup_open(ctx) {
        return; // native popup toggles closed on the same anchor
    }
    dismiss_exposure_disclosure(app, ctx);
    app.cull_view.armed = None;
    if (app.session.active() != Some(lead) || app.session.selection.ids.as_slice() != [lead])
        && app.run("library.select", json!({"ids":[lead.0],"active":lead.0})).is_err()
    {
        return;
    }
    let companions = app.session.catalog.companions(lead);
    if companions.is_empty() {
        return;
    }
    // An uncommon large same-stem family remains inspectable in the
    // existing context menu; do not silently discard a subset here.
    if companions.len() > 15 {
        app.toast_error(ctx, crate::i18n::tr("Use Exposure files in the context menu for this larger group."));
        return;
    }
    let members: Vec<_> = std::iter::once(lead).chain(companions.iter().copied()).collect();
    let Some(originals) = members
        .iter()
        .map(|id| app.session.catalog.photo(*id).filter(|p| p.in_library()).map(|p| (p.source.clone(), p.file_name.clone())))
        .collect::<Option<Vec<_>>>()
    else {
        return;
    };
    app.exposure_disclosure_serial = app.exposure_disclosure_serial.wrapping_add(1);
    app.exposure_disclosure_closing = false;
    app.exposure_disclosure = Some(ExposureDisclosure {
        scope: crate::contact_sheet::Scope::new(&app.session),
        opening: app.exposure_disclosure_serial,
        anchor_pass: ctx.cumulative_pass_nr(),
        originals,
        library: app.session.library_generation(),
        workstation: app.ui.workstation_revision,
        selection: app.session.selection.ids.generation(),
        lead,
        members,
        focus_pending: true,
    });
    if let Some(focused) = ctx.memory(|m| m.focused()) {
        ctx.memory_mut(|m| m.surrender_focus(focused));
    }
}
fn show_exposure_disclosure(app: &mut LightcraftApp, anchor: &egui::Response, lead: PhotoId) {
    let Some(state) = app.exposure_disclosure.as_ref() else { return };
    if state.lead != lead {
        return;
    }
    if !state.matches(app)
        || !disclosure_route_available(app, &anchor.ctx)
        || anchor.ctx.viewport_id() != egui::ViewportId::ROOT
        || !anchor.enabled()
        || !anchor.interact_rect.contains_rect(anchor.rect)
        || anchor.ctx.will_discard()
    {
        dismiss_exposure_disclosure(app, &anchor.ctx);
        return;
    }
    let members = state.members.clone();
    let owner = (state.library, state.workstation, state.selection, state.opening, state.lead.0);
    let opening = state.opening;
    if let Some(state) = app.exposure_disclosure.as_mut() {
        state.anchor_pass = anchor.ctx.cumulative_pass_nr();
    }
    egui::Popup::menu(anchor).id(disclosure_popup_id()).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        ui.set_min_width(250.0);
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(crate::i18n::tr("Exposure files")).strong());
            let linked = app.session.catalog.settings().pairs;
            ui.label(egui::RichText::new(crate::i18n::tr(if linked { "Linked actions" } else { "Separate actions" })).small()).on_hover_text(
                crate::i18n::tr(if linked {
                    "Supported decisions still apply to linked files. Change Link actions in Settings to edit independently."
                } else {
                    "Supported decisions target individual files."
                }),
            );
        });
        let height = (ui.ctx().content_rect().height() - 110.0).clamp(100.0, 390.0);
        egui::ScrollArea::vertical().max_height(height).show(ui, |ui| {
            ui.push_id(owner, |ui| {
                for id in members.iter().copied() {
                    if !disclosure_popup_open(ui.ctx()) || app.exposure_disclosure.as_ref().is_none_or(|s| s.opening != opening || !s.matches(app)) {
                        break;
                    }
                    disclosure_row(app, ui, lead, id);
                }
            });
        });
    });
}
fn disclosure_row(app: &mut LightcraftApp, ui: &mut egui::Ui, lead: PhotoId, id: PhotoId) {
    let Some(photo) = app.session.catalog.photo(id).cloned() else { return };
    let t = Tokens::get(ui.ctx());
    ui.push_id(id.0, |ui| {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(86.0, 57.0), egui::Sense::hover());
            let visible = rect.intersect(ui.clip_rect());
            let live = host::live(ui) && !ui.ctx().will_discard() && visible.is_positive();
            if live && (photo.kind != lightcraft_catalog::MediaKind::Raw || app.session.embedded_thumb_is_final(&photo)) {
                request_thumb_with(app, id, 96, 10, false);
            }
            if let Some(tex) = app.renderer.thumb_of_current(&photo).or_else(|| app.renderer.embedded_thumb_of_current(&photo)) {
                let shown = super::detail::fit_texture_rect(rect, tex.size);
                ui.painter().image(tex.id(), shown, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                let shown_visible = shown.intersect(ui.clip_rect());
                if live && shown_visible.is_positive() {
                    crate::widgets::register_geometry(ui.ctx(), format!("variant:thumbnail:{}", id.0), shown_visible);
                }
            } else {
                crate::thumb::paint_placeholder(ui.painter(), rect, &t);
            }
            ui.vertical(|ui| {
                let kind = if photo.kind == lightcraft_catalog::MediaKind::Raw {
                    "RAW"
                } else if ["HEIC", "HEIF", "HIF"].iter().any(|f| photo.format.eq_ignore_ascii_case(f)) {
                    "HEIF"
                } else {
                    "JPEG"
                };
                let r = ui.add(egui::Button::new(format!("{kind} · {}", photo.file_name)).frame(false).truncate()).on_hover_text(&photo.file_name);
                let spoken = format!("{} {kind} {}", crate::i18n::tr("Inspect this original"), original_photo_spoken(&app.session.catalog, &photo));
                r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, r.enabled(), &spoken));
                crate::widgets::screen_reader_name(ui.ctx(), r.id, &spoken);
                let live = host::live(ui)
                    && !ui.ctx().will_discard()
                    && r.enabled()
                    && r.interact_rect.contains_rect(r.rect)
                    && ui.clip_rect().contains_rect(r.rect);
                if live {
                    crate::widgets::register_response(format!("variant:inspect:{}", id.0), r.rect, &r);
                }
                if live && app.exposure_disclosure.as_ref().is_some_and(|s| s.focus_pending) {
                    r.request_focus();
                    if let Some(s) = app.exposure_disclosure.as_mut() {
                        s.focus_pending = false;
                    }
                }
                if live && r.clicked() && app.exposure_disclosure.as_ref().is_some_and(|s| s.matches(app) && s.members.contains(&id)) {
                    dismiss_exposure_disclosure(app, ui.ctx());
                    inspect_exposure_file(app, ui.ctx(), lead, id);
                }
                let flag = match photo.flag {
                    lightcraft_catalog::Flag::Pick => "Picked",
                    lightcraft_catalog::Flag::Reject => "Rejected",
                    lightcraft_catalog::Flag::None => "Unflagged",
                };
                let status = format!("{} · {} ★", crate::i18n::tr(flag), photo.rating);
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(status).small());
                    if let Some(label) = photo.label {
                        let (r, _) = ui.allocate_exact_size(vec2(12.0, 12.0), egui::Sense::hover());
                        ui.painter().circle_filled(r.center(), 4.0, label_color(label));
                    }
                });
            });
        });
    });
}

/// Inspect one exact member in Detail without changing any flag or adding a
/// separate cell to the library. It uses the normal exact-ID selection route;
/// the walk and all exposure counts remain grouped.
pub(crate) fn inspect_exposure_file(app: &mut LightcraftApp, ctx: &egui::Context, lead: PhotoId, member: PhotoId) {
    if app.session.catalog.shown_for(member) != lead || app.session.catalog.photo(member).is_none() {
        app.toast_error(ctx, crate::i18n::tr("Exposure files changed; choose a file again."));
        return;
    }
    let library = app.session.library_generation();
    // Leave Compare/Survey before explicitly selecting a physical member;
    // their ordinary selection commands deliberately canonicalize aliases.
    match app.run("view.detail", json!({})).and_then(|_| app.run("library.select", json!({"ids":[member.0],"active":member.0}))) {
        Ok(_) => app.exposure_inspection = Some((library, lead, member)),
        Err(e) => app.toast_error(ctx, e),
    }
}

/// What a screen reader says for a photo's thumbnail, in the grid and in the filmstrip: the file,
/// then rating / flag / label.
pub(crate) fn photo_spoken(catalog: &lightcraft_catalog::Catalog, photo: &lightcraft_catalog::Photo) -> String {
    spoken_with_flag(catalog, photo, catalog.exposure_flag(photo.id), false)
}

/// Detail shows an exact original; announce its physical marks, not the exposure's aggregate.
pub(crate) fn original_photo_spoken(catalog: &lightcraft_catalog::Catalog, photo: &lightcraft_catalog::Photo) -> String {
    spoken_with_flag(catalog, photo, photo.flag, true)
}

fn exposure_mixed(catalog: &lightcraft_catalog::Catalog, photo: &lightcraft_catalog::Photo) -> bool {
    let lead = catalog.shown_for(photo.id);
    std::iter::once(lead)
        .chain(catalog.companions(lead).iter().copied())
        .filter_map(|id| catalog.photo(id))
        .any(|p| (p.flag, p.rating, p.label) != (photo.flag, photo.rating, photo.label))
}

fn spoken_with_flag(catalog: &lightcraft_catalog::Catalog, photo: &lightcraft_catalog::Photo, flag: lightcraft_catalog::Flag, exact: bool) -> String {
    let mut spoken = photo.file_name.clone();
    let paired = exposure_label(catalog, photo.id).is_some();
    if paired {
        spoken.push_str(crate::i18n::tr(", one exposure with RAW and companion files"));
        if exposure_mixed(catalog, photo) {
            spoken.push_str(crate::i18n::tr(", mixed decisions"));
        }
    }
    if photo.rating > 0 {
        spoken.push_str(&crate::thumb::spoken_rating(photo.rating));
    }
    match (flag, paired && exact) {
        (lightcraft_catalog::Flag::Pick, true) => spoken.push_str(crate::i18n::tr(", this file picked")),
        (lightcraft_catalog::Flag::Reject, true) => spoken.push_str(crate::i18n::tr(", this file rejected")),
        (lightcraft_catalog::Flag::None, true) => spoken.push_str(crate::i18n::tr(", this file unflagged")),
        (lightcraft_catalog::Flag::Pick, false) => spoken.push_str(crate::i18n::tr(", picked")),
        (lightcraft_catalog::Flag::Reject, false) => spoken.push_str(crate::i18n::tr(", rejected")),
        (lightcraft_catalog::Flag::None, false) => {}
    }
    if let Some(l) = photo.label {
        spoken.push_str(&crate::i18n::tr_format!(", {} label", crate::i18n::color_label(catalog, l)));
    }
    spoken
}

fn preview_geometry(cell: Rect, size: [usize; 2], oriented: f32, fill: bool) -> (Rect, Rect) {
    let full = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    let actual = size[0] as f32 / size[1].max(1) as f32;
    let destination = cell.width() / cell.height().max(0.001);
    let target = card_aspect(oriented, GalleryStyle::EditorialFill);
    if fill && target < oriented - 0.01 && (destination - target).abs() < 0.01 && (actual / oriented - 1.0).abs() <= 0.025 {
        let visible = destination / actual;
        if (0.80..1.0).contains(&visible) {
            let left = (1.0 - visible) / 2.0;
            return (cell, Rect::from_min_max(pos2(left, 0.0), pos2(1.0 - left, 1.0)));
        }
    }
    (super::detail::fit_texture_rect(cell, size), full)
}

pub(super) fn paint_cell_thumbnail(
    app: &mut LightcraftApp,
    p: &egui::Painter,
    t: &Tokens,
    id: PhotoId,
    img_rect: Rect,
    flags: ThumbFlags,
) -> (Rect, Option<String>) {
    let ThumbFlags { state, onscreen, ppp, aspect, fill } = flags;
    if onscreen
        && app.offline_keeper_route(id)
        && let Some((texture, dims)) = app.offline_keeper_screen(p.ctx(), id)
    {
        // Fit, rather than crop: this is a historical rendition, not a
        // promise of full-resolution current pixels.
        let shown = super::detail::fit_texture_rect(img_rect, dims);
        p.image(texture, shown, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        cell_selection_ring(app, p, t, shown, state);
        let badge = Rect::from_min_size(shown.min + vec2(4.0, 4.0), vec2((shown.width() - 8.0).clamp(0.0, 112.0), 18.0));
        if badge.width() >= 46.0 && shown.height() >= 24.0 {
            let label = if badge.width() >= 100.0 { "Cached preview" } else { "Cached" };
            p.with_clip_rect(shown).rect_filled(badge, 3.0, t.chrome);
            p.with_clip_rect(badge).text(
                badge.center(),
                egui::Align2::CENTER_CENTER,
                crate::i18n::tr(label),
                Tokens::role_ctx(p.ctx(), TypeRole::Caption),
                t.text,
            );
            crate::widgets::register_geometry(p.ctx(), format!("grid:offlineCached:{}", id.0), badge);
        }
        return (shown, None);
    }
    // Pending, unavailable, or refused historical receipt: leave the
    // existing thumbnail/render route alone. It can already show normal
    // memory/disk cache pixels, including for legacy Rest-only picks.
    let size = thumb_px(img_rect.width().max(img_rect.height()), ppp);
    request_thumb(app, id, size, if onscreen { 10 } else { 5 });
    let (photo_rect, failure) = if let Some(tex) = app.renderer.thumb(id) {
        let [tw, th] = tex.size;
        // Always preserve actual decoded pixel geometry. A preview-specific
        // mismatch, extreme aspect, or non-Fill style remains full-image Fit.
        let (shown, uv) = preview_geometry(img_rect, [tw, th], aspect, fill);
        p.image(tex.id(), shown, uv, Color32::WHITE);
        cell_selection_ring(app, p, t, shown, state);
        if fill && uv.min.x > 0.0001 && onscreen && !p.ctx().will_discard() {
            crate::widgets::register_geometry(p.ctx(), format!("grid:filled:{}", id.0), shown);
        }
        (shown, None)
    } else {
        let ph = crate::thumb::placeholder_rect(img_rect, aspect);
        crate::thumb::paint_placeholder(p, ph, t);
        // not drawn yet (or unreadable): the selection is still visible
        cell_selection_ring(app, p, t, ph, state);
        let failure = app.renderer.thumb_failure(id).map(str::to_owned);
        if failure.is_none() && thumb_may_arrive(app, id) {
            paint_loading_cue(p, t, img_rect, ph, "badge:loading:", id.0);
        }
        (ph, failure)
    };
    (photo_rect, failure)
}

/// Whether a thumbnail of `id` can still arrive, so its placeholder says so with the loading cue: no
/// thumbnail job is ever asked for a video (`Session::thumb_job`: the image decoders can't read one), and
/// its placeholder stays plain; nor for a photo the catalog no longer has.
pub(crate) fn thumb_may_arrive(app: &LightcraftApp, id: PhotoId) -> bool {
    app.session.catalog.photo(id).is_some_and(|p| !p.is_video())
}

/// Whether `id`'s cell is waiting for its thumbnail: none is drawn, none failed, and one can still arrive (what the
/// loading cue shows, and what the cell's and the filmstrip tile's accessible names say).
pub(crate) fn thumb_loading(app: &LightcraftApp, id: PhotoId) -> bool {
    !app.offline_keeper_drawn(id) && app.renderer.thumb(id).is_none() && app.renderer.thumb_failure(id).is_none() && thumb_may_arrive(app, id)
}

/// A quiet cue on a thumbnail's placeholder while the picture is still on its way (an unreadable one
/// shows the failure mark instead): three small dots in the middle, in the icon color (3:1 on every theme's placeholder). It stands still, so
/// Reduce motion has nothing to stop. It is left off tiles too small to hold it: judged by the
/// `tile` (the placeholder's cell, smaller than 32 pt either way) and by the `rect` (the
/// placeholder, which must have room for the dots). Registered as `{prefix}{id}` (the grid's
/// `badge:loading:{id}`, the filmstrip's `film:badge:loading:{id}`).
pub(crate) fn paint_loading_cue(p: &egui::Painter, t: &Tokens, tile: Rect, rect: Rect, prefix: &str, id: u64) {
    const RADIUS: f32 = 1.75;
    const GAP: f32 = 7.0;
    const CUE_W: f32 = 2.0 * (GAP + RADIUS);
    const CUE_H: f32 = 2.0 * RADIUS;
    if tile.width().min(tile.height()) < 32.0 || rect.width() < CUE_W || rect.height() < CUE_H {
        return;
    }
    let middle = rect.center();
    for dx in [-GAP, 0.0, GAP] {
        p.circle_filled(middle + vec2(dx, 0.0), RADIUS, t.icon);
    }
    crate::widgets::register_geometry(p.ctx(), format!("{prefix}{id}"), Rect::from_center_size(middle, vec2(CUE_W, CUE_H)));
}

fn paint_cell_caption(app: &LightcraftApp, p: &egui::Painter, t: &Tokens, photo: &lightcraft_catalog::Photo, r: Rect, square: bool) {
    if !square && app.ui.show_filenames {
        editorial::paint_caption(app, p, photo, r);
    } else if square && app.ui.show_filenames {
        let m = &photo.meta;
        let name = match app.ui.grid_info.as_str() {
            "exposure" => {
                let parts: Vec<String> = [
                    // whole seconds read "8 s"; fractions as written ("1/250")
                    (!m.shutter.is_empty())
                        .then(|| if m.shutter.contains('/') || m.shutter.ends_with('s') { m.shutter.clone() } else { format!("{} s", m.shutter) }),
                    m.aperture.map(|a| format!("f/{a:.1}").replace(".0", "")),
                    m.iso.map(|i| format!("ISO {i}")),
                    m.focal_mm.map(|f| format!("{f:.0} mm")),
                ]
                .into_iter()
                .flatten()
                .collect();
                if parts.is_empty() { "—".to_string() } else { parts.join(" · ") }
            }
            "date" => photo.captured.as_deref().map(crate::i18n::display_time).unwrap_or_else(|| crate::i18n::tr("No date").into()),
            _ => photo.file_name.rsplit_once('.').map(|(n, _)| n.to_string()).unwrap_or(photo.file_name.clone()),
        };
        p.text(pos2(r.left() + 8.0, r.top() + 12.0), Align2::LEFT_CENTER, name, Tokens::role_ctx(p.ctx(), TypeRole::Caption), t.text_dim);
        let fmt = photo.format.clone();
        let g = p.layout_no_wrap(fmt, Tokens::role_ctx(p.ctx(), TypeRole::Caption), t.text_label);
        let br = Rect::from_min_size(pos2(r.right() - g.size().x - 14.0, r.top() + 5.0), g.size() + vec2(8.0, 3.0));
        p.rect_filled(br, 2.0, t.inset);
        p.galley(br.min + vec2(4.0, 1.5), g, t.text_label);
    }
}

fn cell_interaction(
    app: &mut LightcraftApp,
    ui: &mut egui::Ui,
    resp: &egui::Response,
    id: PhotoId,
    photo: &lightcraft_catalog::Photo,
    badge: Option<egui::Response>,
) {
    if let Some(k) = app.ui.keyword_painter.clone() {
        // painting: a click toggles the keyword on this photo
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        if resp.clicked() {
            let has = photo.meta.keywords.iter().any(|x| x.eq_ignore_ascii_case(&k));
            let key = if has { "removeKeywords" } else { "addKeywords" };
            let _ = app.run("photo.setMeta", json!({"ids": [id.0], key: [k]}));
        }
        return;
    }
    if resp.clicked() {
        let m = ui.input(|i| i.modifiers);
        let mode = if m.shift {
            "range"
        } else if m.command {
            "toggle"
        } else {
            "replace"
        };
        let _ = app.run("library.select", json!({"ids": [id.0], "mode": mode}));
    }
    if resp.double_clicked() {
        let _ = app.run("library.select", json!({"ids": [id.0]}));
        let _ = app.run("view.detail", json!({}));
    }
    // only the primary button drags, so a right-button drag leaves the selection alone
    if resp.drag_started_by(egui::PointerButton::Primary) {
        begin_photo_drag(app, id);
    } else if ui.input(|i| i.pointer.latest_pos()).is_some_and(|p| resp.rect.contains(p) && ui.clip_rect().contains(p))
        && let Some(dragged) = app.ui.dragging_photos.clone()
    {
        // only the cell under the pointer copies the dragged ids
        reorder_drop(app, ui, id, resp.rect, &dragged);
    }
    // a right-click on a photo outside the selection selects it first; the menu then acts on the selection
    if resp.secondary_clicked() && !crate::widgets::carrying(ui.ctx()) && !app.session.selection.contains(id) {
        let _ = app.run("library.select", json!({"ids": [id.0]}));
    }
    host::context_menu(ui, resp, crate::i18n::tr("Photo"), |ui| context_menu(app, ui, id));
    // (the stack badge covers part of the cell: it opens the same menu)
    if let Some(badge) = badge {
        host::context_menu(ui, &badge, crate::i18n::tr("Photo"), |ui| context_menu(app, ui, id));
    }
}

pub(super) struct ThumbFlags {
    pub state: lightcraft_engine::SelectionState,
    pub onscreen: bool,
    pub ppp: f32,
    pub aspect: f32,
    pub fill: bool,
}

/// How `cell` is drawn: the layout, whether it is on screen, the pixel scale, and the photo's stack position.
struct CellView {
    square: bool,
    style: GalleryStyle,
    onscreen: bool,
    ppp: f32,
    stack: Option<(lightcraft_catalog::StackId, usize)>,
}

/// The regular album the library shows: the one whose photos can be put in Custom Order.
pub fn custom_order_album(app: &LightcraftApp) -> Option<lightcraft_catalog::AlbumId> {
    app.session.custom_order_album()
}

/// Photos dragged over a thumbnail of a regular album: a line on the side they would land
/// (before this photo, or after it), and on release they move there in Custom Order (switching the
/// sort to it, as Lightroom Classic does).
fn reorder_drop(app: &mut LightcraftApp, ui: &mut egui::Ui, id: PhotoId, r: Rect, dragged: &[u64]) {
    let Some(album) = custom_order_album(app).filter(|_| !dragged.contains(&id.0)) else { return };
    // the primary button carries the drag (`drag_feedback` ends it on that button's release)
    let (pos, released) = ui.input(|i| (i.pointer.latest_pos(), i.pointer.primary_released()));
    let Some(pos) = pos.filter(|p| r.contains(*p) && ui.clip_rect().contains(*p)) else { return };
    let t = Tokens::get(ui.ctx());
    let left = pos.x < r.center().x;
    let x = if left { r.left() - 2.0 } else { r.right() + 2.0 };
    ui.painter().line_segment([egui::pos2(x, r.top()), egui::pos2(x, r.bottom())], Stroke::new(3.0, t.accent));
    if !released {
        return;
    }
    let before = if left {
        Some(id)
    } else {
        let vis = app.session.visible_cloned();
        vis.iter().position(|v| *v == id).and_then(|i| vis.get(i + 1).copied())
    };
    app.ui.dragging_photos = None;
    // a stale selection can hold photos that are not in the album; they are left out here, as the command would refuse them
    let members: Vec<u64> =
        app.session.catalog.album(album).map(|a| dragged.iter().copied().filter(|d| a.photos.contains(&PhotoId(*d))).collect()).unwrap_or_default();
    if members.is_empty() {
        return;
    }
    if let Err(e) = app.run("album.orderPhotos", json!({"album": album.0, "ids": members, "before": before.map(|b| b.0)})) {
        app.toast(ui.ctx(), e);
    }
}

/// The header of a library view (All Photos, an album, a library folder…): the source's title and
/// the photo count.
fn library_header(app: &mut LightcraftApp, ui: &mut egui::Ui, cnt: &str) -> Rect {
    library_header_layout(app, ui, cnt, 0.0).0
}

fn library_header_date(app: &mut LightcraftApp, ui: &mut egui::Ui, cnt: &str, generation: u64, ids: &Arc<[PhotoId]>, date: SortKey) {
    let label = crate::i18n::tr("Jump to date");
    let width = ui.painter().layout_no_wrap(label.to_owned(), egui::FontId::proportional(14.0), Color32::WHITE).size().x.ceil() + 28.0;
    let (_, button) = library_header_layout(app, ui, cnt, width);
    if !app.ui.view.is_grid() {
        return;
    }
    // The header rectangle was already allocated; a separate child paints
    // within it without advancing the parent cursor or changing the viewport.
    let enabled = crate::contact_sheet::unobstructed(app);
    let mut child = ui
        .new_child(egui::UiBuilder::new().id_salt("grid-date-jump-button").max_rect(button).layout(egui::Layout::left_to_right(egui::Align::Center)));
    let response = child
        .add_enabled(enabled, egui::Button::new(label).min_size(vec2(width, 28.0)))
        .on_hover_text(crate::i18n::tr("Go to a date without filtering photos"));
    crate::widgets::register_response("grid:jump-date", response.rect, &response);
    if !host::live(ui) || ui.ctx().will_discard() {
        return;
    }
    if !enabled {
        app.caches.grid.date_jump.dismiss(ui.ctx());
        return;
    }
    let frame = date_jump::Frame { view: app.ui.view, revision: app.ui.workstation_revision, generation, ids, date };
    if let Some(anchor) = app.caches.grid.date_jump.show(ui, &response, &app.session, frame) {
        crate::contact_sheet::queue_destination(app, generation, anchor);
    }
}

fn library_header_layout(app: &mut LightcraftApp, ui: &mut egui::Ui, cnt: &str, jump_width: f32) -> (Rect, Rect) {
    let t = Tokens::get(ui.ctx());
    if app.ui.view == ViewMode::PhotoGrid && ui.available_width() >= 640.0 {
        return editorial::header(app, ui, cnt, jump_width);
    }
    let (hr, _) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::hover());
    let palette = crate::theme::ShellPalette::current(ui.ctx());
    ui.painter().rect_filled(hr, 0.0, palette.background);
    let inset = gallery_inset(ui.ctx(), app.ui.view == ViewMode::SquareGrid);
    let full = crate::i18n::source_title(&app.session);
    let reserve = if jump_width > 0.0 { jump_width + 16.0 } else { 0.0 };
    // the title gives way to the count: a long album or folder name is trimmed, in full on hover;
    // a count wider than all but the title's ellipsis (a narrow centre pane) is cut, as a Local
    // folder's is, and reads in full on hover
    let count_w = ui
        .painter()
        .layout_no_wrap(cnt.to_owned(), Tokens::role(ui, TypeRole::Label), t.text_dim)
        .size()
        .x
        .ceil()
        .min((hr.width() - 96.0 - reserve).max(0.0).floor());
    let room = (hr.width() - inset - count_w - 36.0 - reserve).max(0.0);
    let font = t.font(if ui.ctx().content_rect().width() >= 1240.0 { 32.0 } else { 26.0 });
    let title = crate::widgets::elide_head(&full, room, |s| ui.painter().layout_no_wrap(s.to_string(), font.clone(), t.text).size().x);
    let title_rect = ui.painter().text(pos2(hr.left() + inset, hr.center().y), Align2::LEFT_CENTER, &title, font, palette.text);
    let count_box = Rect::from_min_max(pos2(hr.right() - 20.0 - count_w, hr.top()), pos2(hr.right() - 20.0, hr.bottom()));
    let label = egui::Label::new(egui::RichText::new(cnt).font(Tokens::role(ui, TypeRole::Label)).color(t.text_dim))
        .truncate()
        .show_tooltip_when_elided(false);
    let count = ui
        .scope_builder(egui::UiBuilder::new().max_rect(count_box).layout(egui::Layout::right_to_left(egui::Align::Center)), |ui| ui.add(label))
        .inner;
    // the title reads in full on hover only where it was trimmed
    let heading = ui.interact(title_rect, ui.scope_id().with("collection-heading"), Sense::hover());
    heading.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &full));
    ui.ctx().accesskit_node_builder(heading.id, |node| {
        node.set_role(egui::accesskit::Role::Heading);
        node.set_level(1);
        node.clear_value();
        node.set_label(full.clone());
    });
    if title != full {
        craft::ui::contract::tooltip::attach(&heading, &full.into());
    }
    crate::widgets::register_response("grid:title", title_rect, &heading);
    crate::widgets::register(ui, "grid:count", count.rect);
    craft::ui::contract::tooltip::attach(&count, &cnt.to_owned().into());
    let jump = Rect::from_min_size(pos2(count_box.left() - 8.0 - jump_width, hr.center().y - 14.0), vec2(jump_width, 28.0));
    (hr, jump)
}

/// The line under "No photos in this folder". It names Include subfolders only while the
/// folder header shows that option turned off.
fn empty_folder_hint(browse: Option<&lightcraft_engine::Browse>) -> &'static str {
    match browse {
        Some(b) if !b.subfolders => "Turn on Include subfolders, or pick another folder under Local",
        _ => "Pick another folder under Local",
    }
}

/// The header of a Local folder view: the path as a breadcrumb (each part opens that folder),
/// Include subfolders, Add to My Photos.
fn folder_header(app: &mut LightcraftApp, ui: &mut egui::Ui, b: &lightcraft_engine::Browse, ids: &[PhotoId], local_n: usize, cnt: &str) -> Rect {
    let t = Tokens::get(ui.ctx());
    let space = craft::ui::runtime::env::Env::of(ui).tokens.space;
    let (gap, pad) = (space.gap, space.pad);
    // The path/count and actions need independent rows. The frame reserves the actual height,
    // including any wrapped actions, so the grid below never paints under the header.
    let header = egui::Frame::NONE.fill(t.canvas).inner_margin(egui::Margin::symmetric(craft::theme::Space::S16.px() as i8, pad.control as i8)).show(
        ui,
        |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap.item;
                let count_w = ui
                    .painter()
                    .layout_no_wrap(cnt.to_owned(), Tokens::role(ui, TypeRole::Label), t.text_dim)
                    .size()
                    .x
                    .ceil()
                    .min((ui.available_width() * 0.45).floor());
                let path_w = (ui.available_width() - count_w - gap.item).max(0.0).floor();
                ui.allocate_ui_with_layout(vec2(path_w, 24.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    folder_breadcrumbs(app, ui, &b.path);
                });
                let count = ui.add_sized(
                    vec2(count_w, 24.0),
                    egui::Label::new(egui::RichText::new(cnt).font(Tokens::role(ui, TypeRole::Label)).color(t.text_dim)).truncate(),
                );
                register(ui, "grid:count", count.rect);
                craft::ui::contract::tooltip::attach(&count, &cnt.to_owned().into());
            });
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = gap.section;
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
                use craft::behavior::Proposal;
                use craft::ui::contract::Bind;
                let real = !ui.is_sizing_pass() && !craft::ui::runtime::measure::active(ui.ctx());
                let interactive = real && ui.is_enabled();
                let sub = {
                    let checkbox = || {
                        craft::ui::choice::Checkbox::new(Bind::given(b.subfolders))
                            .id_salt(("folder-header-subfolders", &b.path))
                            .label(crate::i18n::tr("Include subfolders").to_owned())
                            .enabled(interactive)
                    };
                    if !real {
                        // Sizing and SDK measurement allocate only, with no capture, live alias or edit.
                        let child = ui.new_child(egui::UiBuilder::new().max_rect(ui.available_rect_before_wrap()).sizing_pass().invisible());
                        let size = checkbox().measure_in(&child, Proposal::Width(ui.available_width()));
                        ui.allocate_exact_size(size, Sense::hover());
                        None
                    } else {
                        let shown = checkbox().show(ui);
                        crate::widgets::register_response("check:includeSubfolders", shown.response.interact_rect, &shown.response);
                        shown.events.committed().copied().filter(|sub| ui.is_enabled() && *sub != b.subfolders)
                    }
                };
                if let Some(sub) = sub {
                    let _ = app.run("library.browse", json!({"path": b.path, "subfolders": sub}));
                }
                // Counted once per view (cached); the ids are only gathered on a click.
                if local_n > 0 {
                    let label = crate::i18n::tr_format!("Add {local_n} to My Photos", local_n = local_n);
                    let clicked = {
                        // A release belongs to this folder/view, never a replacement visible set. The
                        // cached generation is constant-time; do not hash every visible photo each frame.
                        let generation = app.session.visible_shared().0;
                        let button = || {
                            craft::ui::buttons::Button::new(label.clone()).id_salt(("folder-header-add", &b.path, generation)).enabled(interactive)
                        };
                        if !real {
                            let child = ui.new_child(egui::UiBuilder::new().max_rect(ui.available_rect_before_wrap()).sizing_pass().invisible());
                            let size = button().measure_in(&child, Proposal::Width(ui.available_width()));
                            ui.allocate_exact_size(size, Sense::hover());
                            false
                        } else {
                            let shown = button().show(ui);
                            crate::widgets::register_response("button:addToLibrary", shown.response.interact_rect, &shown.response);
                            ui.is_enabled() && shown.clicked()
                        }
                    };
                    if clicked {
                        let local: Vec<u64> =
                            ids.iter().filter(|id| app.session.catalog.photo(**id).is_some_and(|p| p.local)).map(|id| id.0).collect();
                        let n = local.len();
                        match app.run("photo.addToLibrary", json!({"ids": local})) {
                            Ok(_) => {
                                app.toast(ui.ctx(), crate::i18n::tr_format!("Added {n} photo{} to My Photos", if n == 1 { "" } else { "s" }, n = n))
                            }
                            Err(e) => app.toast(ui.ctx(), e),
                        }
                    }
                }
            });
        },
    );
    register(ui, "grid:folderHeader", header.response.rect);
    header.response.rect
}

/// The folders a breadcrumb shows for `path`: each name with the path that opens it, spelled as
/// in `path` (its separators, a leading `/` or a UNC `\\server\share`; issue #538). A bare drive
/// (`C:`) gets its separator back: on its own it means the current folder on that drive.
pub(crate) fn crumbs(path: &str) -> Vec<(&str, String)> {
    let mut out = Vec::new();
    let mut start = 0;
    for (i, c) in path.char_indices().chain(std::iter::once((path.len(), '/'))) {
        if c != '/' && c != '\\' {
            continue;
        }
        if let Some(part) = path.get(start..i).filter(|p| !p.is_empty()) {
            let mut to = path.get(..i).unwrap_or(path).to_string();
            if out.is_empty() && part.ends_with(':') && to == part {
                to.push(if path.contains('\\') { '\\' } else { '/' });
            }
            out.push((part, to));
        }
        start = i + c.len_utf8();
    }
    out
}

fn folder_breadcrumbs(app: &mut LightcraftApp, ui: &mut egui::Ui, path: &str) {
    let t = Tokens::get(ui.ctx());
    ui.spacing_mut().item_spacing.x = craft::ui::runtime::env::Env::of(ui).tokens.space.gap.inline;
    let crumbs = crumbs(path);
    let parts: Vec<&str> = crumbs.iter().map(|(name, _)| *name).collect();
    // With all sidebars open even four ellipses and their separators can exceed the row.
    // Prefer the current folder, showing more ancestors as space permits.
    let visible = ((ui.available_width() / 80.0) as usize).clamp(1, 4);
    let skip = parts.len().saturating_sub(visible);
    let separator = |ui: &mut egui::Ui| {
        let (r, _) = ui.allocate_exact_size(vec2(16.0, 24.0), Sense::hover());
        paint(ui.painter(), Rect::from_center_size(r.center(), vec2(16.0, 16.0)), Icon::ChevronRight, t.text_dim);
    };
    if skip > 0 {
        let more = ui.label(egui::RichText::new("…").color(t.text_dim));
        craft::ui::contract::tooltip::attach(&more, &path.to_owned().into());
        separator(ui);
    }
    let separator_w = 16.0 + 2.0 * ui.spacing().item_spacing.x;
    for (i, part) in parts.iter().enumerate().skip(skip) {
        let remaining = parts.len() - i;
        let last = remaining == 1;
        // Share the bounded row among the remaining crumbs, leaving room for every separator.
        let width = ((ui.available_width() - separator_w * (remaining - 1) as f32) / remaining as f32).max(0.0).floor();
        let (rect, _) = ui.allocate_exact_size(vec2(width, 24.0), Sense::hover());
        if !host::live(ui) {
            // sizing and SDK measurement only reserve the room
            if !last {
                separator(ui);
            }
            continue;
        }
        if last {
            // the folder being shown: its name, with the whole path on hover
            let text = egui::RichText::new(*part).font(Tokens::role(ui, TypeRole::BodyStrong)).color(t.text);
            let label = ui.put(rect, egui::Label::new(text).truncate());
            craft::ui::contract::tooltip::attach(&label, &path.to_owned().into());
            crate::widgets::register_response(format!("crumb:{i}"), rect, &label);
        } else {
            // an ancestor: a flat button that opens that folder
            let shown = Button::new((*part).to_owned())
                .id(egui::Id::unique(("folder-crumb", i, path)))
                .variant(Variant::GHOST)
                .tooltip(path.to_owned())
                .show_at(ui, rect);
            crate::widgets::register_response(format!("crumb:{i}"), rect, &shown.response);
            if shown.clicked()
                && let Some((_, to)) = crumbs.get(i)
            {
                let _ = app.run("library.browse", json!({"path": to}));
            }
            separator(ui);
        }
    }
}

/// A drag of photo `id` began (grid cell or filmstrip cell): the photos it carries are the selection,
/// which this photo joins, or replaces when it wasn't part of it.
pub(crate) fn begin_photo_drag(app: &mut LightcraftApp, id: PhotoId) {
    if !app.session.selection.contains(id) {
        let _ = app.run("library.select", json!({"ids": [id.0]}));
    }
    app.ui.dragging_photos = Some(app.session.selection.ids.iter().map(|p| p.0).collect());
}

/// While photos are dragged: a badge at the pointer; the drag ends when the button is up
/// (drop targets act on the release frame, before this runs).
/// What the label following dragged photos says this frame instead of how many there are: where a
/// drop would put them (set by the drop target under the pointer, read by [`drag_feedback`]).
pub fn drag_hint(ctx: &egui::Context, text: String) {
    let frame = ctx.cumulative_frame_nr();
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique("drag-photos-hint"), (frame, text)));
}

/// What a drop target that refuses the dragged photos does: the label says so, the cursor shows
/// it, and a release there toasts `why` and ends the drag, changing nothing.
pub fn refuse_drop(app: &mut LightcraftApp, ctx: &egui::Context, hint: String, why: &str, released: bool) {
    drag_hint(ctx, hint);
    ctx.set_cursor_icon(egui::CursorIcon::NotAllowed);
    if released {
        app.toast(ctx, why);
        app.ui.dragging_photos = None;
    }
}

pub fn drag_feedback(app: &mut LightcraftApp, ctx: &egui::Context) {
    let Some(ids) = &app.ui.dragging_photos else { return };
    let (released, down, pos) = ctx.input(|i| (i.pointer.primary_released(), i.pointer.primary_down(), i.pointer.latest_pos()));
    if released || !down {
        app.ui.dragging_photos = None;
        return;
    }
    let Some(pos) = pos else { return };
    let t = Tokens::get(ctx);
    let n = ids.len();
    // (a row that refuses them has set the not-allowed cursor this frame: it stays)
    if ctx.output(|o| o.cursor_icon) != egui::CursorIcon::NotAllowed {
        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
    }
    // a drop target under the pointer says where they would go (only this frame's)
    let frame = ctx.cumulative_frame_nr();
    let hint = ctx.data(|d| d.get_temp::<(u64, String)>(egui::Id::unique("drag-photos-hint"))).filter(|(f, _)| *f == frame).map(|(_, text)| text);
    let text = hint.unwrap_or_else(|| crate::i18n::tr_format!("{n} photo{}", if n == 1 { "" } else { "s" }, n = n));
    egui::Area::new(egui::Id::unique("drag-photos")).order(egui::Order::Tooltip).interactable(false).fixed_pos(pos + vec2(14.0, 10.0)).show(
        ctx,
        |ui| {
            // Drag ghost: the same fixed pill shape as every drag ghost, not a layout gap.
            egui::Frame::NONE.fill(t.accent).corner_radius(10.0).inner_margin(egui::Margin::symmetric(9, 3)).show(ui, |ui| {
                let label =
                    ui.add(egui::Label::new(egui::RichText::new(text).color(t.on_accent).font(Tokens::role(ui, TypeRole::BodyStrong))).extend());
                crate::widgets::register(ui, "dragPhotos", label.rect);
            });
        },
    );
}

pub use super::filterbar::label_color;

/// Albums hold library photos (issue #684): true when `ids` are photos and all of them are
/// browsed (Local) ones, which album views never show.
pub fn local_only(app: &LightcraftApp, ids: &[PhotoId]) -> bool {
    !ids.is_empty() && ids.iter().all(|id| app.session.catalog.photo(*id).is_some_and(|p| p.local))
}

/// Why an album action is off for Local photos.
pub fn albums_hint() -> String {
    crate::i18n::tr("Albums hold library photos: Add to My Photos first").to_string()
}

/// Tell the user when an album command skipped Local photos of the selection (`skipped` in its
/// result).
pub fn toast_skipped(app: &mut LightcraftApp, ctx: &egui::Context, r: &serde_json::Value) {
    if let Some(n) = r.get("skipped").and_then(serde_json::Value::as_u64).filter(|n| *n > 0) {
        app.toast(
            ctx,
            crate::i18n::tr_format!(
                "{n} Local photo{} skipped: albums hold library photos (Add to My Photos first)",
                if n == 1 { "" } else { "s" },
                n = n
            ),
        );
    }
}

/// "Set Color Label" items of photo `id`'s menu. Choosing one runs the command and the framework closes the menu.
/// Like the rating and flag rows it runs as the Photo menu's rows do (`menubar::run_item`): in Compare and Survey on
/// the right-clicked photo only, made active first (`compare::activate_for_menu`), then Auto Advance.
fn label_menu(app: &mut LightcraftApp, ui: &mut egui::Ui, id: PhotoId) {
    let judged = crate::panels::compare::menu_photo(app, id);
    let current = judged.and_then(|id| app.session.catalog.photo(id)).and_then(|p| p.label);
    if let Some(l) = label_items(app, ui, current, "photoLabel")
        && crate::panels::compare::activate_for_menu(app, ui.ctx(), id)
    {
        let _ = crate::menubar::run_item(app, "photo.label", json!({"label": label_param(l)}));
    }
}

/// The colour label items of a menu (each on its label's colour, then None and Edit Label Names…),
/// `current` checked; each colour is widget `<widget>:<colour>` (`<widget>:none`) for the control
/// channel. Returns the choice (`Some(None)`: None).
pub fn label_items(app: &mut LightcraftApp, ui: &mut egui::Ui, current: Option<ColorLabel>, widget: &str) -> Option<Option<ColorLabel>> {
    let mut chosen = None;
    for l in ColorLabel::ALL {
        let name = crate::i18n::color_label(&app.session.catalog, l);
        let row = Row::new(name).check(current == Some(l)).tint(label_color(l)).named(format!("{widget}:{}", label_param(Some(l))));
        if row.show(ui) {
            chosen = Some(Some(l));
        }
    }
    if Row::new(crate::i18n::tr("None")).check(current.is_none()).named(format!("{widget}:none")).show(ui) {
        chosen = Some(None);
    }
    divider(ui);
    if Row::new(crate::i18n::tr("Edit Label Names…")).show(ui) {
        let _ = app.run("dialog.labelNames", json!({}));
    }
    chosen
}

/// A label as the `label` parameter of `photo.label` / `folder.label` names it.
pub fn label_param(l: Option<ColorLabel>) -> String {
    l.map_or_else(|| "none".to_string(), |l| format!("{l:?}").to_lowercase())
}

struct ExplicitGridExpansion {
    scope: crate::contact_sheet::Scope,
    view: ViewMode,
    revision: u64,
    stack: StackId,
    member: PhotoId,
}

fn explicit_grid_expansion(app: &mut LightcraftApp, ui: &egui::Ui, badge: PhotoId) -> Option<ExplicitGridExpansion> {
    if !host::live(ui)
        || ui.ctx().will_discard()
        || ui.ctx().viewport_id() != egui::ViewportId::ROOT
        || ui.ctx().input(|i| i.viewport().visible() == Some(false))
        || !app.ui.view.is_grid()
        || app.ui.fullscreen
        || !crate::contact_sheet::unobstructed(app)
        || app.session.sort.group != GroupBy::None
    {
        return None;
    }
    let member = app.session.selection.active?;
    let stack = eligible_manual_follow_stack(&app.session, member)?;
    let (generation, ids) = app.session.visible_layout_shared();
    if ids.len() > 4096
        || !crate::contact_sheet::grid_badge_can_reveal(app, generation, &ids)
        || collapsed_manual_follow(app, generation, &ids, member, true) != Some(badge)
        || !crate::contact_sheet::grid_badge_can_reveal(app, generation, &ids)
        || app.session.selection.active != Some(member)
    {
        return None;
    }
    Some(ExplicitGridExpansion {
        scope: crate::contact_sheet::Scope::new(&app.session),
        view: app.ui.view,
        revision: app.ui.workstation_revision,
        stack,
        member,
    })
}

/// An actual gallery badge on the selected physical member's own collapsed
/// manual representative may reveal that member after a successful expand.
/// All other badges/routes keep the ordinary toggle, with no new follow.
pub(crate) fn toggle_grid_manual_badge(app: &mut LightcraftApp, ui: &egui::Ui, id: PhotoId) {
    let Some(reveal) = explicit_grid_expansion(app, ui, id) else {
        toggle_stack(app, ui.ctx(), id);
        return;
    };
    // Same existing command, same exact file/stack authority. Only success
    // and the new actual publication can own the subsequent geometry.
    if let Err(e) = app.run("stack.toggle", json!({"ids":[id.0]})) {
        app.toast(ui.ctx(), e);
        return;
    }
    if reveal.view != app.ui.view
        || reveal.revision != app.ui.workstation_revision
        || !reveal.scope.matches(&app.session)
        || app.session.stack_collapsed(reveal.stack) != Some(false)
        || app.session.view_updating()
    {
        return;
    }
    let (generation, ids) = app.session.visible_layout_shared();
    if ids.len() > 4096 {
        return;
    }
    let positions = app.session.visible_positions();
    let Some(&rank) = positions.get(&reveal.member) else { return };
    if !current_follow_publication(&mut app.session, generation, &ids) || ids.get(rank) != Some(&reveal.member) || !reveal.scope.matches(&app.session)
    {
        return;
    }
    // Date/sticky grouping and sectioned layouts are deliberately excluded;
    // the ordinary gallery will use its actual viewport and inherited clip.
    let anchor = crate::contact_sheet::Anchor { id: reveal.member, rank, y: 0.0 };
    let _ = crate::contact_sheet::queue_expanded_member(app, ui.ctx(), generation, ids, reveal.stack, id, anchor);
}

/// A click on a stack badge (grid or filmstrip): expand / collapse that photo's stack, selected or
/// not. The selection stays as it is (Compare keeps its pair).
pub fn toggle_stack(app: &mut LightcraftApp, ctx: &egui::Context, id: PhotoId) {
    let result = if app.session.catalog.stack_of(id).is_some() {
        app.run("stack.toggle", json!({"ids":[id.0]}))
    } else if app.session.catalog.stop_of(id).is_some() {
        let collapsed = !app.session.stop_collapsed(id);
        app.run("library.stopCollapsed", json!({"id":id.0,"collapsed":collapsed}))
    } else {
        return;
    };
    if let Err(e) = result {
        app.toast(ctx, e);
    }
}

/// Whether `ui` only measures (a sizing pass or an SDK measuring run): its rows are shown for their size, and
/// run and publish nothing.
fn measuring(ui: &egui::Ui) -> bool {
    ui.is_sizing_pass() || craft::ui::runtime::measure::active(ui.ctx())
}

/// Whether the menu layer `ui` draws in is a live one: not a measuring run, and not a body still fading out after
/// its menu closed (it publishes nothing and changes nothing).
fn menu_current(ui: &egui::Ui) -> bool {
    !measuring(ui) && egui::AreaState::load(ui.ctx(), ui.layer_id().id).is_none_or(|state| state.interactable)
}

/// Whether the live menu layer `ui` draws in shows its body for the first time in a run of passes: it did not show it
/// in the pass before. Its closing pass after a chosen row follows a pass that showed it.
fn menu_opens_now(ui: &egui::Ui) -> bool {
    let key = ui.layer_id().id.with("lc-photo-menu-pass");
    let now = ui.ctx().cumulative_pass_nr();
    let last: Option<u64> = ui.ctx().data_mut(|d| {
        let last = d.get_temp(key);
        d.insert_temp(key, now);
        last
    });
    // the same pass again (a discard pass repeating the frame) is not a new opening either
    last.is_none_or(|l| l.saturating_add(1) < now)
}

/// A divider between rows of the photo menu.
fn divider(ui: &mut egui::Ui) {
    Divider::horizontal().show(ui);
}

/// Publish a menu row's automation name for this pass, from a live menu only.
fn publish(ui: &egui::Ui, name: &str, response: &egui::Response) {
    if menu_current(ui) {
        crate::widgets::register_response(name, response.rect, response);
    }
}

/// One row of the photo menu, on the framework's `MenuItem`.
struct Row {
    label: String,
    enabled: bool,
    name: Option<String>,
    tooltip: Option<String>,
    tint: Option<Color32>,
    check: Option<bool>,
}

impl Row {
    fn new(label: impl Into<String>) -> Self {
        Row { label: label.into(), enabled: true, name: None, tooltip: None, tint: None, check: None }
    }

    fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// The row's automation name (`ui.clickWidget`).
    fn named(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    fn tooltip(mut self, tooltip: impl Into<String>) -> Self {
        self.tooltip = Some(tooltip.into());
        self
    }

    /// A user label colour behind the row.
    fn tint(mut self, color: Color32) -> Self {
        self.tint = Some(color);
        self
    }

    fn check(mut self, on: bool) -> Self {
        self.check = Some(on);
        self
    }

    /// Show the row; true when it ran this pass (the framework then closes the menu).
    fn show(self, ui: &mut egui::Ui) -> bool {
        let salt = self.name.clone().unwrap_or_else(|| self.label.clone());
        // `&` marks a mnemonic in a row's label: names of albums, presets and keywords may hold one
        let mut item = MenuItem::new(self.label.replace('&', "&&")).id_salt(("photo-menu", salt)).enabled(self.enabled && ui.is_enabled());
        if let Some(tooltip) = self.tooltip {
            item = item.tooltip(tooltip);
        }
        if let Some(color) = self.tint {
            item = item.tint(craft::theme::Rgba::from(color));
        }
        if let Some(on) = self.check {
            item = item.check(on);
        }
        let shown = item.show(ui);
        if !menu_current(ui) {
            return false;
        }
        if let Some(name) = &self.name {
            crate::widgets::register_response(name.clone(), shown.response.rect, &shown.response);
        }
        shown.ran && self.enabled && ui.is_enabled()
    }
}

/// The photo menu on photo `id`: Open and Edit, rating and labels, albums, files, stacks and edits, locate and
/// export, delete. It shows framework `MenuItem` rows, submenu rows and dividers, so it belongs in an SDK menu
/// body (see `detail::host::context_menu`).
pub fn context_menu(app: &mut LightcraftApp, ui: &mut egui::Ui, id: PhotoId) {
    context_menu_open_and_edit(app, ui, id);
    context_menu_rate(app, ui, id);
    context_menu_albums(app, ui, id);
    context_menu_file_actions(app, ui);
    if app.session.catalog.stop_of(id).is_some_and(|n| app.session.catalog.stops().frames(n).len() > 1) && Row::new("Cull this stack").show(ui) {
        let frames = eligible_stop_frames(app, &[id]);
        if !frames.is_empty() {
            let _ = app.run("view.cull", json!({"ids":frames,"name":"Stack"}));
        }
    }
    context_menu_stack_and_edits(app, ui, id);
    context_menu_locate_and_export(app, ui, id);
    context_menu_delete(app, ui);
}

fn context_menu_open_and_edit(app: &mut LightcraftApp, ui: &mut egui::Ui, id: PhotoId) {
    // the menu acts on the selection, which holds the photo it was opened on; only in the pass it opens: a row that
    // moves the selection on (Auto Advance) must not have the menu's closing pass select the photo again
    if menu_current(ui) && menu_opens_now(ui) {
        if super::compare::culling(app)
            && let Err(e) = super::compare::canonicalize_exposure_selection(app)
        {
            app.toast_error(ui.ctx(), e);
            return;
        }
        if !app.session.selection.contains(id) {
            let _ = app.run("library.select", json!({"ids": [id.0]}));
        }
    }
    if Row::new(crate::i18n::tr("Open in Detail")).show(ui) {
        let _ = app.run("view.detail", json!({}));
    }
    let lead = app.session.catalog.shown_for(id);
    let companions = app.session.catalog.companions(lead);
    if !companions.is_empty() {
        let members = std::iter::once(lead)
            .chain(companions.iter().copied())
            .filter_map(|id| app.session.catalog.photo(id).map(|p| (id, p.file_name.clone())))
            .collect::<Vec<_>>();
        Menu::submenu_row(ui, crate::i18n::tr("Exposure files"), |ui, _| {
            for (member, name) in &members {
                if Row::new(crate::i18n::tr_format!("Inspect {name}", name = name)).named(format!("exposure:inspect:{}", member.0)).show(ui) {
                    inspect_exposure_file(app, ui.ctx(), lead, *member);
                }
                if (app.services.reveal.is_some() || app.services.reveal_many.is_some())
                    && Row::new(crate::i18n::tr_format!("Reveal {name}", name = name)).show(ui)
                    && let Err(e) = app.run("app.showInFinder", json!({"id":member.0}))
                {
                    app.toast_error(ui.ctx(), e);
                }
            }
        });
    }
    // Photo ▸ Edit In: a copy with this photo's edits, opened in PhotoCraft or another editor
    // (desktop only: the web can't start programs)
    let can_edit_in = crate::menus::ui_enabled(app, "photo.editInPhotoCraft");
    Menu::submenu_row_enabled(ui, crate::i18n::tr("Edit In"), can_edit_in, |ui, _| {
        if Row::new(crate::i18n::tr("Edit in PhotoCraft")).show(ui) {
            let _ = app.run("photo.editInPhotoCraft", json!({}));
        }
        if Row::new(crate::i18n::tr("Edit in Other Editor")).show(ui) {
            let _ = app.run("photo.editInExternal", json!({}));
        }
        // the raw itself, unrendered: for a raw developer set as the other editor
        let original = crate::menus::ui_enabled(app, "photo.openOriginalInExternal");
        if Row::new(crate::i18n::tr("Open Original in Other Editor (RAW, no copy)")).enabled(original).show(ui) {
            let _ = app.run("photo.openOriginalInExternal", json!({}));
        }
    });
    let can_search = lightcraft_engine::cmd::similar::no_search_running(&app.session).is_ok();
    if Row::new(crate::i18n::tr("Find Similar Photos")).enabled(can_search).show(ui)
        && let Err(e) = app.run("library.findSimilar", json!({"id": id.0}))
    {
        app.toast(ui.ctx(), e);
    }
    let live = super::compare::live(app, id);
    let mut reference = Row::new(crate::i18n::tr("Set as Reference Photo")).enabled(live);
    if !live {
        reference = reference.tooltip(crate::i18n::tr("Restore the photo to use it as the reference"));
    }
    if reference.show(ui)
        && let Err(e) = app.run("photo.setReference", json!({"id": id.0}))
    {
        app.toast(ui.ctx(), e);
    }
    divider(ui);
}

fn context_menu_rate(app: &mut LightcraftApp, ui: &mut egui::Ui, id: PhotoId) {
    let rating = Menu::submenu_row(ui, crate::i18n::tr("Set Rating"), |ui, _| {
        for r in 0..=5 {
            let row = Row::new(if r == 0 { crate::i18n::tr("No Stars").to_string() } else { "★".repeat(r) });
            if row.named(format!("button:contextRate:{r}")).show(ui) && crate::panels::compare::activate_for_menu(app, ui.ctx(), id) {
                let _ = crate::menubar::run_item(app, "photo.rate", json!({"rating": r}));
            }
        }
    });
    publish(ui, "button:contextSetRating", &rating.response);
    let flag = Menu::submenu_row(ui, crate::i18n::tr("Set Flag"), |ui, _| {
        for (l, f) in [("Pick", "pick"), ("Reject", "reject"), ("Unflagged", "none")] {
            if Row::new(crate::i18n::tr(l)).named(format!("button:contextFlag:{f}")).show(ui)
                && crate::panels::compare::activate_for_menu(app, ui.ctx(), id)
            {
                let _ = crate::menubar::run_item(app, "photo.flag", json!({"flag": f}));
            }
        }
    });
    publish(ui, "button:contextSetFlag", &flag.response);
    let label = Menu::submenu_row(ui, crate::i18n::tr("Set Color Label"), |ui, _| label_menu(app, ui, id));
    publish(ui, "button:contextSetLabel", &label.response);
    // the keyword shortcut (Set Keyword Shortcut…), given to the selected photos
    let keywords = app.session.catalog.keyword_shortcut();
    if !keywords.is_empty() {
        let names = keywords.iter().map(|k| k.replace('|', " › ")).collect::<Vec<_>>().join(", ");
        let add = Row::new(crate::i18n::tr_format!("Add Keyword “{keywords}”", keywords = names)).named("button:contextAddKeywordShortcut");
        if add.show(ui) {
            let _ = app.run("photo.setMeta", json!({"addKeywords": keywords}));
        }
    }
}

/// Show shared album destinations for library photos, then the actions specific to the open
/// album. Local-only selections keep their disabled Add to Album hint.
fn context_menu_albums(app: &mut LightcraftApp, ui: &mut egui::Ui, id: PhotoId) {
    if local_only(app, &app.session.selected_with_stacks()) {
        // albums hold library photos (issue #684): nothing here to add until they join My Photos
        Row::new(crate::i18n::tr("Add to Album")).enabled(false).tooltip(albums_hint()).named("button:contextAddToAlbum").show(ui);
    } else {
        let add = Menu::submenu_row(ui, crate::i18n::tr("Add to Album"), |ui, _| {
            if let Some((command, params)) = crate::menubar::album_destinations_menu(app, ui) {
                match app.run(&command, params) {
                    Ok(r) if command == "album.addPhotos" => toast_skipped(app, ui.ctx(), &r),
                    Ok(_) => {}
                    Err(e) => app.toast(ui.ctx(), e),
                }
            }
        });
        publish(ui, "button:contextAddToAlbum", &add.response);
    }
    // in a (non-smart) album: take the selection out of it, or make this photo its cover
    if let lightcraft_engine::LibrarySource::Album(aid) = app.session.source
        && app.session.catalog.album(aid).is_some_and(|a| !a.folder && !a.is_smart())
    {
        if Row::new(crate::i18n::tr("Remove from Album")).show(ui) {
            let _ = app.run("album.removePhotos", json!({"id": aid.0}));
        }
        if Row::new(crate::i18n::tr("Set as Album Cover")).show(ui) {
            let _ = app.run("album.setCover", json!({"id": aid.0, "photo": id.0}));
        }
    }
}

fn context_menu_file_actions(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    if Row::new(crate::i18n::tr("Rename…")).show(ui) {
        let _ = app.run("dialog.rename", json!({}));
    }
    let can_pick = app.services.pick_folder.is_some() || app.services.picker.is_some();
    if can_pick && Row::new(crate::i18n::tr("Move to Folder…")).named("button:contextMoveToFolder").show(ui) {
        // the folder dialog goes through the shared picker (off the UI thread where the host has
        // one: then photo.moveToFolder runs when it closes, on the photos selected now)
        let ids: Vec<u64> = app.session.selected().iter().map(|id| id.0).collect();
        let req = crate::pick::PickRequest::folder(crate::i18n::tr("Move to Folder…"));
        let picked = crate::pick::ask(app, "photo.moveToFolder", &json!({"ids": ids}), "folder", req, |s| {
            s.pick_folder.as_mut().and_then(|f| f()).map(|x| vec![x])
        });
        if let crate::pick::Picked::Now(v) = picked
            && let Some(into) = v.into_iter().next()
        {
            // as a drop on a Folders row: the photos that leave the view leave the selection
            match crate::panels::left::move_photos(app, Some(&ids), &into) {
                Ok(n) => app.toast(ui.ctx(), crate::panels::left::moved_text(n, &crate::pick::folder_name(&into))),
                Err(e) => app.toast(ui.ctx(), e),
            }
        }
    }
    if Row::new(crate::i18n::tr("Reload from Disk")).show(ui) {
        // the files are read in the background (activity row `reload`)
        if let Err(e) = app.run("photo.reload", json!({})) {
            app.toast_error(ui.ctx(), e);
        }
    }
    if Row::new(crate::i18n::tr("Create Virtual Copy")).show(ui) {
        let _ = app.run("photo.virtualCopy", json!({}));
    }
    if Row::new(crate::i18n::tr("Create Version")).show(ui) {
        let _ = app.run("version.create", json!({}));
    }
}

fn context_menu_stack_and_edits(app: &mut LightcraftApp, ui: &mut egui::Ui, id: PhotoId) {
    Menu::submenu_row(ui, crate::i18n::tr("Stack"), |ui, _| {
        let stacked = app.session.catalog.stack_of(id).is_some();
        let several = app.session.selection.ids.len() > 1;
        for (label, cmd, on) in [
            ("Group into Stack", "stack.group", several),
            ("Ungroup Stack", "stack.ungroup", stacked),
            ("Remove from Stack", "stack.remove", stacked),
            ("Set as Top of Stack", "stack.setTop", stacked),
            ("Move Up in Stack", "stack.moveUp", stacked),
            ("Move Down in Stack", "stack.moveDown", stacked),
            ("Split Stack", "stack.split", stacked),
            ("Expand/Collapse Stack", "stack.toggle", stacked),
        ] {
            if Row::new(crate::i18n::tr(label)).enabled(on).show(ui) {
                let _ = app.run(cmd, json!({}));
            }
        }
        divider(ui);
        if Row::new(crate::i18n::tr("Auto-Stack by Capture Time…")).show(ui) {
            let _ = app.run("dialog.autoStack", json!({}));
        }
    });
    divider(ui);
    if Row::new(crate::i18n::tr("Copy Edit Settings")).show(ui) {
        let _ = app.run("develop.copy", json!({}));
    }
    let pasteable = app.session.clipboard.is_some();
    if Row::new(crate::i18n::tr("Paste Edit Settings")).enabled(pasteable).show(ui) {
        let _ = app.run("develop.paste", json!({}));
    }
    if Row::new(crate::i18n::tr("Paste Selected Settings…")).enabled(pasteable).show(ui) {
        let _ = app.run("dialog.pasteSettings", json!({}));
    }
    if Row::new(crate::i18n::tr("Auto Fix")).show(ui) {
        // (a second one while the first runs is refused: say so, as the Edit panel's button does)
        if let Err(e) = app.run("develop.autoFix", json!({})) {
            app.toast(ui.ctx(), e);
        }
    }
    if Row::new(crate::i18n::tr("Reset Edits")).show(ui) {
        let _ = app.run("develop.reset", json!({}));
    }
    Menu::submenu_row(ui, crate::i18n::tr("Photo Merge"), |ui, _| {
        let n = app.session.selected().len();
        for (id, label) in [("dialog.mergeHdr", "HDR…"), ("dialog.mergePanorama", "Panorama…"), ("dialog.mergeHdrPanorama", "HDR Panorama…")] {
            if Row::new(crate::i18n::tr(label)).enabled(n >= 2).show(ui) {
                let _ = app.run(id, json!({}));
            }
        }
    });
    divider(ui);
    if Row::new(crate::i18n::tr("Rotate Left")).show(ui) {
        let _ = app.run("photo.rotateLeft", json!({}));
    }
    if Row::new(crate::i18n::tr("Rotate Right")).show(ui) {
        let _ = app.run("photo.rotateRight", json!({}));
    }
    divider(ui);
}

fn context_menu_locate_and_export(app: &mut LightcraftApp, ui: &mut egui::Ui, id: PhotoId) {
    // the original moved or its drive is gone: point the photo at the file again
    // (a cached answer, checked off the UI thread)
    let missing = matches!(&app.session.catalog.photo(id).map(|p| p.source.clone()), Some(lightcraft_catalog::Source::File { path }) if app.session.media.availability.is_offline(path));
    if missing
        && Row::new(crate::i18n::tr("Locate Missing File…")).show(ui)
        && let Err(e) = app.run("photo.locate", json!({"id": id.0}))
    {
        app.toast_error(ui.ctx(), e);
    }
    if missing
        && !cfg!(target_arch = "wasm32")
        && (app.services.picker.is_some() || app.services.pick_files.is_some())
        && Row::new(crate::i18n::tr("Review Shared Missing File…")).named("button:contextRelinkGroup").show(ui)
        && let Err(e) = app.run("photo.locateGroup", json!({"id": id.0}))
    {
        app.toast_error(ui.ctx(), e);
    }
    let reveal = crate::menus::ui_enabled(app, "app.showInFinder");
    if Row::new(crate::i18n::tr(crate::menus::reveal_label())).enabled(reveal).show(ui) {
        let _ = app.run("app.showInFinder", json!({}));
    }
    // the photo's folder in the sidebar's Folders section, as Lightroom's Go to Folder in Library
    // (the photo right-clicked, which a multi-selection may leave other than the active one)
    let in_folders = crate::menus::show_in_folders_enabled(app, Some(id));
    // (a photo the filter hides in its folder is refused with a toast, which the command shows itself)
    if Row::new(crate::i18n::tr("Show in Folders")).enabled(in_folders).named("button:contextShowInFolders").show(ui) {
        let _ = app.run("app.showInFolders", json!({"id": id.0}));
    }
    if Row::new(crate::i18n::tr("Show in Map")).show(ui) {
        let _ = app.run("photo.showInMap", json!({"id": id.0}));
    }
    if Row::new(crate::i18n::tr("Export…")).show(ui) {
        let _ = app.run("dialog.export", json!({}));
    }
    Menu::submenu_row(ui, crate::i18n::tr("Export with Preset"), |ui, _| {
        for (p, _) in app.session.all_export_presets() {
            let mut row = Row::new(p.name.clone());
            if let Some(note) = crate::dialogs::preset_lzw_note(&p.params) {
                row = row.tooltip(crate::i18n::tr(note));
            }
            if row.show(ui) {
                let o = lightcraft_engine::export::ExportOptions::from_json(&p.params);
                let r = app.run("app.export", json!({"preset": p.name, "background": true}));
                preset_export_done(app, ui.ctx(), r, o.limit_kb.map(|_| o.quality));
            }
        }
    });
    divider(ui);
}

/// What Export with Preset says once `app.export` returns. A background export says it when it finishes; one that
/// ran here (no background writer) says it now, with its `warning`, which this toast would otherwise replace, and
/// the quality a size limit settled on. `limit_from` is the preset's quality when it sets a size limit.
pub(crate) fn preset_export_done(app: &mut LightcraftApp, ctx: &egui::Context, r: Result<Value, String>, limit_from: Option<u8>) {
    match r {
        Ok(r) if r.get("background").is_some() => {}
        Ok(r) => {
            let files = r["files"].as_array().map(Vec::as_slice).unwrap_or_default();
            let n = files.len();
            let mut m = crate::i18n::tr_format!("Exported {n} photo{}", if n == 1 { "" } else { "s" }, n = n);
            if let Some(note) = limit_from.and_then(|q| crate::export_task::limit_quality_note(files, q)) {
                m += " · ";
                m += &note;
            }
            if let Some(w) = r["warning"].as_str() {
                m += " · ";
                m += crate::i18n::tr(w);
                app.toast_for(ctx, m, 15.0);
            } else {
                app.toast(ctx, m);
            }
        }
        Err(e) => app.toast(ctx, e),
    }
}

fn context_menu_delete(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    if crate::menubar::selection_deleted(app) {
        if Row::new(crate::i18n::tr("Restore")).show(ui) {
            let _ = app.run("photo.restore", json!({}));
        }
        if Row::new(crate::i18n::tr("Delete Permanently")).show(ui) {
            let _ = app.run("photo.deletePermanently", json!({}));
        }
    } else if Row::new(crate::i18n::tr("Move to Recently Deleted…")).named("button:contextDeletePhoto").show(ui) {
        let _ = crate::menubar::run_item(app, "photo.delete", json!({}));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sticky_active_reveal_corrects_only_a_real_painted_occlusion() {
        let viewport = |top, height| Rect::from_min_size(pos2(0.0, top), vec2(798.0, height));
        let header = |top| viewport(top, HEADER_H);
        let cell = |top, height| Rect::from_min_size(pos2(16.0, top), vec2(292.0, height));
        let headers = [header(4.0), header(530.0)];
        let fix = |target: Rect, top: f32, height: f32| {
            let view = viewport(top, height);
            sticky_active_reveal_offset(&headers, target, view, view, 2000.0, 8.0)
        };
        let first = cell(44.0, 205.5);

        // Actual c0c H681 witness: raw viewport includes all of the first
        // cell, but the pinned heading covers the top 36 of its points.
        assert_eq!(fix(first, 40.0, 459.0), Some(4.0));
        // At the resolved header boundary the ordinary request is already
        // satisfactory, including on repeated passes (no scroll oscillation).
        assert_eq!(fix(first, 4.0, 459.0), None);
        assert_eq!(fix(first, 0.0, 459.0), None);
        assert_eq!(fix(first, 40.0, 459.0 + 19.0), Some(4.0));

        // The ordinary reveal of a card above the raw viewport also places
        // its top behind the sticky date. Keep the nearest safe offset.
        assert_eq!(fix(cell(260.0, 220.0), 395.0, 459.0), Some(220.0));
        // A card sufficiently below the viewport needs the ordinary
        // downward reveal, not an unnecessarily large upward jump.
        assert_eq!(fix(cell(575.0, 200.0), 0.0, 459.0), None);
        // Push-off: the next date's natural heading is ahead, so the
        // prior group's partially pinned heading cannot cover its card.
        assert_eq!(fix(cell(570.0, 200.0), 512.0, 459.0), None);
        // Over-height cell: expose its top, not a fake full-photo claim.
        assert_eq!(fix(cell(44.0, 600.0), 80.0, 240.0), Some(4.0));
        // An ordinary bottomward reveal would hide the top again; a zero
        // corrective delta deliberately keeps the same offset.
        assert_eq!(fix(cell(44.0, 600.0), 4.0, 240.0), Some(4.0));
        // Physically unusable crop/body cannot be fixed by consuming its
        // whole remaining viewport with a header.
        assert_eq!(fix(first, 40.0, 32.0), None);
        let view = viewport(40.0, 459.0);
        assert_eq!(sticky_active_reveal_offset(&[], first, view, view, 2000.0, 8.0), None);
        assert_eq!(sticky_active_reveal_offset(&headers, first, view, view, 0.0, 8.0), None);
        // Partial outer clip can already cover the sticky heading: don't
        // change ordinary scrolling in that unrelated case.
        let clipped = viewport(84.0, 415.0);
        assert_eq!(sticky_active_reveal_offset(&headers, first, view, clipped, 2000.0, 8.0), None);
    }

    #[test]
    fn rapid_command_follow_retires_an_older_grouped_grid_glide_before_layout() {
        use crate::{control::widget_rect, headless::Headless, tests::fixtures::SyntheticLibrary};
        let photos = SyntheticLibrary::with_dimensions("sticky-command-glide", 26, [640, 480]);
        let mut app = photos.app();
        app.ui.settings.gpu = false;
        crate::panels::empty_library::open_fresh_library_workspace(&mut app);
        app.run("view.reduceMotion", json!({"on":false})).unwrap();
        app.ui.thumb_size = 330.0;
        app.run("library.sort", json!({"key":"captureDate","ascending":false,"group":"day"})).unwrap();
        let order = app.session.visible_cloned();
        let top = order[0];
        let far = *order.last().unwrap();
        app.run("library.select", json!({"ids":[top],"active":top})).unwrap();
        let mut h = Headless::new(app, [1024.0, 681.0], 1.0);
        let wait = std::time::Duration::from_secs(20);
        assert!(h.settle(wait));
        let (g, top_card) = (widget_rect(&h.app, "grid:scroll").unwrap(), widget_rect(&h.app, &format!("thumb:{}", top.0)).unwrap());
        let top_offset = h.app.grid_scroll.unwrap();
        assert!(top_offset <= 4.0 + 1.5);
        assert!(g.with_min_y(g.top() + HEADER_H).expand(1.5).contains_rect(top_card));
        assert_eq!(order.len(), 26);
        assert!(h.app.caches.grid.layout.as_ref().is_some_and(|(_, l)| !l.headers.is_empty()), "the grouped fixture must have real headers");
        assert!(h.view.ctx.global_style().scroll_animation.duration.max > 0.0, "normal command motion must be enabled");
        let marks = |h: &Headless| {
            order
                .iter()
                .map(|id| {
                    let p = h.app.session.catalog.photo(*id).unwrap();
                    (p.flag, p.rating, p.label)
                })
                .collect::<Vec<_>>()
        };
        let before = marks(&h);
        let context = (h.app.session.source, h.app.session.filter.clone(), h.app.session.sort);

        // No key ticket and no settle between these commands. The first
        // frame schedules an ordinary, long-distance scroll target. The
        // second paints the old offset while egui advances its saved motion.
        h.app.run("library.select", json!({"ids":[far],"active":far})).unwrap();
        h.step();
        assert_eq!(h.app.session.active(), Some(far));
        assert!((h.app.grid_scroll.unwrap() - top_offset).abs() < 1.5, "a command must not borrow keyboard snap");
        assert!(widget_rect(&h.app, &format!("thumb:{}", far.0)).is_none_or(|r| !g.contains_rect(r)), "far destination must not already be painted");
        h.step();
        assert!((h.app.grid_scroll.unwrap() - top_offset).abs() < 1.5, "published viewport is still the pre-animation offset");

        // The active first-row photo is already clear at the last painted
        // offset, so a correction-only preflight would leave the old target
        // alive. The live command must supersede that target too.
        h.app.run("library.select", json!({"ids":[top],"active":top})).unwrap();
        h.step();
        let horizon = h.time() + f64::from(h.view.ctx.global_style().scroll_animation.duration.max) + 0.05;
        while h.time() < horizon {
            h.step();
        }
        assert!(h.settle(wait));
        let card = widget_rect(&h.app, &format!("thumb:{}", top.0)).expect("actual active card");
        let g = widget_rect(&h.app, "grid:scroll").unwrap();
        assert!(
            g.with_min_y(g.top() + HEADER_H).expand(1.5).contains_rect(card),
            "old glide displaced the replacement photograph behind the sticky header: {card:?}"
        );
        let stable = h.app.grid_scroll.unwrap();
        assert!(stable <= 4.0 + 1.5, "old glide must not survive the replacement selection: {stable}");
        for _ in 0..5 {
            h.step();
        }
        assert!((h.app.grid_scroll.unwrap() - stable).abs() < 1.5);
        assert_eq!(h.app.session.active(), Some(top));
        assert_eq!((h.app.session.source, h.app.session.filter.clone(), h.app.session.sort), context);
        assert_eq!(marks(&h), before);
    }

    fn step_sticky_test_frames(h: &mut crate::headless::Headless, count: usize) {
        for _ in 0..count {
            h.step();
        }
    }

    #[test]
    fn actual_sticky_header_does_not_cover_automatically_followed_h681_photo() {
        use crate::{control::widget_rect, headless::Headless, tests::fixtures::SyntheticLibrary};
        let photos = SyntheticLibrary::with_dimensions("sticky-selected-photo", 12, [640, 480]);
        let mut app = photos.app();
        app.ui.settings.gpu = false;
        crate::panels::empty_library::open_fresh_library_workspace(&mut app);
        let mut ids = app.session.visible_cloned();
        let order = ids.clone();
        assert!(order.len() >= 3);
        let selected = order[0];
        ids.sort_unstable();
        app.session.execute("photo.flag", &json!({"ids":[ids[0]],"flag":"pick"})).unwrap();
        app.session.execute("photo.rate", &json!({"ids":[ids[0]],"rating":4})).unwrap();
        app.run("library.select", json!({"ids":[selected],"active":selected})).unwrap();
        let mut h = Headless::new(app, [1024.0, 681.0], 1.0);
        let wait = std::time::Duration::from_secs(20);
        assert!(h.settle(wait));
        let context = (h.app.session.source, h.app.session.filter.clone(), h.app.session.sort);
        let marked = |h: &Headless| {
            let p = h.app.session.catalog.photo(ids[0]).unwrap();
            (p.flag, p.rating)
        };
        let initial_marks = marked(&h);
        let card = |h: &Headless| {
            let id = h.app.session.active().unwrap();
            widget_rect(&h.app, &format!("thumb:{}", id.0)).expect("active actual photo card")
        };
        let gallery = |h: &Headless| widget_rect(&h.app, "grid:scroll").expect("actual grid viewport");
        let assert_revealed = |h: &Headless| {
            let g = gallery(h);
            let r = card(h);
            let usable = g.with_min_y(g.top() + HEADER_H);
            assert!(usable.expand(1.5).contains_rect(r), "active card still clipped behind real date heading: {r:?} vs {usable:?}");
        };

        for height in [681.0, 700.0] {
            h.size.y = height;
            assert!(h.settle(wait));
            // Manual browsing may intentionally cover part of the selected
            // photo with the pinned heading. This must not cause an extra snap.
            let g = gallery(&h);
            let at = g.center();
            assert_eq!(h.request("ui.move", json!({"x":at.x,"y":at.y}), wait)["ok"], true);
            assert_eq!(h.request("ui.scroll", json!({"source":"trackpad","unit":"point","dx":0,"dy":5000}), wait)["ok"], true);
            assert!(h.settle(wait));
            assert_eq!(h.request("ui.scroll", json!({"source":"trackpad","unit":"point","dx":0,"dy":-40}), wait)["ok"], true);
            assert!(h.settle(wait));
            let manual_offset = h.app.grid_scroll.unwrap();
            assert!(manual_offset > 20.0);
            assert!(card(&h).top() < gallery(&h).top() + HEADER_H - 2.0);
            step_sticky_test_frames(&mut h, 4);
            assert!((h.app.grid_scroll.unwrap() - manual_offset).abs() < 1.5, "manual scroll owns the viewport");

            // The actual discrete keyboard reveal now owns the new active
            // card in the same row. The previous raw-rect test falsely
            // accepted it even when 36pt of its pixels were covered.
            let active = h.app.session.active().unwrap();
            let key = if active == order[0] { "Right" } else { "Left" };
            assert_eq!(h.request("ui.key", json!({"key":key}), wait)["ok"], true);
            assert!(h.settle(wait));
            assert_ne!(h.app.session.active(), Some(active));
            assert_revealed(&h);
            let corrected = h.app.grid_scroll.unwrap();
            step_sticky_test_frames(&mut h, 5);
            assert!((h.app.grid_scroll.unwrap() - corrected).abs() < 1.5, "no correction oscillation");
            assert_eq!((h.app.session.source, h.app.session.filter.clone(), h.app.session.sort), context);
            assert_eq!(marked(&h), initial_marks);
            if height == 681.0 {
                // A deliberate density change also owns a real reflow of
                // an active, partially painted (not hidden) card; the
                // old offset may expose only its rect, not its pixels.
                assert_eq!(h.request("ui.scroll", json!({"source":"trackpad","unit":"point","dx":0,"dy":-40}), wait)["ok"], true);
                assert!(h.settle(wait));
                assert!(card(&h).top() < gallery(&h).top() + HEADER_H - 2.0);
                assert_eq!(h.request("ui.set", json!({"thumbSize":180}), wait)["ok"], true);
                assert!(h.settle(wait));
                assert_revealed(&h);
                assert_eq!(marked(&h), initial_marks);
                assert_eq!(h.request("ui.set", json!({"thumbSize":220}), wait)["ok"], true);
                assert!(h.settle(wait));
                assert_revealed(&h);
            }
        }
    }

    #[test]
    fn the_same_photo_in_another_source_scrolls_into_view() {
        let id = PhotoId(3);
        let all = lightcraft_engine::LibrarySource::All;
        let album = lightcraft_engine::LibrarySource::Album(lightcraft_catalog::AlbumId(9));
        let seen = |source| Seen::of(&lightcraft_catalog::Sort::default(), source, Some(id), Some(220.0));
        assert_eq!(follow_changed(seen(all), 4, seen(all), 5), Follow::Stay);
        assert_eq!(follow_changed(seen(all), 4, seen(album), 5), Follow::Active);
    }

    #[test]
    fn reused_numeric_photo_id_in_another_library_follows_the_new_photo() {
        let old = Seen {
            library: 1,
            ..Seen::of(&lightcraft_catalog::Sort::default(), lightcraft_engine::LibrarySource::All, Some(PhotoId(1)), Some(220.0))
        };
        let next = Seen { library: 2, ..old };
        assert_eq!(follow_changed(old, 4, next, 5), Follow::Active);
    }

    #[test]
    fn only_a_new_arrangement_is_a_new_order() {
        use lightcraft_catalog::Sort;
        use lightcraft_engine::LibrarySource;
        // 220 points is the default thumbnail size: `Auto` comes to days there
        let at = |sort: Sort, source: LibrarySource, grid: bool| Seen::of(&sort, source, None, grid.then_some(220.0));
        let all = LibrarySource::All;
        let sort = Sort::default();
        let flipped = Sort { ascending: !sort.ascending, ..sort };
        let regrouped = Sort { group: GroupBy::None, ..sort };
        let named = Sort { key: SortKey::FileName, ..sort };
        let named_regrouped = Sort { group: GroupBy::None, ..named };
        let seeded = Sort { seed: 9, ..sort };
        let new_order = |a: Seen, b: Seen| follow_changed(a, 4, b, 5);
        assert_eq!(new_order(at(sort, all, true), at(flipped, all, true)), Follow::NewOrder);
        assert_eq!(new_order(at(sort, all, true), at(regrouped, all, true)), Follow::NewOrder, "another grouping lays the photos out again");
        let days = Sort { group: GroupBy::Day, ..sort };
        // `Auto` at day size folds sparse neighbouring days into one header and `Day` does not
        assert_eq!(new_order(at(sort, all, true), at(days, all, true)), Follow::NewOrder, "Day lays out differently from Auto at day size");
        assert_eq!(new_order(at(days, all, true), at(sort, all, true)), Follow::NewOrder, "and back");
        assert_eq!(new_order(at(sort, all, true), at(Sort { group: GroupBy::Month, ..sort }, all, true)), Follow::NewOrder);
        // at 120 points `Auto` comes to months: picking Month then lays out nothing again
        let months = Sort { group: GroupBy::Month, ..sort };
        let small = |sort: Sort| Seen::of(&sort, all, None, Some(120.0));
        assert_eq!(new_order(small(sort), small(months)), Follow::Stay, "Month while Auto already shows months changes nothing");
        assert_eq!(new_order(small(months), small(sort)), Follow::Stay, "and back");
        // dragging the thumbnail-size slider moves what `Auto` comes to (days, then months) without choosing
        // anything else: the same choice is not another grouping
        let resized = |size: f32| Seen::of(&sort, all, None, Some(size));
        assert_ne!(resized(220.0).shown, resized(120.0).shown, "the slider changes what Auto comes to");
        assert_eq!(new_order(resized(220.0), resized(120.0)), Follow::Stay, "the thumbnail size alone is no new order");
        assert_eq!(new_order(at(sort, all, false), at(regrouped, all, false)), Follow::Stay, "the filmstrip has no date headers");
        assert_eq!(new_order(at(named, all, true), at(named_regrouped, all, true)), Follow::Stay, "a name sort has no date headers");
        assert_eq!(new_order(at(sort, all, true), at(seeded, all, true)), Follow::Stay, "only a shuffle has a seed");
        let shuffle = Sort { key: SortKey::Random, ..sort };
        assert_eq!(new_order(at(shuffle, all, true), at(Sort { seed: 9, ..shuffle }, all, true)), Follow::NewOrder);
        // Recently Added is always newest import first, grouped by import day: only the grouping counts
        let added = LibrarySource::RecentlyAdded;
        assert_eq!(new_order(at(sort, added, true), at(flipped, added, true)), Follow::Stay);
        assert_eq!(new_order(at(sort, added, true), at(Sort { key: SortKey::Random, seed: 3, ..sort }, added, true)), Follow::Stay);
        assert_eq!(new_order(at(named, added, true), at(named_regrouped, added, true)), Follow::NewOrder);
        // Recently Deleted has no date headers
        let deleted = LibrarySource::RecentlyDeleted;
        assert_eq!(new_order(at(sort, deleted, true), at(regrouped, deleted, true)), Follow::Stay);
        assert_eq!(new_order(at(sort, deleted, true), at(flipped, deleted, true)), Follow::NewOrder);
    }

    #[test]
    fn an_empty_folder_suggests_include_subfolders_only_while_it_is_off() {
        let off = lightcraft_engine::Browse { path: "/photos".into(), subfolders: false };
        let on = lightcraft_engine::Browse { path: "/photos".into(), subfolders: true };
        assert_eq!(empty_folder_hint(Some(&off)), "Turn on Include subfolders, or pick another folder under Local");
        assert_eq!(empty_folder_hint(Some(&on)), "Pick another folder under Local");
        assert_eq!(empty_folder_hint(None), "Pick another folder under Local");
    }

    #[test]
    fn ungrouped_justified_rows_fill_the_width() {
        let aspects = [1.5f32, 1.5, 0.66, 1.0, 1.5, 1.5, 1.5];
        let l = layout(&aspects, &[], 600.0, 150.0, false, 4.0);
        assert!(l.headers.is_empty());
        assert_eq!(l.cells.len(), aspects.len());
        // full rows end at the right edge; rows are at most the target height
        let first_row: Vec<&Rect> = l.cells.iter().filter(|c| (c.top() - l.cells[0].top()).abs() < 0.01).collect();
        assert!(first_row.len() >= 2);
        assert!((first_row.last().unwrap().right() - 604.0).abs() < 0.5, "{first_row:?}");
        assert!(first_row.iter().all(|c| c.height() <= 150.0 + 0.01));
        let last = l.cells.last().unwrap();
        assert!(last.right() <= 604.0 + 0.5);
        assert!((l.height - (last.bottom() + 9.0 + CAPTION_H)).abs() < 0.01);
    }

    #[test]
    fn groups_start_new_rows_below_their_headers() {
        let aspects = [1.5f32; 7];
        let l = layout(&aspects, &[(0, 2), (2, 5)], 1000.0, 200.0, false, 4.0);
        assert_eq!(l.headers.len(), 2);
        assert_eq!(l.headers[0].top(), 4.0);
        assert_eq!(l.headers[0].height(), HEADER_H);
        // group 1: two photos in a short row below its header (not stretched)
        assert_eq!(l.cells[0].top(), l.headers[0].bottom());
        assert!((l.cells[0].height() - 200.0).abs() < 0.01);
        assert_eq!(l.cells[1].top(), l.cells[0].top());
        // group 2 starts on a new row below its own header, after group 1's photos
        assert!(l.headers[1].top() >= l.cells[1].bottom());
        assert_eq!(l.cells[2].top(), l.headers[1].bottom());
        assert!((l.cells[2].left() - 4.0).abs() < 0.01, "a group's first photo starts the row");
        for c in &l.cells[2..] {
            assert!(c.top() >= l.headers[1].bottom());
        }
        // every photo has a cell; nothing overlaps
        for (i, a) in l.cells.iter().enumerate() {
            assert!(a.width() > 0.0);
            for b in &l.cells[i + 1..] {
                assert!(!a.shrink(0.5).intersects(b.shrink(0.5)), "{a:?} {b:?}");
            }
            for h in &l.headers {
                assert!(!a.shrink(0.5).intersects(*h));
            }
        }
    }

    /// The row index covers every cell once, in order and top to bottom, so the visible cells
    /// are found by binary search.
    #[test]
    fn rows_index_every_cell_top_to_bottom() {
        let aspects: Vec<f32> = (0..500).map(|i| [1.5f32, 0.66, 1.0, 1.78][i % 4]).collect();
        let groups = [(0, 7), (7, 200), (207, 1), (208, 292)];
        for square in [false, true] {
            let l = layout(&aspects, &groups, 900.0, 140.0, square, 4.0);
            let mut next = 0;
            for (k, row) in l.rows.iter().enumerate() {
                assert_eq!(row.start, next, "rows are contiguous");
                assert!(row.end > row.start);
                for c in &l.cells[row.start..row.end] {
                    assert!((c.top() - row.top).abs() < 0.01 && (c.bottom() - row.bottom).abs() < 0.01, "{c:?} {row:?}");
                }
                if let Some(prev) = k.checked_sub(1).map(|p| l.rows[p]) {
                    assert!(row.top > prev.bottom, "{prev:?} {row:?}");
                }
                next = row.end;
            }
            assert_eq!(next, aspects.len());
            // the binary search finds exactly the cells a linear scan does
            for (top, bottom) in [(0.0, 300.0), (1234.0, 2100.0), (l.height - 50.0, l.height + 900.0), (-500.0, -1.0)] {
                let band = Rect::from_min_max(pos2(0.0, top), pos2(2000.0, bottom));
                let want: Vec<usize> = (0..aspects.len()).filter(|i| l.cells[*i].intersects(band)).collect();
                let got: Vec<usize> = rows_between(&l.rows, top, bottom).iter().flat_map(|r| r.start..r.end).collect();
                assert_eq!(got, want, "square {square} {top}..{bottom}");
            }
        }
    }

    #[test]
    fn square_grid_groups_and_auto_levels() {
        let l = layout(&[1.0; 5], &[(0, 3), (3, 2)], 400.0, 100.0, true, 4.0);
        // 4 columns: group 1 fills 3 cells of a row, group 2 starts a new row
        assert_eq!(l.cells[0].top(), l.cells[2].top());
        assert_eq!(l.cells[3].left(), 4.0);
        assert!(l.cells[3].top() > l.cells[0].bottom() + HEADER_H - 1.0);
        assert!((l.cells[0].width() - l.cells[0].height()).abs() < 0.01);
        assert_eq!(resolve_group(GroupBy::Auto, 220.0), GroupBy::Auto);
        assert_eq!(resolve_group(GroupBy::Day, 90.0), GroupBy::Day);
        assert_eq!(resolve_group(GroupBy::Auto, 120.0), GroupBy::Month);
        assert_eq!(resolve_group(GroupBy::Auto, 90.0), GroupBy::Year);
        assert_eq!(resolve_group(GroupBy::None, 220.0), GroupBy::None);
        assert_eq!(resolve_group(GroupBy::Year, 400.0), GroupBy::Year);
    }
}
