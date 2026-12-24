//! How one frame has to be moved to lie on another: a phase correlation finds the shift, a least-squares fit adds the small
//! turn and zoom of a hand-held camera.

use crate::fft::{self, Spectrum};
use crate::input::Rect;
use crate::kernels::Plane;
use serde::{Deserialize, Serialize};

/// Long edge of the plane frames are lined up on.
const SMALL: usize = 256;
/// Correlation of the overlap from which two pictures show the same scene.
const SAME_SCENE: f32 = 0.35;
/// Least share of the picture that must overlap.
const OVERLAP: f32 = 0.35;
/// Largest turn (radians) and zoom (natural log) that is still the same framing.
const MAX_TURN: f32 = 0.12;
const MAX_ZOOM: f32 = 0.16;
const PEAKS: usize = 4;

/// Where things in frame `a` are in frame `b`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shift {
    /// Movement of the middle of the picture, in fractions of its width and height.
    pub dx: f32,
    pub dy: f32,
    /// Turn in radians, clockwise on screen.
    pub turn: f32,
    /// Size in `b` over size in `a`.
    pub zoom: f32,
    /// How well the overlap agrees, 0..1.
    pub likeness: f32,
    /// Width over height of the frames.
    pub aspect: f32,
}

impl Shift {
    pub fn none(aspect: f32) -> Self {
        Self { dx: 0.0, dy: 0.0, turn: 0.0, zoom: 1.0, likeness: 1.0, aspect }
    }

    /// A place in `a`, in fractions of the picture, to its place in `b`.
    pub fn map(&self, x: f32, y: f32) -> (f32, f32) {
        let (sin, cos) = self.turn.sin_cos();
        let (px, py) = ((x - 0.5) * self.aspect, y - 0.5);
        let (qx, qy) = ((cos * px - sin * py) * self.zoom, (sin * px + cos * py) * self.zoom);
        (0.5 + qx / self.aspect + self.dx, 0.5 + qy + self.dy)
    }

    pub fn map_rect(&self, r: &Rect) -> Rect {
        let (cx, cy) = r.center();
        let (x, y) = self.map(cx, cy);
        let (w, h) = (r.width() * self.zoom / 2.0, r.height() * self.zoom / 2.0);
        Rect { x0: x - w, y0: y - h, x1: x + w, y1: y + h }
    }

    /// From `b` back to `a`.
    pub fn back(&self) -> Self {
        let turned = Self { dx: 0.0, dy: 0.0, turn: -self.turn, zoom: 1.0 / self.zoom.max(1e-3), ..*self };
        let (x, y) = turned.map(0.5 - self.dx, 0.5 - self.dy);
        Self { dx: x - 0.5, dy: y - 0.5, ..turned }
    }

    /// First `self` (a to b), then `next` (b to c).
    pub fn then(&self, next: &Self) -> Self {
        let (cx, cy) = self.map(0.5, 0.5);
        let (mx, my) = next.map(cx, cy);
        Self {
            dx: mx - 0.5,
            dy: my - 0.5,
            turn: self.turn + next.turn,
            zoom: self.zoom * next.zoom,
            likeness: self.likeness.min(next.likeness),
            aspect: self.aspect,
        }
    }
}

/// What is kept of a frame for lining it up: a small plane without its slow brightness changes, and the spectrum of a smaller one.
#[derive(Clone, Default)]
pub(crate) struct Outline {
    plane: Plane,
    spectrum: Spectrum,
}

impl Outline {
    /// `small` is the picture at up to 256 px.
    pub fn new(small: &Plane) -> Self {
        let plane = without_slow_changes(small);
        let spectrum = fft::spectrum(&crate::kernels::shrink(&plane, 2));
        Self { plane, spectrum }
    }

    pub fn step_for(w: usize, h: usize) -> usize {
        w.max(h).div_ceil(SMALL).max(1)
    }
}

/// Takes the local mean out, so that a bright sky on top does not make every landscape look like every other.
fn without_slow_changes(p: &Plane) -> Plane {
    const REACH: usize = 10;
    let stride = p.w + 1;
    let mut table = vec![0i64; stride * (p.h + 1)];
    for y in 0..p.h {
        let mut line = 0i64;
        for (x, v) in p.row(y as isize).iter().enumerate() {
            line += i64::from(*v);
            table[(y + 1) * stride + x + 1] = table[y * stride + x + 1] + line;
        }
    }
    let mut data = Vec::with_capacity(p.data.len());
    for y in 0..p.h {
        let (y0, y1) = (y.saturating_sub(REACH) * stride, (y + REACH + 1).min(p.h) * stride);
        for (x, v) in p.row(y as isize).iter().enumerate() {
            let (x0, x1) = (x.saturating_sub(REACH), (x + REACH + 1).min(p.w));
            let sum = table[y1 + x1] - table[y0 + x1] - table[y1 + x0] + table[y0 + x0];
            data.push((i64::from(*v) - sum / (((y1 - y0) / stride) * (x1 - x0)) as i64) as i16);
        }
    }
    Plane { w: p.w, h: p.h, data }
}

pub(crate) fn align(a: &Outline, b: &Outline) -> Option<Shift> {
    let (pa, pb) = (&a.plane, &b.plane);
    if pa.w != pb.w || pa.h != pb.h || pa.w < 32 || pa.h < 32 {
        return None;
    }
    let fits = fft::peaks(&a.spectrum, &b.spectrum, PEAKS).into_iter().map(|(dx, dy)| Fit { dx: dx * 2.0, dy: dy * 2.0, turn: 0.0, zoom: 0.0 });
    let (_, coarse) = fits.map(|f| (f.agreement(pa, pb), f)).max_by(|x, y| x.0.total_cmp(&y.0))?;
    let fit = coarse.refined(pa, pb);
    let likeness = fit.likeness(pa, pb, 2);
    (likeness >= SAME_SCENE).then(|| fit.shift(pa, likeness))
}

/// Half the side of the patch a moving subject is recognised by, and how far it is looked for, in pixels of the small plane.
const PATCH: isize = 12;
const SEARCH: isize = 6;
/// Correlation from which two patches show the same thing.
const SAME_THING: f32 = 0.5;

/// Where the thing at `from` in `a` is in `b`, looked for around `to`: for a subject that moves against its surroundings.
pub(crate) fn find(a: &Outline, b: &Outline, from: (f32, f32), to: (f32, f32)) -> Option<Shift> {
    let (pa, pb) = (&a.plane, &b.plane);
    if pa.w != pb.w || pa.h != pb.h || pa.w < 32 || pa.h < 32 {
        return None;
    }
    let (w, h) = (pa.w as f32, pa.h as f32);
    let place = |(x, y): (f32, f32)| ((x * w) as isize, (y * h) as isize);
    let ((ax, ay), (bx, by)) = (place(from), place(to));
    let within = |x: isize, y: isize| x >= 0 && y >= 0 && x < pa.w as isize && y < pa.h as isize;
    let likeness = |mx: isize, my: isize| {
        let mut c = Correlation::default();
        for y in -PATCH..=PATCH {
            for x in -PATCH..=PATCH {
                if within(ax + x, ay + y) && within(mx + x, my + y) {
                    c.add(pa.at(ax + x, ay + y), pb.at(mx + x, my + y));
                }
            }
        }
        if c.n < (2 * PATCH * PATCH) as f32 { 0.0 } else { c.value() }
    };
    let around = (-SEARCH..=SEARCH).flat_map(|y| (-SEARCH..=SEARCH).map(move |x| (bx + x, by + y)));
    let (best, (mx, my)) = around.map(|(x, y)| (likeness(x, y), (x, y))).max_by(|p, q| p.0.total_cmp(&q.0))?;
    (best >= SAME_THING).then(|| Shift { dx: (mx - ax) as f32 / w, dy: (my - ay) as f32 / h, likeness: best, ..Shift::none(w / h) })
}

/// The movement in pixels of the small plane, turning and zooming (as a logarithm) about its middle.
#[derive(Clone, Copy)]
struct Fit {
    dx: f32,
    dy: f32,
    turn: f32,
    zoom: f32,
}

/// Running sums for the correlation of two sets of numbers.
#[derive(Default)]
struct Correlation {
    n: f32,
    a: f32,
    b: f32,
    aa: f32,
    bb: f32,
    ab: f32,
}

impl Correlation {
    fn add(&mut self, a: f32, b: f32) {
        self.n += 1.0;
        self.a += a;
        self.b += b;
        self.aa += a * a;
        self.bb += b * b;
        self.ab += a * b;
    }

    fn spreads(&self) -> (f32, f32) {
        let n = self.n.max(1.0);
        ((self.aa / n - (self.a / n).powi(2)).max(0.0).sqrt(), (self.bb / n - (self.b / n).powi(2)).max(0.0).sqrt())
    }

    fn value(&self) -> f32 {
        let (sa, sb) = self.spreads();
        let n = self.n.max(1.0);
        if sa * sb > 0.0 { (self.ab / n - self.a / n * self.b / n) / (sa * sb) } else { 0.0 }
    }
}

impl Fit {
    fn shift(&self, p: &Plane, likeness: f32) -> Shift {
        let (w, h) = (p.w as f32, p.h as f32);
        Shift { dx: self.dx / w, dy: self.dy / h, turn: self.turn, zoom: self.zoom.exp(), likeness, aspect: w / h }
    }

    /// Calls `each` with offsets from the middle, the value in `a` and the value of `b` that lies on it.
    fn pairs(&self, a: &Plane, b: &Plane, step: usize, mut each: impl FnMut(usize, usize, f32, f32)) {
        let (cx, cy) = (a.w as f32 / 2.0 - 0.5, a.h as f32 / 2.0 - 0.5);
        let (sin, cos) = self.turn.sin_cos();
        let (sin, cos) = (sin * self.zoom.exp(), cos * self.zoom.exp());
        let (right, bottom) = (b.w as f32 - 2.0, b.h as f32 - 2.0);
        for y in (1..a.h - 1).step_by(step) {
            let row = a.row(y as isize);
            let oy = y as f32 - cy;
            for x in (1..a.w - 1).step_by(step) {
                let ox = x as f32 - cx;
                let (bx, by) = (cx + cos * ox - sin * oy + self.dx, cy + sin * ox + cos * oy + self.dy);
                if bx >= 0.0 && by >= 0.0 && bx < right && by < bottom {
                    each(x, y, f32::from(row[x]), between(b, bx, by));
                }
            }
        }
    }

    fn likeness(&self, a: &Plane, b: &Plane, step: usize) -> f32 {
        let mut c = Correlation::default();
        self.pairs(a, b, step, |_, _, va, vb| c.add(va, vb));
        let all = (a.w * a.h / (step * step)) as f32;
        if c.n < all * OVERLAP { 0.0 } else { c.value() }
    }

    /// Likeness that counts for more the more of the picture it holds for: two people side by side, one laid on the other, agree
    /// well too, but only over half of the picture.
    fn agreement(&self, a: &Plane, b: &Plane) -> f32 {
        let (w, h) = (a.w as f32, a.h as f32);
        let share = (1.0 - self.dx.abs() / w).max(0.0) * (1.0 - self.dy.abs() / h).max(0.0);
        self.likeness(a, b, 4) * share
    }

    /// Gauss-Newton on the difference, trusting pixels less the more they disagree: things that moved must not drag the frame along.
    fn refined(self, a: &Plane, b: &Plane) -> Self {
        let mut best = self;
        let mut now = self;
        let mut best_score = self.likeness(a, b, 2);
        for _ in 0..6 {
            let Some(next) = now.step(a, b) else { break };
            let moved = (next.dx - now.dx).abs() + (next.dy - now.dy).abs() + ((next.turn - now.turn).abs() + (next.zoom - now.zoom).abs()) * 100.0;
            now = next;
            if now.turn.abs() > MAX_TURN || now.zoom.abs() > MAX_ZOOM {
                break;
            }
            let score = now.likeness(a, b, 2);
            if score > best_score {
                (best, best_score) = (now, score);
            }
            if moved < 0.02 {
                break;
            }
        }
        best
    }

    fn step(&self, a: &Plane, b: &Plane) -> Option<Self> {
        let mut c = Correlation::default();
        self.pairs(a, b, 4, |_, _, va, vb| c.add(va, vb));
        let (sa, sb) = c.spreads();
        if sa <= 0.0 || sb <= 0.0 {
            return None;
        }
        let gain = sa / sb;
        let (ma, mb) = (c.a / c.n, c.b / c.n);
        let (cx, cy) = (a.w as f32 / 2.0 - 0.5, a.h as f32 / 2.0 - 0.5);
        let mut m = [[0f64; 5]; 4];
        self.pairs(a, b, 2, |x, y, va, vb| {
            let (xi, yi) = (x as isize, y as isize);
            let gx = (a.at(xi + 1, yi) - a.at(xi - 1, yi)) / 2.0;
            let gy = (a.at(xi, yi + 1) - a.at(xi, yi - 1)) / 2.0;
            let (ox, oy) = (x as f32 - cx, y as f32 - cy);
            let slope = [gx, gy, gy * ox - gx * oy, gx * ox + gy * oy];
            let off = (vb - mb) * gain - (va - ma);
            let trust = 1.0 / (1.0 + (off / (sa * 0.6)).powi(2));
            for (i, line) in m.iter_mut().enumerate() {
                for (j, cell) in line.iter_mut().enumerate().take(4) {
                    *cell += f64::from(slope[i] * slope[j] * trust);
                }
                line[4] -= f64::from(slope[i] * off * trust);
            }
        });
        let [dx, dy, turn, zoom] = solve(m)?;
        Some(Self { dx: self.dx + dx, dy: self.dy + dy, turn: self.turn + turn, zoom: self.zoom + zoom })
    }
}

fn between(p: &Plane, x: f32, y: f32) -> f32 {
    let (xi, yi) = (x as usize, y as usize);
    let (fx, fy) = (x - xi as f32, y - yi as f32);
    let at = yi * p.w + xi;
    let (top, bottom) = (&p.data[at..at + 2], &p.data[at + p.w..at + p.w + 2]);
    let t = f32::from(top[0]) * (1.0 - fx) + f32::from(top[1]) * fx;
    let b = f32::from(bottom[0]) * (1.0 - fx) + f32::from(bottom[1]) * fx;
    t * (1.0 - fy) + b * fy
}

/// Four equations, four unknowns, by elimination with row swaps.
fn solve(mut m: [[f64; 5]; 4]) -> Option<[f32; 4]> {
    for i in 0..4 {
        let pivot = (i..4).max_by(|&p, &q| m[p][i].abs().total_cmp(&m[q][i].abs()))?;
        m.swap(i, pivot);
        if m[i][i].abs() < 1e-9 {
            return None;
        }
        let head = m[i];
        for (j, line) in m.iter_mut().enumerate() {
            if j != i {
                let k = line[i] / head[i];
                for (v, h) in line.iter_mut().zip(head) {
                    *v -= k * h;
                }
            }
        }
    }
    let out = [m[0][4] / m[0][0], m[1][4] / m[1][1], m[2][4] / m[2][2], m[3][4] / m[3][3]].map(|v| v as f32);
    out.iter().all(|v| v.is_finite()).then_some(out)
}
