use crate::align::Outline;
use crate::cells::{CELL, Cells, ENOUGH, TILE};
use crate::face::Face;
use crate::hash::hash;
use crate::input::{Input, Rect};
use crate::kernels::{Plane, Row, Scales, WHITE, luma, shrink};
use crate::stats::rank;
use crate::summary::{FaceSummary, GRID, MAX_FACES, Summary, VERSION, pack, pack_level, pack_share};
use crate::tone::{Range, Tone};

/// Pictures smaller than this on the long edge have been shrunk too far to say anything about focus.
pub const SMALLEST: usize = 1000;
/// Tiles a picture needs before its sharpness is summed up in one number.
const FEW: usize = 6;

/// Everything measured about one photo, about 0.6 MB. Kept in memory for the stack being looked at; [`Frame::summary`] is what
/// is stored.
#[derive(Clone, Default)]
pub struct Frame {
    pub(crate) summary: Summary,
    pub(crate) width: usize,
    pub(crate) height: usize,
    pub(crate) focus_point: Option<Rect>,
    pub(crate) noise: f32,
    pub(crate) cells: Cells,
    pub(crate) outline: Outline,
    pub(crate) faces: Vec<Face>,
}

impl Frame {
    pub fn summary(&self) -> &Summary {
        &self.summary
    }

    /// Cells in one full width and height of the picture.
    pub(crate) fn span(&self) -> (f32, f32) {
        let cell = (2 * CELL) as f32;
        (self.width as f32 / cell, self.height as f32 / cell)
    }
}

/// Measures a picture. Never fails: what could not be measured is missing from the result and has its reason in the verdict.
pub fn measure(input: &Input) -> Frame {
    let (w, h) = (input.width, input.height);
    let mut out = Frame { width: w, height: h, focus_point: input.focus_point.and_then(|r| r.clipped()), ..Frame::default() };
    out.summary.version = VERSION;
    out.summary.source = input.source;
    out.summary.set_bias(input.bias_thirds);
    out.summary.size = [w, h].map(|v| u16::try_from(v).unwrap_or(u16::MAX));
    let bytes = w.checked_mul(h).and_then(|n| n.checked_mul(3));
    if w < 64 || h < 64 || bytes.is_none_or(|n| input.rgb.len() < n) {
        return out;
    }
    let scales = Scales::new(luma(input.rgb, w, h));
    let small = shrink(&scales.coarse, Outline::step_for(scales.coarse.w, scales.coarse.h));
    let tone = Tone::of(input);
    out.summary.look = hash(&small).unwrap_or(0);
    out.outline = Outline::new(&small);
    out.noise = scales.noise;
    if input.source != crate::Source::Unknown {
        out.summary.set_noise_proxy(scales.noise_proxy);
    }
    let sharp = w.max(h) >= SMALLEST;
    if sharp {
        let mut row = Row::default();
        out.cells = Cells::of(&scales, &mut row);
        out.faces = input.faces.iter().take(MAX_FACES).map(|f| Face::read(f, input, &scales, &out.cells, &mut row)).collect();
    }
    let long = w.max(h) as f32;
    out.summary.faces = out.faces.iter().map(|f| FaceSummary::of(f, out.noise, long)).collect();
    exposure(&mut out, &tone, &small);
    for i in 0..GRID.0 * GRID.1 {
        let (x, y) = (i % GRID.0, i / GRID.0);
        let (x0, x1) = (x * small.w / GRID.0, (x + 1) * small.w / GRID.0);
        let (y0, y1) = (y * small.h / GRID.1, (y + 1) * small.h / GRID.1);
        let sum = (y0..y1).flat_map(|y| &small.row(y as isize)[x0..x1]).map(|v| f32::from(*v)).sum::<f32>();
        let nibble = (15.0 * sum / ((x1 - x0) * (y1 - y0)).max(1) as f32 / WHITE).round() as u8;
        out.summary.luminance[i / 2] |= nibble << (4 * (i % 2));
    }
    detail(&mut out);
    out
}

fn exposure(out: &mut Frame, tone: &Tone, small: &Plane) {
    let level = |v: f32| pack_level(v / WHITE);
    let mut all: Vec<f32> = small.data.iter().map(|v| f32::from(*v)).collect();
    let face = out.faces.iter().max_by(|a, b| a.rect.area().total_cmp(&b.rect.area()));
    let subject = face.map(|f| f.rect).or(out.focus_point);
    let mut on_subject: Vec<f32> = subject.map(|r| inside(small, &r)).unwrap_or_default();
    let s = &mut out.summary;
    s.middle = level(rank(&mut all, 0.5));
    s.bright = level(rank(&mut all, 0.9));
    s.subject = match face {
        Some(f) => pack_level(f.level),
        None if on_subject.is_empty() => s.middle,
        None => level(rank(&mut on_subject, 0.5)),
    };
    let whole = |range| pack_share(tone.share(&Rect::WHOLE, range));
    (s.blown, s.black, s.lit) = (whole(Range::Blown), whole(Range::Black), whole(Range::Lit));
    s.blown_area = pack_share(tone.largest(Range::Blown));
    s.nearly_blown_area = pack_share(tone.largest(Range::NearlyBlown));
    let focused = |range| pack_share(out.focus_point.map_or(0.0, |r| tone.share(&r, range)));
    (s.subject_blown, s.subject_black) = (focused(Range::Blown), focused(Range::Black));
}

fn inside(p: &Plane, r: &Rect) -> Vec<f32> {
    let part = |a: f32, b: f32, n: usize| ((a * n as f32) as usize, ((b * n as f32).ceil() as usize).min(n));
    let ((x0, x1), (y0, y1)) = (part(r.x0, r.x1, p.w), part(r.y0, r.y1, p.h));
    (y0..y1).flat_map(|y| &p.row(y as isize)[x0..x1]).map(|v| f32::from(*v)).collect()
}

fn detail(out: &mut Frame) {
    let (tw, th) = (out.cells.w / TILE, out.cells.h / TILE);
    let side = TILE as f32;
    let mut found = Vec::with_capacity(tw * th);
    for i in 0..tw * th {
        let (x, y) = ((i % tw) as f32 * side, (i / tw) as f32 * side);
        found.extend(out.cells.over(x, y, x + side, y + side).and_then(|s| s.detail(out.noise, ENOUGH)));
    }
    let (w, h) = out.span();
    if let Some(r) = out.focus_point {
        let r = r.at_least(side * 2.0 / w, side * 2.0 / h);
        let sums = out.cells.over((r.x0 * w).max(0.0), (r.y0 * h).max(0.0), (r.x1 * w).min(out.cells.w as f32), (r.y1 * h).min(out.cells.h as f32));
        out.summary.focus_detail = pack(sums.and_then(|s| s.detail(out.noise, ENOUGH)));
    }
    let (gw, gh) = (out.cells.w as f32 / GRID.0 as f32, out.cells.h as f32 / GRID.1 as f32);
    for (i, cell) in out.summary.grid.iter_mut().enumerate() {
        let (x, y) = ((i % GRID.0) as f32 * gw, (i / GRID.0) as f32 * gh);
        *cell = pack(out.cells.over(x, y, x + gw, y + gh).and_then(|s| s.detail(out.noise, ENOUGH)));
    }
    let (gw, gh) = (gw / 2.0, gh / 2.0);
    for i in 0..4 * GRID.0 * GRID.1 {
        let (x, y) = ((i % (GRID.0 * 2)) as f32 * gw, (i / (GRID.0 * 2)) as f32 * gh);
        let d = out.cells.over(x, y, (x + gw).min(out.cells.w as f32), (y + gh).min(out.cells.h as f32)).and_then(|s| s.detail(out.noise, ENOUGH));
        let band = match d {
            None => 0,
            Some(d) if d < 0.5 => 1,
            Some(d) if d < 1.2 => 2,
            Some(_) => 3,
        };
        out.summary.local[i / 4] |= band << (2 * (i % 4));
    }
    out.summary.detail = pack((found.len() >= FEW).then(|| rank(&mut found, 0.9)));
}

#[cfg(test)]
mod noise_proxy_receipt_tests {
    use super::*;

    fn block_image(w: usize, h: usize, middle: i32, amplitude: u8) -> Vec<u8> {
        let mut state = 12435u32;
        let mut rgb = Vec::with_capacity(w * h * 3);
        for _ in 0..w * h {
            // Deterministic authored fixture noise, not a file fingerprint.
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            let signed = ((state >> 24) as i32) - 128;
            let v = (middle + signed * i32::from(amplitude) / 128).clamp(0, 255) as u8;
            rgb.extend([v; 3]);
        }
        rgb
    }

    fn read(w: usize, h: usize, rgb: &[u8]) -> Summary {
        measure(&Input { rgb, width: w, height: h, source: crate::Source::File, ..Input::default() }).summary().clone()
    }

    #[test]
    fn quiet_midtones_distinguish_quantized_zero_from_missing() {
        let (w, h) = (1024, 512);
        let clean = read(w, h, &block_image(w, h, 128, 0));
        let clipped = read(w, h, &block_image(w, h, 255, 0));
        let dark = read(w, h, &block_image(w, h, 8, 2));
        assert_eq!(clean.noise_proxy(), Some(0.0));
        assert_eq!(clipped.noise_proxy(), None);
        assert_eq!(dark.noise_proxy(), None);
    }

    #[test]
    fn measured_noise_proxy_increases_and_round_trips() {
        let (w, h) = (1024, 512);
        let low = read(w, h, &block_image(w, h, 128, 6));
        let high = read(w, h, &block_image(w, h, 128, 28));
        assert!(low.noise_proxy().is_some_and(|v| v > 0.0));
        assert!(matches!((low.noise_proxy(),high.noise_proxy()),(Some(a),Some(b)) if b > a));
        let mut bytes = Vec::new();
        high.write(&mut bytes);
        let mut input = &bytes[..];
        let decoded = Summary::read(&mut input);
        assert_eq!(decoded, Ok(Some(high)));
        assert!(input.is_empty());
    }

    #[test]
    fn low_resolution_still_has_no_focus_and_invalid_input_no_floor() {
        let p = read(512, 256, &block_image(512, 256, 128, 16));
        assert_eq!(p.detail(), None);
        assert!(p.noise_proxy().is_some_and(|v| v > 0.0));
        let verdict = crate::verdict_stored(&[Some(&p)]);
        assert_eq!(verdict.frames[0].focus.gap, Some(crate::Gap::SmallPicture));
        let missing = read(1024, 512, &[]);
        assert_eq!(missing.noise_proxy(), None);
        let too_few_ordinary_blocks = read(64, 64, &block_image(64, 64, 128, 16));
        assert_eq!(too_few_ordinary_blocks.noise_proxy(), None);
        let pixels = block_image(512, 256, 128, 16);
        let unknown = measure(&Input { rgb: &pixels, width: 512, height: 256, source: crate::Source::Unknown, ..Input::default() });
        assert_eq!(unknown.summary().noise_proxy(), None);
    }

    #[test]
    fn version_two_legacy_zero_remains_current_and_preserves_other_fields() {
        let s = read(1024, 512, &block_image(1024, 512, 128, 12));
        assert_eq!(VERSION, 2);
        assert!(s.noise_proxy().is_some());
        let mut legacy = s.clone();
        // Historical v2 writer left this reserved byte 0; all other fields
        // are current v2 values. Author this record instead of reading user data.
        legacy.noise = 0;
        let mut bytes = Vec::new();
        legacy.write(&mut bytes);
        let mut input = &bytes[..];
        let parsed = Summary::read(&mut input).ok().flatten();
        assert!(parsed.as_ref().is_some_and(Summary::is_current));
        assert_eq!(parsed.as_ref().and_then(Summary::noise_proxy), None);
        assert_eq!(parsed, Some(legacy.clone()));
        assert!(input.is_empty());
        let mut restored = legacy;
        restored.noise = s.noise;
        assert_eq!(restored, s);
    }

    #[test]
    fn near_zero_noise_proxy_has_distinct_codes_and_invalid_is_unknown() {
        let mut s = Summary::default();
        assert_eq!(s.noise_proxy(), None);
        s.set_noise_proxy(Some(0.0));
        assert_eq!(s.noise, 1);
        assert_eq!(s.noise_proxy(), Some(0.0));
        s.set_noise_proxy(Some(0.0000005));
        assert_eq!(s.noise, 1);
        assert_eq!(s.noise_proxy(), Some(0.0)); // a positive input may quantize to zero
        s.set_noise_proxy(Some(0.000001));
        assert_eq!(s.noise, 2);
        assert!(s.noise_proxy().is_some_and(|v| v > 0.0));
        let mut previous = 0.0;
        for n in [0.00005f32, 0.0002, 0.0005, 0.001, 0.002, 0.01, 0.25] {
            s.set_noise_proxy(Some(n));
            let decoded = s.noise_proxy();
            assert!(decoded.is_some_and(|x| x > previous && (x - n).abs() <= 0.001));
            previous = decoded.unwrap_or(0.0);
        }
        let mut previous = -1.0;
        for code in 1..=255u8 {
            s.noise = code;
            let decoded = s.noise_proxy();
            assert!(decoded.is_some_and(|v| v > previous && v <= 0.25));
            previous = decoded.unwrap_or(-1.0);
        }
        assert_eq!(s.noise_proxy(), Some(0.25));
        for n in [Some(f32::NAN), Some(f32::INFINITY), Some(-0.1), Some(0.251), None] {
            s.set_noise_proxy(n);
            assert_eq!(s.noise_proxy(), None);
            assert_eq!(s.noise, 0);
        }
    }

    #[test]
    fn authored_noiseless_checkerboard_has_positive_high_frequency_proxy() {
        let (w, h) = (1024, 512);
        let rgb: Vec<u8> = (0..w * h)
            .flat_map(|i| {
                let v = if (i % w + i / w) % 2 == 0 { 120 } else { 136 };
                [v; 3]
            })
            .collect();
        let s = read(w, h, &rgb);
        // Exact deterministic mixed second derivative, not stochastic noise.
        assert!(s.noise_proxy().is_some_and(|v| (0.10..0.11).contains(&v)));
    }

    #[test]
    fn independent_frozen_v2_binary_record_zero_is_unknown() {
        // Encoded independently of the new writer: v2 header, 88-byte body.
        // [source File, bias unavailable, 1024x512, look zero, singles, grids, no faces].
        let mut bytes = vec![2, 0, 88, 0, 2, 128, 0, 4, 0, 2];
        bytes.extend([0; 8]);
        bytes.extend([0, 128, 190, 128, 3, 2, 4, 1, 0, 0, 200, 100, 0]);
        bytes.extend([100; 24]);
        bytes.extend([85; 12]);
        bytes.extend([21; 24]);
        bytes.push(0);
        let mut input = &bytes[..];
        let parsed = Summary::read(&mut input).ok().flatten();
        assert!(parsed.as_ref().is_some_and(Summary::is_current));
        assert_eq!(parsed.as_ref().and_then(Summary::noise_proxy), None);
        assert_eq!(parsed.as_ref().map(Summary::size), Some((1024, 512)));
        assert_eq!(parsed.as_ref().map(|s| (s.middle, s.bright, s.detail, s.noise)), Some((128, 190, 100, 0)));
        assert!(input.is_empty());
    }

    #[test]
    fn new_diagnostic_byte_is_inert_for_stored_and_full_verdicts() {
        let (w, h) = (1024, 512);
        let mut pixels = block_image(w, h, 128, 8);
        for (i, pixel) in pixels.as_chunks_mut::<3>().0.iter_mut().enumerate() {
            let (x, y) = (i % w, i / w);
            let contrast = if (x / 23 + y / 27) % 2 == 0 { 40 } else { -40 };
            for p in pixel {
                *p = (i32::from(*p) + contrast).clamp(0, 255) as u8;
            }
        }
        let a = measure(&Input { rgb: &pixels, width: w, height: h, source: crate::Source::File, ..Input::default() });
        let varied: Vec<u8> = pixels.iter().map(|x| (i32::from(*x) * 3 / 4 + 32) as u8).collect();
        let b = measure(&Input { rgb: &varied, width: w, height: h, source: crate::Source::File, ..Input::default() });
        let (mut old_a, mut old_b) = (a.clone(), b.clone());
        old_a.summary.noise = 0; // authored legacy byte only; all ranking evidence retained
        old_b.summary.noise = 0;
        assert_eq!(
            crate::verdict_stored(&[Some(a.summary()), Some(b.summary())]),
            crate::verdict_stored(&[Some(old_a.summary()), Some(old_b.summary())])
        );
        assert_eq!(crate::verdict(&[&a, &b]), crate::verdict(&[&old_a, &old_b]));
    }
}
