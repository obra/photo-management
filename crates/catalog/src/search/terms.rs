//! What each term of a search asks of a photo, and what of a photo it reads.

use lightcraft_meta::RegionKind;

use crate::columns::{TimeKey, facts, time_key};
use crate::query::{Hay, contains_lowered, has_jpeg_format, has_person, is_jpeg};
use crate::{Album, AlbumId, Aspects, Catalog, ColorLabel, Flag, MediaKind, Photo, Source};

use super::parse::Node;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Field {
    Rating,
    Flag,
    Label,
    Kind,
    Extension,
    Edited,
    Copy,
    Date,
    From,
    To,
    Last,
    Import,
    Camera,
    Lens,
    Iso,
    Aperture,
    Shutter,
    Focal,
    Film,
    FilmCamera,
    FilmLens,
    Keyword,
    Person,
    Name,
    Title,
    Caption,
    Place,
    City,
    State,
    Country,
    Folder,
    Album,
    Burst,
    Has,
}

type Row = (Field, &'static [&'static str], &'static str);

/// Every field with the names it goes by, the first of which is how we write it, and what it can be.
pub(crate) const FIELDS: &[Row] = &[
    (Field::Rating, &["rating", "stars"], "a number of stars, such as 5 or 3+"),
    (Field::Flag, &["flag"], "pick, reject or undecided"),
    (Field::Label, &["label", "color", "colour"], "a colour, the name you gave it, or none"),
    (Field::Kind, &["kind", "type"], "raw, jpeg, image or video"),
    (Field::Extension, &["ext", "extension"], "a file extension, such as nef"),
    (Field::Edited, &["edited"], "yes or no"),
    (Field::Copy, &["copy", "virtual"], "yes or no"),
    (Field::Date, &["date", "taken", "captured"], "a date such as 2016, 2016-05, 2016-05..2016-08 or last-30d"),
    (Field::From, &["from", "since"], "a date such as 2016 or 2016-05-14"),
    (Field::To, &["to", "until"], "a date such as 2016 or 2016-05-14"),
    (Field::Last, &["last"], "a number of days, weeks, months or years, such as 30d, 2w, 6m or 1y"),
    (Field::Import, &["import", "imported"], "last, the number of an import, or a date such as 2016-05 or last-7d"),
    (Field::Camera, &["camera"], "part of a camera's name"),
    (Field::Lens, &["lens"], "part of a lens's name"),
    (Field::Iso, &["iso"], "a number, such as 800, 3200+ or 100..400"),
    (Field::Aperture, &["f", "aperture"], "an f-number, such as 2.8 or 1.4..2.8"),
    (Field::Shutter, &["shutter"], "a time in seconds, such as 1/250, 2 or 1/500..1/60"),
    (Field::Focal, &["focal"], "a focal length in millimetres, such as 50 or 70..200"),
    (Field::Film, &["film", "filmstock"], "part of a film's name"),
    (Field::FilmCamera, &["filmcamera"], "part of a film camera's name"),
    (Field::FilmLens, &["filmlens"], "part of a film camera's lens's name"),
    (Field::Keyword, &["keyword", "kw"], "a keyword"),
    (Field::Person, &["person", "who"], "a person's name"),
    (Field::Name, &["name", "file"], "part of a file's name"),
    (Field::Title, &["title"], "part of a title"),
    (Field::Caption, &["caption", "description"], "part of a caption"),
    (Field::Place, &["place", "location"], "part of the name of a place, city, state or country"),
    (Field::City, &["city"], "part of a city's name"),
    (Field::State, &["state"], "part of a state's name"),
    (Field::Country, &["country"], "part of a country's name"),
    (Field::Folder, &["folder", "path"], "part of a folder's path"),
    (Field::Album, &["album"], "part of an album's name"),
    (Field::Burst, &["burst", "stack"], "how many photos the stack has, such as 10+ or 1"),
    (Field::Has, &["has"], "gps, faces, people, jpeg, heif, raw, keywords, title, caption or place"),
];

impl Field {
    fn row(self) -> Option<&'static Row> {
        FIELDS.iter().find(|(field, ..)| *field == self)
    }

    /// How we write it.
    pub(crate) fn name(self) -> &'static str {
        self.row().and_then(|(_, names, _)| names.first()).copied().unwrap_or_default()
    }

    pub(crate) fn expected(self) -> &'static str {
        self.row().map(|(.., expected)| *expected).unwrap_or_default()
    }

    /// The field that goes by `name`, in lower case.
    pub(crate) fn named(name: &str) -> Option<Field> {
        FIELDS.iter().find(|(_, names, _)| names.contains(&name)).map(|(field, ..)| *field)
    }

    /// The field a word is a term of, if it is one's.
    pub(crate) fn of_word(word: &str) -> Option<Field> {
        let (name, _) = word.strip_prefix('-').unwrap_or(word).split_once(':')?;
        Field::named(&name.to_lowercase())
    }

    /// The name of a field that `name` is most like: it starts the same, or a third of it has to be written differently at most.
    pub(crate) fn closest(name: &str) -> Option<&'static str> {
        let names = FIELDS.iter().flat_map(|(field, names, _)| names.iter().map(|n| (*field, *n)));
        let near = names.filter_map(|(field, known)| {
            let (length, typed) = (known.chars().count(), name.chars().count());
            let starts = typed > 1 && (known.starts_with(name) || (length > 2 && name.starts_with(known)));
            let distance = edits(name, known);
            (starts || distance <= length.max(typed) / 3).then_some((if starts { 0 } else { distance }, length.abs_diff(typed), field))
        });
        near.min_by_key(|(distance, length, _)| (*distance, *length)).map(|(.., field)| field.name())
    }
}

/// How many letters have to be put in, taken out, changed or swapped with the next to make one word of the other.
fn edits(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().take(64).collect(), b.chars().collect());
    let at = |row: &[usize], i: usize| row.get(i).copied().unwrap_or(usize::MAX - 1);
    let letter = |word: &[char], i: usize| i.checked_sub(1).and_then(|i| word.get(i)).copied();
    let mut before: Vec<usize> = Vec::new();
    let mut last: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut row = vec![i];
        for j in 1..=b.len() {
            let same = usize::from(letter(&a, i) != letter(&b, j));
            let mut best = (at(&last, j - 1) + same).min(at(&last, j) + 1).min(at(&row, j - 1) + 1);
            if i > 1 && j > 1 && letter(&a, i) == letter(&b, j - 1) && letter(&a, i - 1) == letter(&b, j) {
                best = best.min(at(&before, j - 2) + 1);
            }
            row.push(best);
        }
        before = std::mem::replace(&mut last, row);
    }
    at(&last, b.len())
}

/// One thing asked of a photo. Texts are in lower case ([`Term::lowered`]) when it is.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Term {
    /// Text in any of the photo's texts.
    Word(String),
    Flag(Vec<Flag>),
    /// Colours, names given to them, or "none".
    Label(Vec<String>),
    Kind(Vec<Kind>),
    Edited(bool),
    Copy(bool),
    Number(Quantity, Vec<Span>),
    Time(Clock, Vec<When>),
    /// Part of one of the texts.
    Text(TextOf, Vec<String>),
    Extension(Vec<String>),
    /// A keyword or one above it, and whether the name was in quotes ([`Hay::keyword`]).
    Keyword(Vec<(String, bool)>),
    Person(Vec<String>),
    /// Part of the name of an album the photo is in; `smart`: of a smart one too.
    Album { names: Vec<String>, smart: bool },
    /// It came with the last import.
    LastImport,
    Has(Has),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Raw,
    Image,
    Jpeg,
    Video,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Has {
    Gps,
    Faces,
    People,
    Heif,
    Keywords,
    Title,
    Caption,
    Place,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Quantity {
    Rating,
    Iso,
    Aperture,
    Focal,
    Shutter,
    /// The number of the import it came with.
    Import,
    /// How many photos its stop has.
    Burst,
}

/// Which numbers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Span {
    Is(f64),
    Over(f64),
    AtLeast(f64),
    Under(f64),
    AtMost(f64),
    Between(f64, f64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Clock {
    Captured,
    Imported,
}

/// Which times.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum When {
    /// Those that are written with this first.
    Starts(String),
    /// From one to the other; how the two were written, for the description.
    Within { first: TimeKey, last: TimeKey, from: Option<String>, to: Option<String> },
    /// The last so many of a unit ([`crate::rules::last_from`]).
    Last { n: u32, unit: &'static str },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TextOf {
    Camera,
    Lens,
    Film,
    FilmCamera,
    FilmLens,
    FileName,
    Title,
    Caption,
    Folder,
    Place,
    City,
    State,
    Country,
}

impl Quantity {
    /// How far off a number may be and still be the one asked for, as a part of it. A camera that shows 1/250 s writes
    /// 1/256 or 0.004; the next one it can be set to is a quarter further.
    fn slack(self) -> f64 {
        if self == Quantity::Shutter { 0.05 } else { 0.0 }
    }

    /// `v` as a photo keeps such a number: an f-number of 2.8 is the `f32` nearest to that.
    pub(crate) fn rounded(self, v: f64) -> f64 {
        match self {
            Quantity::Aperture | Quantity::Focal | Quantity::Shutter => f64::from(v as f32),
            Quantity::Rating | Quantity::Iso | Quantity::Import | Quantity::Burst => v,
        }
    }

    pub(crate) fn passes(self, x: f64, spans: &[Span]) -> bool {
        let (less, more) = (1.0 - self.slack(), 1.0 + self.slack());
        spans.iter().any(|span| match *span {
            Span::Is(v) if self.slack() > 0.0 => x >= v * less && x <= v * more,
            Span::Is(v) => (x - v).abs() < 1e-9,
            Span::Over(v) => x > v * more,
            Span::AtLeast(v) => x >= v * less,
            Span::Under(v) => x < v * less,
            Span::AtMost(v) => x <= v * more,
            Span::Between(low, high) => x >= low * less && x <= high * more,
        })
    }

    fn of(self, p: &Photo, cat: &Catalog) -> Option<f64> {
        let m = &p.meta;
        match self {
            Quantity::Rating => Some(p.rating.into()),
            Quantity::Iso => m.iso.filter(|v| *v != facts::NONE).map(f64::from),
            Quantity::Aperture => m.aperture.map(f64::from),
            Quantity::Focal => m.focal_mm.map(f64::from),
            Quantity::Shutter => m.shutter_seconds().map(|s| f64::from(s as f32)),
            Quantity::Import => p.ingest.filter(|v| *v != facts::NONE).map(f64::from),
            Quantity::Burst => {
                let stops = cat.stops();
                Some(stops.frames(stops.stop_of(p.id.0)?).len() as f64)
            }
        }
    }
}

impl When {
    /// The first and last time it can be, when that says it all.
    pub(crate) fn range(&self) -> Option<(TimeKey, TimeKey)> {
        match self {
            When::Starts(text) => crate::columns::time_range(text),
            When::Within { first, last, .. } => Some((*first, *last)),
            When::Last { n, unit } => {
                let from = crate::rules::last_from("inLast", &serde_json::json!({ "n": n, "unit": unit }))?;
                crate::columns::time_range(&from).map(|(first, _)| (first, TimeKey::MAX))
            }
        }
    }

    pub(crate) fn holds(&self, time: Option<&str>) -> bool {
        match self {
            When::Starts(text) => time.and_then(|t| t.get(..text.len())).is_some_and(|start| start.eq_ignore_ascii_case(text)),
            _ => self.range().is_some_and(|(first, last)| (first..=last).contains(&time_key(time))),
        }
    }
}

impl Clock {
    pub(crate) fn of(self, p: &Photo) -> Option<&str> {
        match self {
            Clock::Captured => p.captured.as_deref(),
            Clock::Imported => Some(&p.imported),
        }
    }
}

impl TextOf {
    fn texts(self, p: &Photo) -> impl Iterator<Item = &str> {
        let m = &p.meta;
        let one: &str = match self {
            TextOf::Camera => &m.camera,
            TextOf::Lens => &m.lens,
            TextOf::Film => &m.film_stock,
            TextOf::FilmCamera => &m.film_camera,
            TextOf::FilmLens => &m.film_lens,
            TextOf::FileName => &p.file_name,
            TextOf::Title => &m.title,
            TextOf::Caption => &m.caption,
            TextOf::Folder => folder(p),
            TextOf::Place => &m.location,
            TextOf::City => &m.city,
            TextOf::State => &m.state,
            TextOf::Country => &m.country,
        };
        let more: [&str; 3] = if self == TextOf::Place { [&m.city, &m.state, &m.country] } else { [""; 3] };
        std::iter::once(one).chain(more)
    }

    /// Whether one of `parts` is in one of `p`'s texts.
    pub(crate) fn has_one(self, p: &Photo, parts: &[String]) -> bool {
        self.texts(p).any(|text| parts.iter().any(|part| self.contains(text, part)))
    }

    fn contains(self, text: &str, part: &str) -> bool {
        // (a folder is written with either of the two)
        if self == TextOf::Folder && (text.contains('\\') || part.contains('\\')) {
            return contains_lowered(&text.replace('\\', "/"), &part.replace('\\', "/"));
        }
        contains_lowered(text, part)
    }
}

/// The path of the folder a photo's file is in, with the separator after it.
fn folder(p: &Photo) -> &str {
    let Source::File { path } = &p.source else { return "" };
    path.rfind(['/', '\\']).and_then(|at| path.get(..=at)).unwrap_or_default()
}

/// What `label:` asks for in `cat`: colours, and `None` for the photos without a label.
pub(crate) fn labels(names: &[String], cat: &Catalog) -> Vec<Option<ColorLabel>> {
    let colour = |name: &str| ColorLabel::ALL.into_iter().find(|l| format!("{l:?}").eq_ignore_ascii_case(name));
    let named = |name: &String| match name.as_str() {
        "none" | "unlabeled" | "unlabelled" => Some(None),
        name => colour(name).or_else(|| cat.label_from_name(name)).map(Some),
    };
    names.iter().filter_map(named).collect()
}

/// The albums of `cat` with one of `names` in their name.
pub(crate) fn albums<'a>(names: &'a [String], smart: bool, cat: &'a Catalog) -> impl Iterator<Item = &'a Album> {
    cat.albums().filter(move |a| (smart || !a.is_smart()) && names.iter().any(|name| contains_lowered(&a.name, name)))
}

fn is_heif(p: &Photo) -> bool {
    p.kind == MediaKind::Image && has_heif_format(&p.format)
}

pub(crate) fn has_heif_format(format: &str) -> bool {
    facts::is_picture(format) && !has_jpeg_format(format)
}

/// Whether a file's `name` has one of these extensions (in lower case, without the dot).
pub(crate) fn has_extension(name: &str, extensions: &[String]) -> bool {
    let extension = name.rsplit_once('.').filter(|(stem, _)| !stem.is_empty()).map_or("", |(_, ext)| ext);
    extensions.iter().any(|ext| extension.eq_ignore_ascii_case(ext) || extension.to_lowercase() == *ext)
}

/// Whether a word that isn't in what a raw has can be in the name or the format of a file beside it. The names are the
/// same but for what is after the dot, so the word has the dot in it or is part of that.
pub(crate) fn can_be_of_a_companion(word: &str) -> bool {
    word.len() <= 5 || word.contains('.')
}

impl Term {
    /// A word that is a mark, not text: `picks`.
    pub(crate) fn mark(word: &str) -> Option<Term> {
        MARKS.iter().find(|(mark, _)| *mark == word).map(|(_, make)| make())
    }

    pub(super) fn lowered(self) -> Term {
        let each = |texts: Vec<String>| texts.iter().map(|text| text.to_lowercase()).collect();
        match self {
            Term::Word(word) => Term::Word(word.to_lowercase()),
            Term::Label(names) => Term::Label(each(names)),
            Term::Text(of, parts) => Term::Text(of, each(parts)),
            Term::Extension(extensions) => Term::Extension(each(extensions)),
            Term::Keyword(names) => Term::Keyword(names.into_iter().map(|(name, quoted)| (name.to_lowercase(), quoted)).collect()),
            Term::Person(names) => Term::Person(each(names)),
            Term::Album { names, smart } => Term::Album { names: each(names), smart },
            term => term,
        }
    }

    pub(crate) fn matches(&self, p: &Photo, cat: &Catalog, hay: &Hay) -> bool {
        match self {
            Term::Word(word) => {
                let in_file = |p: &Photo| contains_lowered(&p.file_name, word) || contains_lowered(&p.format, word);
                hay.contains(word) || (can_be_of_a_companion(word) && cat.any_file(p, in_file))
            }
            Term::Flag(flags) => flags.contains(&p.flag),
            Term::Label(names) => labels(names, cat).contains(&p.label),
            Term::Kind(kinds) => kinds.iter().any(|kind| kind.is_of(p, cat)),
            Term::Edited(edited) => p.is_edited() == *edited,
            Term::Copy(copy) => p.copy_of.is_some() == *copy,
            Term::Number(quantity, spans) => quantity.of(p, cat).is_some_and(|x| quantity.passes(x, spans)),
            Term::Time(clock, whens) => whens.iter().any(|when| when.holds(clock.of(p))),
            Term::Text(TextOf::FileName, parts) => cat.any_file(p, |p| TextOf::FileName.has_one(p, parts)),
            Term::Text(of, parts) => of.has_one(p, parts),
            Term::Extension(extensions) => cat.any_file(p, |p| has_extension(&p.file_name, extensions)),
            Term::Keyword(values) => values.iter().any(|(value, quoted)| hay.keyword(value, *quoted)),
            Term::Person(names) => names.iter().any(|name| has_person(p, name)),
            Term::Album { names, smart } => albums(names, *smart, cat).any(|a| cat.album_contains(a.id, p)),
            Term::LastImport => cat.last_import().is_some_and(|last| p.ingest == Some(last)),
            Term::Has(has) => has.is_of(p, cat),
        }
    }

    /// What of a photo it reads, but for the albums' own rules ([`Term::Album`]) and what is no photo's
    /// ([`Term::reads_the_library`]).
    pub(crate) fn reads(&self) -> Aspects {
        match self {
            Term::Word(_) => Aspects::META.with(Aspects::FILE).with(Aspects::KEYWORDS).with(Aspects::KEYWORD_LIST),
            Term::Flag(_) => Aspects::FLAG,
            Term::Label(_) => Aspects::LABEL.with(Aspects::LABEL_NAME),
            Term::Kind(_) | Term::Extension(_) => Aspects::FILE,
            Term::Edited(_) => crate::listing::EDITS,
            // (neither changes while there is the photo)
            Term::Copy(_) | Term::Number(Quantity::Import, _) | Term::LastImport | Term::Time(Clock::Imported, _) => Aspects::PRESENCE,
            Term::Number(Quantity::Rating, _) => Aspects::RATING,
            Term::Number(Quantity::Burst, _) => crate::stops::READS,
            Term::Number(..) | Term::Person(_) => Aspects::META,
            Term::Time(Clock::Captured, _) => Aspects::CAPTURED,
            Term::Text(TextOf::FileName | TextOf::Folder, _) => Aspects::FILE,
            Term::Text(..) => Aspects::META.with(Aspects::GEAR),
            Term::Keyword(_) => Aspects::KEYWORDS.with(Aspects::KEYWORD_LIST),
            Term::Album { .. } => Aspects::ALBUM,
            Term::Has(_) => Aspects::META.with(Aspects::FILE).with(Aspects::KEYWORDS),
        }
    }

    pub(crate) fn depends_on_now(&self) -> bool {
        matches!(self, Term::Time(_, whens) if whens.iter().any(|when| matches!(when, When::Last { .. })))
    }
}

/// A term with nothing to say about it.
type Make = fn() -> Term;

/// The words that are marks, not text.
pub(crate) const MARKS: &[(&str, Make)] = &[
    ("picks", || Term::Flag(vec![Flag::Pick])),
    ("rejects", || Term::Flag(vec![Flag::Reject])),
    ("undecided", || Term::Flag(vec![Flag::None])),
    ("edited", || Term::Edited(true)),
    ("unedited", || Term::Edited(false)),
    ("unrated", || Term::Number(Quantity::Rating, vec![Span::Is(0.0)])),
];

impl Kind {
    fn is_of(self, p: &Photo, cat: &Catalog) -> bool {
        match self {
            Kind::Raw => p.kind == MediaKind::Raw,
            Kind::Video => p.kind == MediaKind::Video,
            Kind::Image => cat.any_file(p, |p| p.kind == MediaKind::Image),
            Kind::Jpeg => cat.any_file(p, is_jpeg),
        }
    }
}

impl Has {
    fn is_of(self, p: &Photo, cat: &Catalog) -> bool {
        let m = &p.meta;
        match self {
            Has::Gps => crate::rules::valid_gps(m.gps).is_some(),
            Has::Faces => m.regions.iter().any(|r| r.kind == RegionKind::Face),
            Has::People => !p.people().is_empty(),
            Has::Heif => cat.any_file(p, is_heif),
            Has::Keywords => !m.keywords.is_empty(),
            Has::Title => !m.title.is_empty(),
            Has::Caption => !m.caption.is_empty(),
            Has::Place => TextOf::Place.texts(p).any(|text| !text.is_empty()),
        }
    }
}

impl Node {
    pub(crate) fn matches(&self, p: &Photo, cat: &Catalog, hay: &Hay) -> bool {
        match self {
            Node::All(nodes) => nodes.iter().all(|node| node.matches(p, cat, hay)),
            Node::Any(nodes) => nodes.iter().any(|node| node.matches(p, cat, hay)),
            Node::Not(node) => !node.matches(p, cat, hay),
            Node::Term(term) => term.matches(p, cat, hay),
        }
    }

    /// As a smart album asks it: `album:` finds the albums put together by hand alone, so that no album can lead back
    /// to itself by its name. (To test a smart album there is the Album rule, which is kept from doing so.)
    pub(crate) fn in_an_album(mut self) -> Node {
        let mut next = vec![&mut self];
        while let Some(node) = next.pop() {
            match node {
                Node::All(nodes) | Node::Any(nodes) => next.extend(nodes),
                Node::Not(node) => next.push(node),
                Node::Term(Term::Album { smart, .. }) => *smart = false,
                Node::Term(_) => {}
            }
        }
        self
    }

    /// The smart albums it finds by name.
    pub(crate) fn smart_albums(&self, cat: &Catalog) -> Vec<AlbumId> {
        let named = |term: &&Term| match term {
            Term::Album { names, smart: true } => albums(names, true, cat).filter(|a| a.is_smart()).map(|a| a.id).collect(),
            _ => Vec::new(),
        };
        self.terms().iter().flat_map(named).collect()
    }
}

