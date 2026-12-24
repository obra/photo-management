//! A list a view shows, kept up to date from what the latest ops touched.
//!
//! A [`Listing`] is a query in an order, with stacks arranged when asked. After an edit [`Listing::refresh`] asks only the
//! photos the edit touched, and only those of them whose changed facts the list reads ([`Filter::reads`],
//! [`Sort::reads`]): a flag set in a list by date that asks nothing about flags leaves the list as it is, whatever the
//! library's size. What did change is a [`ListPatch`], which whoever keeps something beside the list (its layout, its
//! selection) can apply too instead of going through the list again.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::columns::order::{insert_all, reads};
use crate::rules::{Rule, album_rule_id, missing_key};
use crate::{Album, AlbumId, Aspects, Catalog, Filter, Photo, PhotoId, RuleSet, Sort, StackId};

/// The most photos an edit may touch for a list to follow it photo by photo; past that a query is as quick.
const MAX_FOLLOWED: usize = 1024;

/// What turns a list into the one after it: some photos taken out, then some put in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ListPatch {
    /// The places of the photos taken out, in the list as it was; from the first to the last.
    pub removed: Vec<usize>,
    /// The photos put in, each with its place in the list as it becomes; from the first to the last.
    pub inserted: Vec<(usize, PhotoId)>,
}

impl ListPatch {
    pub fn is_empty(&self) -> bool {
        self.removed.is_empty() && self.inserted.is_empty()
    }

    /// Make `list`, the list as it was, the list as it is.
    pub fn apply(&self, list: &mut Vec<PhotoId>) {
        // each stretch between two photos taken out moves up at once
        let mut end = self.removed.first().copied().unwrap_or(list.len());
        for (n, at) in self.removed.iter().enumerate() {
            let next = self.removed.get(n + 1).copied().unwrap_or(list.len());
            list.copy_within((at + 1).min(next)..next, end);
            end += next.saturating_sub(at + 1);
        }
        list.truncate(end);
        insert_all(list, &self.inserted);
    }

    /// The patch for a list in which some photos moved and the others stood still. `places`: where those that moved were;
    /// `was` and `is`: they themselves, in the order they were in and the one they are in, each with how many of the
    /// others come before it. One that is where it was among the others and those left out here is left out.
    fn of_moved(places: &[usize], was: &[(usize, PhotoId)], is: &[(usize, PhotoId)]) -> ListPatch {
        let mut stay = vec![false; was.len()];
        let mut inserted = Vec::new();
        let old: HashMap<PhotoId, usize> = was.iter().enumerate().map(|(n, (_, id))| (*id, n)).collect();
        let mut last = None;
        for (n, (before, id)) in is.iter().enumerate() {
            let same = old.get(id).copied().filter(|at| was.get(*at) == Some(&(*before, *id)) && last.is_none_or(|last| *at > last));
            match same {
                Some(at) => {
                    if let Some(stay) = stay.get_mut(at) {
                        *stay = true;
                    }
                    last = same;
                }
                None => inserted.push((before + n, *id)),
            }
        }
        let removed = places.iter().zip(stay).filter(|(_, stay)| !stay).map(|(at, _)| *at).collect();
        ListPatch { removed, inserted }
    }
}

/// How [`Listing::refresh`] changed the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refreshed {
    /// Not at all.
    Same,
    /// The patch was applied.
    Patched(ListPatch),
    /// It was worked out anew: anything may have changed.
    Anew,
}

/// See the [module](self) docs.
#[derive(Clone, Debug)]
pub struct Listing {
    filter: Filter,
    sort: Sort,
    stacked: bool,
    /// The last [`Listing::refresh`] kept photos that stopped matching: some of the list may only be there for that.
    kept: bool,
    /// The catalog's when the list was right.
    revision: u64,
    /// The query's photos.
    found: Arc<Vec<PhotoId>>,
    /// …as shown, with the stacks arranged.
    shown: Arc<Vec<PhotoId>>,
}

impl Listing {
    /// The photos of `cat` that match `filter`, in `sort` order; with `stacked`, as [`Catalog::arrange_stacks`] shows them.
    pub fn of(cat: &Catalog, filter: Filter, sort: Sort, stacked: bool) -> Listing {
        let mut list = Listing { filter, sort, stacked, kept: false, revision: cat.revision, found: Arc::default(), shown: Arc::default() };
        list.work_out(cat, None);
        list
    }

    /// The photos as shown.
    pub fn photos(&self) -> &Arc<Vec<PhotoId>> {
        &self.shown
    }

    /// The photos that match, those a collapsed stack hides too, in the sort's order alone.
    pub fn found(&self) -> &Arc<Vec<PhotoId>> {
        &self.found
    }

    /// The catalog's revision the list is of.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Bring the list up to `cat` as it is now, which has to be the catalog it was made of, further along (another one is told
    /// apart only by its revisions, see [`crate::tally::AlbumTally::update`]). With `within`, a photo that is in the list stays when it
    /// stops matching the filter, as long as it matches `within` ([`Catalog::query_keeping`]).
    ///
    /// The first refresh without `within` after one with it works the list out anew, without the photos that were kept.
    ///
    /// A filter that asks about the last days ([`Filter::depends_on_clock`]) is worked out anew after every op; when time
    /// passes without one, ask for a new list.
    pub fn refresh(&mut self, cat: &Catalog, within: Option<&Filter>) -> Refreshed {
        let let_go = self.kept && within.is_none();
        if self.revision == cat.revision && !let_go {
            return Refreshed::Same;
        }
        self.kept = within.is_some();
        let followed = if let_go { None } else { self.patch(cat, within) };
        match followed {
            Some(patch) => {
                self.revision = cat.revision;
                if patch.is_empty() { Refreshed::Same } else { Refreshed::Patched(patch) }
            }
            None => {
                self.work_out(cat, within);
                Refreshed::Anew
            }
        }
    }

    fn work_out(&mut self, cat: &Catalog, within: Option<&Filter>) {
        let found = match within {
            Some(within) => cat.query_keeping(&self.filter, &self.sort, &self.found.iter().copied().collect(), within),
            None => cat.query(&self.filter, &self.sort),
        };
        self.found = Arc::new(found);
        self.shown = if self.stacked && cat.stacks().next().is_some() { Arc::new(cat.arrange_stacks(&self.found)) } else { self.found.clone() };
        self.revision = cat.revision;
    }

    /// Follow the ops since; what changed in the photos shown. `None`: they can't be followed, and nothing was changed.
    fn patch(&mut self, cat: &Catalog, within: Option<&Filter>) -> Option<ListPatch> {
        // (which of two stacks holds a photo is a question for the whole list)
        if cat.columns().odd_stacks {
            return None;
        }
        if self.filter.depends_on_clock(cat) || within.is_some_and(|w| w.depends_on_clock(cat)) {
            return None;
        }
        let reads = self.filter.reads(cat).with(self.sort.reads()).with(within.map_or(Aspects::NONE, |w| w.reads(cat)));
        let touched = cat.photos_to_ask_since(self.revision, reads).filter(|touched| touched.len() <= MAX_FOLLOWED)?;
        let restacked = if self.stacked { cat.photos_to_ask_since(self.revision, Aspects::STACK)? } else { Vec::new() };
        let mut moved: Vec<PhotoId> = touched.iter().chain(&restacked).copied().collect();
        if self.stacked {
            // what a stack shows, and where, depends on every photo of it
            let stacks: HashSet<StackId> = moved.iter().filter_map(|id| cat.stack_id_of(*id)).collect();
            moved.extend(stacks.into_iter().filter_map(|id| cat.stack(id)).flat_map(|s| s.photos.iter().copied()));
        }
        moved.sort_unstable();
        moved.dedup();
        if moved.len() > MAX_FOLLOWED {
            return None;
        }

        let found = cat.follow_patch(&self.found, &touched, &self.filter, &self.sort, within);
        if !self.stacked || (Arc::ptr_eq(&self.found, &self.shown) && cat.stacks().next().is_none()) {
            // (one list while nothing is stacked, changed once)
            if !found.is_empty() {
                self.shown = Arc::default();
                found.apply(Arc::make_mut(&mut self.found));
                self.shown = self.found.clone();
            }
            return Some(found);
        }
        if !found.is_empty() {
            if Arc::ptr_eq(&self.found, &self.shown) {
                self.shown = Arc::new(self.found.to_vec());
            }
            found.apply(Arc::make_mut(&mut self.found));
        }
        if found.is_empty() && restacked.is_empty() {
            return Some(found);
        }
        let shown = stacks_patch(&self.shown, &self.found, &moved, &Order::of(cat, &self.filter, &self.sort));
        if !shown.is_empty() {
            shown.apply(Arc::make_mut(&mut self.shown));
        }
        Some(shown)
    }
}

/// How two photos of a list are in order: by the sort, or by the Custom Order of the album shown.
struct Order<'a> {
    cat: &'a Catalog,
    sort: &'a Sort,
    rank: Option<HashMap<PhotoId, usize>>,
}

impl<'a> Order<'a> {
    fn of(cat: &'a Catalog, filter: &Filter, sort: &'a Sort) -> Self {
        Order { cat, sort, rank: cat.custom_rank(filter, sort) }
    }

    fn cmp(&self, a: &Photo, b: &Photo) -> std::cmp::Ordering {
        let Some(rank) = &self.rank else { return self.sort.order(a, b) };
        let at = |p: &Photo| rank.get(&p.id).copied().unwrap_or(usize::MAX);
        let o = at(a).cmp(&at(b)).then(a.id.cmp(&b.id));
        if self.sort.ascending { o } else { o.reverse() }
    }

    /// How many of `len` photos in this order, of which `at` gives the one at a place, come before `p`.
    fn before(&self, p: &Photo, len: usize, at: impl Fn(usize) -> Option<PhotoId>) -> usize {
        let (mut from, mut to) = (0, len);
        while from < to {
            let middle = from + (to - from) / 2;
            if at(middle).and_then(|id| self.cat.photo(id)).is_some_and(|o| self.cmp(o, p).is_lt()) {
                from = middle + 1;
            } else {
                to = middle;
            }
        }
        from
    }

    /// The place of photo `id` in `list`, which is in this order.
    fn place(&self, id: PhotoId, list: &[PhotoId]) -> Option<usize> {
        let at = self.before(self.cat.photo(id)?, list.len(), |i| list.get(i).copied());
        (list.get(at) == Some(&id)).then_some(at)
    }
}

/// Some photos, looked for in a whole list.
struct Marked<'a> {
    ids: &'a [PhotoId],
    /// A bit for each id from the first to the last of them, when those are not too far apart.
    bits: Vec<u64>,
    first: u64,
    /// How far the last is from the first.
    span: u64,
}

impl<'a> Marked<'a> {
    /// `ids`, in order.
    fn of(ids: &'a [PhotoId]) -> Self {
        let (first, last) = (ids.first().map_or(0, |id| id.0), ids.last().map_or(0, |id| id.0));
        let span = last.saturating_sub(first);
        let words = usize::try_from(span / 64 + 1).ok().filter(|words| *words <= 1 << 20);
        let mut bits = vec![0u64; words.unwrap_or(0)];
        for id in ids {
            let at = id.0.saturating_sub(first);
            if let Some(word) = usize::try_from(at / 64).ok().and_then(|word| bits.get_mut(word)) {
                *word |= 1 << (at % 64);
            }
        }
        Marked { ids, bits, first, span }
    }

    fn has(&self, id: PhotoId) -> bool {
        if self.bits.is_empty() {
            return self.ids.binary_search(&id).is_ok();
        }
        // (an id before the first is one far after the last)
        let at = id.0.wrapping_sub(self.first);
        usize::try_from(at / 64).ok().and_then(|word| self.bits.get(word)).is_some_and(|word| word >> (at % 64) & 1 != 0)
    }

    /// Their places in `list`, and they themselves with how many of the others come before each.
    fn places(&self, list: &[PhotoId]) -> (Vec<usize>, Vec<(usize, PhotoId)>) {
        const PART: usize = 64;
        let mut places = Vec::new();
        for (n, part) in list.chunks(PART).enumerate() {
            // (mostly none of them is even between the first and the last, which is quick to see of many at once)
            if part.iter().fold(false, |any, id| any | (id.0.wrapping_sub(self.first) <= self.span)) {
                places.extend(part.iter().enumerate().filter(|(_, id)| self.has(**id)).map(|(i, _)| n * PART + i));
            }
        }
        let ids = places.iter().enumerate().filter_map(|(n, at)| Some((at - n, *list.get(*at)?))).collect();
        (places, ids)
    }
}

/// What changes in `shown`, `found` as it was with the stacks arranged, when the photos `moved` (in order of ids; with one
/// photo of a stack all of them) changed, moved, came or went, and `found` is as it is now ([`Catalog::arrange_stacks`]).
fn stacks_patch(shown: &[PhotoId], found: &[PhotoId], moved: &[PhotoId], order: &Order) -> ListPatch {
    let cat = order.cat;
    let marked = Marked::of(moved);
    let mut here: Vec<(usize, PhotoId)> = moved.iter().filter_map(|id| Some((order.place(*id, found)?, *id))).collect();
    here.sort_unstable();
    // what is shown of a stack of whose photos `is_here`, in its place where the first of them is
    let part = |id: StackId, is_here: &dyn Fn(PhotoId) -> bool| -> Vec<PhotoId> {
        let Some(s) = cat.stack(id) else { return Vec::new() };
        let mut seen = HashSet::new();
        s.photos.iter().copied().filter(|p| is_here(*p) && seen.insert(*p)).take(if s.collapsed { 1 } else { usize::MAX }).collect()
    };
    let present: HashSet<PhotoId> = here.iter().map(|(_, id)| *id).collect();
    let mut placed: HashSet<StackId> = HashSet::new();
    let blocks: Vec<(usize, Vec<PhotoId>)> = here
        .iter()
        .filter_map(|(at, id)| match cat.stack_id_of(*id) {
            None => Some((*at, vec![*id])),
            Some(stack) => placed.insert(stack).then(|| (*at, part(stack, &|p| present.contains(&p)))),
        })
        .collect();

    // each goes after what is shown of the photo or the stack before it that stood still: the last photo of that
    let mut stood: HashMap<StackId, (Option<usize>, Option<PhotoId>)> = HashMap::new();
    let mut after = |at: usize| -> Option<PhotoId> {
        found.get(..at)?.iter().enumerate().rev().filter(|(_, id)| !marked.has(**id)).find_map(|(at, id)| {
            let Some(stack) = cat.stack_id_of(*id) else { return Some(*id) };
            let (first, last) = *stood.entry(stack).or_insert_with(|| {
                let places: HashMap<PhotoId, usize> =
                    cat.stack(stack).into_iter().flat_map(|s| &s.photos).filter_map(|p| Some((*p, order.place(*p, found)?))).collect();
                (places.values().min().copied(), part(stack, &|p| places.contains_key(&p)).last().copied())
            });
            // (a stack is shown where the first of its photos is)
            if first == Some(at) { last } else { None }
        })
    };
    let afters: Vec<Option<PhotoId>> = blocks.iter().map(|(at, _)| after(*at)).collect();
    let mut anchors: Vec<PhotoId> = afters.iter().flatten().copied().collect();
    anchors.sort_unstable();
    anchors.dedup();

    let (places, was) = marked.places(shown);
    let (at, found_at) = Marked::of(&anchors).places(shown);
    let anchor_place: HashMap<PhotoId, usize> = at.iter().zip(found_at).map(|(at, (_, id))| (id, *at)).collect();
    let still_before = |at: usize| at - places.partition_point(|place| *place < at);
    let is: Vec<(usize, PhotoId)> = blocks
        .into_iter()
        .zip(afters)
        .flat_map(|((_, ids), after)| {
            let before = after.and_then(|id| anchor_place.get(&id)).map_or(0, |at| still_before(*at) + 1);
            ids.into_iter().map(move |id| (before, id))
        })
        .collect();
    ListPatch::of_moved(&places, &was, &is)
}

impl Catalog {
    /// What turns the list `was` (a [`Catalog::query`] of `filter` in `sort` order, or a [`Catalog::query_keeping`]) into
    /// what the query gives now, after ops that touched only the photos `touched` (sorted by id, each once:
    /// [`Catalog::photos_to_ask_since`], or [`Catalog::touched_since`]). With `within`, a touched photo that was in the
    /// list and still matches `within` stays, as `query_keeping` would keep it. The other photos are not asked again.
    pub fn follow_patch(&self, was: &[PhotoId], touched: &[PhotoId], filter: &Filter, sort: &Sort, within: Option<&Filter>) -> ListPatch {
        if touched.is_empty() {
            return ListPatch::default();
        }
        let (places, listed) = Marked::of(touched).places(was);
        let was_listed: HashSet<PhotoId> = listed.iter().map(|(_, id)| *id).collect();
        let (prepared, within_prepared) = (filter.prepare_one(self), within.map(|w| (w, w.prepare_one(self))));
        let order = Order::of(self, filter, sort);
        let mut now: Vec<&Photo> = touched
            .iter()
            .filter_map(|id| self.photo(*id))
            .map(|p| &**p)
            .filter(|p| {
                filter.matches_in(p, self, &prepared)
                    || (was_listed.contains(&p.id) && within_prepared.as_ref().is_some_and(|(w, prepared)| w.matches_in(p, self, prepared)))
            })
            .collect();
        now.sort_by(|a, b| order.cmp(a, b));
        // the untouched photos of the list are in order: the `n`th of them, past the touched ones before it
        let untouched = |n: usize| {
            let touched = listed.partition_point(|(before, _)| *before <= n);
            was.get(n + touched).copied()
        };
        let still = was.len() - places.len();
        let is: Vec<(usize, PhotoId)> = now.into_iter().map(|p| (order.before(p, still, untouched), p.id)).collect();
        ListPatch::of_moved(&places, &listed, &is)
    }

    /// [`Catalog::follow_patch`] applied: the list as the query would give it now.
    pub fn follow(&self, was: &[PhotoId], touched: &[PhotoId], filter: &Filter, sort: &Sort, within: Option<&Filter>) -> Vec<PhotoId> {
        let mut list = was.to_vec();
        self.follow_patch(was, touched, filter, sort, within).apply(&mut list);
        list
    }
}

impl Sort {
    /// What of a photo decides its place in this order: a photo of which nothing of this changed stays where it is.
    pub fn reads(&self) -> Aspects {
        reads(self.key)
    }
}

impl Filter {
    /// What of a photo decides whether it matches: one of which nothing of this changed matches as before
    /// ([`Catalog::photos_to_ask_since`]). An album's or a rule's own reads are among them; what changes with the clock
    /// is not ([`Filter::depends_on_clock`]).
    pub fn reads(&self, cat: &Catalog) -> Aspects {
        let mut seen = HashSet::new();
        self.reads_past(cat, &mut seen)
    }

    /// [`Filter::reads`], without the smart albums `seen`, which are counted in already.
    fn reads_past(&self, cat: &Catalog, seen: &mut HashSet<AlbumId>) -> Aspects {
        let film = self.film_stock.is_some() || self.film_camera.is_some() || self.film_lens.is_some();
        let dated = self.date.is_some() || self.date_from.is_some() || self.date_to.is_some();
        let asked = [
            (self.rating_filters(), Aspects::RATING),
            (self.flag.is_some() || !self.flags.is_empty(), Aspects::FLAG),
            (self.label.is_some() || !self.labels.is_empty() || self.unlabeled, Aspects::LABEL),
            (self.kind.is_some() || self.jpeg_only || self.merged.is_some(), Aspects::FILE),
            (self.folder.is_some() || self.library_folder.is_some(), Aspects::FILE),
            (self.edited.is_some(), EDITS),
            (dated, Aspects::CAPTURED),
            (self.keyword.is_some(), Aspects::KEYWORDS),
            (self.person.is_some(), Aspects::META),
            (self.camera.is_some() || self.lens.is_some() || film, Aspects::GEAR),
        ];
        let mut all = asked.into_iter().filter(|(asks, _)| *asks).fold(Aspects::PRESENCE, |all, (_, reads)| all.with(reads));
        if let Some(field) = &self.missing {
            all = all.with(missing_reads(field));
        }
        for token in crate::query::search_tokens(&self.text) {
            all = all.with(token_reads(token));
        }
        if let Some(album) = self.album {
            all = all.with(album_reads(album, cat, seen));
        }
        if let Some(rules) = &self.rule_set {
            all = all.with(rules_read(rules, cat, seen));
        }
        all
    }

    /// Whether what matches changes with the clock, in the filter's own rules or those of a smart album it leads to.
    pub fn depends_on_clock(&self, cat: &Catalog) -> bool {
        let mut seen = HashSet::new();
        let mut next: Vec<&Filter> = vec![self];
        while let Some(f) = next.pop() {
            if f.depends_on_now() {
                return true;
            }
            next.extend(f.albums_tested().into_iter().filter(|a| seen.insert(*a)).filter_map(|a| cat.album(a)?.smart.as_deref()));
        }
        false
    }
}

/// What says whether a photo is edited: its settings, beside those its file gives it.
const EDITS: Aspects = Aspects::DEVELOP.with(Aspects::META).with(Aspects::FILE);
/// The texts a word is looked for in, and the keyword list's synonyms.
const WORDS: Aspects = Aspects::META.with(Aspects::FILE).with(Aspects::KEYWORDS).with(Aspects::KEYWORD_LIST);

fn token_reads(token: &str) -> Aspects {
    let token = token.to_lowercase();
    let Some((field, _)) = token.split_once(':').filter(|_| !token.starts_with('"')) else { return WORDS };
    match field {
        "rating" | "stars" => Aspects::RATING,
        "flag" => Aspects::FLAG,
        "label" | "color" => Aspects::LABEL,
        "type" | "kind" | "name" | "file" => Aspects::FILE,
        "edited" => EDITS,
        "date" => Aspects::CAPTURED,
        "copy" | "virtual" => Aspects::NONE,
        // (the other fields are of the metadata; no field is a word)
        _ => WORDS,
    }
}

fn missing_reads(field: &str) -> Aspects {
    match missing_key(field) {
        Some("rating") => Aspects::RATING,
        Some("flag") => Aspects::FLAG,
        Some("label") => Aspects::LABEL,
        _ => Aspects::META,
    }
}

fn album_reads(album: AlbumId, cat: &Catalog, seen: &mut HashSet<AlbumId>) -> Aspects {
    let smart = cat.album(album).filter(|_| seen.insert(album)).and_then(|a: &Album| a.smart.as_deref());
    smart.map_or(Aspects::ALBUM, |f| f.reads_past(cat, seen).with(Aspects::ALBUM))
}

fn rules_read(rules: &RuleSet, cat: &Catalog, seen: &mut HashSet<AlbumId>) -> Aspects {
    rules.rules.iter().fold(Aspects::PRESENCE, |all, rule| {
        all.with(match rule {
            Rule::Group { group } => rules_read(group, cat, seen),
            Rule::Field { field, value, .. } => match field.as_str() {
                "album" => album_rule_id(value).map_or(Aspects::ALBUM, |album| album_reads(album, cat, seen)),
                "missing" => value.as_str().map_or(Aspects::NONE, missing_reads),
                field => field_reads(field),
            },
        })
    })
}

fn field_reads(field: &str) -> Aspects {
    match field {
        "rating" => Aspects::RATING,
        "flag" => Aspects::FLAG,
        "label" => Aspects::LABEL.with(Aspects::LABEL_NAME),
        "stacked" => Aspects::STACK,
        "virtualCopy" | "importDate" => Aspects::NONE,
        "fileName" | "extension" | "filePath" | "kind" | "format" | "duration" | "sameContent" => Aspects::FILE,
        "captureDate" => Aspects::CAPTURED,
        "editDate" | "edited" | "cropped" | "treatment" | "longEdge" | "shortEdge" | "aspect" | "megapixels" => EDITS,
        "keywords" | "keywordCount" => Aspects::KEYWORDS,
        "camera" | "lens" | "filmStock" | "filmCamera" | "filmLens" => Aspects::GEAR,
        "sharpness" | "bestOfGroup" => Aspects::ANALYSIS,
        // the metadata, and what a Text rule looks through; a field nobody knows matches nothing
        _ => Aspects::META.with(Aspects::FILE),
    }
}
