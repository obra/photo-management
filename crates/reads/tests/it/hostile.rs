use crate::synth::Shot;
use crate::{LANDSCAPE, SIZE, painted};
use lightcraft_reads::{FaceIn, Input, Rect, compare, measure, verdict, words};

#[test]
fn no_input_brings_it_down() {
    let picture = Shot::default().take(painted(LANDSCAPE));
    let odd = [f32::NAN, f32::INFINITY, -3.0, 0.0, 0.5, 1.0, 1e9];
    let mut faces = Vec::new();
    for a in odd {
        for b in odd {
            let marks = [(a, b), (b, a), (0.5, a), (b, 0.5), (a, a)];
            faces.push(FaceIn { rect: Rect::new(a, b, b, a), landmarks: Some(marks), who: None });
            faces.push(FaceIn { rect: Rect::new(0.4, 0.4, 0.6, 0.7), landmarks: Some(marks), who: None });
        }
    }
    let area = |a, b| Some(Rect::new(a, a, b, b));
    let inputs = [
        Input::default(),
        Input { rgb: &[0; 3], width: 1, height: 1, ..Input::default() },
        Input { rgb: &picture.rgb[..100], ..picture.input() },
        Input { width: usize::MAX, height: usize::MAX, ..picture.input() },
        Input { width: SIZE.0 * SIZE.1, height: 1, ..picture.input() },
        Input { width: 1, height: SIZE.0 * SIZE.1, ..picture.input() },
        Input { width: SIZE.0 * 9, height: SIZE.1 / 9, ..picture.input() },
        Input { faces: &faces, focus_point: area(f32::NAN, 1.0), ..picture.input() },
        Input { faces: &faces[..1], focus_point: area(0.999, 1.0), ..picture.input() },
        Input { focus_point: area(-5.0, 9.0), ..picture.input() },
        Input { rgb: &vec![0; picture.rgb.len()], ..picture.input() },
        Input { rgb: &vec![255; picture.rgb.len()], ..picture.input() },
    ];
    let frames: Vec<_> = inputs.iter().map(measure).collect();
    for a in &frames {
        for b in &frames {
            let _ = compare(a, b);
            let v = verdict(&[a, b, a]);
            assert!(v.frames.iter().filter_map(|f| f.standing).all(|s| (0.0..=1.0).contains(&s)));
            (0..3).for_each(|i| assert!(!words::standing(&v, i).is_empty()));
        }
    }
    verdict(&frames.iter().collect::<Vec<_>>());
}

#[test]
fn a_black_or_white_frame_is_named_for_its_light() {
    use lightcraft_reads::Issue::{TooBright, TooDark};
    let good = measure(&Shot::default().take(painted(LANDSCAPE)).input());
    for (level, issue) in [(0u8, TooDark), (255, TooBright)] {
        let rgb = vec![level; SIZE.0 * SIZE.1 * 3];
        let flat = measure(&Input { rgb: &rgb, width: SIZE.0, height: SIZE.1, ..Input::default() });
        assert_eq!(verdict(&[&flat]).frames[0].issues, [issue]);
        assert!(verdict(&[&good, &flat]).frames[1].issues.contains(&issue));
    }
}
