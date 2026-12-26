//! What the run knows of each photo, one byte each, with tallies that make every count and every search for the next photo
//! quick however long the run is.

use std::ops::Range;

use super::{Counts, Mark, Scope};

/// One byte a photo: the person's mark, and what happened to it in this run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct State(u8);

impl State {
    const MARK: u8 = 0b11;
    pub(super) const SEEN: u8 = 1 << 2;
    pub(super) const SKIPPED: u8 = 1 << 3;
    /// First seen while the run was showing what was never seen, so that it does not vanish from under the person.
    pub(super) const FRESH: u8 = 1 << 4;
    /// Where the mark that was made on the review board is noted, beside the one that counts now.
    const BOARD: u8 = 5;

    pub(crate) fn mark(self) -> Mark {
        match self.0 & State::MARK {
            1 => Mark::Pick,
            2 => Mark::Reject,
            _ => Mark::None,
        }
    }

    fn bits(mark: Mark) -> u8 {
        match mark {
            Mark::None => 0,
            Mark::Pick => 1,
            Mark::Reject => 2,
        }
    }

    pub(super) fn marked(self, mark: Mark) -> State {
        State(self.0 & !State::MARK | State::bits(mark))
    }

    /// Notes that this mark was made on the review board. The note stays when the mark is taken back, so that it is right
    /// again when that is undone.
    pub(super) fn marked_on_board(self, mark: Mark) -> State {
        State(self.0 & !(State::MARK << State::BOARD) | State::bits(mark) << State::BOARD)
    }

    pub(super) fn has(self, bit: u8) -> bool {
        self.0 & bit != 0
    }

    pub(super) fn with(self, bit: u8, on: bool) -> State {
        State(if on { self.0 | bit } else { self.0 & !bit })
    }

    fn class(self) -> Class {
        match self.mark() {
            Mark::Pick => Class::Picked,
            Mark::Reject => Class::Rejected,
            Mark::None if !self.has(State::SEEN) => Class::NeverSeen,
            Mark::None => match (self.has(State::SKIPPED), self.has(State::FRESH)) {
                (true, false) => Class::Skipped,
                (true, true) => Class::FreshSkipped,
                (false, false) => Class::Undecided,
                (false, true) => Class::FreshUndecided,
            },
        }
    }

    pub(super) fn decided_on_board(self) -> bool {
        self.mark() != Mark::None && self.0 >> State::BOARD == State::bits(self.mark())
    }
}

/// Every photo is in exactly one of these. What a scope shows is some of them.
#[derive(Clone, Copy)]
enum Class {
    Picked,
    Rejected,
    NeverSeen,
    Skipped,
    Undecided,
    FreshSkipped,
    FreshUndecided,
}

const CLASSES: usize = 7;

/// Some of the classes, one bit each.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Classes(u8);

impl Classes {
    pub(super) const OPEN: Classes = Classes(!(Classes::of(Class::Picked) | Classes::of(Class::Rejected)));

    const fn of(class: Class) -> u8 {
        1 << class as u8
    }

    pub(super) fn shown_by(scope: Scope) -> Classes {
        let fresh = Classes::of(Class::FreshSkipped) | Classes::of(Class::FreshUndecided);
        match scope {
            Scope::All => Classes(!0),
            Scope::Undecided => Classes::OPEN,
            Scope::Left => Classes(Classes::of(Class::Undecided) | Classes::of(Class::FreshUndecided)),
            Scope::Picks => Classes(Classes::of(Class::Picked)),
            Scope::Rejects => Classes(Classes::of(Class::Rejected)),
            Scope::Skipped => Classes(Classes::of(Class::Skipped) | Classes::of(Class::FreshSkipped)),
            Scope::NeverSeen => Classes(Classes::of(Class::NeverSeen) | fresh),
        }
    }

    pub(super) fn and(self, other: Classes) -> Classes {
        Classes(self.0 & other.0)
    }

    fn hold(self, class: Class) -> bool {
        self.0 & Classes::of(class) != 0
    }

    fn sum<T: Copy + Into<u64>>(self, tally: &[T; CLASSES]) -> u64 {
        tally.iter().enumerate().filter(|(class, _)| self.0 >> class & 1 == 1).map(|(_, n)| (*n).into()).sum()
    }
}

/// Photos in each tallied block: small enough to look through, large enough that a million photos have few of them.
const BLOCK: usize = 1024;

#[derive(Clone, Debug)]
pub(super) struct Ledger {
    states: Vec<State>,
    blocks: Vec<[u16; CLASSES]>,
    totals: [u32; CLASSES],
    pub(super) counts: Counts,
    pub(super) on_board: usize,
}

impl Ledger {
    pub(super) fn new(states: Vec<State>, stops: usize) -> Ledger {
        let mut totals = [0u32; CLASSES];
        let mut blocks = Vec::with_capacity(states.len().div_ceil(BLOCK));
        for block in states.chunks(BLOCK) {
            let mut tally = [0u16; CLASSES];
            for state in block {
                tally[state.class() as usize] += 1;
            }
            for (total, n) in totals.iter_mut().zip(tally) {
                *total += u32::from(n);
            }
            blocks.push(tally);
        }
        let on_board = states.iter().filter(|state| state.decided_on_board()).count();
        let counts = Counts { photos: states.len(), stops, ..Counts::default() };
        let mut ledger = Ledger { states, blocks, totals, counts, on_board };
        ledger.count();
        ledger
    }

    fn count(&mut self) {
        let of = |class: Class| self.totals[class as usize] as usize;
        self.counts.picked = of(Class::Picked);
        self.counts.rejected = of(Class::Rejected);
        self.counts.never_seen = of(Class::NeverSeen);
        self.counts.skipped = of(Class::Skipped) + of(Class::FreshSkipped);
        self.counts.undecided = of(Class::Undecided) + of(Class::FreshUndecided);
    }

    pub(super) fn state(&self, pos: usize) -> State {
        self.states.get(pos).copied().unwrap_or_default()
    }

    pub(super) fn states(&self) -> &[State] {
        &self.states
    }

    pub(super) fn set(&mut self, pos: usize, state: State) {
        let Some(slot) = self.states.get_mut(pos) else { return };
        let old = std::mem::replace(slot, state);
        self.on_board = self.on_board + usize::from(state.decided_on_board()) - usize::from(old.decided_on_board());
        let (from, to) = (old.class() as usize, state.class() as usize);
        if from != to {
            self.blocks[pos / BLOCK][from] -= 1;
            self.blocks[pos / BLOCK][to] += 1;
            self.totals[from] -= 1;
            self.totals[to] += 1;
            self.count();
        }
    }

    /// How many photos are of these classes.
    pub(super) fn how_many(&self, classes: Classes) -> usize {
        classes.sum(&self.totals) as usize
    }

    pub(super) fn is(&self, pos: usize, classes: Classes) -> bool {
        self.states.get(pos).is_some_and(|state| classes.hold(state.class()))
    }

    /// The first photo of these classes at `from` or after it.
    pub(super) fn next(&self, from: usize, classes: Classes) -> Option<usize> {
        let block = from / BLOCK;
        let here = self.first_in(from..((block + 1) * BLOCK).min(self.states.len()), classes);
        here.or_else(|| {
            let further = self.blocks.get(block + 1..)?.iter().position(|tally| classes.sum(tally) > 0)?;
            let start = (block + 1 + further) * BLOCK;
            self.first_in(start..(start + BLOCK).min(self.states.len()), classes)
        })
    }

    /// The last photo of these classes before `to`.
    pub(super) fn previous(&self, to: usize, classes: Classes) -> Option<usize> {
        let to = to.min(self.states.len());
        let block = to / BLOCK;
        let here = self.last_in(block * BLOCK..to, classes);
        here.or_else(|| {
            let start = self.blocks.get(..block)?.iter().rposition(|tally| classes.sum(tally) > 0)? * BLOCK;
            self.last_in(start..start + BLOCK, classes)
        })
    }

    /// Quick for a range of any length: a stack made by hand can hold a whole folder.
    pub(super) fn first_in(&self, range: Range<usize>, classes: Classes) -> Option<usize> {
        if range.len() > BLOCK {
            return self.next(range.start, classes).filter(|pos| *pos < range.end);
        }
        let from = range.start;
        self.states.get(range)?.iter().position(|state| classes.hold(state.class())).map(|i| from + i)
    }

    pub(super) fn last_in(&self, range: Range<usize>, classes: Classes) -> Option<usize> {
        if range.len() > BLOCK {
            return self.previous(range.end, classes).filter(|pos| *pos >= range.start);
        }
        let from = range.start;
        self.states.get(range)?.iter().rposition(|state| classes.hold(state.class())).map(|i| from + i)
    }
}
