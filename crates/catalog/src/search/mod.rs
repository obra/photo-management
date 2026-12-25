//! The search language: what a person types to say which photos they want.
//!
//! ```text
//! sunset beach                 photos that have both words, in any of their texts
//! "red kite"                   a phrase
//! picks camera:d850 2016..     a word, a mark, a field
//! rating:4+ OR label:red       either; `|` between spaces is the same
//! -keyword:travel              not; so is NOT before a word or a group
//! (iso:3200+ OR burst:10+) has:gps
//! ```
//!
//! Words stand for "and", which binds tighter than `OR`. A field has a value, or several with commas between them, any of
//! which will do; a number or a date also takes `3+`, `<800`, `>=800`, `800..3200` and `..2016`. Quotes make text of anything.
//!
//! A text that was a search before there were operators finds the same photos ([`crate::query::token_matches`] was what
//! read it), but for what it says in the new words: `OR`, `AND` and `NOT` in capitals and `|` between two others,
//! a `-` before a word, `picks` and the other marks, the new fields. A parenthesis is only one where the text has an
//! operator or the parentheses hold a field, so that `IMG_0001 (2)` stays a name.
//!
//! A colon after a word nobody knows as a field is a [`Problem`], not text: a misspelt `camra:d850` that quietly finds
//! nothing (or a photo with that caption) can't be told from a library without such photos. A search with a problem
//! finds nothing. A time (`10:30`), an address and a word with nothing after its colon are text.
//!
//! [`parse`] reads a text without a catalog; [`terms`] says what each term means of a photo and what it reads;
//! [`crate::columns::sift`] finds them in the columns. [`Catalog::read_search`] says what a text means for a person, and
//! [`Catalog::complete_search`] how it could go on.

mod complete;
mod describe;
mod parse;
pub(crate) mod terms;
mod values;

use serde::Serialize;

pub use complete::Completion;
pub use describe::Reading;
pub(crate) use parse::{Node, Search, words};
pub(crate) use terms::Term;

/// The problems in search text alone, without consulting the library or scanning photos.
pub fn problems(text: &str) -> Vec<Problem> {
    parse::Search::parse(text).problems
}

/// An older LightCraft reader can silently reinterpret text saved in a smart album.
/// Allow only literal words and quoted phrases until the library format has been upgraded.
pub(crate) fn needs_our_format(text: &str) -> bool {
    let parsed = Search::parse(text);
    !parsed.problems.is_empty()
        || parsed.tokens.iter().any(|(token, _)| token.kind != TokenKind::Text || token.negated)
        || words(text).any(|(_, word)| {
            if let Some(quoted) = word.strip_prefix('"') {
                quoted.strip_suffix('"').is_none_or(|inner| inner.contains('"'))
            } else {
                word.contains([':', '"']) || word.starts_with('-')
            }
        })
}

/// A part of a search text the interface can point at: a word, a term, an operator or a parenthesis.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Token {
    /// Where it is in the text, in bytes, a `-` and its quotes with it.
    pub start: usize,
    pub end: usize,
    pub kind: TokenKind,
    /// It is what the photos are not to be.
    pub negated: bool,
    /// What it asks for in words: `taken with a Nikon D850`. Empty for operators and parentheses, and where there is a problem.
    pub means: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TokenKind {
    /// Text to look for, a phrase in quotes included.
    Text,
    /// `picks`, `undecided` and the like.
    Mark,
    /// A field and its value.
    Field,
    /// `OR`, `AND`, `NOT` or `|`.
    Operator,
    Open,
    Close,
}

/// What of a search text can't be done as it is written. While there is one the search finds nothing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Problem {
    /// The part it is about, in bytes of the text.
    pub start: usize,
    pub end: usize,
    #[serde(flatten)]
    pub what: What,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "problem", rename_all = "camelCase")]
pub enum What {
    /// There is no such field. `closest`: the field it is most like, when it is like one.
    UnknownField { name: String, closest: Option<&'static str> },
    /// The field can't have this value; `expected` says what it can have.
    BadValue { field: &'static str, value: String, expected: &'static str },
    /// The field needs a value.
    NoValue { field: &'static str, expected: &'static str },
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.what {
            What::UnknownField { name, closest: Some(closest) } => {
                write!(f, "There is no search field called “{name}”. Did you mean “{closest}:”? To search for the text itself, put it in quotes.")
            }
            What::UnknownField { name, closest: None } => {
                write!(f, "There is no search field called “{name}”. To search for the text itself, put it in quotes.")
            }
            What::BadValue { field, value, expected } => write!(f, "“{field}:” can't be “{value}”. Use {expected}."),
            What::NoValue { field, expected } => write!(f, "“{field}:” needs a value: {expected}."),
        }
    }
}

#[cfg(test)]
mod tests;
