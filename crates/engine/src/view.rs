//! Library view state: what the grid shows and what is selected.

use lightcraft_catalog::{AlbumId, Catalog, Filter, PhotoId, SortKey};
use serde::{Deserialize, Serialize};

/// The "My Photos" source in the left panel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "camelCase")]
pub enum LibrarySource {
    #[default]
    All,
    /// Imported in the last import session (we treat "recent" as the latest import date).
    RecentlyAdded,
    Album(AlbumId),
    RecentlyDeleted,
    /// Photos with picks.
    Picks,
    Rejects,
    NotCulled,
    /// Photos added by this archive import (not its duplicates/already-here).
    Import(u32),
    /// A folder on disk ([`crate::Session::browse`]): its files, added to the library or not.
    Folder,
    /// Photos whose original file can't be found (`library.missing`).
    Missing,
    /// A folder the library's photos were imported from ([`crate::Session::library_folder`]),
    /// and the folders inside it (`library.folders`).
    LibraryFolder,
}

/// The folder a [`LibrarySource::Folder`] view shows.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Browse {
    pub path: String,
    pub subfolders: bool,
}

/// How far back Recently Added reaches from the latest import.
pub const RECENT_DAYS: i64 = 30;

impl LibrarySource {
    /// The date the grid's headings (and `library.groups`) go by in this source when the view is sorted by `sort`; `None` = no headings.
    pub fn group_key(&self, sort: SortKey) -> Option<SortKey> {
        match self {
            LibrarySource::RecentlyDeleted => None,
            // always listed by import, whatever the sort
            LibrarySource::RecentlyAdded => Some(SortKey::ImportDate),
            _ => Some(sort),
        }
    }

    pub fn to_filter(&self, f: &Filter, cat: &Catalog) -> Filter {
        let mut f = f.clone();
        match self {
            LibrarySource::All => {}
            // everything imported in the 30 days up to the latest import (by import, newest first)
            LibrarySource::RecentlyAdded => {
                let latest = cat.photos().filter(|p| p.in_library()).map(|p| p.imported.clone()).max().unwrap_or_default();
                let from = lightcraft_catalog::stacks::iso_seconds(&latest)
                    .map(|s| lightcraft_catalog::dates::civil(s - RECENT_DAYS * 86_400))
                    .unwrap_or_else(|| latest.get(..10).unwrap_or("").to_string());
                f.imported_from = Some(from);
            }
            LibrarySource::Album(a) => f.album = Some(*a),
            LibrarySource::RecentlyDeleted => f.deleted = true,
            LibrarySource::Picks | LibrarySource::Rejects | LibrarySource::NotCulled => {
                let flag = match self {
                    LibrarySource::Picks => lightcraft_catalog::Flag::Pick,
                    LibrarySource::Rejects => lightcraft_catalog::Flag::Reject,
                    _ => lightcraft_catalog::Flag::None,
                };
                // An incompatible user filter is genuinely empty, not silently overridden.
                if f.flag.is_some_and(|existing| existing != flag) || (!f.flags.is_empty() && !f.flags.contains(&flag)) {
                    f.only_none = true;
                } else {
                    f.flag = Some(flag);
                }
            }
            LibrarySource::Import(id) => {
                // Keep the source separate from the user's forgiving grammar:
                // unmatched parentheses or quotes must not widen an import scope.
                f.source_import = Some(*id);
            }
            // the folder itself is filled in by the session (it holds the path)
            LibrarySource::Folder | LibrarySource::Missing | LibrarySource::LibraryFolder => {}
        }
        f
    }

    pub fn label(&self, cat: &Catalog) -> String {
        match self {
            LibrarySource::All => "All Photos".into(),
            LibrarySource::RecentlyAdded => "Recently Added".into(),
            LibrarySource::Album(a) => cat.album(*a).map(|a| a.name.clone()).unwrap_or_else(|| "Album".into()),
            LibrarySource::RecentlyDeleted => "Recently Deleted".into(),
            LibrarySource::Picks => "Picks".into(),
            LibrarySource::Rejects => "Rejects".into(),
            LibrarySource::NotCulled => "Not culled yet".into(),
            LibrarySource::Import(id) => format!("Import {id}"),
            LibrarySource::Folder => "Folder".into(),
            LibrarySource::LibraryFolder => "Folder".into(),
            LibrarySource::Missing => "Missing Photos".into(),
        }
    }
}

/// Counts of an explicit source account. Its flags can follow small decision
/// edits while the source membership, shown filters and stop partition stay put.
pub(crate) struct Account {
    pub revision: u64,
    pub stops_generation: u64,
    pub key: String,
    pub flags: std::collections::HashMap<PhotoId, lightcraft_catalog::Flag>,
    pub photos: usize,
    pub stacks: usize,
    pub picked: usize,
    pub rejected: usize,
    pub hidden: usize,
    pub companions: usize,
    /// Distinct catalog file paths represented by the source and its folded companions.
    /// Virtual copies of a path and demo scenes do not invent another original.
    pub original_files: usize,
}

impl Account {
    pub fn add_flag(&mut self, flag: lightcraft_catalog::Flag) {
        self.picked += usize::from(flag == lightcraft_catalog::Flag::Pick);
        self.rejected += usize::from(flag == lightcraft_catalog::Flag::Reject);
    }
    pub fn remove_flag(&mut self, flag: lightcraft_catalog::Flag) {
        self.picked = self.picked.saturating_sub(usize::from(flag == lightcraft_catalog::Flag::Pick));
        self.rejected = self.rejected.saturating_sub(usize::from(flag == lightcraft_catalog::Flag::Reject));
    }
    pub fn value(&self) -> serde_json::Value {
        serde_json::json!({
            "photos": self.photos, "stacks": self.stacks, "picked": self.picked, "rejected": self.rejected,
            "undecided": self.photos.saturating_sub(self.picked + self.rejected), "hiddenByFilters": self.hidden,
            "companionsFolded": self.companions, "originalFiles": self.original_files,
            // The run module supplies this on integration; null is not a count.
            "skippedInRun": serde_json::Value::Null
        })
    }
}

/// View-only folding of catalog stops. The legacy manual Stack arrangement is
/// still applied upstream; this state also supports automatic multi-frame stops.
#[derive(Clone, Default)]
pub(crate) struct StopFolds {
    pub library: u64,
    pub collapsed: std::collections::HashSet<PhotoId>,
    /// Explicit collapse overrides for manually made stacks, keyed by first stop frame.
    pub manual: std::collections::HashMap<PhotoId, bool>,
    pub revision: u64,
    pub key: Option<(u64, u64, u64)>,
    pub ids: std::sync::Arc<[PhotoId]>,
    pub generation: u64,
    pub content_key: (u64, u64),
    pub content_generation: u64,
    pub layout_key: (u64, u64),
    pub layout_generation: u64,
    pub active: bool,
}

/// Ordered, unique photo IDs with constant-time membership. The representation is
/// private: neither order nor lookup can be mutated without advancing its generation.
#[derive(Clone, Default)]
pub struct SelectionIds(std::sync::Arc<SelectionData>);

#[derive(Clone, Default)]
struct SelectionData {
    ordered: Vec<PhotoId>,
    members: std::collections::HashSet<PhotoId>,
    generation: u64,
}

static NEXT_SELECTION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn new_selection_generation() -> u64 {
    NEXT_SELECTION.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl SelectionIds {
    pub fn generation(&self) -> u64 {
        self.0.generation
    }
    pub fn as_slice(&self) -> &[PhotoId] {
        &self.0.ordered
    }
    pub fn contains(&self, id: &PhotoId) -> bool {
        self.0.members.contains(id)
    }
    pub fn push(&mut self, id: PhotoId) {
        if self.contains(&id) {
            return;
        }
        let data = std::sync::Arc::make_mut(&mut self.0);
        data.ordered.push(id);
        data.members.insert(id);
        data.generation = new_selection_generation();
    }
    pub fn remove(&mut self, at: usize) -> PhotoId {
        let data = std::sync::Arc::make_mut(&mut self.0);
        let id = data.ordered.remove(at);
        data.members.remove(&id);
        data.generation = new_selection_generation();
        id
    }
    pub fn clear(&mut self) {
        if !self.is_empty() {
            *self = Self::default();
        }
    }
    pub fn retain(&mut self, mut keep: impl FnMut(&PhotoId) -> bool) {
        let kept: Vec<_> = self.iter().copied().filter(|id| keep(id)).collect();
        if kept.len() != self.len() {
            *self = kept.into();
        }
    }
}

impl From<Vec<PhotoId>> for SelectionIds {
    fn from(mut ordered: Vec<PhotoId>) -> Self {
        if ordered.is_empty() {
            return Self::default();
        }
        let mut members = std::collections::HashSet::with_capacity(ordered.len());
        ordered.retain(|id| members.insert(*id));
        Self(std::sync::Arc::new(SelectionData { ordered, members, generation: new_selection_generation() }))
    }
}

impl FromIterator<PhotoId> for SelectionIds {
    fn from_iter<T: IntoIterator<Item = PhotoId>>(iter: T) -> Self {
        iter.into_iter().collect::<Vec<_>>().into()
    }
}

impl Extend<PhotoId> for SelectionIds {
    fn extend<T: IntoIterator<Item = PhotoId>>(&mut self, iter: T) {
        let incoming: Vec<_> = iter.into_iter().filter(|id| !self.contains(id)).collect();
        if incoming.is_empty() {
            return;
        }
        let data = std::sync::Arc::make_mut(&mut self.0);
        for id in incoming {
            if data.members.insert(id) {
                data.ordered.push(id);
            }
        }
        data.generation = new_selection_generation();
    }
}

impl std::ops::Deref for SelectionIds {
    type Target = [PhotoId];
    fn deref(&self) -> &Self::Target {
        self.as_slice()
    }
}

impl<'a> IntoIterator for &'a SelectionIds {
    type Item = &'a PhotoId;
    type IntoIter = std::slice::Iter<'a, PhotoId>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl IntoIterator for SelectionIds {
    type Item = PhotoId;
    type IntoIter = std::vec::IntoIter<PhotoId>;
    fn into_iter(self) -> Self::IntoIter {
        match std::sync::Arc::try_unwrap(self.0) {
            Ok(data) => data.ordered.into_iter(),
            Err(shared) => shared.ordered.clone().into_iter(),
        }
    }
}

impl std::fmt::Debug for SelectionIds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(self.as_slice(), f)
    }
}

impl PartialEq for SelectionIds {
    fn eq(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.0, &other.0) || self.as_slice() == other.as_slice()
    }
}
impl Eq for SelectionIds {}
impl PartialEq<Vec<PhotoId>> for SelectionIds {
    fn eq(&self, other: &Vec<PhotoId>) -> bool {
        self.as_slice() == other.as_slice()
    }
}
impl PartialEq<SelectionIds> for Vec<PhotoId> {
    fn eq(&self, other: &SelectionIds) -> bool {
        self.as_slice() == other.as_slice()
    }
}
impl PartialEq<[PhotoId]> for SelectionIds {
    fn eq(&self, other: &[PhotoId]) -> bool {
        self.as_slice() == other
    }
}
impl<const N: usize> PartialEq<[PhotoId; N]> for SelectionIds {
    fn eq(&self, other: &[PhotoId; N]) -> bool {
        self.as_slice() == other
    }
}
impl AsRef<[PhotoId]> for SelectionIds {
    fn as_ref(&self) -> &[PhotoId] {
        self.as_slice()
    }
}
impl std::hash::Hash for SelectionIds {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::hash::Hash::hash(self.as_slice(), state);
    }
}
impl Serialize for SelectionIds {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.as_slice().serialize(serializer)
    }
}
impl<'de> Deserialize<'de> for SelectionIds {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Vec::<PhotoId>::deserialize(deserializer).map(Self::from)
    }
}

/// Selected photos (ordered) and the active (most-selected) one.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Selection {
    pub ids: SelectionIds,
    pub active: Option<PhotoId>,
}

/// How a photo relates to the selection: what every view draws (grid cell, filmstrip cell…).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectionState {
    NotSelected,
    /// Selected, but not the photo the loupe and panels act on.
    Selected,
    /// The most-selected photo.
    Active,
}

impl Selection {
    /// What views draw for `id`: active, selected or neither (one answer for grid, filmstrip, …).
    pub fn state_of(&self, id: PhotoId) -> SelectionState {
        if self.active == Some(id) {
            SelectionState::Active
        } else if self.contains(id) {
            SelectionState::Selected
        } else {
            SelectionState::NotSelected
        }
    }
    pub fn new(ids: Vec<PhotoId>, active: Option<PhotoId>) -> Self {
        Self { ids: ids.into(), active }
    }
    pub fn single(id: PhotoId) -> Selection {
        Selection::new(vec![id], Some(id))
    }
    pub fn contains(&self, id: PhotoId) -> bool {
        self.ids.contains(&id)
    }
    pub fn toggle(&mut self, id: PhotoId) {
        if self.ids.contains(&id)
            && let Some(i) = self.ids.iter().position(|x| *x == id)
        {
            self.ids.remove(i);
            if self.active == Some(id) {
                self.active = self.ids.last().copied();
            }
        } else {
            self.ids.push(id);
            self.active = Some(id);
        }
    }
    /// Shift-click: select the range between the active photo and `id` in `order`.
    pub fn extend_to(&mut self, id: PhotoId, order: &[PhotoId]) {
        let anchor = self.active.unwrap_or(id);
        let (Some(a), Some(b)) = (order.iter().position(|x| *x == anchor), order.iter().position(|x| *x == id)) else {
            *self = Selection::single(id);
            return;
        };
        let (lo, hi) = (a.min(b), a.max(b));
        self.ids.extend(order[lo..=hi].iter().copied());
        self.active = Some(id);
    }
}

/// One active filter, shown as a removable chip above the grid.
#[derive(Clone, Debug, PartialEq)]
pub struct FilterChip {
    pub label: String,
    /// `library.filter` patch that clears just this filter.
    pub clear: serde_json::Value,
}

/// The chips for every constraint in the filter bar / search / sidebar (not the source itself).
pub fn filter_chips(f: &Filter, cat: &Catalog) -> Vec<FilterChip> {
    use lightcraft_catalog::{MediaKind, RatingOp};
    use serde_json::{Value::Null, json};
    let mut v = Vec::new();
    let mut add = |label: String, clear: serde_json::Value| v.push(FilterChip { label, clear });
    if !f.text.trim().is_empty() {
        add(format!("Search: “{}”", f.text.trim()), json!({"text": ""}));
    }
    if f.rating_filters() {
        let op = match f.rating_op {
            RatingOp::AtLeast => "≥",
            RatingOp::Exactly => "=",
            RatingOp::AtMost => "≤",
        };
        // "= 0" and "≤ 0" are the unrated photos; clearing the chip takes the operator back too
        let label = if f.rating == 0 { "Unrated".to_string() } else { format!("Rating {op} {}★", f.rating) };
        add(label, json!({"rating": 0, "ratingOp": "atLeast"}));
    }
    if let Some(shown) = f.flags_shown() {
        let name = |fl: &lightcraft_catalog::Flag| format!("{fl:?}").to_lowercase();
        let or = |fls: &[lightcraft_catalog::Flag]| fls.iter().map(name).collect::<Vec<_>>().join(" or ");
        // empty: `flag` and `flags` exclude each other, so name both constraints
        let names = if shown.is_empty() {
            // parenthesised when plural, so "pick and reject or none" cannot read as "(pick and reject) or none"
            let plural = if f.flags.len() > 1 { format!("({})", or(&f.flags)) } else { or(&f.flags) };
            format!("{} and {plural}", f.flag.as_ref().map(name).unwrap_or_default())
        } else {
            or(&shown)
        };
        add(format!("Flag: {names}"), json!({"flag": Null, "flags": []}));
    }
    if let Some(shown) = f.labels_shown() {
        // the colours, then "No label" when the photos without one pass too
        let or = |ls: &[lightcraft_catalog::ColorLabel], none: bool| {
            ls.iter().map(|l| cat.label_name(*l)).chain(none.then(|| "No label".to_string())).collect::<Vec<_>>().join(" or ")
        };
        // empty and no unlabeled photos: `label` and `labels` exclude each other, so name both constraints
        let names = if shown.is_empty() && !f.unlabeled_shown() {
            // parenthesised when plural, so "Red and Yellow or Green" cannot read as "(Red and Yellow) or Green"
            let plural =
                if f.labels.len() + usize::from(f.unlabeled) > 1 { format!("({})", or(&f.labels, f.unlabeled)) } else { or(&f.labels, f.unlabeled) };
            format!("{} and {plural}", f.label.map(|l| cat.label_name(l)).unwrap_or_default())
        } else {
            or(&shown, f.unlabeled_shown())
        };
        add(format!("Label: {names}"), json!({"label": Null, "labels": [], "unlabeled": false}));
    }
    // JPEG is already a subset of Photos. Clearing a separate Photos chip
    // would reset the file type as well.
    if let Some(k) = f.kind
        && (!f.jpeg_only || k != MediaKind::Image)
    {
        let n = match k {
            MediaKind::Image => "Photos",
            MediaKind::Raw => "Raw",
            MediaKind::Video => "Videos",
        };
        add(format!("Type: {n}"), json!({"kind": Null}));
    }
    if f.jpeg_only {
        add("Type: JPEG".into(), json!({"jpegOnly": false}));
    }
    if let Some(m) = &f.merged {
        let n = match m.as_str() {
            "hdr" => "HDR",
            "panorama" => "Panoramas",
            "hdrPanorama" => "HDR panoramas",
            _ => "Merged",
        };
        add(format!("Type: {n}"), json!({"merged": Null}));
    }
    if let Some(e) = f.edited {
        add(if e { "Edited".into() } else { "Unedited".into() }, json!({"edited": Null}));
    }
    if let Some(c) = f.virtual_copy {
        add(if c { "Virtual copies".into() } else { "Originals".into() }, json!({"virtualCopy": Null}));
    }
    if let Some(field) = &f.missing
        && let Some(label) = lightcraft_catalog::rules::choice_label("missing", field)
    {
        add(format!("Missing {label}"), json!({"missing": Null}));
    }
    for (name, key, val) in [
        ("Camera", "camera", &f.camera),
        ("Lens", "lens", &f.lens),
        ("Film stock", "filmStock", &f.film_stock),
        ("Film camera", "filmCamera", &f.film_camera),
        ("Film lens", "filmLens", &f.film_lens),
        ("Keyword", "keyword", &f.keyword),
        ("Person", "person", &f.person),
    ] {
        if let Some(x) = val {
            add(format!("{name}: {x}"), json!({key: Null}));
        }
    }
    if let Some(d) = &f.date {
        add(format!("Date: {}", date_label(d)), json!({"date": Null}));
    }
    if let Some(d) = f.library_folder.as_deref().filter(|d| !d.trim().is_empty()) {
        // the last two names, so two folders called "Pictures" are told apart
        let name = lightcraft_catalog::folders::folder_label(d);
        add(format!("Folder: {name}"), json!({"libraryFolder": Null}));
    }
    if let Some(d) = &f.imported {
        add(format!("Imported: {}", date_label(d)), json!({"imported": Null}));
    }
    match (&f.date_from, &f.date_to) {
        (Some(a), Some(b)) => add(format!("Captured {a} – {b}"), json!({"dateFrom": Null, "dateTo": Null})),
        (Some(a), None) => add(format!("Captured from {a}"), json!({"dateFrom": Null})),
        (None, Some(b)) => add(format!("Captured until {b}"), json!({"dateTo": Null})),
        _ => {}
    }
    if let Some(rs) = f.rule_set.as_ref().filter(|r| !r.rules.is_empty()) {
        add(format!("Rules: {}", rs.describe_with(cat)), json!({"ruleSet": Null}));
    }
    if f.only_none || !f.only.is_empty() {
        let n = if f.only_none { 0 } else { f.only.len() };
        add(format!("Only {n} photos"), json!({"only": [], "onlyNone": false}));
    }
    v
}

/// `2026-01-16` → "January 16, 2026"; `2026-01` → "January 2026"; anything else as is.
fn date_label(d: &str) -> String {
    const MONTHS: [&str; 12] =
        ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    let parts: Vec<&str> = d.split('-').collect();
    let month = parts.get(1).and_then(|m| m.parse::<usize>().ok()).filter(|m| (1..=12).contains(m)).map(|m| MONTHS[m - 1]);
    match (parts.as_slice(), month) {
        ([y, _, day], Some(m)) => format!("{m} {}, {y}", day.trim_start_matches('0')),
        ([y, _], Some(m)) => format!("{m} {y}"),
        _ => d.to_string(),
    }
}

#[cfg(test)]
mod selection_state_tests {
    use super::*;
    use lightcraft_catalog::PhotoId;

    #[test]
    fn select_all_marks_the_others_selected_and_one_active() {
        let ids: Vec<PhotoId> = (1..=3).map(PhotoId).collect();
        let s = Selection { ids: ids.clone().into(), active: Some(ids[0]) };
        assert_eq!(s.state_of(ids[0]), SelectionState::Active);
        assert_eq!(s.state_of(ids[1]), SelectionState::Selected);
        assert_eq!(s.state_of(PhotoId(9)), SelectionState::NotSelected);
    }
}

#[cfg(test)]
mod indexed_selection_tests {
    use super::*;

    #[test]
    fn ordered_membership_generation_and_wire_shape() {
        let a = PhotoId(1);
        let b = PhotoId(2);
        let c = PhotoId(3);
        let mut selected = Selection::new(vec![b, a, b], Some(a));
        assert_eq!(selected.ids, vec![b, a]);
        assert!(selected.contains(a));
        assert!(!selected.contains(c));
        let old = selected.clone();
        let generation = selected.ids.generation();
        selected.ids.push(a);
        assert_eq!(selected.ids.generation(), generation, "duplicate does not alter a selection");
        selected.toggle(c);
        assert_ne!(selected.ids.generation(), generation);
        assert_eq!(selected.ids, vec![b, a, c]);
        assert_eq!(old.ids, vec![b, a], "an earlier selection snapshot keeps its membership");
        assert!(!old.contains(c));
        selected.toggle(a);
        assert_eq!(selected.ids, vec![b, c]);
        assert!(!selected.contains(a));
        let wire = serde_json::to_value(&selected).unwrap();
        assert_eq!(wire, serde_json::json!({"ids":[2,3],"active":3}), "no lookup or generation stored on wire");
        let decoded: Selection = serde_json::from_value(wire).unwrap();
        assert_eq!(decoded, selected);
        assert!(decoded.contains(b));
    }
}

#[cfg(test)]
mod shell_source_tests {
    use super::*;
    use crate::Session;
    use lightcraft_catalog::{Flag, Op, Photo, Source};
    use serde_json::json;
    #[test]
    fn import_and_decision_sources_do_not_replace_the_users_filter() {
        let mut s = Session::new();
        for (i, name, flag, ingest) in [(1, "red.jpg", Flag::Reject, 7), (2, "red-two.jpg", Flag::None, 7), (3, "blue.jpg", Flag::Pick, 8)] {
            let mut p = Photo::new(PhotoId(i), Source::Demo { scene: 0 }, name, "JPEG", 48, 32, "then");
            p.flag = flag;
            p.ingest = Some(ingest);
            s.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
        }
        s.execute("library.filter", &json!({"text":"red"})).unwrap();
        s.execute("library.source", &json!({"kind":"rejects"})).unwrap();
        assert_eq!(s.filter.text, "red");
        assert_eq!(s.visible(), &[PhotoId(1)]);
        s.execute("library.source", &json!({"kind":"notCulled"})).unwrap();
        assert_eq!(s.filter.text, "red");
        assert_eq!(s.visible(), &[PhotoId(2)]);
        s.execute("library.source", &json!({"kind":"import","id":7})).unwrap();
        assert_eq!(s.filter.text, "red");
        assert_eq!(s.visible().len(), 2);
        s.execute("library.filter", &json!({"flag":"reject"})).unwrap();
        s.execute("library.source", &json!({"kind":"picks"})).unwrap();
        assert_eq!(s.filter.flag, Some(Flag::Reject));
        assert!(s.visible().is_empty(), "a conflicting source/filter is genuinely empty");
    }
}

/// Isolate the ordered selection's allocation/COW/lookup costs from catalog
/// and listing work. Run deliberately; no library or files are opened.
/// cargo test --release -p lightcraft-engine --lib selection_mutation_breakdown -- --ignored --nocapture
#[cfg(test)]
#[test]
#[ignore = "synthetic selection mutation benchmark"]
fn selection_mutation_breakdown() {
    use std::hint::black_box;
    use std::time::Instant;
    let n = std::env::var("BENCH_PHOTOS").ok().and_then(|s| s.parse::<u64>().ok()).unwrap_or(1_000_000).clamp(2, 1_000_000);
    let measure = |name: &str, start: Instant| println!("bench {name} {:.3}ms", start.elapsed().as_secs_f64() * 1000.0);
    let ids = (1..=n).map(PhotoId).collect();
    let start = Instant::now();
    let mut selection = Selection::new(ids, Some(PhotoId(1)));
    measure("selection_index_build", start);

    let start = Instant::now();
    for i in 0..10_000 {
        black_box(selection.contains(PhotoId(i % n + 1)));
    }
    measure("selection_contains_10000", start);
    let start = Instant::now();
    let held = selection.clone();
    measure("selection_snapshot_clone", start);
    let start = Instant::now();
    // Known index: isolates COW and ordered removal from searching for an ID.
    let removed = selection.ids.remove(0);
    measure("selection_remove_first_with_snapshot", start);
    assert!(held.contains(removed));
    assert!(!selection.contains(removed));
    let start = Instant::now();
    let removed = selection.ids.remove(0);
    measure("selection_remove_second_with_same_snapshot", start);
    assert!(held.contains(removed));
    let start = Instant::now();
    drop(held);
    measure("selection_snapshot_drop", start);

    let start = Instant::now();
    selection.ids.push(PhotoId(n + 1));
    measure("selection_append_unshared", start);
    let start = Instant::now();
    selection.toggle(PhotoId(n + 1));
    // Toggle includes finding the ordered index, distinct from known-index removal.
    measure("selection_toggle_tail_unshared", start);
    let start = Instant::now();
    selection.ids.retain(|id| id.0.is_multiple_of(2));
    measure("selection_retain_half", start);
    assert!(selection.ids.iter().all(|id| id.0.is_multiple_of(2)));
}
