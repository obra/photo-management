//! What a field's value says: numbers, dates, lists.

use super::What;
use super::parse::Node;
use super::terms::{Clock, Field, Has, Kind, Quantity, Span, Term, TextOf, When};
use crate::Flag;
use crate::columns::{TimeKey, time_range};
use crate::query::unquote;

/// What `field:value` asks for.
pub(super) fn read(field: Field, value: &str) -> Result<Node, What> {
    let lowered = value.to_lowercase();
    let (whole, parts) = (unquote(&lowered), parts(&lowered));
    let bad = |part: &str| What::BadValue { field: field.name(), value: part.to_string(), expected: field.expected() };
    // (these took nothing for an answer before: `camera:` is every photo's, `edited:` those that aren't)
    let can_be_empty = matches!(
        field,
        Field::Flag
            | Field::Edited
            | Field::Copy
            | Field::Date
            | Field::Camera
            | Field::Lens
            | Field::Film
            | Field::FilmCamera
            | Field::FilmLens
            | Field::Name
    );
    if whole.trim().is_empty() && !can_be_empty {
        return Err(What::NoValue { field: field.name(), expected: field.expected() });
    }
    let texts = || self::parts(value).into_iter().map(str::to_string).collect::<Vec<_>>();
    // a name with a comma in it is one, too
    let names = || {
        let mut names = texts();
        if names.len() > 1 {
            names.insert(0, unquote(value).to_string());
        }
        names
    };
    let text = |of| -> Result<Term, What> { Ok(Term::Text(of, texts())) };
    let numbers = |quantity| -> Result<Term, What> {
        let spans = parts.iter().map(|part| span(quantity, part).ok_or_else(|| bad(part)));
        Ok(Term::Number(quantity, spans.collect::<Result<_, _>>()?))
    };
    let times = |read: &dyn Fn(&str) -> Option<When>| -> Result<Term, What> {
        let whens = parts.iter().map(|part| read(part).ok_or_else(|| bad(part)));
        Ok(Term::Time(Clock::Captured, whens.collect::<Result<_, _>>()?))
    };
    let term = match field {
        Field::Rating => numbers(Quantity::Rating),
        Field::Iso => numbers(Quantity::Iso),
        Field::Aperture => numbers(Quantity::Aperture),
        Field::Shutter => numbers(Quantity::Shutter),
        Field::Focal => numbers(Quantity::Focal),
        Field::Burst => numbers(Quantity::Burst),
        Field::Flag => {
            let flag = |part: &str| if part == "undecided" { Some(Flag::None) } else { Flag::parse(part.strip_suffix('s').unwrap_or(part)) };
            let flags = parts.iter().map(|part| flag(part).ok_or_else(|| bad(part)));
            flags.collect::<Result<Vec<_>, _>>().map(Term::Flag)
        }
        Field::Label => Ok(Term::Label(names())),
        Field::Kind => parts.iter().map(|part| kind(part).ok_or_else(|| bad(part))).collect::<Result<Vec<_>, _>>().map(Term::Kind),
        Field::Has => return any_of(&parts, |part| has(part).ok_or_else(|| bad(part))),
        Field::Import => return any_of(&parts, |part| import(part).ok_or_else(|| bad(part))),
        Field::Edited => Ok(Term::Edited(matches!(whole, "true" | "yes"))),
        Field::Copy => Ok(Term::Copy(matches!(whole, "true" | "yes"))),
        Field::Date => times(&|part| when(part).or_else(|| starts(part))),
        Field::From => times(&|part| within(Some(part), None)),
        Field::To => times(&|part| within(None, Some(part))),
        Field::Last => times(&last),
        Field::Camera => text(TextOf::Camera),
        Field::Lens => text(TextOf::Lens),
        Field::Film => text(TextOf::Film),
        Field::FilmCamera => text(TextOf::FilmCamera),
        Field::FilmLens => text(TextOf::FilmLens),
        Field::Name => text(TextOf::FileName),
        Field::Title => text(TextOf::Title),
        Field::Caption => text(TextOf::Caption),
        Field::Place => text(TextOf::Place),
        Field::City => text(TextOf::City),
        Field::State => text(TextOf::State),
        Field::Country => text(TextOf::Country),
        Field::Folder => text(TextOf::Folder),
        Field::Extension => Ok(Term::Extension(texts().iter().map(|part| part.trim_start_matches('.').to_string()).collect())),
        Field::Keyword => {
            let quoted = value.starts_with('"');
            Ok(Term::Keyword(names().into_iter().map(|name| (name, quoted)).collect()))
        }
        Field::Person => Ok(Term::Person(names())),
        Field::Album => Ok(Term::Album { names: texts(), smart: true }),
    };
    term.map(Node::Term)
}

/// The values of a list: what is between the commas outside quotes, without its own quotes; the whole of a value that is
/// no list.
fn parts(value: &str) -> Vec<&str> {
    let mut quoted = false;
    let between = value.split(|c: char| {
        quoted ^= c == '"';
        !quoted && c == ','
    });
    let found: Vec<&str> = between.map(unquote).filter(|part| !part.trim().is_empty()).collect();
    if found.len() > 1 || (found.len() == 1 && value.ends_with(',')) { found } else { vec![unquote(value)] }
}

fn any_of(parts: &[&str], read: impl Fn(&str) -> Result<Term, What>) -> Result<Node, What> {
    let mut nodes = parts.iter().map(|part| read(part).map(Node::Term)).collect::<Result<Vec<_>, _>>()?;
    Ok(if nodes.len() == 1 { nodes.remove(0) } else { Node::Any(nodes) })
}

fn kind(name: &str) -> Option<Kind> {
    match name.strip_suffix('s').unwrap_or(name) {
        "raw" => Some(Kind::Raw),
        "image" => Some(Kind::Image),
        "jpeg" | "jpg" => Some(Kind::Jpeg),
        "video" => Some(Kind::Video),
        _ => None,
    }
}

fn has(what: &str) -> Option<Term> {
    Some(Term::Has(match what.strip_suffix('s').unwrap_or(what) {
        "gp" => Has::Gps,
        "face" => Has::Faces,
        "people" | "person" | "name" => Has::People,
        "keyword" => Has::Keywords,
        "title" => Has::Title,
        "caption" => Has::Caption,
        "place" | "location" => Has::Place,
        "heif" | "heic" => Has::Heif,
        "raw" => return Some(Term::Kind(vec![Kind::Raw])),
        "jpeg" | "jpg" => return Some(Term::Kind(vec![Kind::Jpeg])),
        "edit" => return Some(Term::Edited(true)),
        _ => return None,
    }))
}

/// `last`, the number of an import (`#12`; a bare one that can be a year is a year), or when it was.
fn import(part: &str) -> Option<Term> {
    if part == "last" || part == "latest" {
        return Some(Term::LastImport);
    }
    let date = || when(part).or_else(|| time_range(&part.to_uppercase()).and_then(|_| within(Some(part), Some(part))));
    let number = |digits| span(Quantity::Import, digits).map(|span| Term::Number(Quantity::Import, vec![span]));
    match part.strip_prefix('#') {
        Some(digits) => number(digits),
        None => date().map(|when| Term::Time(Clock::Imported, vec![when])).or_else(|| number(part)),
    }
}

/// `3`, `3+`, `>3`, `<=3`, `3..5`, `3..` or `..5`.
fn span(quantity: Quantity, text: &str) -> Option<Span> {
    let read = |text: &str| number(quantity, text).map(|v| quantity.rounded(v));
    // `>=` before `>`: otherwise `>=3` is over `=3`
    let ops: [(&str, fn(f64) -> Span); 5] = [(">=", Span::AtLeast), ("<=", Span::AtMost), (">", Span::Over), ("<", Span::Under), ("=", Span::Is)];
    if let Some((rest, make)) = ops.into_iter().find_map(|(op, make)| Some((text.strip_prefix(op)?, make))) {
        return read(rest).map(make);
    }
    if let Some((low, high)) = text.split_once("..") {
        return match (low, high) {
            ("", high) => read(high).map(Span::AtMost),
            (low, "") => read(low).map(Span::AtLeast),
            (low, high) => {
                let (low, high) = (read(low)?, read(high)?);
                Some(Span::Between(low.min(high), low.max(high)))
            }
        };
    }
    match text.strip_suffix('+') {
        Some(least) => read(least).map(Span::AtLeast),
        None => read(text).map(Span::Is),
    }
}

fn number(quantity: Quantity, text: &str) -> Option<f64> {
    let text = match quantity {
        Quantity::Focal => text.strip_suffix("mm").unwrap_or(text),
        Quantity::Aperture => text.strip_prefix("f/").unwrap_or(text),
        Quantity::Shutter => text.strip_suffix('s').unwrap_or(text),
        _ => text,
    };
    match text.split_once('/').filter(|_| quantity == Quantity::Shutter) {
        Some((over, under)) => Some(over.parse::<f64>().ok()? / under.parse::<f64>().ok().filter(|v| *v != 0.0)?),
        None => text.parse().ok(),
    }
}

/// The dates that are written like the start of one: what `date:` was before it could be more.
fn starts(text: &str) -> Option<When> {
    (text.is_empty() || text.starts_with(|c: char| c.is_ascii_digit())).then(|| When::Starts(text.to_uppercase()))
}

/// Dates that are more than one: a range, an open one, the last so many days. `None` for a date alone.
fn when(text: &str) -> Option<When> {
    if let Some(rest) = text.strip_prefix("last") {
        return last(rest.strip_prefix([':', '-']).unwrap_or(rest));
    }
    if let Some((from, to)) = text.split_once("..") {
        return within(Some(from).filter(|s| !s.is_empty()), Some(to).filter(|s| !s.is_empty()));
    }
    if let Some(from) = text.strip_suffix('+').or_else(|| text.strip_prefix(">=")) {
        return within(Some(from), None);
    }
    within(None, Some(text.strip_prefix("<=")?))
}

/// From the start of one date to the end of another, whichever of them is first; one of them alone is open.
fn within(from: Option<&str>, to: Option<&str>) -> Option<When> {
    let range = |s: &str| time_range(&s.to_uppercase());
    let (mut from, mut to) = (from.map(|s| (s, range(s))), to.map(|s| (s, range(s))));
    if let (Some((_, Some((a, _)))), Some((_, Some((b, _))))) = (from, to)
        && a > b
    {
        std::mem::swap(&mut from, &mut to);
    }
    // (the first key of a time that says its year)
    let first = from.map_or(Some(2), |(_, range)| range.map(|(first, _)| first))?;
    let last = to.map_or(Some(TimeKey::MAX), |(_, range)| range.map(|(_, last)| last))?;
    let text = |side: Option<(&str, _)>| side.map(|(s, _)| s.to_uppercase());
    (from.is_some() || to.is_some()).then(|| When::Within { first, last, from: text(from), to: text(to) })
}

/// `30d`, `2 weeks`, `month`.
fn last(text: &str) -> Option<When> {
    let digits = text.len() - text.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let (n, unit) = text.split_at(digits);
    let n = if n.is_empty() { 1 } else { n.parse().ok()? };
    let unit = match unit.trim_start_matches([' ', '-']) {
        "h" | "hour" | "hours" => "hours",
        "d" | "day" | "days" => "days",
        "w" | "week" | "weeks" => "weeks",
        "m" | "month" | "months" => "months",
        "y" | "year" | "years" => "years",
        "" if digits > 0 => "days",
        _ => return None,
    };
    (n > 0).then_some(When::Last { n, unit })
}
