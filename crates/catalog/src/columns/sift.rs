//! Which photos a [`Filter`] lets through, found column by column.
//!
//! [`Filter::matches`] says what a filter means, one photo at a time. Here the filter is taken apart into steps, each of
//! which narrows a chunk of rows at once, the cheapest first. A step that can be answered from a column is; one whose
//! answer depends on nothing but the value a column has asks one photo that has the value and remembers what it said;
//! only what is left is asked of every photo still in. Every answer that isn't a plain comparison of columns is given
//! by the same code `matches` runs, so there is one place that says what a rule means.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use super::{Chunk, Columns, NO_STACK, ROWS, Rows, TimeKey, WORDS, bits, day_of, label_tag, parts, tag, time_range};
use crate::query::{Hay, contains_lowered, has_person, in_folder, is_jpeg, merged_kind, photo_in_root, search_tokens, token_matches, unquote};
use crate::rules::{Match, Rule, album_rule_id, missing_value};
use crate::{AlbumId, Catalog, Filter, Flag, MediaKind, Photo, RuleSet, Source};

/// A question to a photo.
type Ask<'a> = Box<dyn Fn(&Photo) -> bool + 'a>;
/// The rows of a chunk that are still in, a bit each.
type Mask = [u64; WORDS];

#[derive(Clone, Copy)]
enum Time {
    Captured,
    Imported,
}

/// The column a step's answer depends on.
#[derive(Clone, Copy)]
enum By {
    /// These tags.
    Tags(u32),
    Gear,
    Keywords,
    /// The folder a file is in (rows with a file).
    Folder,
    /// The day of a time.
    Day(Time),
    /// Whether the photo is in a stack.
    Stacked,
}

impl By {
    /// The tag of a row whose value doesn't say all there is to know.
    fn odd(self) -> u32 {
        match self {
            By::Tags(_) | By::Stacked => 0,
            By::Gear | By::Keywords => tag::ODD_TEXT,
            By::Folder => tag::ODD_PATH,
            By::Day(time) => time.odd(),
        }
    }

    fn value(self, chunk: &Chunk, i: usize) -> u64 {
        let get = |column: &[u32]| column.get(i).copied().unwrap_or(0).into();
        match self {
            By::Tags(mask) => get(&chunk.tags) & u64::from(mask),
            By::Gear => get(&chunk.gear),
            By::Keywords => get(&chunk.keywords),
            By::Folder => get(&chunk.folder),
            By::Day(time) => day_of(time.column(chunk).get(i).copied().unwrap_or(0)),
            By::Stacked => u64::from(chunk.stack.get(i).is_some_and(|s| *s != NO_STACK)),
        }
    }
}

impl Time {
    fn odd(self) -> u32 {
        match self {
            Time::Captured => tag::ODD_CAPTURED,
            Time::Imported => tag::ODD_IMPORTED,
        }
    }

    fn column(self, chunk: &Chunk) -> &[TimeKey] {
        match self {
            Time::Captured => &chunk.captured,
            Time::Imported => &chunk.imported,
        }
    }
}

enum Step<'a> {
    Nothing,
    /// The tags under a mask are these.
    Tagged(u32, u32),
    /// The time is one of these, from the first to the last; an odd one is asked.
    Within(Time, TimeKey, TimeKey, Ask<'a>),
    /// These rows, from the first to the last.
    Of(Vec<u32>),
    /// The photos of an album.
    Album(Rc<Held<'a>>),
    /// What a photo with the column's value says.
    Same(By, RefCell<Known>, Ask<'a>),
    /// The word is in one of the texts of the photo, all in lower case.
    Word(Word<'a>),
    /// Something of the file name in lower case.
    Name(Box<dyn Fn(&str) -> bool + 'a>, Ask<'a>),
    /// Every photo is asked.
    Every(Ask<'a>),
    All(Vec<Step<'a>>),
    Any(Vec<Step<'a>>),
    Not(Box<Step<'a>>),
}

/// What says which photos an album holds, and what it said of the chunk last asked about: several rules, and albums that
/// test each other, can ask about the same album.
struct Held<'a> {
    step: Step<'a>,
    /// The step's, worked out once: each album of a chain can test the one before it more than once.
    cost: u8,
    said: RefCell<Said>,
}

struct Said {
    chunk: usize,
    asked: Mask,
    held: Mask,
}

struct Word<'a> {
    word: String,
    /// By the number of the gear and keywords texts: whether the word is in one of their parts.
    gear: Vec<bool>,
    keywords: Vec<bool>,
    ask: Ask<'a>,
}

/// The answers for the values met so far.
#[derive(Default)]
struct Known {
    /// Of small values, by the value.
    few: Vec<Option<bool>>,
    many: HashMap<u64, bool>,
}

impl Known {
    const FEW: usize = 1 << 20;

    fn get(&self, value: u64) -> Option<bool> {
        match usize::try_from(value) {
            Ok(at) if at < Self::FEW => self.few.get(at).copied().flatten(),
            _ => self.many.get(&value).copied(),
        }
    }

    fn put(&mut self, value: u64, answer: bool) {
        match usize::try_from(value) {
            Ok(at) if at < Self::FEW => {
                if self.few.len() <= at {
                    self.few.resize(at + 1, None);
                }
                if let Some(to) = self.few.get_mut(at) {
                    *to = Some(answer);
                }
            }
            _ => {
                self.many.insert(value, answer);
            }
        }
    }
}

impl Step<'_> {
    /// What a step costs beside others: the ones that ask photos last.
    fn cost(&self) -> u8 {
        match self {
            Step::Nothing | Step::Tagged(..) => 0,
            Step::Of(_) | Step::Within(..) => 1,
            // (a smart album asks for a whole filter: after everything that costs less)
            Step::Album(held) => held.cost,
            Step::Same(..) => 2,
            Step::Name(..) => 3,
            Step::Word(_) => 4,
            Step::Every(_) => 6,
            Step::All(steps) | Step::Any(steps) => steps.iter().map(Step::cost).max().unwrap_or(0).max(1),
            Step::Not(step) => step.cost().max(1),
        }
    }
}

/// `step` as a step of its own, answered by a photo with the same value in column `by`.
fn same<'a>(by: By, ask: impl Fn(&Photo) -> bool + 'a) -> Step<'a> {
    Step::Same(by, RefCell::default(), Box::new(ask))
}

fn every<'a>(ask: impl Fn(&Photo) -> bool + 'a) -> Step<'a> {
    Step::Every(Box::new(ask))
}

/// The steps in the order to take them.
fn cheapest_first(mut steps: Vec<Step<'_>>) -> Vec<Step<'_>> {
    steps.sort_by_key(Step::cost);
    steps
}

/// Takes filters apart into steps, and goes through the photos with them.
struct Sieve<'a> {
    cat: &'a Catalog,
    columns: &'a Columns,
    /// The albums asked about so far.
    albums: RefCell<HashMap<AlbumId, Rc<Held<'a>>>>,
}

impl<'a> Sieve<'a> {
    fn new(cat: &'a Catalog) -> Self {
        Sieve { cat, columns: cat.columns(), albums: RefCell::default() }
    }

    fn filter(&self, f: &'a Filter) -> Step<'a> {
        if f.only_none {
            return Step::Nothing;
        }
        let mut steps = self.place(f);
        steps.extend(self.marks(f));
        steps.extend(self.dates(f));
        steps.extend(self.facts(f));
        let smart = f.album.and_then(|a| self.cat.album(a)).is_some_and(crate::Album::is_smart);
        if (f.rule_set.is_some() || smart) && self.cat.keeps_written_order() {
            // smart albums that test themselves: what a photo answers can depend on what it was asked before, so it is
            // asked everything at once, in the order it always was
            let (cat, prepared) = (self.cat, f.prepare(self.cat));
            steps.push(every(move |p| f.matches_in(p, cat, &prepared)));
            return Step::All(cheapest_first(steps));
        }
        steps.extend(f.album.map(|a| self.album(a)));
        steps.extend(f.rule_set.as_ref().map(|rules| self.rules(rules)));
        steps.extend(search_tokens(&f.text).map(|t| self.token(t.to_lowercase())));
        Step::All(cheapest_first(steps))
    }

    /// Where the filter looks: in the library or among the deleted, in a folder, among some photos.
    fn place(&self, f: &'a Filter) -> Vec<Step<'a>> {
        let deleted = if f.deleted { tag::DELETED } else { 0 };
        let mut steps = vec![Step::Tagged(tag::LIVE | tag::DELETED, tag::LIVE | deleted)];
        match &f.folder {
            None if f.deleted => {}
            None => steps.push(Step::Tagged(tag::LOCAL, 0)),
            Some(dir) => {
                steps.push(Step::Tagged(tag::FILE, tag::FILE));
                steps.push(same(By::Folder, |p| matches!(&p.source, Source::File { path } if in_folder(path, dir, f.subfolders))));
            }
        }
        if let Some(root) = f.library_root() {
            steps.push(Step::Tagged(tag::LOCAL | tag::FILE, tag::FILE));
            steps.push(same(By::Folder, move |p| photo_in_root(p, &root)));
        }
        if !f.only.is_empty() {
            steps.push(Step::Of(self.rows(&f.only)));
        }
        steps
    }

    fn rows(&self, ids: &[crate::PhotoId]) -> Vec<u32> {
        let mut rows: Vec<u32> = ids.iter().filter_map(|id| self.columns.row_of(*id)).filter_map(|row| u32::try_from(row).ok()).collect();
        rows.sort_unstable();
        rows
    }

    /// The person's marks and what kind of photo it is.
    fn marks(&self, f: &'a Filter) -> Vec<Step<'a>> {
        let mut steps = Vec::new();
        if f.rating_filters() {
            steps.push(same(By::Tags(tag::RATING), |p| f.rating_passes(p.rating)));
        }
        steps.extend(f.flag.map(|flag| Step::Tagged(tag::FLAG, flag_tag(flag))));
        steps.extend(f.label.map(|l| Step::Tagged(tag::LABEL, label_tag(Some(l)))));
        steps.extend(f.kind.map(|k| Step::Tagged(tag::KIND, kind_tag(k))));
        if f.jpeg_only {
            steps.push(Step::Tagged(tag::KIND, kind_tag(MediaKind::Image)));
            steps.push(same(By::Gear, is_jpeg));
        }
        steps.extend(f.edited.map(|edited| every(move |p| p.is_edited() == edited)));
        steps.extend(f.virtual_copy.map(|copy| Step::Tagged(tag::COPY, if copy { tag::COPY } else { 0 })));
        if !f.labels.is_empty() || f.unlabeled {
            steps.push(same(By::Tags(tag::LABEL), |p| p.label.map_or(f.unlabeled, |l| f.labels.contains(&l))));
        }
        if !f.flags.is_empty() {
            steps.push(same(By::Tags(tag::FLAG), |p| f.flags.contains(&p.flag)));
        }
        steps
    }

    fn dates(&self, f: &'a Filter) -> Vec<Step<'a>> {
        let mut steps = Vec::new();
        // (a photo without a time has key 0, before every range)
        let mut within = |time, range: Option<(TimeKey, TimeKey)>, ask: Ask<'a>| {
            steps.push(match range {
                Some((first, last)) => Step::Within(time, first, last, ask),
                None => Step::Every(ask),
            });
        };
        if let Some(d) = &f.date {
            within(Time::Captured, time_range(d), Box::new(|p| f.captured_on(p)));
        }
        if let Some(from) = &f.date_from {
            within(Time::Captured, time_range(from).map(|(first, _)| (first, TimeKey::MAX)), Box::new(|p| f.captured_from(p)));
        }
        if let Some(to) = &f.date_to {
            within(Time::Captured, time_range(to).map(|(_, last)| (1, last)), Box::new(|p| f.captured_until(p)));
        }
        if let Some(d) = &f.imported {
            within(Time::Imported, time_range(d), Box::new(|p| p.imported.starts_with(d.as_str())));
        }
        if let Some(from) = &f.imported_from {
            let range = time_range(from).map(|(first, _)| (first, TimeKey::MAX));
            within(Time::Imported, range, Box::new(|p| p.imported.as_str() >= from.as_str()));
        }
        steps
    }

    /// What the photo was taken with, its keywords, its people.
    fn facts(&self, f: &'a Filter) -> Vec<Step<'a>> {
        let mut steps = Vec::new();
        if let Some(lens) = f.lens_lowered() {
            steps.push(same(By::Gear, move |p| contains_lowered(&p.meta.lens, &lens)));
        }
        let film: [fn(&Photo) -> &str; 3] = [|p| &p.meta.film_stock, |p| &p.meta.film_camera, |p| &p.meta.film_lens];
        for (want, have) in f.film_lowered().into_iter().zip(film) {
            steps.extend(want.map(|want| same(By::Gear, move |p| contains_lowered(have(p), &want))));
        }
        if let Some(camera) = &f.camera {
            steps.push(same(By::Gear, |p| p.meta.camera.eq_ignore_ascii_case(camera)));
        }
        if let Some(k) = &f.keyword {
            steps.push(same(By::Keywords, |p| p.meta.keywords.iter().any(|x| crate::keywords::is_under(x, k))));
        }
        if let Some(key) = &f.missing {
            steps.push(missing(key, |p| missing_value(p, key) == Some(true)));
        }
        if let Some(name) = &f.person {
            steps.push(Step::Tagged(tag::PEOPLE, tag::PEOPLE));
            steps.push(every(|p| has_person(p, name)));
        }
        if let Some(want) = &f.merged {
            let is = move |name: &str| merged_kind(name).is_some_and(|k| want == "any" || want == k);
            steps.push(Step::Name(Box::new(is), Box::new(move |p| is(&p.file_name))));
        }
        steps
    }

    /// The photos [`Catalog::album_contains`] finds in an album. Not to be asked while smart albums test themselves
    /// ([`Catalog::keeps_written_order`]).
    fn album(&self, id: AlbumId) -> Step<'a> {
        if let Some(held) = self.albums.borrow().get(&id) {
            return Step::Album(held.clone());
        }
        let step = match self.cat.album(id) {
            None => return Step::Nothing,
            Some(crate::Album { smart: Some(f), .. }) => Step::All(vec![Step::Tagged(tag::DELETED, 0), self.filter(f)]),
            Some(a) => Step::Of(self.rows(&a.photos)),
        };
        let cost = step.cost().max(1);
        let held = Rc::new(Held { step, cost, said: RefCell::new(Said { chunk: usize::MAX, asked: [0; WORDS], held: [0; WORDS] }) });
        self.albums.borrow_mut().insert(id, held.clone());
        Step::Album(held)
    }

    fn rules(&self, rules: &'a RuleSet) -> Step<'a> {
        if rules.rules.is_empty() {
            return if rules.mode == Match::Any { Step::Nothing } else { Step::All(Vec::new()) };
        }
        let steps = cheapest_first(rules.rules.iter().map(|r| self.rule(r)).collect());
        match rules.mode {
            Match::All => Step::All(steps),
            Match::Any => Step::Any(steps),
            Match::None => Step::Not(Box::new(Step::Any(steps))),
        }
    }

    fn rule(&self, rule: &'a Rule) -> Step<'a> {
        let (field, op, value) = match rule {
            Rule::Group { group } => return self.rules(group),
            Rule::Field { field, op, value } => (field.as_str(), op.as_str(), value),
        };
        let cat = self.cat;
        let ask = move |p: &Photo| rule.matches(p, cat);
        match field {
            "rating" => same(By::Tags(tag::RATING), ask),
            "flag" => same(By::Tags(tag::FLAG), ask),
            "label" => same(By::Tags(tag::LABEL), ask),
            "kind" => same(By::Tags(tag::KIND), ask),
            "virtualCopy" => same(By::Tags(tag::COPY), ask),
            "stacked" => same(By::Stacked, ask),
            "camera" | "lens" | "filmStock" | "filmCamera" | "filmLens" | "format" => same(By::Gear, ask),
            "keywords" | "keywordCount" => same(By::Keywords, ask),
            "missing" => missing(value.as_str().unwrap_or_default().trim().to_lowercase().as_str(), ask),
            "captureDate" => date_rule(Time::Captured, op, value, ask),
            "importDate" => date_rule(Time::Imported, op, value, ask),
            "album" => match (album_rule_id(value), op) {
                (Some(a), "is") => self.album(a),
                (Some(a), _) => Step::Not(Box::new(self.album(a))),
                (None, _) => every(ask),
            },
            _ => every(ask),
        }
    }

    /// One word of the search text, in lower case ([`token_matches`]).
    fn token(&self, t: String) -> Step<'a> {
        let cat = self.cat;
        let known = t.split_once(':').filter(|_| !t.starts_with('"')).map(|(field, value)| (field.to_string(), value.to_string()));
        let ask = {
            let t = t.clone();
            move |p: &Photo| token_matches(p, &t, &Hay::of(p, cat))
        };
        let Some((field, value)) = known else { return self.word(unquote(&t).to_string(), Box::new(ask)) };
        match field.as_str() {
            "rating" | "stars" => same(By::Tags(tag::RATING), ask),
            "flag" => same(By::Tags(tag::FLAG), ask),
            "label" | "color" => same(By::Tags(tag::LABEL), ask),
            "type" | "kind" => same(By::Tags(tag::KIND), ask),
            "copy" | "virtual" => same(By::Tags(tag::COPY), ask),
            "camera" | "lens" | "film" | "filmstock" | "filmcamera" | "filmlens" => same(By::Gear, ask),
            "keyword" | "kw" | "-keyword" | "-kw" => same(By::Keywords, ask),
            "person" | "who" => Step::All(vec![Step::Tagged(tag::PEOPLE, tag::PEOPLE), every(ask)]),
            "iso" | "f" | "aperture" | "focal" | "edited" | "date" => every(ask),
            "name" | "file" => {
                let want = unquote(&value).to_string();
                Step::Name(Box::new(move |name| name.contains(&want)), Box::new(ask))
            }
            // no known field: the colon is part of the word, its value unquoted
            _ => self.word(format!("{field}:{}", unquote(&value)), Box::new(ask)),
        }
    }

    fn word(&self, word: String, ask: Ask<'a>) -> Step<'a> {
        if word.contains(super::SEP) {
            return Step::Every(ask);
        }
        let pools = &self.columns.pools;
        let gear = pools.gear.iter().map(|text| parts(text).any(|part| contains_lowered(part, &word))).collect();
        let synonyms = self.cat.synonym_depth() > 0;
        let keywords = pools
            .keywords
            .iter()
            .map(|text| {
                parts(text).any(|part| contains_lowered(part, &word))
                    || (synonyms && {
                        let list: Vec<String> = parts(text).map(str::to_string).collect();
                        self.cat.matches_synonym(&list, |s| contains_lowered(s, &word))
                    })
            })
            .collect();
        Step::Word(Word { word, gear, keywords, ask })
    }

    /// Take the rows out of `mask` (of chunk `at`) that don't pass `step`.
    fn narrow(&self, step: &Step<'a>, chunk: &Chunk, at: usize, mask: &mut Mask) {
        if mask.iter().all(|w| *w == 0) {
            return;
        }
        match step {
            Step::Nothing => *mask = [0; WORDS],
            Step::Tagged(tags, want) => keep(mask, &chunk.tags, |t| t & tags == *want),
            Step::Of(rows) => {
                let (first, mut of) = (at * ROWS, [0; WORDS]);
                let from = rows.partition_point(|row| (*row as usize) < first);
                for i in rows.iter().skip(from).map(|row| *row as usize - first).take_while(|i| *i < ROWS) {
                    if let Some(w) = of.get_mut(i / 64) {
                        *w |= 1 << (i % 64);
                    }
                }
                mask.iter_mut().zip(&of).for_each(|(w, of)| *w &= of);
            }
            Step::Album(held) => self.narrow_to_album(held, chunk, at, mask),
            Step::Within(time, first, last, ask) => {
                let mut odd = self.odd(chunk, mask, time.odd());
                keep(mask, time.column(chunk), |t| (*first..=*last).contains(t));
                self.ask(chunk, &mut odd, ask);
                join(mask, &odd);
            }
            Step::Same(by, known, ask) => {
                let mut odd = self.odd(chunk, mask, by.odd());
                self.ask_once_each(*by, &mut known.borrow_mut(), ask, chunk, mask);
                self.ask(chunk, &mut odd, ask);
                join(mask, &odd);
            }
            Step::Word(word) => self.narrow_to_word(word, chunk, mask),
            Step::Name(is, ask) => {
                let mut odd = self.odd(chunk, mask, tag::ODD_TEXT);
                retain(mask, |i| is(parts(chunk.text_of(i)).next().unwrap_or_default()));
                self.ask(chunk, &mut odd, ask);
                join(mask, &odd);
            }
            Step::Every(ask) => self.ask(chunk, mask, ask),
            Step::All(steps) => steps.iter().for_each(|s| self.narrow(s, chunk, at, mask)),
            Step::Any(steps) => {
                let mut passed = [0; WORDS];
                for s in steps {
                    let mut left = *mask;
                    left.iter_mut().zip(&passed).for_each(|(w, p)| *w &= !p);
                    self.narrow(s, chunk, at, &mut left);
                    join(&mut passed, &left);
                }
                *mask = passed;
            }
            Step::Not(step) => {
                let mut passed = *mask;
                self.narrow(step, chunk, at, &mut passed);
                mask.iter_mut().zip(&passed).for_each(|(w, p)| *w &= !p);
            }
        }
    }

    fn narrow_to_album(&self, album: &Held<'a>, chunk: &Chunk, at: usize, mask: &mut Mask) {
        let mut new = *mask;
        {
            let mut said = album.said.borrow_mut();
            if said.chunk != at {
                *said = Said { chunk: at, asked: [0; WORDS], held: [0; WORDS] };
            }
            new.iter_mut().zip(&said.asked).for_each(|(w, asked)| *w &= !asked);
        }
        let asked = new;
        #[cfg(test)]
        crate::rules::EVALUATED.with(|n| n.set(n.get() + asked.iter().map(|w| w.count_ones() as usize).sum::<usize>()));
        self.narrow(&album.step, chunk, at, &mut new);
        let mut said = album.said.borrow_mut();
        join(&mut said.asked, &asked);
        join(&mut said.held, &new);
        mask.iter_mut().zip(&said.held).for_each(|(w, held)| *w &= held);
    }

    /// Take the rows tagged `odd` out of `mask`: the column a step reads doesn't answer for them.
    fn odd(&self, chunk: &Chunk, mask: &mut Mask, odd: u32) -> Mask {
        let mut out = *mask;
        if odd == 0 || chunk.tags.iter().fold(0, |all, t| all | t) & odd == 0 {
            return [0; WORDS];
        }
        keep(&mut out, &chunk.tags, |t| t & odd != 0);
        mask.iter_mut().zip(&out).for_each(|(w, o)| *w &= !o);
        out
    }

    fn ask_once_each(&self, by: By, known: &mut Known, ask: &Ask, chunk: &Chunk, mask: &mut Mask) {
        // (photos beside each other mostly have the same)
        let mut last = None;
        retain(mask, |i| {
            let value = by.value(chunk, i);
            if let Some((_, answer)) = last.filter(|(v, _)| *v == value) {
                return answer;
            }
            let answer = known.get(value).unwrap_or_else(|| {
                let answer = chunk.ids.get(i).and_then(|id| self.cat.photo(*id)).is_some_and(|p| ask(p));
                known.put(value, answer);
                answer
            });
            last = Some((value, answer));
            answer
        });
    }

    fn narrow_to_word(&self, word: &Word, chunk: &Chunk, mask: &mut Mask) {
        let mut odd = self.odd(chunk, mask, tag::ODD_TEXT);
        let mut found = [0u64; WORDS];
        let mut from = 0;
        while let Some(at) = chunk.text.get(from..).and_then(|text| text.find(&word.word)) {
            let row = chunk.ends.partition_point(|end| *end as usize <= from + at);
            if let Some(w) = found.get_mut(row / 64) {
                *w |= 1 << (row % 64);
            }
            // (on to the next photo's text; the empty word is in every one)
            let Some(end) = chunk.ends.get(row).filter(|end| **end as usize > from) else { break };
            from = *end as usize;
        }
        let has = |of: &[bool], column: &[u32], i: usize| column.get(i).and_then(|n| of.get(*n as usize)).is_some_and(|has| *has);
        let own = found;
        retain(mask, |i| {
            own.get(i / 64).is_some_and(|w| w >> (i % 64) & 1 != 0) || has(&word.gear, &chunk.gear, i) || has(&word.keywords, &chunk.keywords, i)
        });
        self.ask(chunk, &mut odd, &word.ask);
        join(mask, &odd);
    }

    /// Ask the photos of the rows in `mask`, one by one.
    fn ask(&self, chunk: &Chunk, mask: &mut Mask, ask: &Ask) {
        let n: usize = mask.iter().map(|w| w.count_ones() as usize).sum();
        if n == 0 {
            return;
        }
        let (Some(first), Some(last)) = (chunk.ids.first(), chunk.ids.last()) else { return };
        if n * 8 < chunk.len() {
            retain(mask, |i| chunk.ids.get(i).and_then(|id| self.cat.photo(*id)).is_some_and(|p| ask(p)));
            return;
        }
        // most of them: the photos are walked, which is a tenth of the work of looking each one up
        let mut photos = self.cat.photos.range(*first..=*last);
        retain(mask, |i| {
            let Some(id) = chunk.ids.get(i) else { return false };
            photos.by_ref().find(|(at, _)| *at >= id).is_some_and(|(at, p)| at == id && ask(p))
        });
    }
}

/// A rule about a time (`rules::date_op`), asked with `ask`.
fn date_rule<'a>(time: Time, op: &str, value: &serde_json::Value, ask: impl Fn(&Photo) -> bool + 'a) -> Step<'a> {
    if crate::rules::asks_for_days(op, value) {
        return same(By::Day(time), ask);
    }
    let since = crate::rules::last_from(op, value).and_then(|from| time_range(&from)).map(|(first, _)| first);
    match (since, op) {
        (Some(first), "inLast") => Step::Within(time, first, TimeKey::MAX, Box::new(ask)),
        (Some(first), "notInLast") => Step::Not(Box::new(Step::Within(time, first, TimeKey::MAX, Box::new(move |p| !ask(p))))),
        _ => every(ask),
    }
}

/// A Missing Value question about `field`, asked with `ask`.
fn missing<'a>(field: &str, ask: impl Fn(&Photo) -> bool + 'a) -> Step<'a> {
    match field {
        "keywords" => same(By::Keywords, ask),
        "camera" | "lens" => same(By::Gear, ask),
        "rating" => same(By::Tags(tag::RATING), ask),
        "flag" => same(By::Tags(tag::FLAG), ask),
        "label" => same(By::Tags(tag::LABEL), ask),
        _ => every(ask),
    }
}

fn flag_tag(flag: Flag) -> u32 {
    match flag {
        Flag::None => 0,
        Flag::Pick => tag::PICK,
        Flag::Reject => tag::REJECT,
    }
}

fn kind_tag(kind: MediaKind) -> u32 {
    match kind {
        MediaKind::Image => 0,
        MediaKind::Raw => tag::RAW,
        MediaKind::Video => tag::VIDEO,
    }
}

/// Take the rows out of `mask` whose value in `column` doesn't pass.
fn keep<T>(mask: &mut Mask, column: &[T], pass: impl Fn(&T) -> bool) {
    let mut values = column.chunks(64);
    for w in mask {
        // (none past the last row)
        let values = values.next().unwrap_or_default();
        if *w != 0 {
            *w &= values.iter().enumerate().fold(0, |all, (b, v)| all | u64::from(pass(v)) << b);
        }
    }
}

/// Take the rows out of `mask` that don't pass; only those still in are asked, from the first to the last.
fn retain(mask: &mut Mask, mut pass: impl FnMut(usize) -> bool) {
    for (at, w) in mask.iter_mut().enumerate() {
        let was = *w;
        for b in bits(was) {
            if !pass(at * 64 + b) {
                *w &= !(1 << b);
            }
        }
    }
}

fn join(mask: &mut Mask, more: &Mask) {
    mask.iter_mut().zip(more).for_each(|(w, m)| *w |= m);
}

impl Catalog {
    /// The rows of the photos `filter` lets through.
    pub(crate) fn sift(&self, filter: &Filter) -> Rows {
        let sieve = Sieve::new(self);
        let step = sieve.filter(filter);
        let mut out = Vec::with_capacity(sieve.columns.chunks.len() * WORDS);
        for (at, chunk) in sieve.columns.chunks.iter().enumerate() {
            let mut mask = whole(chunk);
            sieve.narrow(&step, chunk, at, &mut mask);
            out.extend(mask);
        }
        Rows(out)
    }

    /// The rows of the photos in each of the smart albums `ids` ([`Catalog::album_photos`]), all of them in one pass: what two of
    /// them ask of the same album is asked once. `None` when they can't be asked album by album
    /// ([`Catalog::keeps_written_order`]).
    pub(crate) fn sift_albums(&self, ids: &[AlbumId]) -> Option<Vec<Rows>> {
        if self.keeps_written_order() {
            return None;
        }
        let sieve = Sieve::new(self);
        let steps: Vec<Step<'_>> = ids.iter().map(|id| Step::All(vec![Step::Tagged(tag::LIVE, tag::LIVE), sieve.album(*id)])).collect();
        let mut held = vec![Rows::default(); ids.len()];
        for (at, chunk) in sieve.columns.chunks.iter().enumerate() {
            for (rows, step) in held.iter_mut().zip(&steps) {
                let mut mask = whole(chunk);
                sieve.narrow(step, chunk, at, &mut mask);
                rows.0.extend(mask);
            }
        }
        Some(held)
    }
}

/// All rows of `chunk`.
fn whole(chunk: &Chunk) -> Mask {
    let mut mask = [u64::MAX; WORDS];
    if chunk.len() < ROWS {
        keep(&mut mask, &chunk.ids, |_| true);
    }
    mask
}
