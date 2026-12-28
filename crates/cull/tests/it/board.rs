use std::collections::{BTreeMap, BTreeSet};

use lightcraft_cull::Key;
use lightcraft_cull::board::{Board, Choice, Cursor, Step, Toggled, Turned, plan};
use lightcraft_cull::run::{Mark, Run, Scope};
use lightcraft_cull::stops::restrict;
use proptest::prelude::{any, prop, prop_assert, prop_assert_eq, proptest};

use crate::library::{choice, library, small_rules};
use crate::run::{at_exposures, run_of, stops_of};

fn show_all(board: &mut Board, run: &mut Run) {
    for stop in board.rows().iter().map(|row| row.stop).collect::<Vec<_>>() {
        board.on_screen(run, stop);
    }
}

proptest! {
    #[test]
    fn a_page_only_does_what_its_rows_say(
        library in library(60), marks in choice(), sieve in choice(), scope in prop::sample::select(vec![Scope::All, Scope::Undecided, Scope::NeverSeen]),
        keeps in choice(), elsewhere in choice(), rows in 1..5usize, presses in prop::collection::vec(any::<(u8, u8)>(), 0..12),
    ) {
        let stops = restrict(&library.split(&small_rules()), &|key| sieve.of(key, 5) > 0);
        let mut marked: BTreeMap<Key, Mark> = stops.all().iter().map(|key| (*key, [Mark::None, Mark::None, Mark::None, Mark::Pick, Mark::Reject][marks.of(*key, 5) as usize])).collect();
        let mut run = Run::new(stops, |key| marked[&key]);
        run.set_scope(scope);
        for stop in 0..run.stops().len() as u32 {
            let frames = run.stops().frames(stop as usize);
            let best = frames[keeps.of(frames[0], frames.len() as u64) as usize];
            run.set_best(stop, (keeps.of(best, 2) == 0).then_some(best));
        }
        let mut board = Board::open(&run, rows);
        for (steps, what) in presses {
            for _ in 0..steps % 7 {
                board.step([Step::Down, Step::Right, Step::Up, Step::Left][usize::from(what) % 4]);
            }
            board.toggle(&run);
        }
        for row in board.rows().iter().map(|row| row.stop).filter(|stop| keeps.of(u64::from(*stop), 4) > 0).collect::<Vec<_>>() {
            board.on_screen(&mut run, row);
        }
        // Meanwhile, in another window.
        let changed: Vec<Key> = marked.keys().copied().filter(|key| elsewhere.of(*key, 6) == 0).collect();
        for key in &changed {
            marked.insert(*key, [Mark::None, Mark::Pick, Mark::Reject][elsewhere.of(key + 1, 3) as usize]);
        }
        run.sync(&changed, |key| marked[&key]);
        let commit = board.plan_commit(&run);
        let listed: BTreeSet<u32> = board.rows().iter().map(|row| row.stop).collect();
        let changed: BTreeMap<Key, Mark> = commit.marks().collect();
        prop_assert_eq!(changed.len(), commit.marks().count(), "a photo is decided once");
        prop_assert_eq!(commit.before.iter().map(|(key, _)| *key).collect::<BTreeSet<_>>(), changed.keys().copied().collect::<BTreeSet<_>>());
        for (key, mark) in &changed {
            let row = board.rows().iter().find(|row| Some(row.stop as usize) == run.stops().stop_of(*key)).unwrap();
            prop_assert!(row.on_screen && !row.keep.is_empty() && row.frames.contains(key));
            prop_assert_eq!(row.keep.contains(key), *mark == Mark::Pick);
            // A decision that stands is only changed by choosing that very photo.
            prop_assert!(marked[key] == Mark::None || (row.chosen && *mark == Mark::Pick));
        }
        prop_assert!(commit.left_alone.iter().chain(&commit.not_seen).all(|stop| listed.contains(stop)));

        // Undo is exact.
        let before = *run.counts();
        run.marked_on_board(commit.marks());
        prop_assert_eq!(run.decided_on_board(), changed.len());
        run.sync(&commit.before.iter().map(|(key, _)| *key).collect::<Vec<_>>(), |key| marked[&key]);
        prop_assert_eq!(*run.counts(), before);
        prop_assert_eq!(run.decided_on_board(), 0);
    }
}

fn window_stops(board: &Board) -> Vec<u32> {
    board.rows().iter().map(|row| row.stop).collect()
}

fn assert_window_retains_drafts(board: &mut Board, run: &mut Run) {
    let before = *run.counts();
    assert!(board.point_at(61));
    board.keep_only(run);
    assert_eq!(board.rows()[5].keep, [60, 61]);
    assert!(board.rows()[5].chosen);
    assert!(board.plan_visible_row(run, 5).is_none(), "unread row is never ready");
    board.on_screen(run, 5);
    assert!(board.plan_visible_row(run, 5).is_some());

    // Scroll across the former six-row boundary, choose another draft, and
    // return. The old row must not count as a currently presented row.
    assert!(board.set_window(run, 12, 6));
    assert_eq!(board.window_start(), Some(12));
    assert_eq!(window_stops(board), [12, 13, 14, 15, 16, 17]);
    assert!(!board.point_at(61));
    assert!(board.plan_visible_row(run, 5).is_none());
    assert!(board.point_at(131));
    board.keep_only(run);
    assert!(board.set_window(run, 0, 6));
    assert_eq!(window_stops(board), [0, 1, 2, 3, 4, 5]);
    let row = &board.rows()[5];
    assert!(row.chosen && !row.on_screen);
    assert_eq!(row.keep, [60, 61], "the exact user's draft survives navigation");
    assert!(board.plan_visible_row(run, 5).is_none());
    assert_eq!(run.counts().picked, before.picked);
    assert_eq!(run.counts().rejected, before.rejected);
    assert_eq!(run.mark(61), Some(Mark::None));
    assert_eq!(run.mark(131), Some(Mark::None));
}

#[test]
fn continuous_window_retains_exact_drafts_and_requires_current_row_presentation() {
    let mut run = run_of(&[3; 20]);
    // A previously picked frame remains protected even when the person
    // chooses a different keep by name. Stop 5 consists of keys 60..63.
    run.sync(&[60], |_| Mark::Pick);
    let mut board = Board::open_window(&run, 6);
    assert_eq!(board.window_start(), Some(0));
    assert_eq!(board.stacks(), 20);
    assert_eq!(window_stops(&board), [0, 1, 2, 3, 4, 5]);
    assert_window_retains_drafts(&mut board, &mut run);

    board.on_screen(&mut run, 5);
    // Reading the same logical viewport again is not scrolling. Its
    // completed presentation stays live so an ordinary refresh cannot
    // disable every visible commit on each UI pass.
    assert!(board.set_window(&run, 0, 6));
    let commit = board.plan_visible_row(&run, 5).expect("current presented row");
    assert_eq!(commit.rows.len(), 1);
    assert_eq!(commit.rows[0].stop, 5);
    assert_eq!(commit.rows[0].also_kept, [60]);
    assert_eq!(commit.rows[0].pick, [61]);
    assert_eq!(commit.rows[0].reject, [62]);
    assert_eq!(commit.before, [(61, Mark::None), (62, Mark::None)]);
    let place = run.place();
    board.committed_in_place(&mut run, &commit);
    assert_eq!(run.place(), place);
    assert_eq!(board.window_start(), Some(0), "committing does not turn a page");
    assert_eq!(window_stops(&board), [0, 1, 2, 3, 4, 5]);
    assert_eq!(board.stacks(), 20, "committed rows keep their stable logical index");
    assert_eq!(run.mark(60), Some(Mark::Pick));
    assert_eq!(run.mark(61), Some(Mark::Pick));
    assert_eq!(run.mark(62), Some(Mark::Reject));
    assert_eq!(run.mark(131), Some(Mark::None));

    // The pure Run ledger mirrors an external Undo; the viewport neither
    // jumps nor loses the independent draft.
    run.sync(&[61, 62], |_| Mark::None);
    board.refresh(&run);
    assert_eq!(board.window_start(), Some(0));
    assert_eq!(run.mark(60), Some(Mark::Pick));
    assert_eq!(run.mark(61), Some(Mark::None));
    assert_eq!(run.mark(62), Some(Mark::None));
    assert!(board.set_window(&run, 12, 6));
    assert_eq!(board.rows()[0].keep, [131]);
    assert!(board.rows()[0].chosen);
}

#[test]
fn continuous_window_is_bounded_and_reconciles_a_retained_draft_with_new_protected_picks() {
    let mut run = run_of(&[3; 120]);
    run.go_to(610);
    let mut board = Board::open_window(&run, 6);
    assert_eq!(board.window_start(), Some(60), "start at the exact stop, not its six-row page");
    assert_eq!(window_stops(&board), [60, 61, 62, 63, 64, 65]);
    assert_eq!(board.stacks(), 120);
    assert!(!board.set_window(&run, 0, 0));
    assert!(!board.set_window(&run, 0, 101));
    assert!(!board.set_window(&run, 120, 6));
    assert!(!board.set_window(&run, usize::MAX, usize::MAX));
    assert_eq!(board.window_start(), Some(60));
    assert!(board.set_window(&run, 117, 6));
    assert_eq!(window_stops(&board), [117, 118, 119], "a tail window is clipped, not padded or expanded");

    assert!(board.set_window(&run, 0, 6));
    assert!(board.point_at(11));
    board.keep_only(&run);
    board.on_screen(&mut run, 0);
    assert!(board.set_window(&run, 6, 6));
    // Another window picked key 12. The old draft may be kept, but the
    // new protected pick must be merged into the current row before it
    // can be shown/applied. Old presentation cannot approve this.
    run.sync(&[12], |_| Mark::Pick);
    assert!(board.set_window(&run, 0, 6));
    let row = &board.rows()[0];
    assert_eq!(row.keep.iter().copied().collect::<BTreeSet<_>>(), BTreeSet::from([11, 12]));
    assert!(row.chosen && !row.on_screen);
    assert!(board.plan_visible_row(&run, 0).is_none());
    board.on_screen(&mut run, 0);
    let commit = board.plan_visible_row(&run, 0).unwrap();
    assert_eq!(commit.rows[0].also_kept, [12]);
    assert_eq!(commit.rows[0].pick, [11]);
    assert_eq!(commit.rows[0].reject, [10]);
}

#[test]
fn the_board_lists_stacks_with_something_undecided_from_where_the_run_is() {
    let mut run = run_of(&[3, 1, 2, 2, 1, 4, 2]);
    run.sync(&[30, 31], |_| Mark::Reject);
    run.go_to(50);
    let board = Board::open(&run, 2);
    assert_eq!((board.stacks(), board.pages(), board.page()), (4, 2, 1));
    assert_eq!(board.rows().iter().map(|row| row.stop).collect::<Vec<_>>(), [5, 6]);
    run.go_to(10);
    assert_eq!(Board::open(&run, 2).page(), 0);
}

#[test]
fn a_clear_best_is_proposed_and_a_tie_has_to_be_chosen() {
    let mut run = run_of(&[3, 3, 3, 3]);
    run.set_best(0, Some(11));
    run.set_best(2, Some(32));
    run.set_best(3, Some(42));
    run.sync(&[32, 40], |key| if key == 40 { Mark::Pick } else { Mark::Reject });
    let mut board = Board::open(&run, 4);
    let proposals: Vec<_> = board.rows().iter().map(|row| row.proposed).collect();
    assert_eq!(proposals, [Some(11), None, None, None], "never a photo that was turned down, nor beside a pick");
    show_all(&mut board, &mut run);
    let commit = board.plan_commit(&run);
    assert_eq!(commit.left_alone, [1, 2]);
    let rows: Vec<_> = commit.rows.iter().map(|row| (row.stop, row.pick.clone(), row.also_kept.clone(), row.reject.clone())).collect();
    assert_eq!(rows, [(0, vec![11], vec![], vec![10, 12]), (3, vec![], vec![40], vec![41, 42])]);
}

#[test]
fn space_keeps_and_lets_go_and_the_cursor_stays_on_the_page() {
    let mut run = run_of(&[3, 2]);
    run.set_best(0, Some(11));
    run.sync(&[21], |_| Mark::Pick);
    let mut board = Board::open(&run, 5);
    assert_eq!(board.cursor(), Cursor { row: 0, frame: 1 }, "it starts at the proposal");
    assert_eq!(board.toggle(&run), Some(Toggled::Dropped));
    assert!(board.rows()[0].keep.is_empty());
    assert!(board.step(Step::Right) && !board.step(Step::Right));
    assert_eq!((board.toggle(&run), board.rows()[0].keep.clone()), (Some(Toggled::Kept), vec![12]));
    assert!(board.step(Step::Left));
    board.keep_only(&run);
    assert_eq!(board.rows()[0].keep, [11]);
    assert!(board.step(Step::Down) && !board.step(Step::Down));
    assert_eq!(board.toggle(&run), Some(Toggled::StaysPicked));
    assert!(board.point_at(20) && !board.point_at(99));
    assert_eq!(board.cursor(), Cursor { row: 1, frame: 0 });
}

#[test]
fn only_rows_that_were_on_screen_as_they_are_now_are_committed() {
    let mut run = run_of(&[3, 3]);
    run.set_best(0, Some(10));
    let mut board = Board::open(&run, 5);
    show_all(&mut board, &mut run);
    assert_eq!(run.counts().never_seen, 0);
    // A verdict arrives after the row was drawn: it has to be seen first.
    run.set_best(1, Some(22));
    board.refresh(&run);
    let commit = board.plan_commit(&run);
    assert_eq!((commit.rows.len(), &commit.not_seen), (1, &vec![1]));
    board.on_screen(&mut run, 1);
    assert_eq!(board.plan_commit(&run).rows.len(), 2);
    // Once the person has chosen, no verdict changes the row.
    board.point_at(21);
    board.keep_only(&run);
    run.set_best(1, Some(20));
    board.refresh(&run);
    assert_eq!((board.rows()[1].keep.clone(), board.rows()[1].on_screen), (vec![21], true));
}

#[test]
fn a_photo_that_was_turned_down_elsewhere_is_not_picked_because_it_was_proposed() {
    let mut run = run_of(&[3, 3, 3]);
    (0..3).for_each(|stop| run.set_best(stop, run.stops().first(stop as usize)));
    let mut board = Board::open(&run, 5);
    board.point_at(32);
    board.keep_only(&run);
    show_all(&mut board, &mut run);
    // In another window, after the page was drawn.
    run.sync(&[10, 21, 31], |key| if key == 21 { Mark::Pick } else { Mark::Reject });
    let commit = board.plan_commit(&run);
    assert_eq!(commit.not_seen, [0, 1], "neither row is what was on screen");
    let rows: Vec<_> = commit.rows.iter().map(|row| (row.stop, row.pick.clone(), row.reject.clone())).collect();
    assert_eq!(rows, [(2, vec![32], vec![30])], "what the person chose stands");
    board.refresh(&run);
    assert_eq!(board.rows().iter().map(|row| (row.proposed, row.keep.clone())).collect::<Vec<_>>()[..2], [(None, vec![]), (None, vec![21])]);
}

#[test]
fn a_page_of_what_was_never_seen_is_committed_whole() {
    let mut run = run_of(&[1, 3, 3]);
    run.set_scope(Scope::NeverSeen);
    let mut board = Board::open(&run, 5);
    show_all(&mut board, &mut run);
    board.point_at(21);
    board.toggle(&run);
    let commit = board.plan_commit(&run);
    assert_eq!((commit.rows.len(), commit.rows[0].reject.clone(), commit.rows[0].left_out.clone()), (1, vec![20, 22], vec![]));
}

#[test]
fn what_was_decided_on_the_board_is_known_as_that_through_undo_and_redo() {
    let mut run = run_of(&[3, 1]);
    run.sync(&[11], |_| Mark::Reject);
    let commit = plan(&run, &[Choice { stop: 0, keep: vec![11] }]);
    let changed: Vec<Key> = commit.marks().map(|(key, _)| key).collect();
    let (before, after): (BTreeMap<Key, Mark>, BTreeMap<Key, Mark>) = (commit.before.iter().copied().collect(), commit.marks().collect());
    run.marked_on_board(commit.marks());
    run.sync(&changed, |key| before[&key]);
    assert_eq!(run.decided_on_board(), 0);
    run.sync(&changed, |key| after[&key]);
    assert_eq!(run.decided_on_board(), 3);
    // Looked at again at full size and decided there.
    run.decided(10, Mark::Pick, false);
    assert_eq!(run.decided_on_board(), 2);
}

#[test]
fn a_row_says_how_many_it_hides() {
    let mut run = Run::new(restrict(&stops_of(&[5, 2]), &|key| key != 14), |_| Mark::None);
    run.sync(&[12], |_| Mark::Reject);
    run.see(&[11]);
    run.set_scope(Scope::NeverSeen);
    let board = Board::open(&run, 5);
    let row = &board.rows()[0];
    assert_eq!((row.frames.clone(), row.hidden), (vec![12, 13], 3));
}

#[test]
fn committing_turns_to_what_is_left_and_pages_keep_their_numbers() {
    let mut run = run_of(&[2; 6]);
    (0..6).for_each(|stop| run.set_best(stop, run.stops().first(stop as usize)));
    let mut board = Board::open(&run, 2);
    show_all(&mut board, &mut run);
    let commit = board.plan_commit(&run);
    assert_eq!(board.committed(&mut run, &commit), Turned::To(1));
    assert_eq!((commit.page, board.page(), board.pages()), (0, 1, 3));
    assert_eq!(run.decided_on_board(), 4);
    // Back on the first page there is nothing to do again.
    board.turn_to(&run, 0);
    show_all(&mut board, &mut run);
    assert!(board.plan_commit(&run).is_empty());
    // The window grew: the stack at the top stays in view.
    board.turn_to(&run, 1);
    board.set_rows_per_page(&run, 4);
    assert!(board.rows().iter().any(|row| row.stop == 2));
    show_all(&mut board, &mut run);
    let commit = board.plan_commit(&run);
    assert_eq!(board.committed(&mut run, &commit), Turned::To(1));
    show_all(&mut board, &mut run);
    let commit = board.plan_commit(&run);
    assert_eq!(board.committed(&mut run, &commit), Turned::Finished);
    assert_eq!(run.counts().to_go(), 0);
}

#[test]
fn a_plan_from_outside_is_held_to_the_same_rules() {
    let stops = restrict(&stops_of(&[4, 3]), &|key| key != 13);
    let mut run = Run::new(stops, |key| if key == 11 { Mark::Reject } else { Mark::None });
    let keep = |stop, keep: &[Key]| Choice { stop, keep: keep.to_vec() };
    // A photo of another stack is no keep, a stack that does not exist is left alone, and naming one twice does nothing more.
    let commit = plan(&run, &[keep(0, &[11]), keep(0, &[10]), keep(1, &[10]), keep(9, &[10])]);
    assert_eq!(commit.left_alone, [1, 9]);
    let row = &commit.rows[0];
    assert_eq!((row.pick.clone(), row.was_rejected.clone(), row.reject.clone(), row.left_out.clone()), (vec![11], vec![11], vec![10, 12], vec![13]));
    assert_eq!(commit.before, [(10, Mark::None), (11, Mark::Reject), (12, Mark::None)]);
    run.marked_on_board(commit.marks());
    assert_eq!((run.mark(11), run.counts().rejected), (Some(Mark::Pick), 2));
}

#[test]
fn a_bracket_is_kept_whole_unless_an_exposure_is_dropped() {
    let mut run = Run::new(at_exposures(&[0, -6, 6], 3), |_| Mark::None);
    run.set_best(0, Some(2));
    let mut board = Board::open(&run, 4);
    show_all(&mut board, &mut run);
    assert_eq!((board.rows()[0].proposed, board.rows()[0].keep.as_slice()), (None, [1, 2, 3].as_slice()));
    assert_eq!(board.plan_commit(&run).marks().collect::<Vec<_>>(), [(1, Mark::Pick), (2, Mark::Pick), (3, Mark::Pick)]);
    board.point_at(2);
    board.toggle(&run);
    assert_eq!(board.plan_commit(&run).marks().collect::<Vec<_>>(), [(1, Mark::Pick), (3, Mark::Pick), (2, Mark::Reject)]);
}

#[test]
fn manual_choice_survives_only_in_a_freshly_displayed_membership() {
    let mut run = run_of(&[3, 2]);
    run.see(&[12]);
    run.set_scope(Scope::NeverSeen);
    let mut board = Board::open(&run, 5);
    assert!(!board.rows()[0].frames.contains(&12));
    board.point_at(11);
    board.keep_only(&run);
    board.on_screen(&mut run, 0);
    run.sync(&[12], |_| Mark::Reject);
    assert!(board.plan_commit(&run).is_empty());
    board.refresh(&run);
    assert_eq!(board.rows()[0].keep, [11]);
    assert!(board.rows()[0].frames.contains(&12));
    assert!(!board.rows()[0].on_screen);
    board.on_screen(&mut run, 0);
    assert!(board.plan_commit(&run).marks().all(|(id, _)| id != 12));
}
