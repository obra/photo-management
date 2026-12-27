//! Describe the actual selected cards and exact selected catalog records.
//! This is presentation only: neither count nor recorded bytes is an action
//! target or a sum of unique disk storage.
use lightcraft_catalog::{Aspects, PhotoId, Source};
use lightcraft_engine::Session;
use std::{collections::HashMap, sync::Arc, time::Duration};

const SMALL: usize = 4096;
const RECORDS_PER_PASS: usize = 1024;
const VISIBLE_PER_PASS: usize = 16_384;

#[derive(Default)]
pub(super) struct Cache {
    records: Option<Records>,
    visible: Option<Visible>,
}

#[derive(Clone, Copy, Default)]
struct Records {
    library: u64,
    selection: u64,
    revision: u64,
    next: usize,
    bytes: u64,
    unknown: usize,
    paired: bool,
    hidden_originals: usize,
}

enum Membership {
    /// Reuse the existing index only if it already belongs to this exact view.
    Selected(Arc<HashMap<PhotoId, usize>>),
    /// A bounded walk of the published list; SelectionIds has O(1) membership.
    Visible,
}

struct Visible {
    library: u64,
    selection: u64,
    order: Arc<[PhotoId]>,
    walk: Membership,
    next: usize,
    count: usize,
    done: bool,
}

impl Cache {
    fn records(&mut self, s: &Session) -> Records {
        let ids = &s.selection.ids;
        let library = s.library_generation();
        let revision = s.catalog.revision;
        let selection = ids.generation();
        let mut r = self
            .records
            .filter(|r| {
                r.library == library
                    && r.selection == selection
                    && (r.revision == revision
                        || s.catalog.aspects_since(r.revision).is_some_and(|a| !a.any_of(Aspects::FILE.with(Aspects::PRESENCE))))
            })
            .unwrap_or(Records { library, selection, revision, ..Default::default() });
        let end = if ids.len() <= SMALL { ids.len() } else { (r.next + RECORDS_PER_PASS).min(ids.len()) };
        for &id in &ids[r.next..end] {
            if let Some(photo) = s.catalog.photo(id) {
                r.bytes = r.bytes.saturating_add(photo.file_size);
                r.unknown += usize::from(photo.file_size == 0);
                let companion = s.catalog.shown_for(id) != id;
                r.paired |= companion || !s.catalog.companions(id).is_empty();
                // Only an actual folded original earns the "hidden original"
                // wording. A filtered record or a virtual copy is not one.
                r.hidden_originals += usize::from(companion && photo.copy_of.is_none() && matches!(photo.source, Source::File { .. }));
            } else {
                r.unknown += 1;
            }
        }
        r.next = end;
        r.revision = revision;
        self.records = Some(r);
        r
    }

    fn visible(&mut self, s: &Session, ids: &Arc<[PhotoId]>) -> Option<usize> {
        let selected = &s.selection.ids;
        let library = s.library_generation();
        let selection = selected.generation();
        if self.visible.as_ref().is_none_or(|v| v.library != library || v.selection != selection || !Arc::ptr_eq(&v.order, ids)) {
            let walk = s.cached_visible_positions_for(ids).map_or(Membership::Visible, Membership::Selected);
            self.visible = Some(Visible { library, selection, order: ids.clone(), walk, next: 0, count: 0, done: false });
        }
        let v = self.visible.as_mut()?;
        if !v.done {
            let (length, budget) = match &v.walk {
                Membership::Selected(_) => (selected.len(), RECORDS_PER_PASS),
                Membership::Visible => (ids.len(), VISIBLE_PER_PASS),
            };
            let end = if length <= SMALL { length } else { (v.next + budget).min(length) };
            v.count += match &v.walk {
                Membership::Selected(map) => selected[v.next..end].iter().filter(|id| map.contains_key(id)).count(),
                Membership::Visible => ids[v.next..end].iter().filter(|id| selected.contains(id)).count(),
            };
            v.next = end;
            // Only all exact selected IDs is a universal upper bound. Don't
            // assume a companion cannot be displayed in a special source.
            v.done = v.next == length || v.count == selected.len();
        }
        v.done.then_some(v.count)
    }

    pub(super) fn text(&mut self, s: &Session, ctx: &egui::Context, ids: &Arc<[PhotoId]>, counted: &str) -> String {
        let n = s.selection.ids.len();
        if n == 0 {
            *self = Self::default();
            return counted.to_owned();
        }
        let records = self.records(s);
        let visible = self.visible(s, ids);
        let Some(visible) = visible.filter(|_| records.next == n) else {
            ctx.request_repaint_after(Duration::from_millis(16));
            return crate::i18n::tr_format!("Counting selection… · {counted}", counted = counted);
        };
        let size = size_text(records);
        if visible == n && !records.paired {
            // Keep the ordinary ungrouped header's existing wording.
            let with_size = format!("{size} · {counted}");
            return crate::i18n::tr_format!("{sel_n} selected · {counted}", sel_n = n, counted = with_size);
        }
        if visible == 0 {
            let hidden = hidden_text(n, records.hidden_originals == n);
            return format!("{hidden} · {size} · {counted}");
        }
        let selected = if visible == 1 {
            crate::i18n::tr("1 exposure selected").to_owned()
        } else {
            crate::i18n::tr_format!("{n} exposures selected", n = visible)
        };
        let record_text = if n == 1 { crate::i18n::tr("1 record").to_owned() } else { crate::i18n::tr_format!("{n} records", n = n) };
        format!("{selected} · {record_text} · {size} · {counted}")
    }
}

fn hidden_text(n: usize, originals: bool) -> String {
    match (n, originals) {
        (1, true) => crate::i18n::tr("1 hidden original selected").to_owned(),
        (1, false) => crate::i18n::tr("1 hidden record selected").to_owned(),
        (_, true) => crate::i18n::tr_format!("{n} hidden originals selected", n = n),
        (_, false) => crate::i18n::tr_format!("{n} hidden records selected", n = n),
    }
}

fn size_text(r: Records) -> String {
    let bytes = r.bytes;
    let unknown = r.unknown;
    let size = if bytes >= 1 << 30 {
        format!("{:.1} GiB", bytes as f64 / (1u64 << 30) as f64)
    } else if bytes >= 1 << 20 {
        format!("{:.1} MiB", bytes as f64 / (1u64 << 20) as f64)
    } else {
        format!("{bytes} B")
    };
    if unknown > 0 { format!("{size} known ({unknown} sizes unknown)") } else { size }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lightcraft_engine::SelectionIds;

    #[test]
    fn cold_large_membership_walk_is_bounded_and_not_repeated() {
        let mut s = Session::new();
        let ids: Arc<[PhotoId]> = (1..=100_000).map(PhotoId).collect::<Vec<_>>().into();
        s.selection.ids = SelectionIds::from(vec![PhotoId(100_000), PhotoId(100_001)]);
        let mut cache = Cache::default();
        assert!(cache.visible(&s, &ids).is_none());
        assert_eq!(cache.visible.as_ref().unwrap().next, VISIBLE_PER_PASS);
        assert!(matches!(cache.visible.as_ref().unwrap().walk, Membership::Visible));
        for _ in 0..6 {
            let before = cache.visible.as_ref().unwrap().next;
            let _ = cache.visible(&s, &ids);
            assert!(cache.visible.as_ref().unwrap().next.saturating_sub(before) <= VISIBLE_PER_PASS);
        }
        assert_eq!(cache.visible(&s, &ids), Some(1));
        let finished = cache.visible.as_ref().unwrap().next;
        assert_eq!(finished, ids.len());
        assert_eq!(cache.visible(&s, &ids), Some(1));
        assert_eq!(cache.visible.as_ref().unwrap().next, finished);
        assert!(s.cached_visible_positions_for(&ids).is_none());
    }

    #[test]
    fn warmed_membership_index_is_reused_without_a_new_view_walk() {
        let mut s = Session::with_demo();
        let (_, ids) = s.visible_shared();
        let chosen = ids[0];
        s.selection.ids = SelectionIds::from(vec![chosen]);
        let warmed = s.visible_positions();
        let mut cache = Cache::default();
        assert_eq!(cache.visible(&s, &ids), Some(1));
        let Membership::Selected(map) = &cache.visible.as_ref().unwrap().walk else { panic!("use the existing view index") };
        assert!(Arc::ptr_eq(map, &warmed));
        assert_eq!(cache.visible.as_ref().unwrap().next, 1);
    }
}
