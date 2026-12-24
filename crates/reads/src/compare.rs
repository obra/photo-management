use crate::align::{self, Shift};
use crate::cells::{ENOUGH, Sums, TILE};
use crate::face::{ACROSS, DOWN, ENOUGH_ON_FACE, EYES_TO_JUDGE, Face};
use crate::input::Rect;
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
        if self.elsewhere || self.detail.abs() <= self.floor { std::cmp::Ordering::Equal } else { self.detail.total_cmp(&0.0) }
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
    let subject = by_faces(a, b, faces).or_else(|| by_focus_point(a, b, tiles.as_ref()));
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

/// Ratio of grain from which two frames are not equally grainy.
const GRAINIER: f32 = 1.2;
/// Least grain told apart.
const NO_GRAIN: f32 = 0.0008;

/// Takes out what more grain adds to a lead. Compression hides grain in the quiet places where it is measured, so the estimate
/// alone is not enough: but grain adds the same energy everywhere, which counts for much where the picture has little detail
/// and for nothing where it has a lot. The lead is therefore read off where detail is strongest. Returns the lead and how
/// much of it was in doubt.
fn without_grain(pairs: &[&Pair], lead: f32, noise: (f32, f32)) -> (f32, f32) {
    let (na, nb) = (noise.0.max(NO_GRAIN), noise.1.max(NO_GRAIN));
    if na.max(nb) / na.min(nb) < GRAINIER {
        return (lead, 0.0);
    }
    let weakness = |p: &Pair| {
        let s = if na > nb { &p.b } else { &p.a };
        s.n / (s.fine[0] + s.fine[2]).max(1e-12)
    };
    let mut all: Vec<(f32, f32)> = pairs.iter().map(|p| (weakness(p), p.da - p.db)).collect();
    all.sort_by(|p, q| p.0.total_cmp(&q.0));
    let (strong, weak) = all.split_at(all.len() / 2);
    let middle = |half: &[(f32, f32)]| {
        let mut x: Vec<f32> = half.iter().map(|p| p.0).collect();
        let mut d: Vec<f32> = half.iter().map(|p| p.1).collect();
        (median(&mut x), median(&mut d))
    };
    let ((x1, d1), (x2, d2)) = (middle(strong), middle(weak));
    let slope = (d2 - d1) / (x2 - x1).max(1e-12);
    // More grain can only make the grainier frame look sharper.
    if (slope > 0.0) != (na > nb) {
        return (lead, 0.0);
    }
    let left = d1 - slope * x1;
    let left = if left * lead > 0.0 { left.abs().min(lead.abs()).copysign(lead) } else { 0.0 };
    (left, (lead - left).abs())
}

fn judge<'a>(chosen: impl Iterator<Item = &'a Pair>, noise: (f32, f32), region: Region, floor: f32) -> Option<Delta> {
    let chosen: Vec<&Pair> = chosen.collect();
    if chosen.len() < FEWEST {
        return None;
    }
    let mut lead: Vec<f32> = chosen.iter().map(|p| p.da - p.db).collect();
    let share = |side: f32| lead.iter().filter(|d| **d * side > MOVED).count() as f32 / lead.len() as f32;
    let elsewhere = share(1.0) >= MOVED_SHARE && share(-1.0) >= MOVED_SHARE;
    let m = middle(&mut lead);
    let (detail, doubt) = without_grain(&chosen, m.value, noise);
    // What the softer frame kept of the other's detail, over the tiles from `from` on, every `step`th.
    let kept = |from: usize, step: usize| {
        let (mut ta, mut tb) = (Tensors::default(), Tensors::default());
        for p in chosen.iter().skip(from).step_by(step) {
            ta.add(&p.a, noise.0);
            tb.add(&p.b, noise.1);
        }
        if detail >= 0.0 { Kept::of(&tb.fine, &ta.fine) } else { Kept::of(&ta.fine, &tb.fine) }
    };
    Some(Delta {
        region,
        detail,
        floor: (floor + doubt / 3.0).max(ERRORS * m.error),
        tiles: m.count,
        elsewhere,
        softness: Softness::of(kept(0, 1), [kept(0, 2), kept(1, 2)]),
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

/// By what the camera focused on. When it followed something that moves, that is compared with itself, wherever it went.
fn by_focus_point(a: &Frame, b: &Frame, scene: Option<&(Tiles, Shift)>) -> Option<Delta> {
    let least = |r: Rect| r.at_least(3.0 * TILE as f32 / a.span().0.max(1.0), 3.0 * TILE as f32 / a.span().1.max(1.0));
    let near = |p: &Rect, q: &Rect| {
        let ((px, py), (qx, qy)) = (p.center(), q.center());
        (px - qx).abs() <= p.width().max(q.width()) / 2.0 && (py - qy).abs() <= p.height().max(q.height()) / 2.0
    };
    match (a.focus_point.map(least), b.focus_point.map(least), scene) {
        (Some(p), Some(q), Some((tiles, shift))) if near(&shift.map_rect(&p), &q) => on_area(tiles, &p, a, b, FLOOR),
        (Some(p), Some(q), _) => on_area(&pairs(a, b, &align::find(&a.outline, &b.outline, p.center(), q.center())?), &p, a, b, FACE_FLOOR),
        (Some(p), None, Some((tiles, _))) => on_area(tiles, &p, a, b, FLOOR),
        (None, Some(q), Some((tiles, shift))) => on_area(tiles, &shift.back().map_rect(&q), a, b, FLOOR),
        _ => None,
    }
}

fn on_area(t: &Tiles, r: &Rect, a: &Frame, b: &Frame, floor: f32) -> Option<Delta> {
    let inside = |p: &&Pair| {
        let (x, y) = ((p.x as f32 + 0.5) / t.w as f32, (p.y as f32 + 0.5) / t.h as f32);
        x >= r.x0 && x <= r.x1 && y >= r.y0 && y <= r.y1
    };
    judge(t.pairs.iter().filter(inside), (a.noise, b.noise), Region::FocusPoint, floor)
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
