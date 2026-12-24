use crate::synth::{Head, Look, PLAIN, Pose, Rng, Scene, Shot, portraits};
use crate::{FOLIAGE, LANDSCAPE, SIZE, each, painted};
use lightcraft_reads::{Best, FaceIn, Frame, Gap, Input, Issue, Level, Rect, Verdict, Version, measure, verdict};

fn read(frames: &[Frame]) -> Verdict {
    verdict(&frames.iter().collect::<Vec<_>>())
}

#[test]
fn everybody_is_found_again_and_equal_versions_are_shared() {
    each(8, |i| {
        let people = 1 + i as usize % 3;
        let v = read(&portraits(&mut Rng::new(i), SIZE, 60.0, people, &[PLAIN; 5]));
        assert_eq!(v.people.len(), people, "stack {i}: {:?}", v.people);
        assert!(v.people.iter().all(|p| p.prominent && p.best.is_none() && p.faces.iter().all(Option::is_some)), "stack {i}: {:?}", v.people);
        assert!(matches!(v.best, Best::Tied(_)), "stack {i}: {v:?}");
        assert!(v.frames.iter().flat_map(|f| &f.faces).all(|c| c.version == Version::Shared && c.sharpness.level == Some(Level::Good)));
        assert!(v.frames.iter().all(|f| f.issues.is_empty()), "stack {i}: {v:?}");
    });
}

#[test]
fn the_sharp_version_of_each_face_is_the_best_one() {
    each(8, |i| {
        let soft = Pose { blur: 1.4, ..PLAIN };
        let v = read(&portraits(&mut Rng::new(i + 20), SIZE, 45.0 + 8.0 * i as f32, 2, &[soft, PLAIN, soft]));
        assert_eq!(v.best, Best::Clear(1), "stack {i}: {v:?}");
        assert!(v.people.iter().all(|p| p.best == Some(1)), "stack {i}: {:?}", v.people);
        for c in &v.frames[0].faces {
            assert_eq!((c.version, c.sharpness.level.is_some_and(|l| l < Level::Good)), (Version::Behind, true), "stack {i}: {c:?}");
        }
    });
}

#[test]
fn closed_eyes_are_a_guess_that_breaks_ties_only() {
    let found = each(10, |i| {
        let poses = [1.0, 0.0, 0.95, 1.0].map(|open| Pose { open, ..PLAIN });
        let v = read(&portraits(&mut Rng::new(i + 50), SIZE, 90.0, 1, &poses));
        for n in [0, 2, 3] {
            assert_ne!(v.frames[n].faces[0].eyes.level, Some(Level::Poor), "stack {i}, frame {n}");
        }
        assert_ne!(v.best.first(), Some(1), "stack {i}: {v:?}");
        // Without a difference between the frames nothing is claimed, open or closed.
        let same = read(&portraits(&mut Rng::new(i + 70), SIZE, 90.0, 1, &[Pose { open: 0.0, ..PLAIN }; 3]));
        assert!(same.frames.iter().all(|f| f.issues.is_empty() && f.faces[0].eyes.gap == Some(Gap::SameInAll)), "stack {i}: {same:?}");
        v.frames[1].issues == [Issue::EyesClosed]
    });
    assert!(found.iter().filter(|f| **f).count() >= 8, "{found:?}");
    assert!(Issue::EyesClosed.is_tentative());

    // Sharp with closed eyes against soft with open ones: the machine has no favourite.
    let v = read(&portraits(&mut Rng::new(90), SIZE, 90.0, 1, &[1.0, 1.0, 0.0].map(|open| Pose { open, blur: open * 0.45, smile: 0.0 })));
    assert!(!matches!(v.best, Best::Clear(2)), "{v:?}");
}

#[test]
fn a_bigger_smile_is_noticed_and_decides_nothing() {
    let found = each(8, |i| {
        let poses = [0.0, 1.0, 0.0, 0.1].map(|smile| Pose { smile, ..PLAIN });
        let v = read(&portraits(&mut Rng::new(i + 30), SIZE, 90.0, 1, &poses));
        assert!([0, 2, 3].iter().all(|n| !v.frames[*n].faces[0].bigger_smile), "stack {i}");
        assert!(matches!(v.best, Best::Tied(_)), "stack {i}: {v:?}");
        v.frames[1].faces[0].bigger_smile
    });
    assert!(found.iter().filter(|f| **f).count() >= 6, "{found:?}");
}

/// Landmarks of a face around the middle of the picture whose nose sits `turn` to the side, in distances between the eyes.
fn turned(apart: f32, turn: f32, box_only: bool) -> FaceIn {
    let (w, h) = (SIZE.0 as f32, SIZE.1 as f32);
    let at = |(u, v): (f32, f32)| (0.5 + u * apart / w, 0.45 + v * apart / h);
    let marks = [(-0.5, 0.0), (0.5, 0.0), (turn, 0.55), (-0.38, 1.05), (0.38, 1.05)].map(at);
    let ((x0, y0), (x1, y1)) = (at((-1.0, -0.9)), at((1.0, 1.7)));
    FaceIn { rect: Rect::new(x0, y0, x1, y1), landmarks: (!box_only).then_some(marks), who: None }
}

#[test]
fn each_missing_level_has_its_reason() {
    let picture = Shot::default().take(painted(LANDSCAPE));
    let card = |face: FaceIn| {
        let f = measure(&Input { faces: &[face], ..picture.input() });
        verdict(&[&f, &f.clone(), &f.clone()]).frames[0].faces[0]
    };
    assert_eq!(card(turned(90.0, 0.0, false)).facing.level, Some(Level::Good));
    assert_eq!(card(turned(90.0, -0.25, false)).facing.level, Some(Level::Fair));
    let away = card(turned(90.0, 0.7, false));
    assert_eq!((away.facing.level, away.eyes.gap), (Some(Level::Poor), Some(Gap::TurnedAway)));
    let far = card(turned(18.0, 0.0, false));
    assert_eq!((far.sharpness.gap, far.eyes.gap), (Some(Gap::TooSmall), Some(Gap::TooSmall)));
    let bare = card(turned(90.0, 0.0, true));
    assert_eq!((bare.facing.gap, bare.eyes.gap), (Some(Gap::NoLandmarks), Some(Gap::NoLandmarks)));
    assert!(bare.sharpness.level.is_some() && bare.light.level.is_some());
}

#[test]
fn people_who_change_places_are_followed_by_who_they_are() {
    let picture = Shot::default().take(painted(LANDSCAPE));
    let at = |x: f32, who| FaceIn { rect: Rect::new(x, 0.3, x + 0.1, 0.5), landmarks: None, who };
    let read = |faces: &[FaceIn]| measure(&Input { faces, ..picture.input() });
    let v = read(&[at(0.2, Some(7)), at(0.6, Some(9))]);
    let w = read(&[at(0.21, Some(9)), at(0.6, Some(7))]);
    let people = verdict(&[&v, &w]).people;
    assert_eq!(people.iter().map(|p| p.faces.clone()).collect::<Vec<_>>(), [[Some(0), Some(1)], [Some(1), Some(0)]]);
    // Two boxes on one place could be either person: nobody is guessed.
    let crowd = read(&[at(0.2, None), at(0.23, None)]);
    let people = verdict(&[&read(&[at(0.215, None)]), &crowd]).people;
    assert_eq!(people.len(), 3, "{people:?}");
}

#[test]
fn a_face_out_of_focus_before_a_sharp_background_is_named_without_any_other_photo() {
    let found = each(4, |i| {
        let mut rng = Rng::new(i + 5);
        let mut scene = painted(FOLIAGE).clone();
        let head = Head::new(80.0 * scene.finer(), 0.3, i);
        let (x, y) = scene.place(0.5, 0.45);
        let marks = scene.face(&head, &Look { x, y, open: 1.0, smile: 0.0 });
        let missed = scene.clone().with(&scene.softened(8.0), (0.5, 0.52), (0.16, 0.42));
        let shot = Shot { grain: 0.005, ..Shot::any(&mut rng) };
        let mut issues = |s: &Scene| {
            let mut p = shot.take(s);
            p.faces = vec![shot.found(s, &marks, &mut rng, 1.0)];
            verdict(&[&measure(&p.input())]).frames.remove(0).issues
        };
        assert!(issues(&scene).is_empty(), "scene {i}");
        issues(&missed)
    });
    assert!(found.iter().all(|f| f.is_empty() || *f == [Issue::SoftSubject]), "{found:?}");
    assert!(found.iter().filter(|f| !f.is_empty()).count() >= 3, "{found:?}");
}
