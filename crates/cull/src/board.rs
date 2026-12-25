//! The review board: many stacks on a page, one row each, committed a page at a time (docs/design.md, *The review board*).
//!
//! What the board lists is fixed when it is opened, so that page 3 stays page 3 while pages are committed and there is a way
//! back to what was done on it.

use crate::Key;
use crate::run::{Mark, Run};
use crate::stops::Why;

/// One stack on the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub stop: u32,
    /// Its photos in capture order, without undecided ones that the run's scope hides.
    pub frames: Vec<Key>,
    /// How many more are in the library's stack: hidden by the scope, or not in the run. They are never rejected from here.
    pub hidden: usize,
    /// The recommended frame, when there is one and the person has not picked from this stack before. `None` is a stack that
    /// is too close to call, or that nothing is known about: it has to be chosen from. A bracket has none either.
    pub proposed: Option<Key>,
    /// What committing the page keeps: the photos that were picked before, and the proposal or what the person chose. Of a
    /// bracket that is every exposure not turned down, until the person drops one.
    pub keep: Vec<Key>,
    /// The person has chosen here. The row no longer follows the recommendation.
    pub chosen: bool,
    /// The whole row, as it is now, has been on screen with every picture drawn. Only such rows are committed.
    pub on_screen: bool,
}

/// What Space did to a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Toggled {
    Kept,
    /// It is not a keep any more. With no keep left, the row is left alone.
    Dropped,
    /// It was picked before, and the board does not take picks back.
    StaysPicked,
}

/// A frame on the page, both counted from 0.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cursor {
    pub row: usize,
    pub frame: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Up,
    Down,
    Left,
    Right,
}

/// Where a page commit leads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turned {
    To(usize),
    /// Nothing undecided is on a page after this one. There can be on one before it, and photos that stand alone are not on
    /// the board at all.
    Edge,
    /// Everything in the run is decided or skipped.
    Finished,
}

/// What to keep of one stack.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Choice {
    pub stop: u32,
    pub keep: Vec<Key>,
}

/// What a page commit does to one stack.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RowCommit {
    pub stop: u32,
    /// New picks.
    pub pick: Vec<Key>,
    /// Those of them that were rejects until now, which the person chose all the same.
    pub was_rejected: Vec<Key>,
    /// Picked before, and still.
    pub also_kept: Vec<Key>,
    pub reject: Vec<Key>,
    /// Undecided or unknown, but not shown: they stay as they are.
    pub left_out: Vec<Key>,
}

/// What a page commit does, to be carried out and undone as one step.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PageCommit {
    /// The page to come back to when it is undone.
    pub page: usize,
    /// Only the stacks in which something changes.
    pub rows: Vec<RowCommit>,
    /// Stacks without a keep. Nothing happens to them, and they stay in the backlog.
    pub left_alone: Vec<u32>,
    /// Stacks with a keep that were never fully on screen as they are now. Nothing happens to them either.
    pub not_seen: Vec<u32>,
    /// The marks of everything that changes, as they were.
    pub before: Vec<(Key, Mark)>,
}

impl PageCommit {
    /// Every photo that changes, with its new mark.
    pub fn marks(&self) -> impl Iterator<Item = (Key, Mark)> + '_ {
        self.rows.iter().flat_map(|row| {
            let picks = row.pick.iter().map(|key| (*key, Mark::Pick));
            picks.chain(row.reject.iter().map(|key| (*key, Mark::Reject)))
        })
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    fn add(&mut self, run: &Run, choice: &Choice) {
        let stop = choice.stop as usize;
        let range = run.stops().range(stop);
        let is_kept = |key: &Key| choice.keep.contains(key);
        if !run.stops().frames(stop).iter().any(is_kept) {
            self.left_alone.push(choice.stop);
            return;
        }
        let mut row = RowCommit { stop: choice.stop, ..RowCommit::default() };
        for pos in range {
            let key = run.stops().all()[pos];
            let mark = run.state(pos).mark();
            match mark {
                Mark::Pick => row.also_kept.push(key),
                _ if is_kept(&key) => {
                    row.pick.push(key);
                    if mark == Mark::Reject {
                        row.was_rejected.push(key);
                    }
                }
                Mark::Reject => {}
                Mark::None if run.is_shown(pos) => row.reject.push(key),
                Mark::None => row.left_out.push(key),
            }
            if mark != Mark::Pick && (is_kept(&key) || (mark == Mark::None && run.is_shown(pos))) {
                self.before.push((key, mark));
            }
        }
        row.left_out.extend(run.stops().left_out(stop));
        if !row.pick.is_empty() || !row.reject.is_empty() {
            self.rows.push(row);
        }
    }
}

/// What keeping these photos of these stacks does. Stacks without a keep are left alone, photos that were decided before
/// stay decided unless they are kept by name, and what the run's scope hides is never rejected.
pub fn plan(run: &Run, choices: &[Choice]) -> PageCommit {
    let mut commit = PageCommit::default();
    let mut done: Vec<u32> = Vec::with_capacity(choices.len());
    for choice in choices {
        // A stack named twice would be decided twice.
        if !done.contains(&choice.stop) {
            done.push(choice.stop);
            commit.add(run, choice);
        }
    }
    commit
}

/// The board as it is open now. It belongs to the stops of its run: after [`Run::restack`] or [`Run::drop_photos`], open it
/// again.
#[derive(Clone, Debug)]
pub struct Board {
    stops: Vec<u32>,
    rows_per_page: usize,
    page: usize,
    rows: Vec<Row>,
    cursor: Cursor,
}

impl Board {
    /// The stacks of a run that have something undecided, in the order of the walk, open at the page of the stop the run is
    /// at or the next one after it.
    pub fn open(run: &Run, rows_per_page: usize) -> Board {
        let stops: Vec<u32> =
            (0..run.stops().len()).filter(|stop| run.stops().is_stack(*stop) && run.open_and_shown(*stop)).map(|stop| stop as u32).collect();
        let at = stops.partition_point(|stop| *stop < run.place().stop);
        let at = if at == stops.len() { 0 } else { at };
        let rows_per_page = rows_per_page.max(1);
        let mut board = Board { stops, rows_per_page, page: 0, rows: Vec::new(), cursor: Cursor::default() };
        board.turn_to(run, at / rows_per_page);
        board
    }

    /// How many stacks were listed when it was opened.
    pub fn stacks(&self) -> usize {
        self.stops.len()
    }

    pub fn pages(&self) -> usize {
        self.stops.len().div_ceil(self.rows_per_page)
    }

    pub fn page(&self) -> usize {
        self.page
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub fn cursor(&self) -> Cursor {
        self.cursor
    }

    /// Turns to a page (the last one, if there are fewer). What was chosen on the page before and not committed is gone.
    pub fn turn_to(&mut self, run: &Run, page: usize) {
        self.page = page.min(self.pages().saturating_sub(1));
        let from = self.page * self.rows_per_page;
        let stops = self.stops.iter().skip(from).take(self.rows_per_page);
        self.rows = stops.map(|stop| Row::new(run, *stop)).collect();
        self.cursor = Cursor::default();
        self.cursor.frame = self.rows.first().map_or(0, Row::entry);
    }

    /// The next page that still has something undecided, or `None` when there is none after this one.
    pub fn next_open_page(&self, run: &Run) -> Option<usize> {
        let from = (self.page + 1) * self.rows_per_page;
        let next = self.stops.get(from..)?.iter().position(|stop| run.open_and_shown(*stop as usize))?;
        Some((from + next) / self.rows_per_page)
    }

    /// Another number of rows fits now. The stack that was at the top stays on the page.
    pub fn set_rows_per_page(&mut self, run: &Run, rows: usize) {
        let top = self.page * self.rows_per_page;
        if rows.max(1) != self.rows_per_page {
            self.rows_per_page = rows.max(1);
            self.turn_to(run, top / self.rows_per_page);
        }
    }

    /// Takes over recommendations ([`Run::set_best`]) and decisions made elsewhere ([`Run::sync`]) that came in since, on the
    /// rows where the person has not chosen. A row that changes has to be on screen again before it can be committed: nobody
    /// has seen it like this.
    pub fn refresh(&mut self, run: &Run) {
        for row in self.rows.iter_mut().filter(|row| !row.is_up_to_date(run)) {
            let mut now = Row::new(run, row.stop);
            if row.chosen {
                now.chosen = true;
                now.proposed = None;
                now.keep = now.frames.iter().copied().filter(|key| row.keep.contains(key) || run.mark(*key) == Some(Mark::Pick)).collect();
            }
            *row = now;
        }
        if let Some(row) = self.rows.get(self.cursor.row) {
            self.cursor.frame = self.cursor.frame.min(row.frames.len().saturating_sub(1));
        }
    }

    /// A row, with every picture in it, has been on screen as it is now. That is seeing its photos.
    pub fn on_screen(&mut self, run: &mut Run, stop: u32) {
        if let Some(row) = self.rows.iter_mut().find(|row| row.stop == stop) {
            row.on_screen = true;
            run.see(&row.frames);
        }
    }

    /// Moves the cursor; false at the edge of the page.
    pub fn step(&mut self, step: Step) -> bool {
        let Cursor { row, frame } = self.cursor;
        let last_frame = |row: usize| self.rows.get(row).map_or(0, |row| row.frames.len().saturating_sub(1));
        let to = match step {
            Step::Up => row.checked_sub(1).map(|row| Cursor { row, frame: frame.min(last_frame(row)) }),
            Step::Down => (row + 1 < self.rows.len()).then(|| Cursor { row: row + 1, frame: frame.min(last_frame(row + 1)) }),
            Step::Left => frame.checked_sub(1).map(|frame| Cursor { row, frame }),
            Step::Right => (frame < last_frame(row)).then_some(Cursor { row, frame: frame + 1 }),
        };
        self.cursor = to.unwrap_or(self.cursor);
        to.is_some()
    }

    /// Puts the cursor on a photo of this page, as a click does.
    pub fn point_at(&mut self, key: Key) -> bool {
        let at = self.rows.iter().enumerate().find_map(|(row, of)| Some(Cursor { row, frame: of.frames.iter().position(|frame| *frame == key)? }));
        self.cursor = at.unwrap_or(self.cursor);
        at.is_some()
    }

    /// Keeps the photo under the cursor, or no longer. Nothing else in the row changes.
    pub fn toggle(&mut self, run: &Run) -> Option<Toggled> {
        let row = self.rows.get_mut(self.cursor.row)?;
        let key = *row.frames.get(self.cursor.frame)?;
        Some(row.toggle(run, key))
    }

    /// Keeps the photo under the cursor in place of whatever else the row would have kept: "that one instead". Photos picked
    /// before stay.
    pub fn keep_only(&mut self, run: &Run) -> Option<Key> {
        let row = self.rows.get_mut(self.cursor.row)?;
        let key = *row.frames.get(self.cursor.frame)?;
        row.keep.retain(|kept| *kept == key || run.mark(*kept) == Some(Mark::Pick));
        if !row.keep.contains(&key) {
            row.keep.push(key);
        }
        row.chosen = true;
        Some(key)
    }

    /// What Return does now: only to rows that were on screen as they are, and only to rows with a keep.
    pub fn plan_commit(&self, run: &Run) -> PageCommit {
        let (ready, others): (Vec<&Row>, Vec<&Row>) = self.rows.iter().partition(|row| row.on_screen && row.is_up_to_date(run));
        let choices: Vec<Choice> = ready.iter().map(|row| Choice { stop: row.stop, keep: row.keep.clone() }).collect();
        let mut commit = plan(run, &choices);
        commit.page = self.page;
        for row in others {
            if row.keep.is_empty() { &mut commit.left_alone } else { &mut commit.not_seen }.push(row.stop);
        }
        commit
    }

    /// The planned commit has been carried out: tells the run, and turns to the next page with something undecided.
    pub fn committed(&mut self, run: &mut Run, commit: &PageCommit) -> Turned {
        let finished = run.marked_on_board(commit.marks());
        let next = self.next_open_page(run);
        self.turn_to(run, next.unwrap_or(self.page));
        match next {
            Some(page) => Turned::To(page),
            None if finished => Turned::Finished,
            None => Turned::Edge,
        }
    }
}

impl Row {
    fn new(run: &Run, stop: u32) -> Row {
        let positions = || run.stops().range(stop as usize);
        let key = |pos: usize| run.stops().all()[pos];
        let mark = |pos: usize| run.state(pos).mark();
        let picked: Vec<Key> = positions().filter(|pos| mark(*pos) == Mark::Pick).map(key).collect();
        let frames: Vec<Key> = positions().filter(|pos| mark(*pos) != Mark::None || run.is_shown(*pos)).map(key).collect();
        // Never proposes what the person has turned down, or anything where they have already picked.
        let is_bracket = run.stops().why(stop as usize) == Why::Bracket;
        let proposed = run.best(stop).filter(|best| !is_bracket && picked.is_empty() && frames.contains(best) && run.mark(*best) == Some(Mark::None));
        let keep = if is_bracket {
            frames.iter().copied().filter(|key| run.mark(*key) != Some(Mark::Reject)).collect()
        } else if picked.is_empty() {
            proposed.into_iter().collect()
        } else {
            picked
        };
        let hidden = positions().len() - frames.len() + run.stops().left_out(stop as usize).count();
        Row { stop, frames, hidden, proposed, keep, chosen: false, on_screen: false }
    }

    /// Whether the row says what is so now. What the person chose stays theirs whatever else happens.
    fn is_up_to_date(&self, run: &Run) -> bool {
        let now = Row::new(run, self.stop);
        now.frames == self.frames && now.hidden == self.hidden && (self.chosen || (now.proposed, &now.keep) == (self.proposed, &self.keep))
    }

    /// The frame the cursor starts at: the first that is kept, else the first.
    fn entry(&self) -> usize {
        self.frames.iter().position(|key| self.keep.contains(key)).unwrap_or(0)
    }

    fn toggle(&mut self, run: &Run, key: Key) -> Toggled {
        if run.mark(key) == Some(Mark::Pick) {
            return Toggled::StaysPicked;
        }
        self.chosen = true;
        if let Some(at) = self.keep.iter().position(|kept| *kept == key) {
            self.keep.remove(at);
            return Toggled::Dropped;
        }
        self.keep.push(key);
        Toggled::Kept
    }
}
