use super::qualifies;
use lightcraft_catalog::{Analysis, CaptureProvenance, MediaKind, Photo, PhotoId, Source, StopHint};

fn photos() -> [Photo; 3] {
    std::array::from_fn(|i| {
        let name = format!("IMG_{:04}.CR3", 9814 + i);
        let when = ["2023-09-13T07:07:46.330-05:00", "2023-09-13T07:07:46.650-05:00", "2023-09-13T07:07:46.840-05:00"][i];
        let mut p = Photo::new(PhotoId(i as u64 + 1), Source::File { path: format!("/nowhere/{name}") }, &name, "CR3", 4000, 6000, when);
        p.kind = MediaKind::Raw;
        p.captured = Some(when.into());
        p.capture_provenance = CaptureProvenance::RecordedMetadata;
        p.meta.make = "Canon".into();
        p.meta.camera = "Canon EOS Rebel T8i".into();
        p.meta.serial_number = "fixture-body".into();
        p.meta.focal_mm = Some(33.);
        p.meta.flash = Some(false);
        p.meta.iso = Some(100);
        p.meta.aperture = Some(11.);
        p.meta.exposure_time = Some([0.2, 0.05, 0.8][i]);
        p.meta.shutter = lightcraft_meta::format_exposure_time(p.meta.exposure_time.unwrap()).unwrap();
        p.meta.exposure_bias = Some(0.);
        p
    })
}

fn test(name: &str, mutate: impl FnOnce(&mut [Photo; 3]), expected: bool) {
    let mut p = photos();
    mutate(&mut p);
    assert_eq!(qualifies([&p[0], &p[1], &p[2]]), expected, "{name}");
}

#[test]
fn known_exposure_variation_predicate_measured_and_authored_controls() {
    test("real Canon scalars", |_| {}, true);
    for (label, t, expected) in [
        ("constant", [0.2, 0.2, 0.2], false),
        ("normal AE", [0.2, 0.16, 0.25], false),
        ("asymmetric", [0.2, 0.05, 0.25], false),
        ("monotone", [0.05, 0.2, 0.8], false),
        ("reverse center-first", [0.2, 0.8, 0.05], true),
        ("too large", [0.2, 0.0125, 3.2], false),
    ] {
        test(
            label,
            |p| {
                for (p, t) in p.iter_mut().zip(t) {
                    p.meta.exposure_time = Some(t);
                    p.meta.shutter = lightcraft_meta::format_exposure_time(t).unwrap()
                }
            },
            expected,
        );
    }
    test("different serial", |p| p[1].meta.serial_number = "other".into(), false);
    test(
        "all-zero canonical serial",
        |p| {
            for p in p {
                p.meta.serial_number = "000000".into();
            }
        },
        false,
    );
    test("unknown serial", |p| p[1].meta.serial_number.clear(), false);
    test("different make", |p| p[1].meta.make = "other".into(), false);
    test("different model", |p| p[1].meta.camera = "other".into(), false);
    test("different aperture", |p| p[1].meta.aperture = Some(8.), false);
    test("zero aperture", |p| p[1].meta.aperture = Some(0.), false);
    test("different ISO", |p| p[1].meta.iso = Some(400), false);
    test("zero ISO", |p| p[1].meta.iso = Some(0), false);
    test("different focal", |p| p[1].meta.focal_mm = Some(24.), false);
    test("unknown flash", |p| p[1].meta.flash = None, false);
    test("fired flash", |p| p[1].meta.flash = Some(true), false);
    test("missing bias", |p| p[1].meta.exposure_bias = None, false);
    test("nonzero bias", |p| p[1].meta.exposure_bias = Some(1.), false);
    test("contradictory shutter display", |p| p[1].meta.shutter = "1/5".into(), false);
    test("absent shutter display", |p| p[1].meta.shutter.clear(), false);
    test("missing shutter", |p| p[1].meta.exposure_time = None, false);
    test("zero shutter", |p| p[1].meta.exposure_time = Some(0.), false);
    test("infinite shutter", |p| p[1].meta.exposure_time = Some(f64::INFINITY), false);
    test("NaN shutter", |p| p[1].meta.exposure_time = Some(f64::NAN), false);
    test("counter gap", |p| p[1].file_name = "IMG_9894.CR3".into(), false);
    test("counter overflow", |p| p[1].file_name = "IMG_9999999999.CR3".into(), false);
    test("legacy provenance", |p| p[1].capture_provenance = CaptureProvenance::Unknown, false);
    test("date only", |p| p[1].captured = Some("2023-09-13".into()), false);
    test("timezone difference", |p| p[1].captured = Some("2023-09-13T07:07:46.650-04:00".into()), false);
    test("seconds only", |p| p[1].captured = Some("2023-09-13T07:07:46-05:00".into()), false);
    test("delay", |p| p[2].captured = Some("2023-09-13T07:07:48.840-05:00".into()), false);
    test("duplicate ID", |p| p[1].id = p[0].id, false);
    test("dimensions", |p| p[1].width = 3999, false);
    test("explicit Join", |p| p[1].stop_hint = StopHint::Join, false);
    test("explicit Break", |p| p[1].stop_hint = StopHint::Break, false);
    test("deleted", |p| p[1].deleted = true, false);
    test("different folder", |p| p[1].source = Source::File { path: "/other/IMG_9815.CR3".into() }, false);
    test("manual rank", |p| p[1].analysis = Some(Analysis { rank: Some(0), ..Default::default() }), false);
    test("unknown focal", |p| p[1].meta.focal_mm = None, false);
    test(
        "known Panasonic bias",
        |p| {
            for (p, b) in p.iter_mut().zip([-1.66, -0.66, 0.33]) {
                p.meta.exposure_bias = Some(b)
            }
        },
        false,
    );
}
