use crate::align::{self, Shift};
use crate::cells::{ENOUGH, Sums, TILE};
use crate::face::{ACROSS, DOWN, ENOUGH_ON_FACE, EYES_TO_JUDGE, Face};
use crate::kernels::FINE_NOISE;
use crate::measure::Frame;
use crate::smear::{Kept, Softness, Tensors};
use crate::stats::{median, middle, rank};
use crate::tone::largest;
use crate::track;
use serde::{Deserialize, Serialize};

/// The part of the picture two frames were judged by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Region {
    /// The face around the eyes.
    Eyes,
    /// The whole face: the eyes are too small.
    Face,
    /// Where the camera focused.
    FocusPoint,
    /// The largest area that is sharp in either frame. Nobody said what the subject is.
    Sharpest,
    /// The whole picture is about equally sharp.
    Whole,
}

/// How two frames differ in sharpness, and how sure that is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Delta {
    pub region: Region,
    /// Natural logarithm of the fine detail in `a` over that in `b`: positive when `a` is sharper.
    pub detail: f32,
    /// A difference smaller than this is chance.
    pub floor: f32,
    /// Tiles the comparison rests on.
    pub tiles: usize,
    /// Some parts are sharper in `a` and others in `b`: the focus fell in different places, and neither is simply the better.
    pub elsewhere: bool,
    /// Why the softer one is softer.
    pub softness: Softness,
    /// The same difference over the whole picture, when `region` is a subject.
    pub around: Option<f32>,
    pub shift: Option<Shift>,
}

impl Delta {
    /// `Greater` when `a` is measurably sharper, `Less` when `b` is, `Equal` when it is too close to call.
    pub fn sharper(&self) -> std::cmp::Ordering {
        if self.elsewhere || self.detail.abs() <= self.floor {
            std::cmp::Ordering::Equal
        } else {
            self.detail.total_cmp(&0.0)
        }
    }

    pub(crate) fn turned(self) -> Self {
        Self { detail: -self.detail, around: self.around.map(|v| -v), shift: self.shift.map(|s| s.back()), ..self }
    }
}

/// Differences under this are never called, however many tiles agree: moving the camera by half a pixel and saving the file
/// again already shifts everything by a third of it.
pub(crate) const FLOOR: f32 = 0.05;
/// Faces move, turn and blink between frames, and there are fewer tiles on them.
const FACE_FLOOR: f32 = 0.08;
const ERRORS: f32 = 2.5;
/// Fewer tiles than this decide nothing.
const FEWEST: usize = 6;
/// Tiles this much less detailed than the best hold no fine detail in either frame.
const INFORMATIVE: f32 = 0.7;
/// What counts as clearly sharper in one tile, and the share of tiles on each side that means the focus moved.
const MOVED: f32 = 0.18;
const MOVED_SHARE: f32 = 0.15;

pub fn align(a: &Frame, b: &Frame) -> Option<Shift> {
    align::align(&a.outline, &b.outline)
}

/// Compares two frames of a stack. `None` when they cannot be compared: different sizes or sources, or not the same scene.
pub fn compare(a: &Frame, b: &Frame) -> Option<Delta> {
    if !track::same_kind(&a.summary, &b.summary) {
        return None;
    }
    let shift = align(a, b);
    let tracks = track::between(a, b, shift.as_ref());
    between(a, b, shift, &tracks)
}

/// `faces` are the pairs of prominent faces that are the same person.
pub(crate) fn between(a: &Frame, b: &Frame, shift: Option<Shift>, faces: &[(usize, usize)]) -> Option<Delta> {
    let tiles = shift.map(|s| (pairs(a, b, &s), s));
    let whole = tiles.as_ref().and_then(|(t, _)| over_sharpest(t, (a.noise, b.noise)));
    let subject = by_faces(a, b, faces).or_else(|| tiles.as_ref().and_then(|(t, s)| by_focus_point(t, a, b, s)));
    let mut out = match subject {
        Some(s) => Delta { around: whole.map(|w| w.detail), ..s },
        None => whole?,
    };
    out.shift = shift;
    Some(out)
}

/// A tile that has detail in both frames.
struct Pair {
    x: usize,
    y: usize,
    a: Sums,
    b: Sums,
    da: f32,
    db: f32,
}

struct Tiles {
    w: usize,
    h: usize,
    pairs: Vec<Pair>,
}

fn pairs(a: &Frame, b: &Frame, shift: &Shift) -> Tiles {
    let side = TILE as f32;
    let (w, h) = (a.cells.w / TILE, a.cells.h / TILE);
    let (left, top) = ((a.cells.w % TILE) as f32 / 2.0, (a.cells.h % TILE) as f32 / 2.0);
    let (across, down) = a.span();
    let mut pairs = Vec::with_capacity(w * h);
    for i in 0..w * h {
        let (x, y) = (left + (i % w) as f32 * side, top + (i / w) as f32 * side);
        let Some(p) = a.cells.over(x, y, x + side, y + side) else { continue };
        let Some(da) = p.detail(a.noise, ENOUGH) else { continue };
        let (mx, my) = shift.map((x + side / 2.0) / across, (y + side / 2.0) / down);
        let (bx, by) = (mx * across - side / 2.0, my * down - side / 2.0);
        if let Some(q) = b.cells.over(bx, by, bx + side, by + side)
            && let Some(db) = q.detail(b.noise, ENOUGH)
        {
            pairs.push(Pair { x: i % w, y: i / w, a: p, b: q, da, db });
        }
    }
    Tiles { w, h, pairs }
}

/// How much grain could be mistaken for detail when the two frames are not equally grainy: compression hides grain where the
/// picture is quiet, so the estimate is not trusted to have taken all of it out.
fn grain(sums: &Sums, noise: f32) -> f32 {
    sums.n * noise * noise * FINE_NOISE / 2.0 / (sums.fine[0] + sums.fine[2]).max(1e-12)
}

fn judge<'a>(chosen: impl Iterator<Item = &'a Pair>, noise: (f32, f32), region: Region, floor: f32) -> Option<Delta> {
    let (mut lead, mut doubt) = (Vec::new(), Vec::new());
    let (mut ta, mut tb) = (Tensors::default(), Tensors::default());
    for p in chosen {
        lead.push(p.da - p.db);
        doubt.push((grain(&p.a, noise.0) - grain(&p.b, noise.1)).abs());
        ta.add(&p.a, noise.0);
        tb.add(&p.b, noise.1);
    }
    if lead.len() < FEWEST {
        return None;
    }
    let share = |side: f32| lead.iter().filter(|d| **d * side > MOVED).count() as f32 / lead.len() as f32;
    let elsewhere = share(1.0) >= MOVED_SHARE && share(-1.0) >= MOVED_SHARE;
    let m = middle(&mut lead);
    let kept = if m.value >= 0.0 { Kept::of(&tb.fine, &ta.fine) } else { Kept::of(&ta.fine, &tb.fine) };
    Some(Delta {
        region,
        detail: m.value,
        floor: (floor + 2.0 * median(&mut doubt)).max(ERRORS * m.error),
        tiles: m.count,
        elsewhere,
        softness: Softness::of(kept),
        around: None,
        shift: None,
    })
}

/// Where at least one of the frames is sharp. The choice treats both alike, so it cannot favour one.
fn over_sharpest(t: &Tiles, noise: (f32, f32)) -> Option<Delta> {
    let mut best: Vec<f32> = t.pairs.iter().map(|p| p.da.max(p.db)).collect();
    let from = rank(&mut best, 0.9) - INFORMATIVE;
    let sharp = |p: &&Pair| p.da.max(p.db) >= from;
    let all = judge(t.pairs.iter().filter(sharp), noise, Region::Whole, FLOOR)?;
    if all.elsewhere {
        return Some(all);
    }
    let mut on = vec![false; t.w * t.h];
    for p in t.pairs.iter().filter(sharp) {
        on[p.y * t.w + p.x] = true;
    }
    let area = largest(&on, t.w);
    if area.len() * 5 >= t.pairs.len() * 3 {
        return Some(all);
    }
    on.fill(false);
    area.iter().for_each(|i| on[*i] = true);
    judge(t.pairs.iter().filter(|p| on[p.y * t.w + p.x]), noise, Region::Sharpest, FLOOR).or(Some(all))
}

fn by_focus_point(t: &Tiles, a: &Frame, b: &Frame, shift: &Shift) -> Option<Delta> {
    let r = a.focus_point.or_else(|| b.focus_point.map(|r| shift.back().map_rect(&r)))?;
    let r = r.at_least(3.0 / t.w.max(1) as f32, 3.0 / t.h.max(1) as f32);
    let inside = |p: &&Pair| {
        let (x, y) = ((p.x as f32 + 0.5) / t.w as f32, (p.y as f32 + 0.5) / t.h as f32);
        x >= r.x0 && x <= r.x1 && y >= r.y0 && y <= r.y1
    };
    judge(t.pairs.iter().filter(inside), (a.noise, b.noise), Region::FocusPoint, FLOOR)
}

/// Every prominent face counts: a frame is ahead when some face is sharper in it and none is softer.
fn by_faces(a: &Frame, b: &Frame, faces: &[(usize, usize)]) -> Option<Delta> {
    let found: Vec<Delta> = faces.iter().filter_map(|(i, j)| face(a.faces.get(*i)?, b.faces.get(*j)?, a.noise, b.noise)).collect();
    let most = |side: f32| found.iter().copied().max_by(|p, q| (p.detail * side / p.floor).total_cmp(&(q.detail * side / q.floor)));
    let (up, down) = (most(1.0)?, most(-1.0)?);
    let (ahead, behind) = (up.detail > up.floor, down.detail < -down.floor);
    let out = if up.detail / up.floor >= -down.detail / down.floor { up } else { down };
    Some(Delta { elsewhere: ahead && behind, ..out })
}

/// The same face in two frames, tile by tile.
pub(crate) fn face(a: &Face, b: &Face, na: f32, nb: f32) -> Option<Delta> {
    let mut pairs = Vec::with_capacity(ACROSS * DOWN);
    for (i, (p, q)) in a.tiles.iter().zip(&b.tiles).enumerate() {
        if let (Some(da), Some(db)) = (p.detail(na, ENOUGH_ON_FACE), q.detail(nb, ENOUGH_ON_FACE)) {
            pairs.push(Pair { x: i % ACROSS, y: i / ACROSS, a: *p, b: *q, da, db });
        }
    }
    let size = |f: &Face| f.eyes_apart.unwrap_or(f.rect.width().max(1e-3));
    let grown = (size(a) / size(b)).ln().abs();
    let region = if a.eyes_apart.zip(b.eyes_apart).is_some_and(|(p, q)| p.min(q) >= EYES_TO_JUDGE) { Region::Eyes } else { Region::Face };
    let d = judge(pairs.iter(), (na, nb), region, FACE_FLOOR + 0.5 * grown)?;
    Some(Delta { elsewhere: false, ..d })
}
