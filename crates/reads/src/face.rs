//! What can be read off one face in one frame: detail, light, where it looks, and raw numbers about eyes and mouth that only
//! mean something next to the same face in other frames.

use crate::cells::{CELL, Cells, ENOUGH, Sums, TILE};
use crate::input::{FaceIn, Input, Rect};
use crate::kernels::{Row, Scales};
use crate::tone::is_blown;

/// Tiles over a face: `ACROSS` by `DOWN`, each 0.4 of the distance between the eyes, from above the brows to below the mouth.
pub(crate) const ACROSS: usize = 6;
pub(crate) const DOWN: usize = 7;
const TILE_IN_EYES: f32 = 0.4;
/// Rows of tiles above the eye line.
const ABOVE: f32 = 1.75;
/// Edge pixels (half size) a face's tile needs.
pub(crate) const ENOUGH_ON_FACE: f32 = 10.0;
/// Pixels between the eyes under which their sharpness cannot be told, and under which their lids cannot.
pub(crate) const EYES_TO_JUDGE: f32 = 28.0;
pub(crate) const EYES_TO_SEE_LIDS: f32 = 44.0;
/// Side of the little picture of a face that tells it from the one next to it.
const LOOK: usize = 10;

/// Which way a face is turned, in degrees; about 10 off at best, so only ever used in bands.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Pose {
    pub yaw: f32,
    pub pitch: f32,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Face {
    pub rect: Rect,
    pub who: Option<u64>,
    /// Pixels between the eyes; `None` without landmarks.
    pub eyes_apart: Option<f32>,
    pub pose: Option<Pose>,
    /// Width of the mouth in distances between the eyes.
    pub mouth: Option<f32>,
    /// How open the eye on the left and on the right of the picture look; only comparable for the same face.
    pub open: [Option<f32>; 2],
    /// Middle brightness of the skin, 0..1, and the share of it that is blown.
    pub level: f32,
    pub blown: f32,
    pub tiles: Vec<Sums>,
    pub look: Vec<f32>,
}

/// Where a face sits in the picture, in pixels.
#[derive(Clone, Copy)]
pub(crate) struct Seat {
    /// Between the eyes.
    pub x: f32,
    pub y: f32,
    pub apart: f32,
    /// Direction from the eye on the left to the eye on the right.
    pub cos: f32,
    pub sin: f32,
}

/// How far outside its box a face may have its landmarks, in sizes of the box, and how far below the eyes its mouth must be.
const OUTSIDE: f32 = 0.3;
const MOUTH_BELOW: f32 = 0.1;

impl Seat {
    /// `None` when the landmarks cannot be this face's: far from its box, or with the mouth not below the eyes. Believing them
    /// would mean judging whatever is in that place.
    pub fn of(marks: &[(f32, f32); 5], rect: &Rect, w: f32, h: f32) -> Option<Self> {
        let near = |v: f32, from: f32, to: f32| {
            let slack = (to - from) * OUTSIDE;
            v >= (from - slack).max(-1.0) && v <= (to + slack).min(2.0)
        };
        if !marks.iter().all(|(x, y)| near(*x, rect.x0, rect.x1) && near(*y, rect.y0, rect.y1)) {
            return None;
        }
        let ((ax, ay), (bx, by)) = ((marks[0].0 * w, marks[0].1 * h), (marks[1].0 * w, marks[1].1 * h));
        let apart = (bx - ax).hypot(by - ay);
        let seat = Self { x: (ax + bx) / 2.0, y: (ay + by) / 2.0, apart, cos: (bx - ax) / apart, sin: (by - ay) / apart };
        let (_, mouth) = seat.from((marks[3].0 + marks[4].0) / 2.0 * w, (marks[3].1 + marks[4].1) / 2.0 * h);
        let inside = (0.0..w).contains(&seat.x) && (0.0..h).contains(&seat.y);
        (apart > 4.0 && inside && mouth * apart > MOUTH_BELOW * rect.height() * h).then_some(seat)
    }

    /// Without landmarks: where the eyes usually are in a detector's box.
    fn guess(r: &Rect, w: f32, h: f32) -> Self {
        let (cx, _) = r.center();
        Self { x: cx * w, y: (r.y0 + r.height() * 0.42) * h, apart: r.width() * w * 0.45, cos: 1.0, sin: 0.0 }
    }

    /// From distances between the eyes, right and down along the face, to pixels.
    pub fn at(&self, u: f32, v: f32) -> (f32, f32) {
        let (u, v) = (u * self.apart, v * self.apart);
        (self.x + u * self.cos - v * self.sin, self.y + u * self.sin + v * self.cos)
    }

    /// The other way round.
    fn from(&self, x: f32, y: f32) -> (f32, f32) {
        let (dx, dy) = (x - self.x, y - self.y);
        ((dx * self.cos + dy * self.sin) / self.apart, (dy * self.cos - dx * self.sin) / self.apart)
    }
}

impl Face {
    pub fn read(face: &FaceIn, input: &Input, scales: &Scales, cells: &Cells, row: &mut Row) -> Self {
        let Some(rect) = face.rect.clipped() else { return Self::default() };
        let (w, h) = (input.width as f32, input.height as f32);
        let marked = face.landmarks.as_ref().and_then(|m| Seat::of(m, &face.rect, w, h).map(|s| (m, s)));
        let seat = marked.map_or_else(|| Seat::guess(&rect, w, h), |(_, s)| s);
        let mut out = Self { rect, who: face.who, tiles: tiles(&seat, scales, cells, row), look: look(&seat, scales), ..Self::default() };
        (out.level, out.blown) = light(&seat, input, scales);
        if let Some((marks, seat)) = marked {
            let local: [(f32, f32); 5] = marks.map(|(x, y)| seat.from(x * w, y * h));
            out.eyes_apart = Some(seat.apart);
            out.pose = Some(pose(&local));
            out.mouth = Some((local[4].0 - local[3].0).hypot(local[4].1 - local[3].1)).filter(|m| (0.2..3.0).contains(m));
            if seat.apart >= EYES_TO_SEE_LIDS {
                out.open = [-0.5, 0.5].map(|u| crate::eyes::open(&scales.fine, &seat, u));
            }
        }
        out
    }

    /// Detail over the whole face: the middle of its tiles.
    pub fn detail(&self, noise: f32) -> Option<f32> {
        let mut found: Vec<f32> = self.tiles.iter().filter_map(|t| t.detail(noise, ENOUGH_ON_FACE)).collect();
        (found.len() >= 5).then(|| crate::stats::median(&mut found))
    }

    /// How alike two faces look, -1..1.
    pub fn alike(&self, o: &Self) -> f32 {
        if self.look.is_empty() || self.look.len() != o.look.len() {
            return 0.0;
        }
        self.look.iter().zip(&o.look).map(|(a, b)| a * b).sum()
    }
}

/// Sums over the tiles of a face. A big face takes them from the frame's cells; a small one is measured again, pixel by pixel.
fn tiles(seat: &Seat, scales: &Scales, cells: &Cells, row: &mut Row) -> Vec<Sums> {
    let side = seat.apart * TILE_IN_EYES;
    let (x0, y0) = (seat.x - side * ACROSS as f32 / 2.0, seat.y - side * ABOVE);
    if side >= (2 * CELL * TILE) as f32 {
        let k = 1.0 / (2 * CELL) as f32;
        // A tile of the frame has 64 px a side; scale the count so that the same share of edges is asked for.
        let scale = ENOUGH_ON_FACE / ENOUGH;
        return (0..ACROSS * DOWN)
            .map(|i| {
                let (x, y) = (x0 + (i % ACROSS) as f32 * side, y0 + (i / ACROSS) as f32 * side);
                let mut out = Sums::default();
                if let Some(s) = cells.over(x * k, y * k, (x + side) * k, (y + side) * k) {
                    out.add(&s, scale);
                }
                out
            })
            .collect();
    }
    let mut out = vec![Sums::default(); ACROSS * DOWN];
    let half = side / 2.0;
    let (hx, hy) = (x0 / 2.0, y0 / 2.0);
    let (w, h) = (scales.coarse.w as f32, scales.coarse.h as f32);
    let (left, right) = (hx.max(0.0) as usize, (hx + half * ACROSS as f32).clamp(0.0, w) as usize);
    let (top, bottom) = (hy.max(0.0) as usize, (hy + half * DOWN as f32).clamp(0.0, h) as usize);
    if right <= left || bottom <= top {
        return out;
    }
    let part = scales.crop(left, top, right - left, bottom - top);
    let column: Vec<usize> = (0..right - left).map(|x| ((((x + left) as f32 + 0.5 - hx) / half).max(0.0) as usize).min(ACROSS - 1)).collect();
    part.scales.rows(part.top, part.top + bottom - top, row, |y, r| {
        let line = ((((y - part.top + top) as f32 + 0.5 - hy) / half).max(0.0) as usize).min(DOWN - 1);
        for (x, c) in column.iter().enumerate() {
            let at = x + part.left;
            if r.on[at] > 0.0 {
                let s = &mut out[line * ACROSS + c];
                s.n += 1.0;
                for i in 0..3 {
                    s.fine[i] += r.fine[i][at];
                    s.coarse[i] += r.coarse[i][at];
                }
            }
        }
    });
    out
}

/// Middle brightness of the skin between brows and mouth, and how much of it is blown.
fn light(seat: &Seat, input: &Input, scales: &Scales) -> (f32, f32) {
    const STEPS: usize = 24;
    let mut levels = Vec::with_capacity(STEPS * STEPS);
    let mut blown = 0usize;
    for i in 0..STEPS * STEPS {
        let part = |n: usize| (n as f32 + 0.5) / STEPS as f32;
        let (x, y) = seat.at(part(i % STEPS) * 1.6 - 0.8, part(i / STEPS) * 1.7 - 0.5);
        if x >= 0.0 && y >= 0.0 && (x as usize) < input.width && (y as usize) < input.height {
            let at = y as usize * input.width + x as usize;
            levels.push(f32::from(scales.fine.data[at]) / crate::kernels::WHITE);
            blown += usize::from(is_blown(&input.rgb[at * 3..at * 3 + 3]));
        }
    }
    let share = blown as f32 / levels.len().max(1) as f32;
    (if levels.is_empty() { 0.0 } else { crate::stats::median(&mut levels) }, share)
}

/// Turn and nod from where the nose sits between eyes and mouth, measured along the face.
fn pose(marks: &[(f32, f32); 5]) -> Pose {
    /// Height of the nose between eyes and mouth at nods of -30, -20 ... 30 degrees, for an average face.
    const NODS: [f32; 7] = [0.277, 0.359, 0.429, 0.495, 0.560, 0.629, 0.706];
    let nose = marks[2];
    let at = nose.1 / ((marks[3].1 + marks[4].1) / 2.0);
    let i = NODS.iter().take(6).rposition(|v| at >= *v).unwrap_or(0).min(5);
    let pitch = (i as f32 + (at - NODS[i]) / (NODS[i + 1] - NODS[i])) * 10.0 - 30.0;
    Pose { yaw: (nose.0 / 0.444).atan().to_degrees(), pitch: pitch.clamp(-60.0, 60.0) }
}

fn look(seat: &Seat, scales: &Scales) -> Vec<f32> {
    let step = 2.2 / LOOK as f32;
    let mut v: Vec<f32> = (0..LOOK * LOOK)
        .map(|i| {
            let (x, y) = seat.at((i % LOOK) as f32 * step - 1.0, (i / LOOK) as f32 * step - 0.7);
            let blur = |dx: f32, dy: f32| scales.coarse.sample(x / 2.0 + dx * seat.apart * 0.05, y / 2.0 + dy * seat.apart * 0.05);
            blur(-1.0, -1.0) + blur(1.0, -1.0) + blur(-1.0, 1.0) + blur(1.0, 1.0)
        })
        .collect();
    let mean = v.iter().sum::<f32>() / v.len() as f32;
    v.iter_mut().for_each(|x| *x -= mean);
    let size = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-6);
    v.iter_mut().for_each(|x| *x /= size);
    v
}
