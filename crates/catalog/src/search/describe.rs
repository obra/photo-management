//! A search in words: "Picks from 2016 taken with a Nikon D850".

use serde::Serialize;

use super::parse::{Node, Search};
use super::terms::{Clock, Has, Kind, Quantity, Span, Term, TextOf, When, labels};
use super::{Problem, Token};
use crate::columns::parts;
use crate::query::contains_lowered;
use crate::{Catalog, Flag};

/// What a search text means ([`Catalog::read_search`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Reading {
    /// The parts of the text in order, each with where it is and what it asks for.
    pub tokens: Vec<Token>,
    /// What can't be done as it is written; the search finds nothing while there is any.
    pub problems: Vec<Problem>,
    /// The whole search in words, or the first problem.
    pub description: String,
}

impl Catalog {
    /// What a search text ([`crate::Filter::text`]) means: its parts, what is wrong with it, and the whole of it in words.
    pub fn read_search(&self, text: &str) -> Reading {
        let Search { node, tokens, problems } = Search::parse(text);
        let words = Words { cat: self };
        let description = match (problems.first(), &node) {
            (Some(problem), _) => problem.to_string(),
            (None, Some(node)) => words.whole(node),
            (None, None) => "All photos".to_string(),
        };
        let tokens = tokens.into_iter().map(|(token, node)| Token { means: node.map(|n| words.alone(&n)).unwrap_or_default(), ..token });
        Reading { tokens: tokens.collect(), problems, description }
    }
}

struct Words<'a> {
    cat: &'a Catalog,
}

fn quoted(texts: &[String]) -> String {
    texts.iter().map(|t| format!("“{t}”")).collect::<Vec<_>>().join(" or ")
}

/// `a, b and c`
fn listed(mut items: Vec<String>, last: &str) -> String {
    match items.pop() {
        Some(end) if !items.is_empty() => format!("{} {last} {end}", items.join(", ")),
        end => end.unwrap_or_default(),
    }
}

/// The contrary of a phrase.
fn not(phrase: &str) -> String {
    let turned = [("without ", "with "), ("with ", "without "), ("that are not ", "that are "), ("that are ", "that are not ")];
    let turn = turned.iter().find_map(|(from, to)| Some(format!("{to}{}", phrase.strip_prefix(from)?)));
    turn.unwrap_or_else(|| format!("not {phrase}"))
}

/// `name` after "a" or "an", as it is said: an iPhone, an X-T5, a Nikon.
fn with_article(name: &str) -> String {
    let mut letters = name.chars();
    let (first, second) = (letters.next().unwrap_or(' '), letters.next().unwrap_or(' '));
    // (a letter said by its name: "ex tee five")
    let spelled = first.is_uppercase() && !second.is_lowercase() && !second.is_whitespace();
    let vowel = if spelled { "AEFHILMNORSX8".contains(first) } else { "aeiou8".contains(first.to_ascii_lowercase()) };
    format!("{} {name}", if vowel { "an" } else { "a" })
}

fn capital(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map_or_else(String::new, |first| first.to_uppercase().chain(letters).collect())
}

/// `2016`, `May 2016`, `14 May 2016`; another text as it is.
fn date(text: &str) -> String {
    let read = |text: &str| chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d").ok();
    match text.len() {
        7 => read(&format!("{text}-01")).map(|day| day.format("%B %Y").to_string()),
        10 => read(text).map(|day| day.format("%-d %B %Y").to_string()),
        _ => None,
    }
    .unwrap_or_else(|| text.replace('T', " "))
}

impl Span {
    fn say(self, say: impl Fn(f64) -> String) -> String {
        match self {
            Span::Is(v) => say(v),
            Span::Over(v) => format!("over {}", say(v)),
            Span::AtLeast(v) => format!("{} or more", say(v)),
            Span::Under(v) => format!("under {}", say(v)),
            Span::AtMost(v) => format!("{} or less", say(v)),
            Span::Between(low, high) => format!("{} to {}", say(low), say(high)),
        }
    }
}

/// `v` as it was typed: 2.8, not the nearest `f32`.
pub(super) fn plain(v: f64) -> String {
    format!("{}", v as f32)
}

/// A shutter time as cameras show it: `1/250`, `2`.
pub(super) fn shutter(seconds: f64) -> String {
    if seconds > 0.0 && seconds < 0.3 { format!("1/{}", (1.0 / seconds).round()) } else { plain((seconds * 10.0).round() / 10.0) }
}

impl Quantity {
    fn say(self, spans: &[Span]) -> String {
        let unit = |v: f64| match self {
            Quantity::Aperture => format!("f/{}", plain(v)),
            Quantity::Focal => format!("{} mm", plain(v)),
            Quantity::Shutter => format!("{} s", shutter(v)),
            _ => format!("{v}"),
        };
        let amount = listed(spans.iter().map(|span| span.say(unit)).collect(), "or");
        match (self, spans) {
            (Quantity::Rating, [Span::Is(0.0)]) => "without a rating".to_string(),
            (Quantity::Burst, [Span::Is(1.0)]) => "that are in no stack".to_string(),
            (Quantity::Rating, _) => format!("rated {amount}"),
            (Quantity::Iso, _) => format!("at ISO {amount}"),
            (Quantity::Aperture | Quantity::Focal | Quantity::Shutter, _) => format!("at {amount}"),
            (Quantity::Import, _) => format!("from import {amount}"),
            (Quantity::Burst, _) => format!("in stacks of {amount}"),
        }
    }
}

impl When {
    fn say(&self, clock: Clock) -> String {
        let imported = clock == Clock::Imported;
        let (alone, begins) = if imported { ("imported in", "imported ") } else { ("from", "") };
        match self {
            When::Starts(text) if text.is_empty() => "with a capture date".to_string(),
            When::Starts(text) => format!("{alone} {}", date(text)),
            When::Within { from: Some(from), to: Some(to), .. } if from == to => format!("{alone} {}", date(from)),
            When::Within { from: Some(from), to: Some(to), .. } => format!("{begins}from {} to {}", date(from), date(to)),
            When::Within { from: Some(from), .. } => format!("{begins}since {}", date(from)),
            When::Within { to, .. } => format!("{begins}until {}", date(to.as_deref().unwrap_or_default())),
            When::Last { n: 1, unit } => format!("{alone} the last {}", unit.trim_end_matches('s')),
            When::Last { n, unit } => format!("{alone} the last {n} {unit}"),
        }
    }
}

impl Has {
    fn say(self) -> &'static str {
        match self {
            Has::Gps => "with a place on the map",
            Has::Faces => "with faces",
            Has::People => "with people who are named",
            Has::Heif => "with a HEIF",
            Has::Keywords => "with keywords",
            Has::Title => "with a title",
            Has::Caption => "with a caption",
            Has::Place => "with the name of a place",
        }
    }
}

/// What photos are, when all that is asked of them is that.
fn noun(term: &Term) -> Option<String> {
    let flag = |flag: &Flag| match flag {
        Flag::Pick => "picks",
        Flag::Reject => "rejects",
        Flag::None => "undecided photos",
    };
    let kind = |kind: &Kind| match kind {
        Kind::Raw => "raws",
        Kind::Image => "images",
        Kind::Jpeg => "JPEGs",
        Kind::Video => "videos",
    };
    let names: Vec<&str> = match term {
        Term::Flag(flags) => flags.iter().map(flag).collect(),
        Term::Kind(kinds) => kinds.iter().map(kind).collect(),
        Term::Edited(true) => vec!["edited photos"],
        _ => return None,
    };
    Some(listed(names.into_iter().map(str::to_string).collect(), "or"))
}

impl Words<'_> {
    /// The whole of a search, as the title of what it shows.
    fn whole(&self, node: &Node) -> String {
        capital(&self.photos(node))
    }

    /// One part of it alone, as it stands on a button that takes it out.
    fn alone(&self, node: &Node) -> String {
        match node {
            Node::Term(term) => noun(term).unwrap_or_else(|| self.phrase(node)),
            _ => self.phrase(node),
        }
    }

    /// The photos a node finds: `picks from 2016`.
    fn photos(&self, node: &Node) -> String {
        match node {
            Node::Term(term) => noun(term).unwrap_or_else(|| format!("photos {}", self.phrase(node))),
            Node::Not(_) => format!("photos {}", self.phrase(node)),
            Node::Any(nodes) if nodes.iter().any(|n| self.has_noun(n)) => listed(nodes.iter().map(|n| self.photos(n)).collect(), "or"),
            Node::Any(_) => format!("photos {}", self.phrase(node)),
            Node::All(nodes) => {
                let is = nodes.iter().position(|n| matches!(n, Node::Term(term) if noun(term).is_some()));
                let who = is.and_then(|at| nodes.get(at)).map_or_else(|| "photos".to_string(), |n| self.photos(n));
                let rest: Vec<&Node> = nodes.iter().enumerate().filter(|(at, _)| Some(*at) != is).map(|(_, n)| n).collect();
                let said = self.phrases(&rest);
                // (two follow each other well: "from 2016 taken with …")
                if said.len() <= 2 { format!("{who} {}", said.join(" ")) } else { format!("{who} {}", listed(said, "and")) }
            }
        }
    }

    fn has_noun(&self, node: &Node) -> bool {
        match node {
            Node::Term(term) => noun(term).is_some(),
            Node::All(nodes) => nodes.iter().any(|n| matches!(n, Node::Term(term) if noun(term).is_some())),
            Node::Any(_) | Node::Not(_) => false,
        }
    }

    /// What is said of the photos after what they are, the words of the text in one phrase.
    fn phrases(&self, nodes: &[&Node]) -> Vec<String> {
        let word = |node: &&Node| if let Node::Term(Term::Word(word)) = node { Some(format!("“{word}”")) } else { None };
        let words: Vec<String> = nodes.iter().filter_map(word).collect();
        let others = nodes.iter().filter(|n| word(n).is_none()).map(|n| self.part(n));
        others.chain((!words.is_empty()).then(|| format!("matching {}", listed(words, "and")))).collect()
    }

    /// A phrase inside another: more than one thing in it in parentheses.
    fn part(&self, node: &Node) -> String {
        let phrase = self.phrase(node);
        if matches!(node, Node::All(_) | Node::Any(_)) { format!("({phrase})") } else { phrase }
    }

    fn phrase(&self, node: &Node) -> String {
        match node {
            Node::Term(term) => self.term(term),
            Node::Not(node) => not(&self.part(node)),
            Node::Any(nodes) => listed(nodes.iter().map(|n| self.part(n)).collect(), "or"),
            Node::All(nodes) => listed(self.phrases(&nodes.iter().collect::<Vec<_>>()), "and"),
        }
    }

    fn term(&self, term: &Term) -> String {
        match term {
            Term::Word(word) => format!("matching “{word}”"),
            Term::Flag(_) | Term::Kind(_) => {
                format!("that are {}", noun(term).unwrap_or_default().replace("undecided photos", "undecided"))
            }
            Term::Edited(edited) => format!("that are {}edited", if *edited { "" } else { "not " }),
            Term::Copy(copy) => format!("that are {}virtual copies", if *copy { "" } else { "not " }),
            Term::Label(names) => self.label(names),
            Term::Number(quantity, spans) => quantity.say(spans),
            Term::Time(clock, whens) => listed(whens.iter().map(|when| when.say(*clock)).collect(), "or"),
            Term::Text(of, texts) => self.text(*of, texts),
            Term::Extension(extensions) => format!("with the file extension {}", listed(extensions.clone(), "or")),
            Term::Keyword(names) => format!("with the keyword {}", quoted(&own(names.iter().map(|(name, _)| name)))),
            Term::Person(names) => format!("with {}", listed(own(names.iter()), "or")),
            Term::Album { names, .. } => format!("in an album called {}", quoted(names)),
            Term::LastImport => "from the last import".to_string(),
            Term::Has(has) => has.say().to_string(),
        }
    }

    fn label(&self, names: &[String]) -> String {
        let lowered: Vec<String> = names.iter().map(|name| name.to_lowercase()).collect();
        let labels = labels(&lowered, self.cat);
        if labels == [None] {
            return "without a label".to_string();
        }
        let name = |label: Option<crate::ColorLabel>| match label {
            None => "nothing".to_string(),
            Some(l) => self.cat.custom_label_name(l).map_or_else(|| format!("{l:?}").to_lowercase(), |name| format!("“{name}”")),
        };
        if labels.is_empty() {
            format!("labelled {}", quoted(names))
        } else {
            format!("labelled {}", listed(labels.into_iter().map(name).collect(), "or"))
        }
    }

    fn text(&self, of: TextOf, texts: &[String]) -> String {
        let said = quoted(texts);
        match of {
            TextOf::Camera => match self.camera(texts) {
                Some(camera) => format!("taken with {}", with_article(&camera)),
                None => format!("taken with a camera called {said}"),
            },
            TextOf::Lens => format!("taken with a lens called {said}"),
            TextOf::Film => format!("taken on {said}"),
            TextOf::FilmCamera => format!("taken with a film camera called {said}"),
            TextOf::FilmLens => format!("taken with a film camera's lens called {said}"),
            TextOf::FileName => format!("with {said} in the file name"),
            TextOf::Title => format!("with {said} in the title"),
            TextOf::Caption => format!("with {said} in the caption"),
            TextOf::Folder => format!("in a folder called {said}"),
            TextOf::Place | TextOf::City | TextOf::State | TextOf::Country => format!("taken in {said}"),
        }
    }

    /// The name of the camera, when `camera:` finds one alone.
    fn camera(&self, texts: &[String]) -> Option<String> {
        let texts: Vec<String> = texts.iter().map(|t| t.to_lowercase()).collect();
        let columns = self.cat.columns();
        let named = |gear: &str| parts(gear).next().filter(|camera| texts.iter().any(|t| contains_lowered(camera, t))).map(str::to_lowercase);
        let gears: Vec<Option<String>> = columns.pools.gear.iter().map(named).collect();
        let mut cameras = gears.iter().flatten();
        let camera = cameras.next().filter(|camera| !camera.is_empty())?;
        if cameras.any(|other| other != camera) {
            return None;
        }
        let is_it = |gear: &u32| gears.get(*gear as usize).is_some_and(Option::is_some);
        let id = columns.chunks.iter().find_map(|c| c.ids.get(c.gear.iter().position(is_it)?))?;
        self.cat.photo(*id)?.meta.camera_name()
    }
}

/// The names of a list, without the whole of it that stands before its parts ([`super::values`]).
fn own<'a>(names: impl Iterator<Item = &'a String> + Clone) -> Vec<String> {
    let whole = usize::from(names.clone().count() > 1);
    names.skip(whole).cloned().collect()
}
