//! How a search text could go on: fields, marks, and the names the library has, with how many photos have them.

use std::collections::HashMap;

use serde::Serialize;

use super::describe::{plain, shutter};
use super::parse::words;
use super::terms::{FIELDS, Field, MARKS};
use crate::columns::{Chunk, Pool, facts, parts, tag};
use crate::query::unquote;
use crate::{Catalog, ColorLabel};

/// One way to go on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Completion {
    /// What of the text it takes the place of, in bytes.
    pub start: usize,
    pub end: usize,
    /// What to put there: `camera:`, `keyword:birds`, `"NIKON D850"`.
    pub insert: String,
    /// What to show: `NIKON D850`.
    pub label: String,
    /// The field it is a value of, when the text doesn't say it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<&'static str>,
    /// How many photos of the library have it, when that is known without asking each of them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub count: Option<usize>,
}

/// A name and how many photos have it.
type Counted = (String, Option<usize>);

/// Fields whose values are offered for a word that names no field.
const NAMED: [Field; 7] = [Field::Camera, Field::Lens, Field::Keyword, Field::Person, Field::Album, Field::Place, Field::Folder];

impl Catalog {
    /// How the word of `text` that `cursor` (in bytes) stands in or after could go on, the likeliest first, `most` of
    /// them at most.
    pub fn complete_search(&self, text: &str, cursor: usize, most: usize) -> Vec<Completion> {
        let cursor = (0..=cursor.min(text.len())).rev().find(|at| text.is_char_boundary(*at)).unwrap_or(0);
        let word = words(text).find(|(start, word)| (*start..=start + word.len()).contains(&cursor));
        let (start, word) = word.unwrap_or((cursor, ""));
        let before = word.trim_start_matches(['(', '-']);
        let start = start + (word.len() - before.len());
        let end = start + if before.contains('"') { before.len() } else { before.trim_end_matches(')').len() };
        let typed = text.get(start..cursor.max(start)).unwrap_or_default();
        let end = end.max(cursor).max(start);
        let mut found = match typed.split_once(':').filter(|_| !typed.starts_with('"')) {
            Some((name, value)) => Field::named(&name.to_lowercase()).map(|field| self.values(field, value, (cursor, end))).unwrap_or_default(),
            None => self.beginnings(typed, (start, end)),
        };
        found.truncate(most);
        found
    }

    /// The values of `field` for what is typed after its colon, up to `cursor`.
    fn values(&self, field: Field, value: &str, (cursor, end): (usize, usize)) -> Vec<Completion> {
        // (the last of a list)
        let mut quoted = false;
        let comma = value.char_indices().filter(|(_, c)| {
            quoted ^= *c == '"';
            !quoted && *c == ','
        });
        let from = comma.last().map_or(0, |(at, _)| at + 1);
        let typed = value.get(from..).unwrap_or_default();
        let start = cursor.saturating_sub(typed.len());
        let found = likeliest(&unquote(typed).to_lowercase(), self.names(field, unquote(typed)));
        found.into_iter().map(|(label, count)| Completion { start, end, insert: written(&label), label, field: None, count }).collect()
    }

    /// Fields, marks and names that begin with what is typed.
    fn beginnings(&self, typed: &str, (start, end): (usize, usize)) -> Vec<Completion> {
        let typed = typed.to_lowercase();
        if typed.starts_with('"') {
            return Vec::new();
        }
        let counts = self.library_counts();
        let count = |mark: &str| match mark {
            "picks" => Some(counts.picks),
            "rejects" => Some(counts.rejects),
            "undecided" => Some(counts.total - counts.picks - counts.rejects),
            _ => None,
        };
        let marks = MARKS.iter().filter(|(mark, _)| mark.starts_with(&typed)).map(|(mark, _)| ((*mark).to_string(), count(mark)));
        let fields = FIELDS.iter().filter(|(_, names, _)| names.iter().any(|name| name.starts_with(&typed)));
        let fields = fields.map(|(field, ..)| (format!("{}:", field.name()), None));
        let mut found: Vec<Completion> =
            marks.chain(fields).map(|(label, count)| Completion { start, end, insert: label.clone(), label, field: None, count }).collect();
        if typed.is_empty() {
            return found;
        }
        let mut names: Vec<(Field, Counted)> = Vec::new();
        for field in NAMED {
            names
                .extend(self.names(field, &typed).into_iter().filter(|(name, _)| begins(&name.to_lowercase(), &typed) < 2).map(|name| (field, name)));
        }
        names.sort_by_key(|(_, (_, count))| std::cmp::Reverse(count.unwrap_or(0)));
        found.extend(names.into_iter().map(|(field, (label, count))| {
            let insert = format!("{}:{}", field.name(), written(&label));
            Completion { start, end, insert, label, field: Some(field.name()), count }
        }));
        found
    }

    /// The values of a field that the library has, or that are always there.
    fn names(&self, field: Field, typed: &str) -> Vec<Counted> {
        let columns = self.columns();
        let counted = |values: Vec<(String, usize)>| -> Vec<Counted> { values.into_iter().map(|(name, n)| (name, Some(n))).collect() };
        let fixed = |values: &[&str]| -> Vec<Counted> { values.iter().map(|v| ((*v).to_string(), None)).collect() };
        let number = |of: fn(&Chunk) -> &[u32], say: fn(u32) -> String| counted(self.common_numbers(of, say));
        match field {
            Field::Camera => counted(self.gear_counts().cameras),
            Field::Lens => counted(self.gear_counts().lenses),
            Field::Film => counted(self.gear_counts().film_stocks),
            Field::FilmCamera => counted(self.gear_counts().film_cameras),
            Field::FilmLens => counted(self.gear_counts().film_lenses),
            Field::Keyword => counted(self.keywords()),
            Field::Person => counted(self.people().into_iter().map(|p| (p.name, p.count)).collect()),
            Field::Album => self.albums().map(|a| (a.name.clone(), (!a.is_smart()).then(|| self.album_count(a.id)))).collect(),
            Field::Folder => counted(self.common_texts(&columns.pools.folder, |c| &c.folder, folder_names)),
            Field::Place => counted(self.common_texts(&columns.pools.place, |c| &c.place, |text| parts(text).collect())),
            Field::City => counted(self.common_texts(&columns.pools.place, |c| &c.place, |text| parts(text).take(1).collect())),
            Field::State => counted(self.common_texts(&columns.pools.place, |c| &c.place, |text| parts(text).skip(1).take(1).collect())),
            Field::Country => counted(self.common_texts(&columns.pools.place, |c| &c.place, |text| parts(text).skip(2).take(1).collect())),
            Field::Date | Field::From | Field::To => counted(self.dates(typed)),
            Field::Iso => number(|c| &c.facts.iso, |v| v.to_string()),
            Field::Aperture => number(|c| &c.facts.aperture, |v| f32::from_bits(v).to_string()),
            Field::Focal => number(|c| &c.facts.focal, |v| plain(f64::from((f32::from_bits(v) * 10.0).round() / 10.0))),
            Field::Shutter => number(|c| &c.facts.shutter, |v| shutter(f64::from(f32::from_bits(v)))),
            Field::Label => {
                let none = ("none".to_string(), None);
                ColorLabel::ALL.into_iter().map(|l| (self.label_name(l).to_lowercase(), None)).chain([none]).collect()
            }
            Field::Rating => fixed(&["5", "4+", "3+", "2+", "1+", "0"]),
            Field::Flag => fixed(&["pick", "reject", "undecided"]),
            Field::Kind => fixed(&["raw", "jpeg", "image", "video"]),
            Field::Edited | Field::Copy => fixed(&["yes", "no"]),
            Field::Last => fixed(&["7d", "30d", "6m", "1y"]),
            Field::Import => fixed(&["last", "last-7d", "last-30d"]),
            Field::Burst => fixed(&["1", "2+", "5+", "10+"]),
            Field::Has => fixed(&["gps", "faces", "people", "jpeg", "raw", "keywords", "title", "caption", "place"]),
            Field::Extension => counted(self.extensions()),
            Field::Name | Field::Title | Field::Caption => Vec::new(),
        }
    }

    /// The names in the texts of a pool, each with how many photos of the library have it.
    fn common_texts(&self, pool: &Pool, column: fn(&Chunk) -> &[u32], names: fn(&str) -> Vec<&str>) -> Vec<(String, usize)> {
        // (one in ten thousand photos has a text that isn't what it seems, and isn't counted)
        let (counts, _) = self.columns().count_texts(pool, column, tag::ODD_TEXT | tag::ODD_PATH);
        let mut found: HashMap<&str, usize> = HashMap::new();
        for (text, n) in pool.iter().zip(counts).filter(|(_, n)| *n > 0) {
            let mut names = names(text);
            names.sort_unstable();
            names.dedup();
            names.into_iter().for_each(|name| *found.entry(name).or_default() += n);
        }
        sorted(found.into_iter().map(|(name, n)| (name.to_string(), n)))
    }

    fn common_numbers(&self, of: fn(&Chunk) -> &[u32], say: fn(u32) -> String) -> Vec<(String, usize)> {
        let mut found: HashMap<u32, usize> = HashMap::new();
        for (chunk, i, _) in self.columns().library() {
            if let Some(v) = of(chunk).get(i).filter(|v| **v != facts::NONE) {
                *found.entry(*v).or_default() += 1;
            }
        }
        // (numbers apart in the last digit are said the same)
        let mut said: HashMap<String, usize> = HashMap::new();
        found.into_iter().for_each(|(v, n)| *said.entry(say(v)).or_default() += n);
        sorted(said.into_iter())
    }

    fn extensions(&self) -> Vec<(String, usize)> {
        let mut found: HashMap<&str, usize> = HashMap::new();
        for (chunk, i, _) in self.columns().library() {
            if let Some((_, extension)) = parts(chunk.text_of(i)).next().and_then(|name| name.rsplit_once('.')) {
                *found.entry(extension).or_default() += 1;
            }
        }
        sorted(found.into_iter().map(|(name, n)| (name.to_string(), n)))
    }

    /// The years with photos, the months of the year that is typed, the days of its month.
    fn dates(&self, typed: &str) -> Vec<(String, usize)> {
        let typed = typed.rsplit("..").next().unwrap_or_default();
        let years = self.date_groups().into_iter();
        match typed.len() {
            0..4 => years.map(|y| (y.year, y.count)).collect(),
            4..7 => years.flat_map(|y| y.months).collect(),
            _ => years.flat_map(|y| y.days).collect(),
        }
    }
}

/// The names of the folders on a path, from the last up.
fn folder_names(path: &str) -> Vec<&str> {
    path.split(['/', '\\']).filter(|name| !name.is_empty() && !name.ends_with(':')).collect()
}

fn sorted(found: impl Iterator<Item = (String, usize)>) -> Vec<(String, usize)> {
    let mut found: Vec<(String, usize)> = found.filter(|(name, _)| !name.is_empty()).collect();
    found.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    found
}

/// How well `name` goes on from what is typed (both in lower case): 0 when it starts with it, 1 when one of its words
/// does, 2 when it is somewhere in it, 3 when it isn't.
fn begins(name: &str, typed: &str) -> u8 {
    if name.starts_with(typed) {
        0
    } else if name.split(|c: char| !c.is_alphanumeric()).any(|word| word.starts_with(typed)) {
        1
    } else if name.contains(typed) {
        2
    } else {
        3
    }
}

/// The names that go on from what is typed, the ones that start with it first, in the order they came in otherwise but
/// for how many photos have them.
fn likeliest(typed: &str, names: Vec<Counted>) -> Vec<Counted> {
    let mut found: Vec<(u8, Counted)> = names
        .into_iter()
        // (a quote in a name can't be written)
        .filter(|(name, _)| !name.is_empty() && !name.contains('"'))
        .map(|name| (begins(&name.0.to_lowercase(), typed), name))
        .filter(|(how, _)| *how < 3)
        .collect();
    found.sort_by_key(|(how, (_, count))| (*how, std::cmp::Reverse(count.unwrap_or(0))));
    found.into_iter().map(|(_, name)| name).collect()
}

/// `value` as it is written after a field's colon.
fn written(value: &str) -> String {
    let plain = !value.contains(|c: char| c.is_whitespace() || matches!(c, ',' | '(' | ')'));
    if plain { value.to_string() } else { format!("\"{value}\"") }
}
