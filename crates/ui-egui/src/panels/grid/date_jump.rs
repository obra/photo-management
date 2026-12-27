//! A lazy, scope-specific chronological destination index. A destination
//! scrolls the current visible exposure list; it never selects or filters it.
use std::{collections::HashSet, sync::Arc};

use crate::{
    contact_sheet::{Anchor, Scope},
    state::ViewMode,
    widgets,
};
use lightcraft_catalog::{GroupBy, PhotoId, SortKey};
use lightcraft_engine::Session;

const SCAN_PER_PASS: usize = 1024;
fn popup_id() -> egui::Id {
    egui::Id::unique("grid-date-jump-popup")
}

pub(super) fn date_key(s: &Session) -> Option<SortKey> {
    s.source.group_key(s.view_sort().key).filter(|key| matches!(key, SortKey::CaptureDate | SortKey::ImportDate | SortKey::EditDate))
}

struct Row {
    key: String,
    anchor: Anchor,
}

struct Index {
    scope: Scope,
    view: ViewMode,
    revision: u64,
    generation: u64,
    ids: Arc<[PhotoId]>,
    date: SortKey,
    at: usize,
    seen: HashSet<String>,
    rows: Vec<Row>,
}
impl Index {
    fn new(session: &Session, view: ViewMode, revision: u64, generation: u64, ids: Arc<[PhotoId]>, date: SortKey) -> Self {
        Self { scope: Scope::new(session), view, revision, generation, ids, date, at: 0, seen: HashSet::new(), rows: Vec::new() }
    }
    fn matches(&self, session: &Session, view: ViewMode, revision: u64) -> bool {
        self.view == view && self.revision == revision && self.scope.matches(session) && !session.view_updating()
    }
    fn push(&mut self, key: String, anchor: Anchor) {
        if self.seen.insert(key.clone()) {
            self.rows.push(Row { key, anchor });
        }
    }
    fn advance(&mut self, session: &Session) {
        let end = self.at.saturating_add(SCAN_PER_PASS).min(self.ids.len());
        for rank in self.at..end {
            let id = self.ids[rank];
            // Use the card's actual date, rather than interpolating ranks or
            // assuming the dates of members of hand-made stacks are monotone.
            let month = session.catalog.date_group(id, self.date, GroupBy::Month);
            let anchor = Anchor { id, rank, y: f64::from(super::HEADER_H + 4.0) };
            if let Some(year) = month.get(..4) {
                self.push(year.to_owned(), anchor);
            }
            self.push(month, anchor);
        }
        self.at = end;
    }
}

fn row_button(ui: &mut egui::Ui, row: &Row) -> Option<Anchor> {
    let label = crate::i18n::date_group_label(&row.key, false);
    let r = ui.add_sized([ui.available_width(), 24.0], egui::Button::new(label).frame(false));
    let key = if row.key.is_empty() { "undated" } else { &row.key };
    widgets::register_response(format!("grid:jump-date:{key}"), r.rect, &r);
    if r.clicked() && super::host::live(ui) && !ui.ctx().will_discard() {
        ui.close();
        Some(row.anchor)
    } else {
        None
    }
}

#[derive(Default)]
pub(super) struct Cache {
    index: Option<Index>,
    close_pending: bool,
}
impl Cache {
    #[cfg(test)]
    pub(super) fn test_scanned(&self) -> Option<usize> {
        self.index.as_ref().map(|index| index.at)
    }

    pub(super) fn invalidate(&mut self) {
        if self.index.take().is_some() {
            self.close_pending = true;
        }
    }

    pub(super) fn reconcile(&mut self, session: &Session, view: ViewMode, revision: u64) {
        if self.index.as_ref().is_some_and(|i| !view.is_grid() || !i.matches(session, view, revision)) {
            self.invalidate();
        }
    }
    pub(super) fn dismiss(&mut self, ctx: &egui::Context) {
        egui::Popup::close_id(ctx, popup_id());
        self.index = None;
        self.close_pending = false;
    }
    /// The button already owns a real response in the existing header. The
    /// popup's body and the bounded scan are not called on a closed pass.
    pub(super) fn show(&mut self, ui: &egui::Ui, response: &egui::Response, session: &Session, frame: Frame<'_>) -> Option<Anchor> {
        let Frame { view, revision, generation, ids, date } = frame;
        self.reconcile(session, view, revision);
        if self.index.as_ref().is_some_and(|i| i.generation != generation || !Arc::ptr_eq(&i.ids, ids) || i.date != date) {
            self.index = None;
            self.close_pending = true;
        }
        if self.close_pending {
            egui::Popup::close_id(ui.ctx(), popup_id());
            self.close_pending = false;
        }
        let mut result = None;
        egui::Popup::menu(response).id(popup_id()).show(|ui| {
            let index = self.index.get_or_insert_with(|| Index::new(session, view, revision, generation, ids.clone(), date));
            if super::host::live(ui) && !ui.ctx().will_discard() {
                index.advance(session);
            }
            ui.set_min_width(160.0);
            ui.label(crate::i18n::tr(match date {
                SortKey::ImportDate => "Import date",
                SortKey::EditDate => "Edit date",
                _ => "Capture date",
            }));
            if index.at < index.ids.len() {
                ui.label(format!("{} · {} / {}", crate::i18n::tr("Counting dates…"), index.at, index.ids.len()));
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(16));
                return;
            }
            if index.rows.len() <= 10 {
                // A short list expands naturally as counting completes. A
                // scroll area in the previous sizing rectangle can clip its
                // own newly populated rows even with ample screen space.
                for row in &index.rows {
                    if let Some(anchor) = row_button(ui, row) {
                        result = Some(anchor);
                    }
                }
            } else {
                egui::ScrollArea::vertical().min_scrolled_height(260.0).max_height(360.0).show_rows(ui, 24.0, index.rows.len(), |ui, range| {
                    for row in &index.rows[range] {
                        if let Some(anchor) = row_button(ui, row) {
                            result = Some(anchor);
                        }
                    }
                });
            }
        });
        result
    }
}

pub(super) struct Frame<'a> {
    pub view: ViewMode,
    pub revision: u64,
    pub generation: u64,
    pub ids: &'a Arc<[PhotoId]>,
    pub date: SortKey,
}

#[cfg(test)]
mod tests {
    use super::*;
    use lightcraft_catalog::{Op, Photo, Source};

    fn date_index_fixture() -> (Session, Arc<[PhotoId]>) {
        let mut session = Session::new();
        // Deliberately use an interleaved display order, like a hand-made
        // stack can produce: first appearance, not sorted date arithmetic.
        // The index observes only the supplied visible order, never the
        // unfiltered catalog or a chosen physical companion.
        let mut visible = Vec::new();
        let mut ops = Vec::new();
        for i in 0..2052 {
            let id = session.catalog.alloc_photo_id();
            let name = format!("date-{i}.jpg");
            let mut p = Photo::new(id, Source::File { path: format!("/date-jump-fixture/{name}") }, &name, "JPEG", 60, 40, "2026-01-01T10:00:00");
            let captured = match i {
                0 => Some("2025-02-01T12:00:00"), // catalog-only, not shown
                1 => Some("2026-03-01T10:00:00"),
                2 => Some("2026-02-01T10:00:00"),
                3 => Some("2026-99-99T10:00:00"), // invalid, not a fabricated date
                4 => None,
                1025 => Some("2025-02-03T10:00:00"), // first shown 2025 February
                2049 => Some("2024-04-03T10:00:00"),
                // These are the same instant in UTC, but different camera-
                // local calendar dates and therefore different Capture months.
                2050 => Some("2024-03-01T00:15:00+14:00"),
                2051 => Some("2024-02-29T02:15:00-08:00"),
                _ => Some("2026-03-02T10:00:00"),
            };
            p.captured = captured.map(str::to_owned);
            if i != 0 {
                visible.push(id);
            }
            ops.push(Op::AddPhoto { photo: Box::new(p) });
        }
        session.commit("Date index metadata fixture", Op::Batch { ops }).unwrap();
        (session, visible.into())
    }

    #[test]
    fn destination_index_advances_in_bounded_slices_and_keeps_the_first_exact_shown_rank() {
        let (mut session, ids) = date_index_fixture();
        let mut index = Index::new(&session, ViewMode::PhotoGrid, 0, 0, ids.clone(), SortKey::CaptureDate);
        assert_eq!(index.at, 0);
        assert!(index.rows.is_empty(), "constructing an index does not read metadata");
        let rank = |index: &Index, key: &str| index.rows.iter().find(|row| row.key == key).map(|row| (row.anchor.id, row.anchor.rank));
        index.advance(&session);
        assert_eq!(index.at, 1024, "bounded work on one live advance");
        assert_eq!(rank(&index, "2026"), Some((ids[0], 0)));
        assert_eq!(rank(&index, "2026-03"), Some((ids[0], 0)));
        assert_eq!(rank(&index, "2026-02"), Some((ids[1], 1)));
        assert_eq!(rank(&index, ""), Some((ids[2], 2)), "first invalid/undated visible record, not a fake date");
        assert_eq!(rank(&index, "2025-02"), None, "a catalog-only date is not a destination");
        index.advance(&session);
        assert_eq!(index.at, 2048);
        assert_eq!(rank(&index, "2025-02"), Some((ids[1024], 1024)));
        assert_eq!(rank(&index, "2024-04"), None);
        index.advance(&session);
        assert_eq!(index.at, ids.len());
        assert_eq!(rank(&index, "2024-04"), Some((ids[2048], 2048)));
        assert_eq!(rank(&index, "2026-03"), Some((ids[0], 0)));
        assert_eq!(rank(&index, ""), Some((ids[2], 2)));
        assert_eq!(rank(&index, "2024-03"), Some((ids[2049], 2049)));
        assert_eq!(rank(&index, "2024-02"), Some((ids[2050], 2050)));
        assert_eq!(index.rows.len(), 10, "unique real years/months plus one undated destination");
        index.advance(&session);
        assert_eq!(index.at, ids.len(), "settled index does not read beyond the visible order");
        assert_eq!(index.rows.len(), 10);

        // Recently Added uses the import clock even when normal Library
        // sorting is a non-date filename order. All this fixture's imports
        // are from the same month (including both offset captures).
        session.sort.key = SortKey::FileName;
        assert!(date_key(&session).is_none());
        session.source = lightcraft_engine::LibrarySource::RecentlyAdded;
        assert_eq!(date_key(&session), Some(SortKey::ImportDate));
        let mut imported = Index::new(&session, ViewMode::PhotoGrid, 0, 0, ids.clone(), SortKey::ImportDate);
        imported.advance(&session);
        imported.advance(&session);
        imported.advance(&session);
        assert_eq!(imported.at, ids.len());
        assert_eq!(rank(&imported, "2026-01"), Some((ids[0], 0)));
        assert_eq!(rank(&imported, "2024-03"), None);
        assert_eq!(rank(&imported, "2024-02"), None);
        assert_eq!(imported.rows.len(), 2);
    }
}
