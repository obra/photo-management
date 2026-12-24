use crate::synth::{Scene, Shot};
use crate::{SIZE, each, painted, scene};
use lightcraft_reads::{LOOK_ALIKE, align, apart, measure};

#[test]
fn fingerprints_survive_everything_but_another_scene() {
    let looks = each(8, |i| {
        let (scene, mut rng) = scene(i);
        let base = Shot::any(&mut rng);
        let look = |shot: Shot| measure(&shot.take(scene).input()).summary().look().expect("there is something to see");
        let first = look(base);
        for (what, shot) in [
            ("saved smaller", Shot { quality: 50, ..base }),
            ("a stop darker", Shot { stops: -1.0, ..base }),
            ("another white balance", Shot { balance: (1.25, 0.8), ..base }),
        ] {
            assert!(apart(first, look(shot)) <= LOOK_ALIKE, "scene {i}, {what}");
        }
        // Thin leaves all over leave little to hold on to when they move.
        let moved = look(Shot { dx: SIZE.0 as f32 * 0.014, dy: SIZE.1 as f32 * -0.014, seed: 9, ..base });
        (first, apart(first, moved) <= LOOK_ALIKE)
    });
    assert!(looks.iter().filter(|l| l.1).count() >= 7, "{looks:?}");
    let looks: Vec<u64> = looks.into_iter().map(|l| l.0).collect();
    for (n, a) in looks.iter().enumerate() {
        assert!(looks[..n].iter().all(|b| apart(*a, *b) > LOOK_ALIKE), "scene {n} looks like another");
    }
    let blank = Shot::default().take(&Scene::blank(SIZE, 0.2));
    assert_eq!(measure(&blank.input()).summary().look(), None);
}

#[test]
fn frames_are_lined_up_to_within_a_pixel_or_two() {
    each(8, |i| {
        let (scene, mut rng) = scene(i);
        let base = Shot::any(&mut rng);
        let shot =
            Shot { dx: rng.range(-60.0, 60.0), dy: rng.range(-40.0, 40.0), turn: rng.range(-1.5, 1.5), zoom: rng.range(0.98, 1.02), seed: 5, ..base };
        let found = align(&measure(&base.take(scene).input()), &measure(&shot.take(scene).input())).expect("the same scene");
        for (x, y) in [(0.5, 0.5), (0.2, 0.3), (0.8, 0.7)] {
            let (px, py) = scene.place(x, y);
            let (truth, at) = (shot.sees(scene, px, py), found.map(x, y));
            let off = ((truth.0 - at.0) * SIZE.0 as f32).hypot((truth.1 - at.1) * SIZE.1 as f32);
            assert!(off < 2.0, "scene {i} at {x}, {y}: {off} px off, {found:?}");
            let home = found.back().map(at.0, at.1);
            assert!((home.0 - x).hypot(home.1 - y) < 1e-3);
        }
    });
}

#[test]
fn other_scenes_do_not_line_up() {
    let frames = each(8, |i| measure(&Shot::default().take(painted(i)).input()));
    for (n, a) in frames.iter().enumerate() {
        assert!(frames[..n].iter().all(|b| align(a, b).is_none()), "scene {n} lies on another");
    }
}
