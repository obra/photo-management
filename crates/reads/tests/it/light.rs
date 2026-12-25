use crate::synth::{Head, Look, PLAIN, Picture, Rng, Scene, Shot, portraits};
use crate::{LANDSCAPE, SIZE, each, painted};
use lightcraft_reads::{Best, Frame, Issue, Level, Reason, Rect, Verdict, measure, verdict};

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
            shot.about.bias_thirds = Some(step);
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
