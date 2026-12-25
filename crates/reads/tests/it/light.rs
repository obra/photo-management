use crate::synth::{Head, Look, PLAIN, Picture, Rng, Scene, Shot, portraits};
use crate::{LANDSCAPE, SIZE, each, painted};
use lightcraft_reads::{Best, Frame, Gap, Issue, Level, Reason, Rect, Verdict, measure, verdict, verdict_stored};

/// A landscape with a sky, an evenly lit area over the top third of the picture.
fn under_a_sky(sky: f32) -> Scene {
    let mut s = painted(LANDSCAPE).clone();
    s.light.iter_mut().for_each(|v| *v = v.min(0.5));
    let edge = s.h as f32 * 0.4;
    s.paint((0.0, 0.0, s.w as f32, edge), |_, _| (sky, 1.0));
    s
}

fn shoot(scene: &Scene, shot: Shot) -> Frame {
    measure(&shot.take(scene).input())
}

#[test]
fn a_blown_sky_counts_only_where_the_others_kept_it() {
    let (kept, lost) = (under_a_sky(0.6), under_a_sky(3.0));
    each(4, |i| {
        let mut rng = Rng::new(i);
        let base = Shot::any(&mut rng);
        let frames = [shoot(&kept, base.again(&mut rng, 10.0)), shoot(&lost, base.again(&mut rng, 10.0)), shoot(&lost, base.again(&mut rng, 10.0))];
        let v = verdict(&frames.iter().collect::<Vec<_>>());
        assert_eq!((&v.best, v.reason), (&Best::Clear(0), Reason::OthersHaveIssues { issue: Some(Issue::BlownArea), over: 2 }), "{v:?}");
        // The same white sky in every frame is how the scene is.
        let v = verdict(&[&frames[1], &frames[2]]);
        assert!(matches!(v.best, Best::Tied(_)) && v.frames.iter().all(|f| f.issues.is_empty()), "{v:?}");
    });
}

#[test]
fn a_little_more_white_decides_nothing() {
    // Shares on both sides of the threshold, but close to each other.
    let mut frames = Vec::new();
    for part in [0.0, 0.05, 0.08] {
        let mut s = painted(LANDSCAPE).clone();
        s.light.iter_mut().for_each(|v| *v = v.min(0.5));
        let (x, y) = s.place(0.0, 0.0);
        let side = (part * (SIZE.0 * SIZE.1) as f32).sqrt() * s.finer();
        s.paint((x, y, x + side, y + side), |_, _| (3.0, 1.0));
        frames.push(shoot(&s, Shot::default()));
    }
    let issues = |v: &Verdict| v.frames.iter().map(|f| f.issues.contains(&Issue::BlownArea)).collect::<Vec<_>>();
    let v = verdict(&frames.iter().collect::<Vec<_>>());
    assert_eq!(issues(&v), [false, false, true]);
    assert_eq!(v.best, Best::Tied(vec![0, 1]), "{v:?}");
    let v = verdict(&[&frames[1], &frames[2]]);
    assert_eq!(v.best, Best::Tied(vec![0, 1]), "{v:?}");
}

#[test]
fn a_flash_that_did_not_fire_is_too_dark_but_a_bracket_is_not() {
    each(4, |i| {
        let mut rng = Rng::new(i + 9);
        let base = Shot { grain: 0.004, ..Shot::any(&mut rng) };
        let mut shots: Vec<_> = [0.0, 0.0, -2.2, 0.0].iter().map(|s| Shot { stops: *s, ..base.again(&mut rng, 10.0) }.take(painted(i))).collect();
        let read = |shots: &[Picture]| {
            let frames: Vec<Frame> = shots.iter().map(|s| measure(&s.input())).collect();
            verdict(&frames.iter().collect::<Vec<_>>())
        };
        let v = read(&shots);
        assert_eq!(v.frames[2].issues, [Issue::TooDark], "scene {i}: {v:?}");
        assert_eq!(v.frames[2].light.level, Some(Level::Poor));
        assert_eq!(v.best, Best::Tied(vec![0, 1, 3]), "scene {i}: {v:?}");
        for (shot, step) in shots.iter_mut().zip([0, 0, -6, 0]) {
            shot.bias_thirds = Some(step);
        }
        assert!(read(&shots).frames.iter().all(|f| f.issues.is_empty()));
    });
}

/// Equal frames of a scene that is dark by itself: no problem, no winner.
fn nothing_wrong(frames: &[Frame], what: &str) {
    let v = verdict(&frames.iter().collect::<Vec<_>>());
    assert!(matches!(v.best, Best::Tied(_)) && v.frames.iter().all(|f| f.issues.is_empty()), "{what}: {v:?}");
}

#[test]
fn night_around_a_lit_subject_is_no_problem() {
    // The middle brightness is one of the last few levels before black, or black.
    each(8, |i| {
        let mut rng = Rng::new(i);
        let mut night = painted(LANDSCAPE).clone();
        night.light.iter_mut().for_each(|v| *v *= 0.0004 * (1.0 + i as f32));
        let night = night.with(painted(LANDSCAPE), (0.5, 0.5), (0.2, 0.35));
        let base = Shot { grain: 0.002, ..Shot::any(&mut rng) };
        let frames: Vec<Frame> = (0..5).map(|_| shoot(&night, base.again(&mut rng, 10.0))).collect();
        nothing_wrong(&frames, &format!("stack {i}"));
    });
}

#[test]
fn a_shadow_over_half_of_the_scene_is_no_problem() {
    // The framing decides on which side of the shadow's edge the middle brightness falls.
    let mut scene = Scene::blank(SIZE, 0.3);
    scene.noise(&mut Rng::new(1), 300.0, 5.0, 0.3);
    let w = scene.w;
    scene.light.iter_mut().enumerate().filter(|(i, _)| i % w < w / 2).for_each(|(_, v)| *v *= 0.06);
    let frames = [-40.0, -40.0, 40.0, -40.0].map(|dx| shoot(&scene, Shot { dx, seed: dx as u64, ..Shot::default() }));
    nothing_wrong(&frames, "framed differently");
}

#[test]
fn light_is_judged_on_the_subject_first() {
    let mut rng = Rng::new(3);
    let frames = portraits(&mut rng, SIZE, 90.0, 1, &[PLAIN; 3]);
    let v = verdict(&frames.iter().collect::<Vec<_>>());
    assert!(v.frames.iter().all(|f| f.faces[0].light.level == Some(Level::Good)), "{v:?}");

    // One frame with the flash too close: the face is burnt out, most of the picture is not.
    let mut back = Scene::blank(SIZE, 0.05);
    back.noise(&mut rng, 900.0, 150.0, 0.5);
    let stack: Vec<Frame> = [0.3, 0.3, 4.0]
        .iter()
        .map(|skin| {
            let head = Head::new(90.0 * back.finer(), *skin, 8);
            let mut scene = back.clone();
            let (x, y) = scene.place(0.5, 0.45);
            let marks = scene.face(&head, &Look { x, y, open: 1.0, smile: 0.0 });
            let shot = Shot::default().again(&mut rng, 10.0);
            let mut p = shot.take(&scene);
            p.faces = vec![shot.found(&scene, &marks, &mut rng, 1.0)];
            measure(&p.input())
        })
        .collect();
    let v = verdict(&stack.iter().collect::<Vec<_>>());
    assert_eq!(v.frames.iter().map(|f| f.issues.contains(&Issue::BlownFace)).collect::<Vec<_>>(), [false, false, true], "{v:?}");
    assert_eq!(v.frames[2].faces[0].light.level, Some(Level::Poor));
    assert!(!v.best.first().is_some_and(|b| b == 2));

    // Crushed where the camera focused, unchanged elsewhere.
    let scene = painted(LANDSCAPE);
    let mut shaded = scene.clone();
    let ((x0, y0), (x1, y1)) = (shaded.place(0.4, 0.4), shaded.place(0.6, 0.6));
    shaded.paint((x0, y0, x1, y1), |_, _| (0.0, 1.0));
    let read = |s: &Scene| {
        let mut p = Shot { grain: 0.002, ..Shot::default() }.take(s);
        p.focus_point = Some(Rect::new(0.42, 0.42, 0.58, 0.58));
        measure(&p.input())
    };
    let v = verdict(&[&read(scene), &read(&shaded)]);
    assert_eq!((v.best, &v.frames[1].issues[..]), (Best::Clear(0), &[Issue::TooDark][..]));
}

#[test]
fn a_bracket_is_called_one_and_has_no_winner() {
    each(4, |i| {
        let mut rng = Rng::new(i + 60);
        let base = Shot::any(&mut rng);
        let frames: Vec<Frame> = [(0.0, 0), (-2.0, -6), (2.0, 6)]
            .iter()
            .map(|(stops, step)| {
                let mut p = Shot { stops: *stops, ..base.again(&mut rng, 5.0) }.take(painted(i));
                p.bias_thirds = Some(*step);
                measure(&p.input())
            })
            .collect();
        let v = verdict(&frames.iter().collect::<Vec<_>>());
        assert!(matches!(v.best, Best::Tied(_)) && v.reason == Reason::Bracket, "scene {i}: {v:?}");
        assert!(v.frames.iter().all(|f| f.light.gap == Some(Gap::Bracket)), "scene {i}: {v:?}");
        assert!(v.frames.iter().flat_map(|f| &f.issues).all(|i| *i != Issue::TooDark && *i != Issue::BlownArea), "scene {i}: {v:?}");
    });
}

#[test]
fn white_that_comes_and_goes_with_the_light_decides_nothing() {
    // A cloud on the edge of being blown out: a tenth of a stop between equal frames is enough to lose it or to keep it.
    let scene = under_a_sky(0.93);
    let frames = [0.0, 0.1, 0.0, 0.1].map(|stops| shoot(&scene, Shot { stops, grain: 0.002, ..Shot::default() }));
    let lost = |f: &Frame| verdict(&[f, &shoot(&under_a_sky(0.3), Shot::default())]).frames[0].issues.contains(&Issue::BlownArea);
    assert_eq!([lost(&frames[0]), lost(&frames[1])], [false, true], "the scene does not test what it should");
    nothing_wrong(&frames, "flickering");
}

#[test]
fn a_small_light_in_the_dark_and_a_thing_on_white_are_no_problem() {
    let with = |ground: f32, thing: f32, (rx, ry): (f32, f32)| {
        let mut back = Scene::blank(SIZE, ground);
        let mut top = Scene::blank(SIZE, thing);
        top.noise(&mut Rng::new(4), 60.0, 5.0, 0.5);
        back = back.with(&top, (0.6, 0.4), (rx, ry));
        [1, 2, 3].map(|seed| shoot(&back, Shot { seed, grain: 0.001, ..Shot::default() }))
    };
    for (what, frames) in [("the moon", with(0.00005, 0.5, (0.018, 0.038))), ("on white", with(3.0, 0.2, (0.3, 0.3)))] {
        if what == "the moon" {
            let v = verdict(&frames.iter().collect::<Vec<_>>());
            assert_eq!((v.best, v.reason), (Best::Unread, Reason::NoDetail), "{what}");
            assert!(v.frames.iter().all(|f| f.issues.is_empty()), "{what}");
        } else {
            nothing_wrong(&frames, what);
        }
        assert!(verdict(&[&frames[0]]).frames[0].issues.is_empty(), "{what}, alone");
    }
}

#[test]
fn another_scene_is_not_held_against_the_light_of_this_one() {
    let here = under_a_sky(0.5);
    let mut there = Scene::blank(SIZE, 0.3);
    there.noise(&mut Rng::new(12), 500.0, 5.0, 0.8);
    let (x, y) = there.place(0.6, 0.5);
    there.paint((x, y, there.w as f32, there.h as f32), |_, _| (3.0, 1.0));
    let frames = [shoot(&here, Shot::default()), shoot(&here, Shot { seed: 2, ..Shot::default() }), shoot(&there, Shot::default())];
    for v in [verdict(&frames.iter().collect::<Vec<_>>()), verdict_stored(&frames.iter().map(|f| Some(f.summary())).collect::<Vec<_>>())] {
        assert!(!matches!(v.best, Best::Clear(_)) && v.frames[2].issues.is_empty(), "{v:?}");
        assert!(matches!(v.reason, Reason::NotAlike { .. }), "{v:?}");
    }
}

#[test]
fn unrelated_extreme_exposure_is_an_issue_not_a_relative_win() {
    let good = shoot(painted(LANDSCAPE), Shot::default());
    for level in [0u8, 255] {
        let rgb = vec![level; SIZE.0 * SIZE.1 * 3];
        let other = measure(&lightcraft_reads::Input { rgb: &rgb, width: SIZE.0, height: SIZE.1, ..Default::default() });
        for v in [verdict(&[&good, &other]), verdict_stored(&[Some(good.summary()), Some(other.summary())])] {
            assert!(!matches!(v.best, Best::Clear(_)), "{v:?}");
            assert!(!v.frames[1].issues.is_empty(), "the extreme exposure is still reported");
        }
    }
}
