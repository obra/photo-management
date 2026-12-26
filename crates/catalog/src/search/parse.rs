//! From a search text to a [`Node`]: words, parentheses, operators.

use super::terms::{Field, Term};
use super::{Problem, Token, TokenKind, What, values};
use crate::query::unquote;

/// How deep parentheses go. Deeper ones are text: nobody writes them, and each costs a call into itself for every photo.
const MAX_DEPTH: usize = 32;

/// What a search asks for.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Node {
    /// All of these; of none, anything.
    All(Vec<Node>),
    Any(Vec<Node>),
    Not(Box<Node>),
    Term(Term),
}

impl Node {
    /// Every term, as deep as it may be.
    pub(crate) fn terms(&self) -> Vec<&Term> {
        let (mut found, mut next) = (Vec::new(), vec![self]);
        while let Some(node) = next.pop() {
            match node {
                Node::All(nodes) | Node::Any(nodes) => next.extend(nodes.iter().rev()),
                Node::Not(node) => next.push(node),
                Node::Term(term) => found.push(term),
            }
        }
        found
    }

    /// With its texts in lower case, as they are asked.
    fn lowered(self) -> Node {
        let each = |nodes: Vec<Node>| nodes.into_iter().map(Node::lowered).collect();
        match self {
            Node::All(nodes) => Node::All(each(nodes)),
            Node::Any(nodes) => Node::Any(each(nodes)),
            Node::Not(node) => Node::Not(Box::new(node.lowered())),
            Node::Term(term) => Node::Term(term.lowered()),
        }
    }

    fn all(mut nodes: Vec<Node>) -> Option<Node> {
        if nodes.len() > 1 { Some(Node::All(nodes)) } else { nodes.pop() }
    }
}

/// A search text, read. Its texts are as they were typed.
#[derive(Clone, Debug)]
pub(crate) struct Search {
    /// What it asks for; `None` for a text of spaces. Not to be used while there are problems.
    pub(crate) node: Option<Node>,
    /// Each part of the text, with what it asks for when it is a term.
    pub(crate) tokens: Vec<(Token, Option<Node>)>,
    pub(crate) problems: Vec<Problem>,
}

/// The words of a search text, each with where it starts: split at whitespace, except inside double quotes, so
/// `person:"Jane Doe"` is one word. An unclosed quote runs to the end of the text; a backslash is an ordinary character.
pub(crate) fn words(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut rest = text;
    std::iter::from_fn(move || {
        rest = rest.trim_start();
        if rest.is_empty() {
            return None;
        }
        let mut quoted = false;
        let end = rest
            .char_indices()
            .find(|&(_, c)| {
                quoted ^= c == '"';
                !quoted && c.is_whitespace()
            })
            .map_or(rest.len(), |(i, _)| i);
        let start = text.len() - rest.len();
        let (word, tail) = rest.split_at(end);
        rest = tail;
        Some((start, word))
    })
}

/// A word with the parentheses around it told apart from it.
struct Word<'a> {
    start: usize,
    text: &'a str,
    /// `-(`
    negated: bool,
    opens: usize,
    closes: usize,
}

impl<'a> Word<'a> {
    fn of(start: usize, text: &'a str) -> Word<'a> {
        let negated = text.starts_with("-(");
        let from = usize::from(negated);
        let mut quoted = false;
        let parens: Vec<(usize, char)> = text
            .char_indices()
            .filter(|(_, c)| {
                quoted ^= *c == '"';
                !quoted && matches!(c, '(' | ')')
            })
            .collect();
        let leading = parens.iter().enumerate().take_while(|(n, p)| **p == (from + n, '(')).count();
        let trailing = parens.iter().rev().enumerate().take_while(|(n, p)| **p == (text.len() - 1 - n, ')')).count();
        let count = |which| parens.iter().filter(|(_, c)| *c == which).count();
        let (opens, closes) = if parens.len() > leading + trailing {
            // (parentheses of the word's own: `f(x)`)
            let (open, close) = (count('('), count(')'));
            (open.saturating_sub(close).min(leading), close.saturating_sub(open).min(trailing))
        } else {
            (leading, trailing)
        };
        let mut word = Word { start, text, negated, opens, closes };
        let around = opens.min(closes);
        if around > 0 && !negated && !word.core().is_empty() && Field::of_word(word.core()).is_none() {
            // `(2)` is a word
            (word.opens, word.closes) = (opens - around, closes - around);
        }
        word.negated &= word.opens > 0;
        word
    }

    /// The word without the parentheses that are not its own.
    fn core(&self) -> &'a str {
        let from = usize::from(self.negated) + self.opens;
        self.text.get(from..self.text.len() - self.closes).unwrap_or_default()
    }

    fn is_operator(&self) -> bool {
        operator(self.core()).is_some()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Operator {
    Or,
    And,
    Not,
}

fn operator(word: &str) -> Option<Operator> {
    match word {
        "OR" | "|" => Some(Operator::Or),
        "AND" => Some(Operator::And),
        "NOT" => Some(Operator::Not),
        _ => None,
    }
}

/// Whether the parentheses in the text group its words, rather than being part of them.
fn grouped(words: &[Word]) -> bool {
    if words.iter().any(|w| w.negated) || (words.iter().any(|w| w.opens > 0) && words.iter().any(Word::is_operator)) {
        return true;
    }
    let mut depth = 0usize;
    words.iter().any(|w| {
        depth += w.opens;
        let holds_field = depth > 0 && Field::of_word(w.core()).is_some();
        depth = depth.saturating_sub(w.closes);
        holds_field
    })
}

#[derive(Debug)]
enum Part {
    Open {
        negated: bool,
    },
    Close,
    Operator(Operator),
    /// `None`: there is a problem with it.
    Term(Option<Node>),
}

struct Placed {
    token: Token,
    part: Part,
}

impl Placed {
    fn starts(&self) -> bool {
        matches!(self.part, Part::Open { .. } | Part::Term(_))
    }

    fn ends(&self) -> bool {
        matches!(self.part, Part::Close | Part::Term(_))
    }
}

impl Search {
    pub(crate) fn parse(text: &str) -> Search {
        let mut problems = Vec::new();
        let mut parts = place(text, &mut problems);
        operators_with_nothing_to_join_are_words(text, &mut parts);
        let node = any(&mut parts.iter().peekable());
        let term = |part| if let Part::Term(node) = part { node } else { None };
        let tokens = parts.into_iter().map(|p| (p.token, term(p.part))).collect();
        Search { node, tokens, problems }
    }

    /// What the photos are asked: nothing passes a search that has a problem.
    pub(crate) fn asked(self) -> Node {
        if self.problems.is_empty() { self.node.map_or(Node::All(Vec::new()), Node::lowered) } else { Node::Any(Vec::new()) }
    }
}

/// The parts of the text, one by one.
fn place(text: &str, problems: &mut Vec<Problem>) -> Vec<Placed> {
    let mut words: Vec<Word> = words(text).map(|(start, word)| Word::of(start, word)).collect();
    if !grouped(&words) {
        words.iter_mut().for_each(|w| (w.opens, w.closes, w.negated) = (0, 0, false));
    }
    let mut parts = Vec::new();
    let mut add = |start: usize, end: usize, kind, negated, part| {
        parts.push(Placed { token: Token { start, end, kind, negated, means: String::new() }, part });
    };
    let mut depth = 0usize;
    for mut word in words {
        word.opens = word.opens.min(MAX_DEPTH.saturating_sub(depth));
        depth += word.opens;
        word.closes = word.closes.min(depth);
        depth -= word.closes;
        for n in 0..word.opens {
            let negated = word.negated && n == 0;
            let at = word.start + usize::from(word.negated) + n;
            add(at - usize::from(negated), at + 1, TokenKind::Open, negated, Part::Open { negated });
        }
        let core = word.core();
        let start = word.start + usize::from(word.negated) + word.opens;
        let end = start + core.len();
        if let Some(op) = operator(core) {
            add(start, end, TokenKind::Operator, false, Part::Operator(op));
        } else if !core.is_empty() {
            let (kind, negated, node) = read_word(core);
            let node = node.map_err(|what| problems.push(Problem { start, end, what })).ok();
            add(start, end, kind, negated, Part::Term(node));
        }
        for n in 0..word.closes {
            add(end + n, end + n + 1, TokenKind::Close, false, Part::Close);
        }
    }
    parts
}

/// `Portland OR` is about a city: an operator needs something to join.
fn operators_with_nothing_to_join_are_words(text: &str, parts: &mut [Placed]) {
    let mut starts_after = false;
    for part in parts.iter_mut().rev() {
        let joins = starts_after;
        match part.part {
            Part::Operator(Operator::Not) if joins => {}
            Part::Operator(_) if !joins => become_word(text, part),
            _ => {}
        }
        starts_after = part.starts() || matches!(part.part, Part::Operator(Operator::Not));
    }
    let mut ends_before = false;
    for part in parts {
        if !ends_before && matches!(part.part, Part::Operator(Operator::Or | Operator::And)) {
            become_word(text, part);
        }
        ends_before = part.ends();
    }
}

fn become_word(text: &str, part: &mut Placed) {
    let word = text.get(part.token.start..part.token.end).unwrap_or_default();
    part.token.kind = TokenKind::Text;
    part.part = Part::Term(Some(Node::Term(Term::Word(word.to_string()))));
}

type Parts<'a> = std::iter::Peekable<std::slice::Iter<'a, Placed>>;

/// What is joined by `OR`, up to the end of the group.
fn any(parts: &mut Parts) -> Option<Node> {
    let mut nodes: Vec<Node> = all(parts).into_iter().collect();
    while parts.next_if(|p| matches!(p.part, Part::Operator(Operator::Or))).is_some() {
        nodes.extend(all(parts));
    }
    if nodes.len() > 1 { Some(Node::Any(nodes)) } else { nodes.pop() }
}

fn all(parts: &mut Parts) -> Option<Node> {
    let mut nodes = Vec::new();
    while let Some(part) = parts.next_if(|p| !matches!(p.part, Part::Close | Part::Operator(Operator::Or))) {
        if matches!(part.part, Part::Operator(Operator::And)) {
            continue;
        }
        nodes.extend(one(part, parts));
    }
    Node::all(nodes)
}

/// A term, a group, or either after `NOT`; `part` is its first.
fn one<'a>(mut part: &'a Placed, parts: &mut Parts<'a>) -> Option<Node> {
    let mut negated = false;
    while matches!(part.part, Part::Operator(_)) {
        negated = !negated;
        part = parts.next()?;
    }
    let node = match &part.part {
        Part::Term(node) => node.clone(),
        Part::Open { negated: before } => {
            negated ^= *before;
            let node = any(parts);
            parts.next_if(|p| matches!(p.part, Part::Close));
            node
        }
        Part::Close | Part::Operator(_) => None,
    }?;
    Some(if negated { Node::Not(Box::new(node)) } else { node })
}

/// What one word asks for.
fn read_word(word: &str) -> (TokenKind, bool, Result<Node, What>) {
    let (negated, body) = match word.strip_prefix('-').filter(|body| !body.trim_start_matches('-').is_empty()) {
        Some(body) => (true, body),
        None => (false, word),
    };
    let (kind, node) = read_term(body);
    (kind, negated, node.map(|node| if negated { Node::Not(Box::new(node)) } else { node }))
}

fn read_term(word: &str) -> (TokenKind, Result<Node, What>) {
    let text = |text: String| (TokenKind::Text, Ok(Node::Term(Term::Word(text))));
    // (what starts with a quote is a phrase, even with a colon in it)
    if word.starts_with('"') {
        return text(unquote(word).to_string());
    }
    if let Some(term) = Term::mark(&word.to_lowercase()) {
        return (TokenKind::Mark, Ok(Node::Term(term)));
    }
    let Some((name, value)) = word.split_once(':') else { return text(word.to_string()) };
    let lowered = name.to_lowercase();
    if let Some(field) = Field::named(&lowered) {
        return (TokenKind::Field, values::read(field, value));
    }
    if is_a_field_to_be(name, value) {
        return (TokenKind::Field, Err(What::UnknownField { name: name.to_string(), closest: Field::closest(&lowered) }));
    }
    // the colon is part of a plain word ("10:30", "Re:"), its value unquoted (`re:"a b"` is the text `re:a b`)
    text(format!("{name}:{}", unquote(value)))
}

/// Whether someone who writes `name:value` means a field: not a disk, a time, an address or a word before a colon.
fn is_a_field_to_be(name: &str, value: &str) -> bool {
    name.chars().count() > 1
        && name.chars().all(char::is_alphabetic)
        && !unquote(value).is_empty()
        && !value.starts_with("//")
        && !value.starts_with('\\')
}
