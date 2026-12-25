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
