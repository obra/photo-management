use crate::synth::{Head, Look, PLAIN, Pose, Rng, Scene, Shot, portraits};
use crate::{FOLIAGE, LANDSCAPE, SIZE, each, painted};
use lightcraft_reads::{Best, FaceIn, Frame, Gap, Input, Issue, Level, Reason, Rect, Verdict, Version, measure, verdict};

fn read(frames: &[Frame]) -> Verdict {
    verdict(&frames.iter().collect::<Vec<_>>())
}

#[test]
fn everybody_is_found_again_and_equal_versions_are_shared() {
    each(6, |i| {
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
    each(6, |i| {
        let soft = Pose { blur: 1.4, ..PLAIN };
        let v = read(&portraits(&mut Rng::new(i + 20), SIZE, 45.0 + 10.0 * i as f32, 2, &[soft, PLAIN, soft]));
        assert_eq!(v.best, Best::Clear(1), "stack {i}: {v:?}");
        assert!(v.people.iter().all(|p| p.best == Some(1)), "stack {i}: {:?}", v.people);
        for c in &v.frames[0].faces {
            assert_eq!((c.version, c.sharpness.level.is_some_and(|l| l < Level::Good)), (Version::Behind, true), "stack {i}: {c:?}");
        }
    });
}

#[test]
fn closed_eyes_are_a_guess_that_breaks_ties_only() {
    let found = each(6, |i| {
        let poses = [1.0, 0.0, 0.95, 1.0].map(|open| Pose { open, ..PLAIN });
        let v = read(&portraits(&mut Rng::new(i + 50), SIZE, 90.0, 1, &poses));
        for n in [0, 2, 3] {
            assert_ne!(v.frames[n].faces[0].eyes.level, Some(Level::Poor), "stack {i}, frame {n}");
        }
        assert_ne!(v.best.first(), Some(1), "stack {i}: {v:?}");
        v.frames[1].issues == [Issue::EyesClosed]
    });
    assert!(found.iter().filter(|f| **f).count() >= 5, "{found:?}");
    assert!(Issue::EyesClosed.is_tentative());

    // Without a difference between the frames nothing is claimed, open or closed.
    let same = read(&portraits(&mut Rng::new(70), SIZE, 90.0, 1, &[Pose { open: 0.0, ..PLAIN }; 3]));
    assert!(same.frames.iter().all(|f| f.issues.is_empty() && f.faces[0].eyes.gap == Some(Gap::SameInAll)), "{same:?}");

    // One is left without closed eyes, and still it is not measurably better.
    let v = read(&portraits(&mut Rng::new(51), SIZE, 90.0, 1, &[0.0, 1.0, 0.0].map(|open| Pose { open, ..PLAIN })));
    let guessed = Reason::OthersHaveIssues { issue: Some(Issue::EyesClosed), over: 2 };
    assert_eq!((&v.best, v.reason), (&Best::Tied(vec![1]), guessed), "{v:?}");

    // Sharp with closed eyes against soft with open ones: the machine has no favourite, neither for the photo nor for the face.
    each(4, |i| {
        let v = read(&portraits(&mut Rng::new(90 + i), SIZE, 90.0, 1, &[1.0, 1.0, 0.0].map(|open| Pose { open, blur: open * 0.55, smile: 0.0 })));
        assert!(!matches!(v.best, Best::Clear(2)), "stack {i}: {v:?}");
        assert!(v.frames[2].faces[0].version != Version::Behind, "stack {i}: a guess outweighs the sharper version, {v:?}");
        assert_eq!(v.people[0].best.filter(|b| *b == 2), None, "stack {i}: {v:?}");
    });
}

#[test]
fn a_face_too_soft_to_see_the_eyes_is_soft_and_not_asleep() {
    each(6, |i| {
        let v = read(&portraits(&mut Rng::new(i + 110), SIZE, 80.0, 1, &[PLAIN, PLAIN, Pose { blur: 5.0, ..PLAIN }, PLAIN]));
        assert_eq!(v.frames[2].faces[0].eyes.gap, Some(Gap::TooSoft), "stack {i}: {v:?}");
        assert!(!v.frames[2].issues.contains(&Issue::EyesClosed) && !v.frames[2].issues.is_empty(), "stack {i}: {v:?}");
    });
}

#[test]
fn landmarks_that_are_not_on_the_face_are_not_believed() {
    let picture = Shot::default().take(painted(LANDSCAPE));
    let real = turned(90.0, 0.0, false);
    let odd: [(&str, [(f32, f32); 5]); 5] = [
        ("elsewhere", real.landmarks.expect("landmarks").map(|(x, y)| (x - 0.35, y))),
        ("outside", real.landmarks.expect("landmarks").map(|(x, y)| (x + 0.8, y))),
        ("huge", real.landmarks.expect("landmarks").map(|(x, y)| (0.5 + (x - 0.5) * 6.0, 0.45 + (y - 0.45) * 6.0))),
        ("upside down", real.landmarks.expect("landmarks").map(|(x, y)| (x, 0.9 - y))),
        ("on one spot", [(0.5, 0.45); 5]),
    ];
    for (what, marks) in odd {
        let shots = [Some(marks), real.landmarks, real.landmarks].map(|landmarks| {
            let face = FaceIn { landmarks, ..real };
            measure(&Input { faces: &[face], ..picture.input() })
        });
        let v = read(&shots);
        assert_eq!(v.frames[0].faces[0].facing.gap, Some(Gap::NoLandmarks), "{what}: {v:?}");
        assert!(!matches!(v.best, Best::Clear(_)) && v.frames.iter().all(|f| f.issues.is_empty()), "{what}: {v:?}");
    }
}

#[test]
fn a_face_the_detector_lost_is_no_reason_to_praise_the_background() {
    each(4, |i| {
        let mut rng = Rng::new(i + 130);
        let leaves = painted(FOLIAGE);
        let head = Head::new(70.0 * leaves.finer(), 0.3, i);
        let (x, y) = leaves.place(0.5, 0.45);
        let mut sharp = leaves.softened(3.0);
        let marks = sharp.face(&head, &Look { x, y, open: 1.0, smile: 0.0 });
        let mut missed = leaves.clone();
        missed.face(&head, &Look { x, y, open: 1.0, smile: 0.0 });
        let missed = leaves.clone().with(&missed.softened(9.0), (0.5, 0.5), (0.13, 0.36));
        let shot = Shot::any(&mut rng);
        let mut p = shot.take(&sharp);
        p.faces = vec![shot.found(&sharp, &marks, &mut rng, 1.0)];
        let v = read(&[measure(&p.input()), measure(&shot.again(&mut rng, 8.0).take(&missed).input())]);
        assert_ne!(v.best, Best::Clear(1), "scene {i}: {v:?}");
    });
}

#[test]
fn a_bigger_smile_is_noticed_and_decides_nothing() {
    let found = each(5, |i| {
        let poses = [0.0, 1.0, 0.0, 0.1].map(|smile| Pose { smile, ..PLAIN });
        let v = read(&portraits(&mut Rng::new(i + 30), SIZE, 90.0, 1, &poses));
        assert!([0, 2, 3].iter().all(|n| !v.frames[*n].faces[0].bigger_smile), "stack {i}");
        assert!(matches!(v.best, Best::Tied(_)), "stack {i}: {v:?}");
        v.frames[1].faces[0].bigger_smile
    });
    assert!(found.iter().filter(|f| **f).count() >= 4, "{found:?}");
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
