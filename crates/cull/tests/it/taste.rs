use lightcraft_cull::taste::{Lesson, Taste, Trait, Traits};

/// A small, repeatable source of chance.
struct Chance(u64);

impl Chance {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }

    fn below(&mut self, count: usize) -> usize {
        ((self.next() * count as f32) as usize).min(count - 1)
    }
}

/// A stack of six frames that are all as sharp as each other, more or less.
fn tied_stack(chance: &mut Chance) -> Vec<Traits> {
    (0..6)
        .map(|i| {
            Traits::default()
                .with(Trait::SubjectFocus, 50.0 + chance.next())
                .with(Trait::OpenEyes, chance.next())
                .with(Trait::Brightness, 80.0 + 60.0 * chance.next())
                .with(Trait::Lateness, i as f32 / 5.0)
        })
        .collect()
}

fn most(frames: &[Traits], what: Trait) -> usize {
    (0..frames.len()).max_by(|a, b| frames[*a].get(what).partial_cmp(&frames[*b].get(what)).unwrap()).unwrap()
}

/// Commits `stacks` tied stacks of which `keep` chooses the frame, following no star.
fn teach(taste: &mut Taste, chance: &mut Chance, stacks: usize, keep: impl Fn(&[Traits], &mut Chance) -> usize) {
    for id in 0..stacks {
        let frames = tied_stack(chance);
        let kept = vec![keep(&frames, chance)];
        let tied = (0..frames.len()).collect();
        taste.committed(id as u64, Lesson { frames, kept, tied, ..Lesson::default() });
    }
    taste.settle();
}

/// Someone who keeps the frame with the most open eyes, four times out of five.
fn likes_open_eyes(frames: &[Traits], chance: &mut Chance) -> usize {
    if chance.next() < 0.8 { most(frames, Trait::OpenEyes) } else { chance.below(frames.len()) }
}

#[test]
fn it_learns_a_habit_says_so_and_only_then_breaks_a_tie() {
    let (mut taste, mut chance) = (Taste::default(), Chance(1));
    let frames = tied_stack(&mut chance);
    let tied: Vec<usize> = (0..frames.len()).collect();
    assert_eq!(taste.name(&frames, &tied), None);
    teach(&mut taste, &mut chance, 15, likes_open_eyes);
    assert_eq!(taste.name(&frames, &tied), None, "a few stacks prove nothing");
    teach(&mut taste, &mut chance, 150, likes_open_eyes);

    let report = taste.report();
    assert!(report.speaks && report.right as f32 > 2.0 * report.plain_right, "{report:?}");
    let habits = taste.habits();
    assert_eq!(habits[0].what, Trait::OpenEyes);
    assert!(habits[0].more > 4 * habits[0].less);

    let mut agreed = 0;
    for _ in 0..50 {
        let frames = tied_stack(&mut chance);
        if let Some(named) = taste.name(&frames, &tied) {
            agreed += usize::from(named.frame == most(&frames, Trait::OpenEyes));
            assert!(named.because.iter().all(|because| because.share > 0.0 && because.share <= 1.0));
            assert!(named.because.iter().any(|because| because.what == Trait::OpenEyes && because.more));
        }
    }
    assert!(agreed > 30, "{agreed}");
}

#[test]
fn a_person_without_a_habit_is_not_given_one() {
    let mut spoke = 0;
    for seed in 0..60 {
        let (mut taste, mut chance) = (Taste::default(), Chance(seed * 977 + 5));
        teach(&mut taste, &mut chance, 400, |frames, chance| chance.below(frames.len()));
        spoke += usize::from(taste.report().speaks);
    }
    // It asks after every stack, so chance alone lets it through now and then.
    assert!(spoke <= 3, "{spoke} of 60");
}

#[test]
fn it_never_chooses_outside_the_tie_and_stays_silent_when_unsure() {
    let (mut taste, mut chance) = (Taste::default(), Chance(3));
    teach(&mut taste, &mut chance, 200, likes_open_eyes);
    for _ in 0..50 {
        let frames = tied_stack(&mut chance);
        let tied = [chance.below(3), 3 + chance.below(3)];
        assert!(taste.name(&frames, &tied).is_none_or(|named| tied.contains(&named.frame) && tied.contains(&named.over)));
    }
    let same = vec![tied_stack(&mut chance)[0]; 4];
    assert_eq!(taste.name(&same, &[0, 1, 2, 3]), None);
    assert_eq!(taste.name(&[Traits::default(); 3], &[0, 1, 2]), None, "nothing was measured");
    assert_eq!(taste.name(&same, &[0, 9]), None);
}

#[test]
fn agreeing_with_its_own_star_earns_nothing_and_being_overruled_silences_it() {
    let (mut taste, mut chance) = (Taste::default(), Chance(4));
    let tied: Vec<usize> = (0..6).collect();
    // Stacks where the star was its own never count for it.
    for id in 0..200 {
        let frames = tied_stack(&mut chance);
        let kept = vec![most(&frames, Trait::OpenEyes)];
        taste.committed(id, Lesson { frames, kept, tied: tied.clone(), led: true, ..Lesson::default() });
    }
    taste.settle();
    assert!(!taste.report().speaks);

    teach(&mut taste, &mut chance, 200, likes_open_eyes);
    assert!(taste.report().speaks);
    // From here on the person goes by something that is not measured, whatever is starred: the stars stop.
    let mut stars = Vec::new();
    for id in 0..400 {
        let frames = tied_stack(&mut chance);
        let led = taste.name(&frames, &tied).is_some();
        stars.push(led);
        taste.committed(id, Lesson { frames, kept: vec![chance.below(6)], tied: tied.clone(), led, ..Lesson::default() });
    }
    let count = |stars: &[bool]| stars.iter().filter(|star| **star).count();
    assert!(count(&stars[..50]) > 10 && count(&stars[300..]) < 10, "{stars:?}");
}

#[test]
fn it_follows_a_change_of_mind() {
    let (mut taste, mut chance) = (Taste::default(), Chance(9));
    teach(&mut taste, &mut chance, 300, likes_open_eyes);
    let darkest =
        |frames: &[Traits]| (0..6).min_by(|a, b| frames[*a].get(Trait::Brightness).partial_cmp(&frames[*b].get(Trait::Brightness)).unwrap()).unwrap();
    teach(&mut taste, &mut chance, 300, |frames, _| darkest(frames));
    let named: Vec<bool> = (0..50)
        .filter_map(|_| {
            let frames = tied_stack(&mut chance);
            taste.name(&frames, &[0, 1, 2, 3, 4, 5]).map(|named| named.frame == darkest(&frames))
        })
        .collect();
    assert!(named.len() > 20 && named.iter().filter(|right| **right).count() * 10 > named.len() * 7, "{named:?}");
}

#[test]
fn a_commit_that_is_undone_teaches_nothing() {
    let lesson = |chance: &mut Chance| {
        let frames = tied_stack(chance);
        Lesson { kept: vec![most(&frames, Trait::OpenEyes)], tied: (0..6).collect(), frames, ..Lesson::default() }
    };
    let (mut with, mut without) = (Taste::default(), Taste::default());
    let mut chance = Chance(5);
    for id in 0..40 {
        let lesson = lesson(&mut chance);
        with.committed(id, lesson.clone());
        if id == 33 {
            assert!(with.take_back(33));
        } else {
            without.committed(id, lesson);
        }
    }
    with.settle();
    without.settle();
    assert_eq!(with, without);
    assert!(!with.take_back(39), "too late once it is learned");
}

#[test]
fn a_keep_nothing_was_compared_with_teaches_nothing() {
    let mut chance = Chance(6);
    let frames = tied_stack(&mut chance);
    let mut taste = Taste::default();
    taste.committed(1, Lesson { frames: frames.clone(), kept: vec![0], only_one_seen: true, ..Lesson::default() });
    taste.committed(2, Lesson { frames: frames.clone(), kept: vec![], ..Lesson::default() });
    taste.committed(3, Lesson { frames: frames.clone(), kept: (0..6).collect(), ..Lesson::default() });
    taste.committed(4, Lesson { frames: vec![], kept: vec![7], ..Lesson::default() });
    taste.settle();
    assert_eq!(taste, Taste::default());
}

#[test]
fn what_is_learned_is_small_kept_and_can_be_forgotten() {
    let (mut taste, mut chance) = (Taste::default(), Chance(7));
    teach(&mut taste, &mut chance, 1_500, likes_open_eyes);
    let written = serde_json::to_string(&taste).unwrap();
    assert!(written.len() < 40_000, "{}", written.len());
    let mut back: Taste = serde_json::from_str(&written).unwrap();
    assert_eq!(back, taste);
    back.forget();
    assert_eq!((back.report().stacks, back.habits().len(), back), (0, 0, Taste::default()));
    // A damaged file is not worse than none.
    for odd in ["{}", r#"{"weights":[1e39,null]}"#, r#"{"weights":[1e30],"spreads":[-1],"record":{"speaks":true}}"#] {
        if let Ok(taste) = serde_json::from_str::<Taste>(odd) {
            let frames = tied_stack(&mut chance);
            assert_eq!(taste.name(&frames, &[0, 1, 2]), None);
        }
    }
}

#[test]
fn a_habit_shows_whatever_a_trait_is_measured_in() {
    // Someone who keeps the last frame, and a focus measured in the thousands beside it.
    let (mut taste, mut chance) = (Taste::default(), Chance(8));
    for id in 0..200 {
        let frames: Vec<Traits> =
            (0..5).map(|i| Traits::default().with(Trait::FrameFocus, 9_000.0 * chance.next()).with(Trait::Lateness, i as f32 / 4.0)).collect();
        let tied = (0..5).collect();
        taste.committed(id, Lesson { frames, kept: vec![4 - usize::from(chance.next() < 0.2)], tied, ..Lesson::default() });
    }
    taste.settle();
    assert_eq!(taste.habits()[0].what, Trait::Lateness);
    assert!(taste.report().speaks);
}
