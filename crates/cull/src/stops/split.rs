//! Making the partition.
//!
//! 1. Photos in hand-made stacks are set aside: those stacks are stops as they are, with what the person joined to them.
//! 2. The rest is sorted into lanes, one for each camera and folder, and walked in capture order. Each photo is tied to the
//!    one before it or starts a new stop.
//! 3. What came out too long is cut at its longest pause. Photos the person joined to the one before are put back.
//! 4. The stops are put in the order of their first photos. Two last ties are made there: a burst that ran on into the
//!    camera's next folder, and photos the person joined to a hand-made stack or to a stop further back.
//!
//! No tie of steps 2 and 4 except one made by hand reaches further than [`reach`], which is what lets
//! [`Stops::replace`](super::Stops::replace) work on a small stretch and still get the same answer.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

use super::{Hint, Parts, Rules, Shot, Stops, Why, dated, moment};
use crate::Key;

/// How many of a stack's latest intervals its pace is taken from.
const PACE_WINDOW: usize = 32;
/// Long exposures make a bracket slow: its photos may be this many times `max_gap_ms` apart.
const SLOW_BRACKET: i64 = 3;
/// The counter in file names goes from this to 0 or 1.
const LAST_NUMBER: u32 = 9_999;
const DAY_MS: i64 = 86_400_000;

/// The stops of a library. `shots` can be in any order; a photo given twice counts once. `alike(a, b)` is `Some(true)` only
/// when the pictures are known to look the same.
pub fn split(shots: &[Shot], rules: &Rules, alike: &dyn Fn(Key, Key) -> Option<bool>) -> Stops {
    let (stops, twice) = Stops::assemble(partition(shots, rules, alike).0, *rules);
    if !twice {
        return stops;
    }
    let mut seen = HashSet::new();
    let once: Vec<Shot> = shots.iter().filter(|shot| seen.insert(shot.key)).copied().collect();
    Stops::assemble(partition(&once, rules, alike).0, *rules).0
}

/// The furthest apart two photos can be and still be tied by anything but the person's hand.
pub(super) fn reach(rules: &Rules) -> i64 {
    rules.gap_ms.max(slow_bracket(rules)).max(rules.reshoot_ms).max(0)
}

fn slow_bracket(rules: &Rules) -> i64 {
    rules.max_gap_ms.max(0).saturating_mul(SLOW_BRACKET)
}

/// The stops of some photos, and whether the first of them asks to be joined to a stop that is not here.
pub(super) fn partition(shots: &[Shot], rules: &Rules, alike: &dyn Fn(Key, Key) -> Option<bool>) -> (Parts, bool) {
    let mut items: Vec<Item> = Vec::with_capacity(shots.len());
    items.extend(shots.iter().filter(|shot| shot.hand.is_none()).map(|shot| Item::new(shot, lane(shot))));
    let loose = items.len();
    items.extend(shots.iter().filter_map(|shot| Some(Item::new(shot, u64::from(shot.hand?)))));
    let (walked, by_hand) = items.split_at_mut(loose);
    in_capture_order(walked);
    in_capture_order(by_hand);

    let known = Known { typed: typed_dates(walked, rules), into_made: joined_to_made(walked, by_hand, shots, rules) };

    let mut splitter =
        Splitter { items: &items[..loose], rules, alike, known: &known, ties: vec![Tie::Pace; loose], bracket_until: 0, pieces: Vec::new() };
    splitter.walk();
    let mut pieces = splitter.pieces;
    let mut from = loose;
    for stack in items[loose..].chunk_by(|a, b| a.lane == b.lane) {
        pieces.push(Piece { from: from as u32, to: (from + stack.len()) as u32, why: Why::ByHand, set: true });
        from += stack.len();
    }
    let (groups, added) = group(&items, &pieces, &known, rules);
    write(&items, &pieces, &groups, &added, rules)
}

fn lane(shot: &Shot) -> u64 {
    u64::from(shot.body) << 32 | u64::from(shot.folder)
}

type Order = (i64, bool, u32, Key);

/// A photo as the splitter sees it.
#[derive(Clone, Copy)]
struct Item {
    /// The camera and the folder; for photos in a hand-made stack, the stack.
    lane: u64,
    at: i64,
    clock_untrusted: bool,
    recorded_offset_seconds: Option<i32>,
    /// `u32::MAX` when the name has no number: after those that have.
    number: u32,
    /// The counter started over just before this one.
    turned: bool,
    hint: Hint,
    bias: Option<i8>,
    key: Key,
}

impl Item {
    fn new(shot: &Shot, lane: u64) -> Item {
        Item {
            lane,
            at: moment(shot),
            clock_untrusted: shot.clock_untrusted,
            recorded_offset_seconds: shot.recorded_offset_seconds,
            number: shot.number.unwrap_or(u32::MAX),
            turned: false,
            hint: shot.hint,
            bias: shot.bias_thirds,
            key: shot.key,
        }
    }

    /// Capture order: the clock, then the file number, then the id.
    fn order(&self) -> Order {
        (self.at, self.turned, self.number, self.key)
    }

    fn by_capture(&self, other: &Item) -> Ordering {
        self.order().cmp(&other.order())
    }

    fn body(&self) -> u32 {
        (self.lane >> 32) as u32
    }

    /// Whether another photo comes soon enough after this one to be in a stack with it. Photos without a capture time have
    /// only their folder in common.
    fn reaches(&self, later: &Item, rules: &Rules) -> bool {
        if dated(self.at) { dated(later.at) && later.at.saturating_sub(self.at) <= reach(rules) } else { self.at == later.at }
    }
}

/// Positive evidence carried by an inferred component, not a new camera identity.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ClockBasis {
    Unknown,
    Known(i32),
    Mixed,
}

impl ClockBasis {
    fn of(item: &Item) -> Self {
        item.recorded_offset_seconds.map_or(Self::Unknown, Self::Known)
    }

    fn union(self, other: Self) -> Self {
        match (self, other) {
            (Self::Unknown, basis) | (basis, Self::Unknown) => basis,
            (Self::Known(a), Self::Known(b)) if a == b => Self::Known(a),
            _ => Self::Mixed,
        }
    }

    fn with_items(self, items: &[Item]) -> Self {
        items.iter().fold(self, |basis, item| basis.union(Self::of(item)))
    }
}

fn in_capture_order(items: &mut [Item]) {
    items.sort_unstable_by(|a, b| a.lane.cmp(&b.lane).then_with(|| a.by_capture(b)));
    for tied in items.chunk_by_mut(|a, b| a.lane == b.lane && a.at == b.at) {
        turn_counter(tied);
    }
}

/// Photos the clock cannot tell apart are in the order of their numbers, except where the camera's counter started over
/// between them: then 9999 comes before 0001. The place is the one hole that takes up most of the counter.
fn turn_counter(tied: &mut [Item]) {
    let numbered = tied.partition_point(|item| item.number <= LAST_NUMBER);
    let tied = &mut tied[..numbered];
    let (Some(first), Some(last)) = (tied.first(), tied.last()) else { return };
    let around = LAST_NUMBER - last.number + first.number;
    if last.number - first.number <= LAST_NUMBER / 2 || around > LAST_NUMBER / 10 {
        return;
    }
    let Some(seam) = tied.windows(2).position(|pair| pair[1].number - pair[0].number > LAST_NUMBER / 2) else { return };
    for item in &mut tied[..=seam] {
        item.turned = true;
    }
    tied.rotate_left(seam + 1);
}

/// What has to be known about the loose photos before they are walked.
struct Known {
    /// Those with a date that somebody typed ([`Rules::max_at_once`]).
    typed: Vec<Range<usize>>,
    /// Those that the person joined to a photo in a hand-made stack, and the first photo of that stack.
    into_made: HashMap<Key, Key>,
}

impl Known {
    fn is_typed(&self, i: usize) -> bool {
        self.typed.get(self.typed.partition_point(|typed| typed.end <= i)).is_some_and(|typed| typed.start <= i)
    }
}

fn typed_dates(items: &[Item], rules: &Rules) -> Vec<Range<usize>> {
    let mut typed = Vec::new();
    let mut from = 0;
    for tied in items.chunk_by(|a, b| a.lane == b.lane && a.at == b.at) {
        if dated(tied[0].at) && tied.iter().filter(|item| !item.clock_untrusted).count() > rules.max_at_once.max(1) {
            typed.push(from..from + tied.len());
        }
        from += tied.len();
    }
    typed
}

/// For each loose photo that is to be with the one before it: whether that one, from the same camera and folder, is in a
/// hand-made stack, and which. Only stacks that begin within reach count, not one from long ago with a late addition.
fn joined_to_made(loose: &[Item], by_hand: &[Item], shots: &[Shot], rules: &Rules) -> HashMap<Key, Key> {
    let mut into = HashMap::new();
    if by_hand.is_empty() || loose.iter().all(|item| item.hint != Hint::Join) {
        return into;
    }
    let firsts: HashMap<u64, &Item> = by_hand.chunk_by(|a, b| a.lane == b.lane).map(|stack| (stack[0].lane, &stack[0])).collect();
    let in_stack = |shot: &Shot| Some((lane(shot), Item::new(shot, 0).order(), *firsts.get(&u64::from(shot.hand?))?));
    let mut made: Vec<(u64, Order, &Item)> = shots.iter().filter_map(in_stack).collect();
    made.sort_unstable_by_key(|(lane, order, _)| (*lane, *order));
    for (i, item) in loose.iter().enumerate().filter(|(_, item)| item.hint == Hint::Join) {
        let place = made.partition_point(|(lane, order, _)| (*lane, *order) < (item.lane, item.order()));
        let mut near =
            made[..place].iter().rev().take_while(|(lane, order, _)| *lane == item.lane && item.at.saturating_sub(order.0) <= reach(rules));
        let beside = i.checked_sub(1).map(|i| &loose[i]).filter(|beside| beside.lane == item.lane);
        if let Some((_, order, first)) = near.find(|(.., first)| first.reaches(item, rules))
            && beside.is_none_or(|beside| beside.order() < *order)
        {
            into.insert(item.key, first.key);
        }
    }
    into
}

/// What ties a photo to the one before it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tie {
    /// Pressed again soon enough, at whatever exposure.
    Pace,
    LookAlike,
}

/// Items `from..to`, which belong together.
struct Piece {
    from: u32,
    to: u32,
    why: Why,
    /// A hand-made stack: nothing about it is worked out.
    set: bool,
}

impl Piece {
    fn items<'a>(&self, items: &'a [Item]) -> &'a [Item] {
        &items[self.from as usize..self.to as usize]
    }
}

struct Splitter<'a> {
    /// The photos in no hand-made stack.
    items: &'a [Item],
    rules: &'a Rules,
    alike: &'a dyn Fn(Key, Key) -> Option<bool>,
    known: &'a Known,
    /// What ties item `i` to item `i - 1`, where they are in one piece.
    ties: Vec<Tie>,
    /// Items before this one and after its start are in a bracket that has been recognised.
    bracket_until: usize,
    pieces: Vec<Piece>,
}

impl Splitter<'_> {
    fn walk(&mut self) {
        let (count, mut start) = (self.items.len(), 0);
        while start < count {
            let mut end = start + 1;
            let mut basis = ClockBasis::of(&self.items[start]);
            while end < count {
                let combined = basis.union(ClockBasis::of(&self.items[end]));
                if combined == ClockBasis::Mixed {
                    // A known clock disagreement ends every automatic tie,
                    // even through intervening unknowns or an earlier bracket.
                    self.bracket_until = 0;
                    break;
                }
                let Some(tie) = self.tie(start, end, basis) else { break };
                self.ties[end] = tie;
                basis = combined;
                end += 1;
            }
            self.close(start, end);
            start = end;
        }
    }

    /// What ties item `i` to the one before it, in a stack that began at `start`.
    fn tie(&mut self, start: usize, i: usize, basis: ClockBasis) -> Option<Tie> {
        let (before, item) = (self.items[i - 1], self.items[i]);
        if self.begins(&item) || !self.in_reach(i) || before.clock_untrusted || item.clock_untrusted {
            return None;
        }
        let pause = item.at.saturating_sub(before.at);
        if !dated(item.at) || self.known.is_typed(i - 1) || self.known.is_typed(i) {
            return self.same_picture(before.key, item.key).then_some(Tie::LookAlike);
        }
        let stepped = before.bias.zip(item.bias).is_some_and(|(a, b)| a != b);
        // The last photo of a finished bracket does not begin or lengthen another.
        let free = i > self.bracket_until;
        if stepped
            && free
            && let Some(frames) = self.bracket(i - 1, basis)
        {
            self.bracket_until = i - 1 + frames;
        }
        if i < self.bracket_until {
            return Some(Tie::Pace);
        }
        if pause <= self.rules.gap_ms || (pause <= self.rules.max_gap_ms && stepped && free) {
            return Some(Tie::Pace);
        }
        if pause <= self.rules.max_gap_ms && self.pace(start, i).is_some_and(|pace| pace <= self.rules.gap_ms && pause <= pace.saturating_mul(4)) {
            return Some(Tie::Pace);
        }
        // The first try is asked too: a person who strayed often comes back to it.
        let again = pause < self.rules.reshoot_ms && (self.same_picture(before.key, item.key) || self.same_picture(self.items[start].key, item.key));
        again.then_some(Tie::LookAlike)
    }

    /// Whether item `i` is close enough to the one before it to be tied to it at all.
    fn in_reach(&self, i: usize) -> bool {
        let (before, item) = (&self.items[i - 1], &self.items[i]);
        before.lane == item.lane && before.reaches(item, self.rules)
    }

    /// Whether the person said that a photo is not in one stop with the loose one before it.
    fn begins(&self, item: &Item) -> bool {
        match item.hint {
            Hint::None => false,
            Hint::Break => true,
            Hint::Join => self.known.into_made.contains_key(&item.key),
        }
    }

    fn same_picture(&self, a: Key, b: Key) -> bool {
        (self.alike)(a, b) == Some(true)
    }

    /// The stack's own pace before item `i`: the middle one of its latest intervals (the lower of two). Two photos have an
    /// interval, not a pace. Once long pauses outnumber the quick ones the pace is no longer a burst's.
    fn pace(&self, start: usize, i: usize) -> Option<i64> {
        let latest = &self.items[start.max(i.saturating_sub(PACE_WINDOW + 1))..i];
        let mut pauses = [0i64; PACE_WINDOW];
        let pauses = &mut pauses[..latest.len() - 1];
        if pauses.len() < 2 {
            return None;
        }
        for (pause, pair) in pauses.iter_mut().zip(latest.windows(2)) {
            *pause = pair[1].at.saturating_sub(pair[0].at);
        }
        let middle = (pauses.len() - 1) / 2;
        Some(*pauses.select_nth_unstable(middle).1)
    }

    /// How many photos from item `from` on are one bracket: three or more, each at another exposure, in even steps. Taken
    /// slowly they must be at least two thirds of a stop apart, because light that fades moves the exposure by single ones.
    fn bracket(&self, from: usize, basis: ClockBasis) -> Option<usize> {
        [9usize, 7, 5, 3].into_iter().find(|frames| {
            let Some(shots) = self.items.get(from..from + frames) else { return false };
            let pauses = || shots.windows(2).map(|pair| pair[1].at.saturating_sub(pair[0].at));
            let one_go = shots.windows(2).all(|pair| pair[0].lane == pair[1].lane && !self.begins(&pair[1]));
            if !one_go
                || basis.with_items(shots) == ClockBasis::Mixed
                || shots.iter().any(|shot| shot.clock_untrusted)
                || pauses().any(|pause| pause > slow_bracket(self.rules))
            {
                return false;
            }
            let mut biases = [0i32; 9];
            for (bias, shot) in biases.iter_mut().zip(shots) {
                let Some(thirds) = shot.bias else { return false };
                *bias = i32::from(thirds);
            }
            let biases = &mut biases[..*frames];
            biases.sort_unstable();
            let steps = || biases.windows(2).map(|pair| pair[1] - pair[0]);
            let (Some(least), Some(most)) = (steps().min(), steps().max()) else { return false };
            let slow = pauses().any(|pause| pause > self.rules.max_gap_ms);
            // Half stops do not divide into thirds, so steps that were equal can come out one apart.
            least >= if slow { 2 } else { 1 } && most - least <= 1
        })
    }

    /// Whether a piece is one bracket after another and nothing else. A burst in which the person turned the exposure dial
    /// is no bracket: its frames are tries at one picture.
    fn is_all_brackets(&self, from: usize, to: usize) -> bool {
        let mut at = from;
        while at < to {
            match self.bracket(at, ClockBasis::Unknown) {
                Some(frames) if at + frames <= to => at += frames,
                _ => return false,
            }
        }
        true
    }

    /// Adds the stack `start..end`, cut until every piece is within the limits. A piece the person joined goes to the one
    /// before it: that undoes a cut, or bridges a pause, and leaves every other cut where it was.
    fn close(&mut self, start: usize, end: usize) {
        let mut open = vec![(start, end)];
        while let Some((from, to)) = open.pop() {
            if let Some(cut) = self.cut(from, to) {
                open.push((cut, to));
                open.push((from, cut));
                continue;
            }
            if self.items[from].hint == Hint::Join
                && !self.begins(&self.items[from])
                && from > 0
                && self.in_reach(from)
                && let Some(before) = self.pieces.last_mut()
            {
                (before.to, before.why) = (to as u32, Why::ByHand);
                continue;
            }
            let why = match &self.ties[from + 1..to] {
                [] => Why::Single,
                _ if self.is_all_brackets(from, to) => Why::Bracket,
                ties if ties.contains(&Tie::LookAlike) => Why::LookAlike,
                _ => Why::Burst,
            };
            self.pieces.push(Piece { from: from as u32, to: to as u32, why, set: false });
        }
    }

    /// Where to cut a stack that is too long: at its longest pause, or of several about as long, the one nearest the
    /// middle (the pauses of a time-lapse are all the same).
    fn cut(&self, from: usize, to: usize) -> Option<usize> {
        let span = self.items[to - 1].at.saturating_sub(self.items[from].at);
        if to - from <= self.rules.max_frames.max(1) && span <= self.rules.max_span_ms {
            return None;
        }
        let pause = |i: usize| self.items[i].at.saturating_sub(self.items[i - 1].at);
        let longest = (from + 1..to).map(pause).max()?;
        (from + 1..to).filter(|i| pause(*i) >= longest - longest / 5).min_by_key(|i| (2 * i).abs_diff(from + to))
    }
}

/// A stop in the making.
struct Group {
    /// The piece that begins it.
    piece: u32,
    frames: u32,
    since: i64,
    /// The last item of the last piece that ran on into it.
    last: u32,
    basis: ClockBasis,
}

/// Puts the pieces in the order of the walk and makes the last ties. The second list is of pieces that were added to a
/// group, as (group, piece).
fn group(items: &[Item], pieces: &[Piece], known: &Known, rules: &Rules) -> (Vec<Group>, Vec<(u32, u32)>) {
    let mut walk: Vec<_> = pieces.iter().enumerate().map(|(i, piece)| (items[piece.from as usize].order(), i as u32)).collect();
    walk.sort_unstable();
    let mut groups: Vec<Group> = Vec::with_capacity(pieces.len());
    let mut added = Vec::new();
    // The group each camera was in last.
    let mut latest: HashMap<u32, u32> = HashMap::new();
    for (_, at) in walk {
        let piece = &pieces[at as usize];
        let first = &items[piece.from as usize];
        let group = Group {
            piece: at,
            frames: piece.to - piece.from,
            since: first.at,
            last: piece.to - 1,
            basis: ClockBasis::Unknown.with_items(piece.items(items)),
        };
        if piece.set {
            groups.push(group);
            continue;
        }
        if first.hint == Hint::Join && !groups.is_empty() {
            let made = known.into_made.get(&first.key);
            let made = made.and_then(|made| groups.iter().rposition(|group| items[pieces[group.piece as usize].from as usize].key == *made));
            let number = made.unwrap_or(groups.len() - 1);
            // Explicit Join retains its existing authority, but any later
            // automatic continuation must see all the joined clock evidence.
            groups[number].basis = groups[number].basis.union(group.basis);
            added.push((number as u32, at));
            continue;
        }
        let open = latest.get(&first.body()).and_then(|open| Some((*open, groups.get_mut(*open as usize)?)));
        if let Some((number, open)) = open
            && !known.is_typed(open.last as usize)
            && !known.is_typed(piece.from as usize)
            && runs_on(items, open, &group, rules)
        {
            added.push((number, at));
            open.frames += group.frames;
            open.last = group.last;
            open.basis = open.basis.union(group.basis);
            continue;
        }
        latest.insert(first.body(), groups.len() as u32);
        groups.push(group);
    }
    added.sort_unstable();
    (groups, added)
}

/// Whether a stop goes on in another folder: a camera starts a new folder in the middle of a burst when the old one is
/// full. The file numbers must run on, or it is a copy of the photos somewhere else, and folders of different days are
/// different stops.
fn runs_on(items: &[Item], group: &Group, next: &Group, rules: &Rules) -> bool {
    let last = &items[group.last as usize];
    let first = &items[(next.last + 1 - next.frames) as usize];
    let numbers = first.number == last.number.saturating_add(1) || (last.number == LAST_NUMBER && first.number <= 1);
    first.lane != last.lane
        && group.basis.union(next.basis) != ClockBasis::Mixed
        && !first.clock_untrusted
        && !last.clock_untrusted
        && first.hint == Hint::None
        && dated(last.at)
        && dated(first.at)
        && numbers
        && (0..=rules.gap_ms).contains(&first.at.saturating_sub(last.at))
        && first.at.div_euclid(DAY_MS) == last.at.div_euclid(DAY_MS)
        && (group.frames + next.frames) as usize <= rules.max_frames
        && items[next.last as usize].at.saturating_sub(group.since) <= rules.max_span_ms
}

/// Writes the groups out as stops, and says whether the first of them asks to be joined to one that is not here.
fn write(items: &[Item], pieces: &[Piece], groups: &[Group], added: &[(u32, u32)], rules: &Rules) -> (Parts, bool) {
    let mut parts = Parts::with_room(groups.len(), items.len());
    let mut added = added.chunk_by(|a, b| a.0 == b.0).peekable();
    for (number, group) in groups.iter().enumerate() {
        let head = &pieces[group.piece as usize];
        let own = head.items(items);
        if head.set {
            parts.hands.push((number as u32, own.first().map_or(0, |item| item.lane as u32)));
        }
        if let Some(more) = added.next_if(|more| more[0].0 as usize == number) {
            let more: Vec<&Piece> = more.iter().map(|(_, piece)| &pieces[*piece as usize]).collect();
            write_joined(items, head, &more, rules, &mut parts);
            continue;
        }
        parts.frames.extend(own.iter().map(|item| item.key));
        let last = own.last().map_or(group.since, |item| item.at);
        if !head.set && last.saturating_sub(group.since) > rules.max_span_ms {
            parts.wide.push((number as u32, last));
        }
        parts.end_stop(head.why, group.since);
    }
    let first = groups.first().map(|group| &pieces[group.piece as usize]);
    let asks = first.is_some_and(|piece| !piece.set && items[piece.from as usize].hint == Hint::Join);
    (parts, asks)
}

/// Writes a stop made of several pieces.
fn write_joined(items: &[Item], head: &Piece, more: &[&Piece], rules: &Rules, parts: &mut Parts) {
    let mut why = head.why.max(Why::Burst);
    // Each photo, and whether its place was worked out rather than set by hand.
    let mut all: Vec<(&Item, bool)> = head.items(items).iter().map(|item| (item, !head.set)).collect();
    for piece in more {
        let own = piece.items(items);
        let by_hand = own.first().is_some_and(|item| item.hint == Hint::Join);
        why = why.max(if by_hand { Why::ByHand } else { piece.why });
        all.extend(own.iter().map(|item| (item, true)));
    }
    all.sort_unstable_by(|a, b| a.0.by_capture(b.0));
    let since = all.first().map_or(0, |(item, _)| item.at);
    let stop = parts.len() as u32;
    let is_far = |at: i64| if dated(at) { at.saturating_sub(since) > rules.max_span_ms } else { at != since };
    let far = all.iter().filter(|(item, worked_out)| *worked_out && is_far(item.at));
    // One entry for the last of the dated photos, and one for each folder of undated ones.
    for (item, _) in far {
        match parts.wide.last_mut() {
            Some((of, until)) if *of == stop && dated(item.at) => *until = item.at,
            Some((of, until)) if *of == stop && *until == item.at => {}
            _ => parts.wide.push((stop, item.at)),
        }
    }
    parts.frames.extend(all.iter().map(|(item, _)| item.key));
    parts.end_stop(why, since);
}
