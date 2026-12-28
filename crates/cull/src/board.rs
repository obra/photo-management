//! The review board: one frozen, capture-ordered index of stacks. Legacy page
//! clients keep their page semantics; continuous clients materialize only a
//! bounded window and retain explicit drafts by exact row identity.

use std::collections::{BTreeMap, BTreeSet};

use crate::Key;
use crate::run::{Mark, Run, Scope};
use crate::stops::Why;

/// One stack on the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub stop: u32,
    /// A continuous row too large to display in full. Its frozen frame count
    /// is known in O(1); no pictures, keeps, or hidden count are materialized.
    /// Legacy page rows remain unchanged.
    pub oversized: Option<usize>,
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

const MAX_WINDOW_ROWS: usize = 100;
/// A hand-made stack may contain a whole folder. Don't allocate its entire
/// contents for every Board paint. Larger stacks are Stage-only navigation.
pub const MAX_WINDOW_STACK_FRAMES: usize = 256;

/// A draft contains user intent, not the current protected Picks. If an
/// external Undo removes a protected Pick, it must not quietly turn into
/// an explicit keep. The exact ordered row tuple prevents a draft from
/// being inherited by somebody else's changed stop.
#[derive(Clone, Debug)]
struct Draft {
    frames: Vec<Key>,
    hidden: usize,
    keep: BTreeSet<Key>,
}

impl Draft {
    fn from_row(row: &Row, run: &Run) -> Self {
        Self::new(row, row.keep.iter().copied().filter(|key| run.mark(*key) != Some(Mark::Pick)).collect())
    }

    fn new(row: &Row, keep: BTreeSet<Key>) -> Self {
        Self { frames: row.frames.clone(), hidden: row.hidden, keep }
    }

    fn matches(&self, row: &Row) -> bool {
        self.frames == row.frames && self.hidden == row.hidden
    }

    fn apply(&self, row: &mut Row, run: &Run) {
        row.chosen = true;
        row.proposed = None;
        // Picks are recomputed every time a row is rehydrated. The draft
        // remembers only explicit keep IDs, never a stale mark.
        row.keep = row.frames.iter().copied().filter(|key| self.keep.contains(key) || run.mark(*key) == Some(Mark::Pick)).collect();
    }
}

#[derive(Clone, Debug)]
struct Window {
    first: usize,
    count: usize,
    scope: Scope,
    valid: bool,
    epoch: u64,
    drafts: BTreeMap<u32, Draft>,
    /// Marks of the currently materialized frames. Even when the frame
    /// tuple and keep list stay the same, a newly rejected non-keep has
    /// changed what the user actually sees and invalidates its old proof.
    marks: Vec<Vec<Mark>>,
}

impl Window {
    fn new(first: usize, count: usize, scope: Scope) -> Self {
        Self { first, count, scope, valid: true, epoch: 1, drafts: BTreeMap::new(), marks: Vec::new() }
    }

    fn matches(&self, run: &Run) -> bool {
        self.valid && self.scope == run.scope()
    }

    /// The epoch is local to this Board object. The engine combines it with
    /// its own non-reused board-instance identity across resets.
    fn invalidate(&mut self, rows: &mut [Row]) {
        self.epoch += 1;
        for row in rows {
            row.on_screen = false;
        }
    }

    fn expected(&self, run: &Run, stop: u32) -> Row {
        let mut row = Row::new_window(run, stop);
        if let Some(draft) = self.drafts.get(&stop).filter(|d| d.matches(&row)) {
            draft.apply(&mut row, run);
        }
        row
    }

    fn materialize(&mut self, run: &Run, stop: u32) -> Row {
        let row = self.expected(run, stop);
        if self.drafts.get(&stop).is_some_and(|d| !d.matches(&row)) {
            self.drafts.remove(&stop);
        }
        row
    }
}

fn row_marks(run: &Run, row: &Row) -> Vec<Mark> {
    row.frames.iter().map(|key| run.mark(*key).unwrap_or_default()).collect()
}

fn listed_stops(run: &Run) -> (Vec<u32>, usize) {
    let stops: Vec<u32> =
        (0..run.stops().len()).filter(|stop| run.stops().is_stack(*stop) && run.open_and_shown(*stop)).map(|stop| stop as u32).collect();
    let at = stops.partition_point(|stop| *stop < run.place().stop);
    let at = if at == stops.len() { 0 } else { at };
    (stops, at)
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
    window: Option<Window>,
}

impl Board {
    /// The stacks of a run that have something undecided, in the order of the walk, open at the page of the stop the run is
    /// at or the next one after it.
    pub fn open(run: &Run, rows_per_page: usize) -> Board {
        let (stops, at) = listed_stops(run);
        let rows_per_page = rows_per_page.max(1);
        let mut board = Board { stops, rows_per_page, page: 0, rows: Vec::new(), cursor: Cursor::default(), window: None };
        board.turn_to(run, at / rows_per_page);
        board
    }

    /// Freeze the same ordered candidate index as a legacy page client,
    /// but open at the exact logical stop rather than a page boundary.
    /// The engine validates incoming requests; the core independently
    /// bounds even a direct caller's initial materialized window.
    pub fn open_window(run: &Run, rows: usize) -> Board {
        let (stops, first) = listed_stops(run);
        let count = rows.clamp(1, MAX_WINDOW_ROWS);
        let mut board = Board {
            stops,
            rows_per_page: count,
            page: 0,
            rows: Vec::new(),
            cursor: Cursor::default(),
            window: Some(Window::new(first, count, run.scope())),
        };
        board.load_window(run);
        board
    }

    pub fn window_start(&self) -> Option<usize> {
        self.window.as_ref().map(|w| w.first)
    }

    pub fn window_count(&self) -> Option<usize> {
        self.window.as_ref().map(|w| w.count)
    }

    /// Local revision only; never reuse this alone as an engine token
    /// after the Board has been replaced.
    pub fn window_epoch(&self) -> Option<u64> {
        self.window.as_ref().map(|w| w.epoch)
    }

    /// Image edits can retire renderer authority without changing any
    /// visible membership or draft. Keep view/cursor/drafts, but do not
    /// permit the old completed paint to become current after re-decoding.
    pub fn invalidate_window_presentation(&mut self) {
        if let Some(window) = &mut self.window {
            window.invalidate(&mut self.rows);
        }
    }

    pub fn window_matches(&self, run: &Run) -> bool {
        self.window.as_ref().is_some_and(|w| w.matches(run))
    }

    /// An absolute window over frozen stops: changing the range does not
    /// stage a photo, acknowledge a row, or write a mark. A no-op query is
    /// not a scroll, so an unchanged completed presentation remains live.
    pub fn set_window(&mut self, run: &Run, first: usize, rows: usize) -> bool {
        let valid_first = first < self.stops.len() || (first == 0 && self.stops.is_empty());
        if self.window.as_ref().is_some_and(|w| !w.matches(run)) {
            self.refresh_window(run);
            return false;
        }
        let Some(w) = self.window.as_mut() else { return false };
        if !valid_first || !(1..=MAX_WINDOW_ROWS).contains(&rows) {
            return false;
        }
        if (first, rows) == (w.first, w.count) {
            self.refresh_window(run);
            return true;
        }
        w.first = first;
        w.count = rows;
        self.load_window(run);
        if let Some(w) = &mut self.window {
            w.invalidate(&mut self.rows);
        }
        true
    }

    fn focused_key(&self) -> Option<Key> {
        self.rows.get(self.cursor.row)?.frames.get(self.cursor.frame).copied()
    }

    fn load_window(&mut self, run: &Run) {
        let anchor = self.focused_key();
        let Some(w) = &mut self.window else { return };
        self.rows = self.stops.iter().skip(w.first).take(w.count).map(|stop| w.materialize(run, *stop)).collect();
        w.marks = self.rows.iter().map(|row| row_marks(run, row)).collect();
        self.cursor = Cursor { row: 0, frame: self.rows.first().map_or(0, Row::entry) };
        if let Some(key) = anchor {
            self.point_at(key);
        }
    }

    fn refresh_window(&mut self, run: &Run) {
        let anchor = self.focused_key();
        let Some(w) = &mut self.window else { return };
        if !w.matches(run) {
            // The scope is an authority boundary. The engine opens a new
            // Board after a scope/partition change; this object can never
            // resume its old drafts or presentation by changing back.
            if w.valid {
                w.valid = false;
                w.drafts.clear();
                w.marks.clear();
                self.rows.clear();
                w.invalidate(&mut self.rows);
                self.cursor = Cursor::default();
            }
            return;
        }
        let mut marks = Vec::with_capacity(self.rows.len());
        let mut changed = false;
        for (i, old) in self.rows.iter_mut().enumerate() {
            let now = w.materialize(run, old.stop);
            let current = row_marks(run, &now);
            if !old.same_content(&now) || w.marks.get(i) != Some(&current) {
                *old = now;
                changed = true;
            }
            marks.push(current);
        }
        w.marks = marks;
        if changed {
            w.invalidate(&mut self.rows);
        }
        if let Some(row) = self.rows.get(self.cursor.row) {
            self.cursor.frame = self.cursor.frame.min(row.frames.len().saturating_sub(1));
        }
        if let Some(key) = anchor {
            self.point_at(key);
        }
    }

    /// Even if the caller has not refreshed yet, do not consume a draft
    /// or presentation against changed content/marks.
    fn window_row_current(&self, run: &Run, stop: u32) -> bool {
        let Some(w) = self.window.as_ref().filter(|w| w.matches(run)) else { return false };
        let Some(i) = self.rows.iter().position(|row| row.stop == stop) else { return false };
        let row = &self.rows[i];
        row.oversized.is_none() && row.same_content(&w.expected(run, stop)) && w.marks.get(i) == Some(&row_marks(run, row))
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
        if self.window.is_some() {
            return; // legacy paging must not discard continuous drafts
        }
        self.page = page.min(self.pages().saturating_sub(1));
        let from = self.page * self.rows_per_page;
        let stops = self.stops.iter().skip(from).take(self.rows_per_page);
        self.rows = stops.map(|stop| Row::new(run, *stop)).collect();
        self.cursor = Cursor::default();
        self.cursor.frame = self.rows.first().map_or(0, Row::entry);
    }

    /// The next page that still has something undecided, or `None` when there is none after this one.
    pub fn next_open_page(&self, run: &Run) -> Option<usize> {
        if self.window.is_some() {
            return None;
        }
        let from = (self.page + 1) * self.rows_per_page;
        let next = self.stops.get(from..)?.iter().position(|stop| run.open_and_shown(*stop as usize))?;
        Some((from + next) / self.rows_per_page)
    }

    /// Another number of rows fits now. The stack that was at the top stays on the page.
    pub fn set_rows_per_page(&mut self, run: &Run, rows: usize) {
        if self.window.is_some() {
            return;
        }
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
        if self.window.is_some() {
            self.refresh_window(run);
            return;
        }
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
        // The engine additionally echoes the current window token on a
        // completed paint; here refuse stale row content even in direct use.
        if self.window.is_some() && !self.window_row_current(run, stop) {
            return;
        }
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
        if self.window.is_some() {
            return self.toggle_window(run);
        }
        let row = self.rows.get_mut(self.cursor.row)?;
        let key = *row.frames.get(self.cursor.frame)?;
        Some(row.toggle(run, key))
    }

    /// Keeps the photo under the cursor in place of whatever else the row would have kept: "that one instead". Photos picked
    /// before stay.
    pub fn keep_only(&mut self, run: &Run) -> Option<Key> {
        if self.window.is_some() {
            return self.keep_only_window(run);
        }
        let row = self.rows.get_mut(self.cursor.row)?;
        let key = *row.frames.get(self.cursor.frame)?;
        row.keep.retain(|kept| *kept == key || run.mark(*kept) == Some(Mark::Pick));
        if !row.keep.contains(&key) {
            row.keep.push(key);
        }
        row.chosen = true;
        Some(key)
    }

    fn toggle_window(&mut self, run: &Run) -> Option<Toggled> {
        let row = self.rows.get(self.cursor.row)?;
        let stop = row.stop;
        let key = *row.frames.get(self.cursor.frame)?;
        if !self.window_row_current(run, stop) {
            return None;
        }
        if run.mark(key) == Some(Mark::Pick) {
            return Some(Toggled::StaysPicked);
        }
        let w = self.window.as_mut()?;
        // The first toggle takes responsibility for the other proposed
        // keeps (including a bracket's retained exposures). Subsequent
        // toggles change only the sparse explicit draft.
        let draft = w.drafts.entry(stop).or_insert_with(|| Draft::from_row(row, run));
        let toggled = if draft.keep.remove(&key) {
            Toggled::Dropped
        } else {
            draft.keep.insert(key);
            Toggled::Kept
        };
        self.refresh_window(run);
        Some(toggled)
    }

    fn keep_only_window(&mut self, run: &Run) -> Option<Key> {
        let row = self.rows.get(self.cursor.row)?;
        let stop = row.stop;
        let key = *row.frames.get(self.cursor.frame)?;
        if !self.window_row_current(run, stop) {
            return None;
        }
        let w = self.window.as_mut()?;
        w.drafts.insert(stop, Draft::new(row, BTreeSet::from([key])));
        self.refresh_window(run);
        Some(key)
    }

    /// Only a single current, fully presented row may be applied. The
    /// engine still checks its actual decision stamp and companion policy.
    pub fn plan_visible_row(&self, run: &Run, stop: u32) -> Option<PageCommit> {
        if !self.window_row_current(run, stop) {
            return None;
        }
        let row = self.rows.iter().find(|row| row.stop == stop && row.on_screen && !row.keep.is_empty())?;
        let commit = plan(run, &[Choice { stop, keep: row.keep.clone() }]);
        (!commit.is_empty()).then_some(commit)
    }

    /// After the engine carries out its validated single-row transaction,
    /// keep the fixed index and current viewport. Only the applied draft
    /// is consumed. Undo/Redo comes in via Run::sync and refresh.
    pub fn committed_in_place(&mut self, run: &mut Run, commit: &PageCommit) {
        let [row] = commit.rows.as_slice() else { return };
        let Some(w) = self.window.as_mut().filter(|w| w.matches(run)) else { return };
        if !self.rows.iter().any(|r| r.stop == row.stop) {
            return;
        }
        run.marked_on_board(commit.marks());
        w.drafts.remove(&row.stop);
        // The physical transaction may already have synced the run before
        // this callback. Still invalidate any prior paint acknowledgment.
        w.invalidate(&mut self.rows);
        self.refresh_window(run);
    }

    /// What Return does now: only to rows that were on screen as they are, and only to rows with a keep.
    pub fn plan_commit(&self, run: &Run) -> PageCommit {
        if self.window.is_some() {
            return PageCommit::default(); // continuous mode is row-only
        }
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
        if self.window.is_some() {
            return Turned::Edge;
        }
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
    fn new_window(run: &Run, stop: u32) -> Row {
        let n = run.stops().range(stop as usize).len();
        if n <= MAX_WINDOW_STACK_FRAMES {
            return Self::new(run, stop);
        }
        // No frame/mark enumeration, even if the current scope hides most
        // of this stack. The explicit Stage action can resolve exact scope.
        Row { stop, oversized: Some(n), frames: Vec::new(), hidden: 0, proposed: None, keep: Vec::new(), chosen: false, on_screen: false }
    }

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
        let hidden = positions().len() - frames.len() + run.stops().left_out_count(stop as usize);
        Row { stop, oversized: None, frames, hidden, proposed, keep, chosen: false, on_screen: false }
    }

    /// Presentation content, excluding the acknowledgment itself.
    fn same_content(&self, other: &Row) -> bool {
        self.stop == other.stop
            && self.oversized == other.oversized
            && self.frames == other.frames
            && self.hidden == other.hidden
            && self.proposed == other.proposed
            && self.keep == other.keep
            && self.chosen == other.chosen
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
