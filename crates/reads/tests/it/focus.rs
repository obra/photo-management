use crate::synth::{Kind, PLAIN, Pose, Rng, Scene, Shot, portraits};
use crate::{FOLIAGE, LANDSCAPE, SIZE, each, painted, scene};
use lightcraft_reads::{Best, Frame, Gap, Issue, Level, Reason, Rect, Region, Softness, Summary, Verdict, compare, measure, verdict, verdict_stored};
use std::cmp::Ordering;

#[test]
fn frames_that_differ_by_grain_and_a_shift_are_too_close_to_call() {
    let found = each(20, |i| {
        let (scene, mut rng) = scene(i);
        let base = Shot::any(&mut rng);
        let frames: Vec<Frame> = (0..5).map(|_| measure(&base.again(&mut rng, 40.0).take(scene).input())).collect();
        let pairs = (0..5).flat_map(|a| (0..a).map(move |b| (a, b)));
        let called = pairs.filter(|(a, b)| compare(&frames[*a], &frames[*b]).expect("the same scene").sharper() != Ordering::Equal).count();
        let v = verdict(&frames.iter().collect::<Vec<_>>());
        assert!(v.frames.iter().all(|f| f.issues.is_empty()), "scene {i}: {:?}", v.frames);
        let stored = verdict_stored(&frames.iter().map(|f| Some(f.summary())).collect::<Vec<_>>());
        (called, matches!(v.best, Best::Clear(_)), matches!(stored.best, Best::Clear(_)))
    });
    let called: usize = found.iter().map(|f| f.0).sum();
    let winners = found.iter().filter(|f| f.1).count();
    assert!(called * 50 < found.len() * 10, "{called} of {} pairs were called", found.len() * 10);
    assert_eq!(winners, 0, "stacks of equal frames with a winner");
    assert_eq!(found.iter().filter(|f| f.2).count(), 0, "the same from stored reads");
}

#[test]
fn neither_grain_nor_light_nor_colour_passes_for_sharpness() {
    each(8, |i| {
        let (scene, mut rng) = scene(i);
        let base = Shot { grain: 0.008, ..Shot::any(&mut rng) };
        let first = measure(&base.take(scene).input());
        for (what, other) in [
            ("twice the grain", Shot { grain: 0.016, ..base }),
            ("a stop darker", Shot { stops: -1.0, ..base }),
            ("warmer", Shot { balance: (1.2, 0.8), ..base }),
            ("saved smaller", Shot { quality: 70, ..base }),
        ] {
            let d = compare(&measure(&other.again(&mut rng, 20.0).take(scene).input()), &first).expect("the same scene");
            assert_ne!(d.sharper(), Ordering::Greater, "scene {i}, {what}: {d:?}");
        }
    });
}

/// A stack with one sharp frame: where it is, and the stack.
fn one_sharp(i: u64, worse: impl Fn(Shot, &mut Rng) -> Shot) -> (usize, Vec<Frame>) {
    let (scene, mut rng) = scene(i);
    let base = Shot::any(&mut rng);
    let sharp = i as usize % 4;
    let shot = |n: usize, rng: &mut Rng| if n == sharp { base } else { worse(base, rng) };
    let frames = (0..4)
        .map(|n| {
            let s = shot(n, &mut rng).again(&mut rng, 30.0);
            measure(&s.take(scene).input())
        })
        .collect();
    (sharp, frames)
}

#[test]
fn the_sharp_frame_among_blurred_ones_wins() {
    let causes = each(12, |i| {
        let (sharp, frames) = one_sharp(i, |s, rng| s.softer(rng.range(0.9, 2.0)));
        let v = verdict(&frames.iter().collect::<Vec<_>>());
        assert_eq!(v.best, Best::Clear(sharp), "scene {i}: {v:?}");
        assert!(matches!(v.reason, Reason::Sharper { over: 3, .. }), "{:?}", v.reason);
        assert!(v.frames.iter().enumerate().all(|(n, f)| n == sharp || f.standing < v.frames[sharp].standing));
        assert!(v.frames[sharp].issues.is_empty());
        v.frames.iter().flat_map(|f| f.issues.clone()).collect::<Vec<_>>()
    });
    assert!(causes.iter().flatten().all(|i| *i == Issue::SoftFrame), "blur taken for something else: {causes:?}");
    assert!(causes.iter().flatten().count() > 24, "plain blur mostly without a name: {causes:?}");
}

#[test]
fn a_moved_camera_is_told_from_missed_focus_with_its_direction() {
    let found = each(8, |i| {
        let angle = (i * 47) as f32 % 180.0;
        let (sharp, frames) = one_sharp(i, |s, rng| Shot { motion: (rng.range(6.0, 10.0), angle), ..s });
        let v = verdict(&frames.iter().collect::<Vec<_>>());
        assert_eq!(v.best, Best::Clear(sharp), "scene {i}: {v:?}");
        let d = compare(&frames[sharp], &frames[(sharp + 1) % 4]).expect("the same scene");
        let off = match d.softness {
            Softness::Motion { angle: found } => {
                let off = (found - angle).rem_euclid(180.0);
                Some(off.min(180.0 - off))
            }
            Softness::Unclear => None,
            Softness::Focus => panic!("scene {i}: motion taken for focus, {d:?}"),
        };
        (off, v.frames[(sharp + 1) % 4].issues.contains(&Issue::CameraShake))
    });
    let near = found.iter().filter(|(off, _)| off.is_some_and(|o| o < 15.0)).count();
    assert!(near * 10 >= found.len() * 7, "{found:?}");
    assert!(found.iter().all(|(off, said)| off.is_none() || *said), "{found:?}");
}

/// A detailed scene that is sharp on the left or on the right only.
fn sharp_on(one_side: f32) -> Scene {
    painted(LANDSCAPE).softened(2.5).with(painted(LANDSCAPE), (one_side, 0.5), (0.22, 0.4))
}

#[test]
fn focus_on_different_things_is_no_win_until_the_camera_says_where_it_focused() {
    let scenes = [sharp_on(0.27), sharp_on(0.73)];
    each(6, |i| {
        let mut rng = Rng::new(i);
        let base = Shot::any(&mut rng);
        let mut shots: Vec<_> = scenes.iter().map(|s| base.again(&mut rng, 15.0).take(s)).collect();
        let frames: Vec<Frame> = shots.iter().map(|s| measure(&s.input())).collect();
        let v = verdict(&[&frames[0], &frames[1]]);
        assert_eq!((v.best.clone(), v.reason), (Best::Tied(vec![0, 1]), Reason::FocusMoved { tied: 2 }), "scene {i}: {v:?}");

        shots.iter_mut().for_each(|s| s.focus_point = Some(Rect::new(0.68, 0.45, 0.78, 0.55)));
        let frames: Vec<Frame> = shots.iter().map(|s| measure(&s.input())).collect();
        let v = verdict(&[&frames[0], &frames[1]]);
        assert_eq!(v.best, Best::Clear(1), "scene {i}: {v:?}");
        assert_eq!(v.frames[0].region, Some(Region::FocusPoint));
        assert_eq!(v.frames[0].issues, [Issue::SoftSubject], "scene {i}");
    });
}

#[test]
fn a_subject_that_the_focus_followed_is_compared_with_itself() {
    each(4, |i| {
        let mut rng = Rng::new(i + 40);
        let mut back = Scene::blank(SIZE, 0.2);
        back.noise(&mut rng, 900.0, 120.0, 0.9);
        let thing = painted(FOLIAGE);
        let base = Shot::any(&mut rng);
        let mut shoot = |x: f32, soft: f32| {
            // The subject takes its own detail along: the same part of `thing`, laid down further right.
            let mut moved = thing.clone();
            let by = ((x - 0.3) * SIZE.0 as f32 * thing.finer()) as usize;
            moved.light.chunks_exact_mut(thing.w).for_each(|row| row.rotate_right(by));
            let moved = if soft > 0.0 { moved.softened(soft) } else { moved };
            let mut p = base.again(&mut rng, 5.0).take(&back.clone().with(&moved, (x, 0.5), (0.13, 0.22)));
            p.focus_point = Some(Rect::new(x - 0.06, 0.4, x + 0.06, 0.6));
            measure(&p.input())
        };
        let (here, there, soft) = (shoot(0.3, 0.0), shoot(0.62, 0.0), shoot(0.62, 1.6));
        let d = compare(&here, &there).expect("both show the subject");
        assert_eq!((d.region, d.sharper()), (Region::FocusPoint, Ordering::Equal), "scene {i}: {d:?}");
        let d = compare(&here, &soft).expect("both show the subject");
        assert_eq!((d.region, d.sharper()), (Region::FocusPoint, Ordering::Greater), "scene {i}: {d:?}");
    });
}

#[test]
fn what_cannot_be_compared_is_not() {
    let shot = |scene: &Scene| measure(&Shot::default().take(scene).input());
    let (a, b) = (shot(painted(LANDSCAPE)), shot(painted(FOLIAGE)));
    let v = verdict(&[&a, &b]);
    assert_eq!((v.best, v.reason), (Best::Unread, Reason::NotAlike { tied: 0 }));

    let small = shot(&Scene::new(Kind::Landscape, (512, 240), 1));
    let v = verdict(&[&a, &a.clone(), &small]);
    assert_eq!((v.frames[2].standing, v.frames[2].focus.gap), (None, Some(Gap::SmallPicture)));

    let v = verdict(&[&a]);
    assert_eq!((v.best, v.reason, v.frames[0].focus.gap), (Best::Unread, Reason::OnlyOneRead, Some(Gap::Alone)));
}

#[test]
fn a_photo_alone_is_only_called_soft_when_nothing_in_it_is_sharp() {
    let named = each(8, |i| {
        let (scene, mut rng) = scene(i);
        let mut alone = |blur: f32| {
            let grain = rng.range(0.002, 0.008);
            let f = measure(&Shot { blur, grain, ..Shot::any(&mut rng) }.take(scene).input());
            verdict(&[&f]).frames.remove(0)
        };
        for blur in [0.4, 1.5] {
            assert!(alone(blur).issues.is_empty(), "scene {i}, blur {blur}");
        }
        // Some pictures lose all edges on the way, and then there is nothing to judge by.
        let bad = alone(7.0);
        assert!(bad.focus.level == Some(Level::Poor) || bad.focus.gap == Some(Gap::NoDetail), "scene {i}: {bad:?}");
        bad.issues == [Issue::SoftFrame]
    });
    assert!(named.iter().filter(|n| **n).count() >= 5, "{named:?}");
}

#[test]
fn stored_reads_find_plain_blur_and_say_that_they_are_early() {
    let right = each(8, |i| {
        let (sharp, frames) = one_sharp(i, |s, _| s.softer(1.8));
        let kept: Vec<Option<&Summary>> = frames.iter().map(|f| Some(f.summary())).collect();
        let v = verdict_stored(&kept);
        assert!(v.early);
        assert!(!matches!(v.best, Best::Clear(n) if n != sharp), "scene {i}: {v:?}");
        v.best == Best::Clear(sharp)
    });
    assert!(right.iter().filter(|r| **r).count() * 10 >= right.len() * 8, "{right:?}");
}

/// Which of two shots of a scene wins, with what the camera says it focused on.
fn winner(shots: [&Scene; 2], seed: u64, focus_point: Option<Rect>) -> Verdict {
    let mut rng = Rng::new(seed);
    let base = Shot::any(&mut rng);
    let frames = shots.map(|s| {
        let mut p = base.again(&mut rng, 8.0).take(s);
        p.focus_point = focus_point;
        measure(&p.input())
    });
    verdict(&[&frames[0], &frames[1]])
}

#[test]
fn a_sharp_background_is_no_reason_to_praise_a_soft_subject() {
    let place = (0.5, 0.5);
    let leaves = painted(FOLIAGE);
    each(4, |i| {
        // Large and blurred until no edge is left, where the camera says it focused.
        let size = (0.12, 0.25);
        let right = leaves.softened(3.0).with(painted(LANDSCAPE), place, size);
        let missed = leaves.clone().with(&painted(LANDSCAPE).softened(14.0), place, size);
        let at = Rect::new(0.44, 0.4, 0.56, 0.6);
        let v = winner([&right, &missed], i, Some(at));
        assert_ne!(v.best, Best::Clear(1), "scene {i}, known: {v:?}");
        // Small, and nobody says that it is the subject.
        let size = (0.1, 0.2);
        let right = leaves.softened(2.0).with(painted(LANDSCAPE), place, size);
        let missed = leaves.clone().with(&painted(LANDSCAPE).softened(3.0), place, size);
        let v = winner([&right, &missed], i, None);
        assert_eq!((&v.best, v.reason), (&Best::Tied(vec![0, 1]), Reason::FocusMoved { tied: 2 }), "scene {i}, not known: {v:?}");
        assert!(v.frames.iter().all(|f| f.focus.gap == Some(Gap::FocusMoved)), "scene {i}: {v:?}");
    });
}

#[test]
fn a_frame_of_something_else_hides_nothing_about_the_others() {
    let here = |seed: u64, soft: f32| measure(&Shot { seed, dx: seed as f32, ..Shot::default().softer(soft) }.take(painted(LANDSCAPE)).input());
    let there = measure(&Shot::default().take(painted(FOLIAGE)).input());
    let frames = [here(1, 0.0), here(2, 1.8), there, here(3, 0.0), here(4, 0.0)];
    let v = verdict(&frames.iter().collect::<Vec<_>>());
    assert_eq!((&v.best, v.reason), (&Best::Tied(vec![0, 2, 3, 4]), Reason::NotAlike { tied: 4 }), "{v:?}");
    assert_eq!(v.frames[1].issues, [Issue::SoftFrame]);
    assert_eq!(v.frames.iter().map(|f| f.focus.gap == Some(Gap::Different)).collect::<Vec<_>>(), [false, false, true, false, false]);
}

#[test]
fn a_frame_blurred_beyond_recognition_still_loses() {
    let v = winner([painted(LANDSCAPE), &painted(LANDSCAPE).softened(22.0)], 1, None);
    assert_eq!(v.best, Best::Clear(0), "{v:?}");
    assert_eq!(v.frames[1].issues, [Issue::SoftFrame], "{v:?}");
}

#[test]
fn clouds_are_alike_and_leave_nothing_to_judge_by() {
    let mut clouds = Scene::blank(SIZE, 0.4);
    clouds.noise(&mut Rng::new(8), 1200.0, 500.0, 0.35);
    let v = winner([&clouds, &clouds], 3, None);
    assert_eq!((&v.best, v.reason), (&Best::Unread, Reason::NoDetail), "{v:?}");
    assert!(v.frames.iter().all(|f| f.focus.gap == Some(Gap::NoDetail) && f.issues.is_empty()), "{v:?}");
}

#[test]
fn missed_focus_is_never_called_movement() {
    each(8, |i| {
        let mut rng = Rng::new(i + 200);
        let soft = Pose { blur: rng.range(1.5, 6.0), ..PLAIN };
        let faces = portraits(&mut rng, SIZE, 40.0 + 12.0 * i as f32, 1, &[PLAIN, soft, PLAIN]);
        let (scene, base) = (painted(i), Shot::any(&mut rng));
        let whole = [0.0, 4.0, 0.0].map(|by| measure(&base.softer(by).again(&mut rng, 10.0).take(scene).input()));
        for (what, frames) in [("face", &faces[..]), ("picture", &whole[..])] {
            let v = verdict(&frames.iter().collect::<Vec<_>>());
            let moved = |i: &Issue| matches!(i, Issue::CameraShake | Issue::SubjectMotion);
            assert!(!v.frames[1].issues.is_empty() && !v.frames[1].issues.iter().any(moved), "{what} {i}: {v:?}");
        }
    });
}

#[test]
fn stored_reads_do_not_praise_a_sharp_background_over_a_soft_subject() {
    let leaves = painted(FOLIAGE);
    let right = leaves.softened(2.0).with(painted(LANDSCAPE), (0.5, 0.5), (0.1, 0.2));
    let missed = leaves.clone().with(&painted(LANDSCAPE).softened(3.0), (0.5, 0.5), (0.1, 0.2));
    each(4, |i| {
        let mut rng = Rng::new(i);
        let base = Shot::any(&mut rng);
        let frames = [&right, &missed].map(|s| measure(&base.again(&mut rng, 8.0).take(s).input()));
        let v = verdict_stored(&frames.iter().map(|f| Some(f.summary())).collect::<Vec<_>>());
        assert!(!matches!(v.best, Best::Clear(1)), "scene {i}: {v:?}");
    });
}

#[test]
fn a_sharp_frame_does_not_beat_an_unrelated_soft_scene() {
    let shot = Shot::default();
    let a = measure(&shot.take(painted(LANDSCAPE)).input());
    let b = measure(&shot.take(&painted(FOLIAGE).softened(22.0)).input());
    for v in [verdict(&[&a, &b]), verdict_stored(&[Some(a.summary()), Some(b.summary())])] {
        assert!(!matches!(v.best, Best::Clear(_)), "{v:?}");
    }
}

#[test]
fn a_full_resolution_picture_does_not_beat_a_soft_preview_from_another_source() {
    let shot = Shot::default();
    let a = shot.take(painted(LANDSCAPE));
    let b = shot.take(&painted(LANDSCAPE).softened(22.0));
    let a = measure(&lightcraft_reads::Input { source: lightcraft_reads::Source::File, ..a.input() });
    let b = measure(&lightcraft_reads::Input { source: lightcraft_reads::Source::Preview, ..b.input() });
    for v in [verdict(&[&a, &b]), verdict_stored(&[Some(a.summary()), Some(b.summary())])] {
        assert!(!matches!(v.best, Best::Clear(_)), "{v:?}");
    }
}
