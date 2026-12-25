//! Made-up photographs with a known truth: a scene is painted once, three times finer than the picture, and every shot of it
//! is then taken with its own shift, turn, blur, exposure, grain and compression.

use lightcraft_reads::{FaceIn, Frame, Input, Rect, measure};

/// How much finer than the picture the scene is painted.
const FINER: usize = 3;
/// How much scene there is around the picture, on each side, as a share of the picture.
pub const MARGIN: f32 = 0.14;

#[derive(Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x5DEE_CE66_D1CE_4E5B)
    }

    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }

    pub fn range(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.unit()
    }

    /// Close to a normal distribution, cheap enough for every pixel.
    pub fn normal(&mut self) -> f32 {
        let v = self.next();
        let sum: u32 = (0..4).map(|i| ((v >> (i * 16)) & 0xFFFF) as u32).sum();
        (sum as f32 / 65536.0 - 2.0) * 1.732
    }
}

/// Brightness of a scene in linear light, and its colours on a coarse grid.
#[derive(Clone)]
pub struct Scene {
    pub w: usize,
    pub h: usize,
    pub frame: (usize, usize),
    pub light: Vec<f32>,
    tint: Vec<[f32; 3]>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// Detail all over at every size, with some hard edges.
    Landscape,
    /// A detailed thing in front of a background that is out of focus.
    Subject,
    /// Straight edges, mostly upright and level.
    Building,
    /// Thin strokes in all directions.
    Foliage,
}

pub const KINDS: [Kind; 4] = [Kind::Landscape, Kind::Subject, Kind::Building, Kind::Foliage];

const TINTS: usize = 8;

impl Scene {
    pub fn blank(frame: (usize, usize), level: f32) -> Self {
        let size = |n: usize| (n as f32 * (1.0 + 2.0 * MARGIN)) as usize * FINER;
        let (w, h) = (size(frame.0), size(frame.1));
        Self { w, h, frame, light: vec![level; w * h], tint: vec![[1.0; 3]; TINTS * TINTS] }
    }

    pub fn new(kind: Kind, frame: (usize, usize), seed: u64) -> Self {
        let mut rng = Rng::new(seed);
        let mut s = Self::blank(frame, 0.18);
        for t in &mut s.tint {
            *t = [rng.range(0.7, 1.3), rng.range(0.85, 1.1), rng.range(0.6, 1.3)];
        }
        let big = s.w as f32;
        match kind {
            Kind::Landscape => {
                s.noise(&mut rng, big / 3.0, 5.0, 0.9);
                s.shapes(&mut rng, 30, 0.02..0.12, 2.0);
            }
            Kind::Subject => {
                s.noise(&mut rng, big / 3.0, big / 24.0, 0.7);
                s.shapes(&mut rng, 14, 0.02..0.08, big / 60.0);
                let mut thing = Self::blank(frame, 0.2);
                thing.noise(&mut rng, big / 10.0, 5.0, 1.1);
                thing.shapes(&mut rng, 40, 0.01..0.05, 2.0);
                let (cx, cy) = (s.w as f32 * rng.range(0.38, 0.62), s.h as f32 * rng.range(0.4, 0.6));
                let (rx, ry) = (big * rng.range(0.1, 0.2), big * rng.range(0.1, 0.18));
                let w = s.w;
                s.paint((cx - rx, cy - ry, cx + rx, cy + ry), |x, y| {
                    let d = 1.0 - ((x - cx) / rx).hypot((y - cy) / ry);
                    (thing.light[y as usize * w + x as usize], (d * rx / 2.5).clamp(0.0, 1.0))
                });
            }
            Kind::Building => {
                s.noise(&mut rng, big / 3.0, big / 30.0, 0.5);
                s.windows(&mut rng);
                s.noise(&mut rng, 40.0, 5.0, 0.25);
            }
            Kind::Foliage => {
                s.noise(&mut rng, big / 4.0, 12.0, 0.8);
                s.strokes(&mut rng, 2600, big / 40.0);
            }
        }
        s
    }

    /// Smooth random brightness at every wavelength from `long` down to `short` (in scene pixels), each octave weaker than the last.
    pub fn noise(&mut self, rng: &mut Rng, long: f32, short: f32, strength: f32) {
        let mut wave = long;
        let mut amount = strength;
        let mut bumps = vec![0f32; self.light.len()];
        while wave >= short {
            self.octave(&mut bumps, rng, wave, amount);
            wave /= 2.0;
            amount *= 0.72;
        }
        for (v, b) in self.light.iter_mut().zip(bumps) {
            *v *= b.clamp(-2.5, 2.5).exp();
        }
    }

    fn octave(&self, bumps: &mut [f32], rng: &mut Rng, wave: f32, amount: f32) {
        let (nw, nh) = ((self.w as f32 / wave) as usize + 5, (self.h as f32 / wave) as usize + 5);
        let grid: Vec<f32> = (0..nw * nh).map(|_| rng.normal()).collect();
        let weights = |v: f32| {
            let (i, t) = (v.floor(), v - v.floor());
            let (t2, t3) = (t * t, t * t * t);
            (i as usize, [(1.0 - t).powi(3) / 6.0, (4.0 - 6.0 * t2 + 3.0 * t3) / 6.0, (1.0 + 3.0 * (t + t2 - t3)) / 6.0, t3 / 6.0])
        };
        let across: Vec<(usize, [f32; 4])> = (0..self.w).map(|x| weights(x as f32 / wave)).collect();
        let mut line = vec![0f32; nw];
        for (y, row) in bumps.chunks_exact_mut(self.w).enumerate() {
            let (j, k) = weights(y as f32 / wave);
            for (i, v) in line.iter_mut().enumerate() {
                *v = (0..4).map(|n| grid[(j + n) * nw + i] * k[n] * amount).sum();
            }
            for (v, (i, k)) in row.iter_mut().zip(&across) {
                let l = &line[*i..i + 4];
                *v += l[0] * k[0] + l[1] * k[1] + l[2] * k[2] + l[3] * k[3];
            }
        }
    }

    /// Mixes `f`'s value over the scene by the amount it gives, inside a box in scene pixels.
    pub fn paint(&mut self, area: (f32, f32, f32, f32), f: impl Fn(f32, f32) -> (f32, f32)) {
        let (x0, y0) = (area.0.max(0.0) as usize, area.1.max(0.0) as usize);
        let (x1, y1) = ((area.2.max(0.0) as usize).min(self.w), (area.3.max(0.0) as usize).min(self.h));
        for y in y0..y1 {
            for x in x0..x1 {
                let (v, k) = f(x as f32, y as f32);
                let old = &mut self.light[y * self.w + x];
                *old += (v - *old) * k;
            }
        }
    }

    fn shapes(&mut self, rng: &mut Rng, count: usize, size: std::ops::Range<f32>, soft: f32) {
        for _ in 0..count {
            let r = self.w as f32 * rng.range(size.start, size.end);
            let (cx, cy) = (rng.range(0.0, self.w as f32), rng.range(0.0, self.h as f32));
            let (sin, cos) = rng.range(0.0, std::f32::consts::PI).sin_cos();
            let (long, round, level) = (rng.range(0.4, 1.0), rng.unit() < 0.5, rng.range(0.02, 0.8));
            let see_through = rng.range(0.6, 1.0);
            self.paint((cx - r * 1.5, cy - r * 1.5, cx + r * 1.5, cy + r * 1.5), |x, y| {
                let (px, py) = ((x - cx) * cos + (y - cy) * sin, ((y - cy) * cos - (x - cx) * sin) / long);
                let d = if round { r - px.hypot(py) } else { r - px.abs().max(py.abs()) };
                (level, (0.5 + d / soft).clamp(0.0, 1.0) * see_through)
            });
        }
    }

    fn windows(&mut self, rng: &mut Rng) {
        let step = self.w as f32 / rng.range(14.0, 24.0);
        let (iw, ih) = (step * rng.range(0.45, 0.7), step * rng.range(0.5, 0.8));
        let mut y = step * 0.2;
        while y < self.h as f32 {
            let mut x = step * 0.3;
            while x < self.w as f32 {
                let (level, bar) = (rng.range(0.02, 0.5), rng.range(0.3, 0.9));
                self.paint((x - 3.0, y - 3.0, x + iw + 3.0, y + ih + 3.0), |px, py| {
                    let d = (px - x).min(x + iw - px).min(py - y).min(y + ih - py);
                    let cross = (px - x - iw / 2.0).abs().min((py - y - ih / 2.0).abs());
                    (if cross < step * 0.02 { bar } else { level }, (0.5 + d / 2.0).clamp(0.0, 1.0))
                });
                x += step;
            }
            y += step * 1.2;
        }
    }

    pub fn strokes(&mut self, rng: &mut Rng, count: usize, long: f32) {
        for _ in 0..count {
            let (x, y, a) = (rng.range(0.0, self.w as f32), rng.range(0.0, self.h as f32), rng.range(0.0, std::f32::consts::PI));
            let level = rng.range(0.01, 0.9);
            let len = long * rng.range(0.4, 1.6);
            self.stroke((x, y), (x + a.cos() * len, y + a.sin() * len), rng.range(2.0, 6.0), level);
        }
    }

    pub fn stroke(&mut self, a: (f32, f32), b: (f32, f32), wide: f32, level: f32) {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let len2 = (dx * dx + dy * dy).max(1e-6);
        let r = wide + 2.0;
        self.paint((a.0.min(b.0) - r, a.1.min(b.1) - r, a.0.max(b.0) + r, a.1.max(b.1) + r), |x, y| {
            let t = (((x - a.0) * dx + (y - a.1) * dy) / len2).clamp(0.0, 1.0);
            let d = (x - a.0 - t * dx).hypot(y - a.1 - t * dy);
            (level, (wide / 2.0 - d + 0.75).clamp(0.0, 1.0))
        });
    }

    /// Paints a face looking at the camera, eyes and mouth as asked. Returns the five landmarks in scene pixels.
    pub fn face(&mut self, head: &Head, look: &Look) -> [(f32, f32); 5] {
        let (x0, y0) = ((look.x - head.x) as isize, (look.y - head.y) as isize);
        for y in 0..head.h {
            for x in 0..head.w {
                let (light, k) = head.data[y * head.w + x];
                let (sx, sy) = (x0 + x as isize, y0 + y as isize);
                if k > 0.0 && sx >= 0 && sy >= 0 && (sx as usize) < self.w && (sy as usize) < self.h {
                    let old = &mut self.light[sy as usize * self.w + sx as usize];
                    *old += (light - *old) * k;
                }
            }
        }
        let (cx, cy, d) = (x0 as f32 + head.x, y0 as f32 + head.y, head.apart);
        for side in [-0.5, 0.5] {
            self.eye((cx + side * d, cy), head, look.open);
        }
        let soft = move |v: f32| (v * d / 1.5 + 0.5).clamp(0.0, 1.0);
        let wide = 0.38 * (1.0 + 0.3 * look.smile);
        self.paint((cx - 0.6 * d, cy + 0.85 * d, cx + 0.6 * d, cy + 1.3 * d), |x, y| {
            let (u, v) = ((x - cx) / d, (y - cy) / d);
            let bend = 1.05 - 0.12 * look.smile * (u / wide).powi(2);
            let lips = soft(0.09 * (1.0 - (u / wide).powi(2)).max(0.0) - (v - bend).abs());
            let line = soft(0.018 - (v - bend).abs()) * soft(wide - u.abs());
            (head.skin * (0.55 - 0.4 * line), lips.max(line))
        });
        let mouth = 1.05 - 0.12 * look.smile;
        [(-0.5, 0.0), (0.5, 0.0), (0.0, 0.53), (-wide, mouth), (wide, mouth)].map(|(u, v)| (cx + u * d, cy + v * d))
    }

    fn eye(&mut self, (cx, cy): (f32, f32), head: &Head, open: f32) {
        let (d, skin) = (head.apart, head.skin);
        let soft = move |v: f32| (v * d / 1.5 + 0.5).clamp(0.0, 1.0);
        let to = move |x: f32, y: f32| ((x - cx) / d, (y - cy) / d);
        let area = (cx - 0.3 * d, cy - 0.2 * d, cx + 0.3 * d, cy + 0.2 * d);
        // The lids meet 0.04 below the middle of the open eye.
        let half = 0.085 * open;
        let lid = move |u: f32| (1.0 - (u / 0.21).powi(2)).max(0.0);
        self.paint(area, |x, y| {
            let (u, v) = to(x, y);
            let (upper, lower) = (0.035 - (half + 0.035 * open) * lid(u), 0.035 + half * 0.5 * lid(u));
            let r = u.hypot(v + 0.005);
            let glint = (u + 0.03).hypot(v + 0.035) < 0.016;
            let ball = if glint {
                0.95
            } else if r < 0.042 {
                0.012
            } else if r < 0.095 {
                0.09
            } else {
                0.55
            };
            (ball, soft((v - upper).min(lower - v)) * soft(0.21 - u.abs()))
        });
        self.paint(area, |x, y| {
            let (u, v) = to(x, y);
            let upper = 0.035 - (half + 0.035 * open) * lid(u) + (1.0 - open) * 0.03 * lid(u);
            (skin * 0.08, soft(0.014 - (v - upper).abs()) * soft(0.23 - u.abs()))
        });
        self.paint(area, |x, y| {
            let (u, v) = to(x, y);
            let crease = -0.075 - 0.05 * lid(u);
            (skin * 0.55, 0.6 * soft(0.007 - (v - crease).abs()) * soft(0.2 - u.abs()))
        });
    }

    /// The colour of the light at a place in the picture: it changes slowly and adds no edges.
    fn colour(&self, x: f32, y: f32) -> [f32; 3] {
        let last = (TINTS - 1) as f32;
        let (x, y) = (x * last, y * last);
        let (xi, yi) = ((x as usize).min(TINTS - 2), (y as usize).min(TINTS - 2));
        let (fx, fy) = (x - xi as f32, y - yi as f32);
        let at = |x: usize, y: usize, c: usize| self.tint[y * TINTS + x][c];
        std::array::from_fn(|c| {
            (at(xi, yi, c) * (1.0 - fx) + at(xi + 1, yi, c) * fx) * (1.0 - fy) + (at(xi, yi + 1, c) * (1.0 - fx) + at(xi + 1, yi + 1, c) * fx) * fy
        })
    }

    /// The scene out of focus by `sigma` pixels of the picture.
    pub fn softened(&self, sigma: f32) -> Self {
        Self { light: gaussian(&self.light, self.w, self.h, sigma * FINER as f32), ..self.clone() }
    }

    /// Lays `other` over an oval around a place, all in fractions of the picture.
    pub fn with(mut self, other: &Self, (x, y): (f32, f32), (rx, ry): (f32, f32)) -> Self {
        let ((cx, cy), w) = (self.place(x, y), self.w);
        let (rx, ry) = (rx * (self.frame.0 * FINER) as f32, ry * (self.frame.1 * FINER) as f32);
        self.paint((cx - rx, cy - ry, cx + rx, cy + ry), |px, py| {
            let edge = 1.0 - ((px - cx) / rx).hypot((py - cy) / ry);
            (other.light[py as usize * w + px as usize], (edge * 8.0).clamp(0.0, 1.0))
        });
        self
    }

    /// Scene pixels of a place given in fractions of the picture.
    pub fn place(&self, x: f32, y: f32) -> (f32, f32) {
        let f = FINER as f32;
        (self.w as f32 / 2.0 + (x - 0.5) * self.frame.0 as f32 * f, self.h as f32 / 2.0 + (y - 0.5) * self.frame.1 as f32 * f)
    }

    /// Scene pixels to a picture pixel.
    pub fn finer(&self) -> f32 {
        FINER as f32
    }
}

/// What changes about a face from frame to frame.
#[derive(Clone, Copy, Debug)]
pub struct Look {
    /// Between the eyes, in scene pixels.
    pub x: f32,
    pub y: f32,
    /// 1 for open eyes, 0 for closed ones.
    pub open: f32,
    pub smile: f32,
}

/// Skin, hair, brows and nose of one person, painted once: brightness and cover.
pub struct Head {
    w: usize,
    h: usize,
    /// Between the eyes.
    x: f32,
    y: f32,
    /// Distance between the eyes in scene pixels.
    apart: f32,
    /// Brightness of the skin in linear light.
    skin: f32,
    data: Vec<(f32, f32)>,
}

impl Head {
    pub fn new(apart: f32, skin: f32, seed: u64) -> Self {
        let d = apart;
        let soft = move |v: f32| (v * d / 1.5 + 0.5).clamp(0.0, 1.0);
        let bumps = Bumps(seed);
        let (w, h) = ((3.4 * d) as usize, (3.6 * d) as usize);
        let (x, y) = (1.7 * d, 1.6 * d);
        let mut data = Vec::with_capacity(w * h);
        for i in 0..w * h {
            let (u, v) = (((i % w) as f32 - x) / d, ((i / w) as f32 - y) / d);
            let hair = soft(1.0 - (u / 1.45).hypot((v - 0.2) / 1.7));
            if hair <= 0.0 {
                data.push((0.0, 0.0));
                continue;
            }
            let strand = bumps.at(u * 60.0 + v * 9.0, v * 4.0) + 0.5 * bumps.at(u * 25.0, v * 3.0);
            let mut light = 0.05 * (strand * 1.6).exp();
            let mut mix = |value: f32, k: f32| light += (value - light) * k;
            let face = soft(1.0 - (u / 1.12).hypot((v - 0.55) / 1.5));
            if face > 0.0 {
                let shade = 1.0 - 0.25 * u.abs() - 0.12 * (v - 0.4).abs() + 0.25 * bumps.at(u * 3.0, v * 3.0) + 0.16 * bumps.at(u * 14.0, v * 14.0);
                mix(skin * (shade + 0.2 * bumps.at(u * 40.0, v * 40.0)).max(0.2), face);
                let side = u.abs() - 0.5;
                let arch = -0.33 + side.powi(2) * 0.6;
                let brow = 0.5 + 0.5 * bumps.at(u * 50.0 + v * 30.0, v * 12.0);
                mix(skin * 0.18, soft(0.05 - (v - arch).abs()) * soft(0.28 - side.abs()) * brow);
                mix(skin * 0.15, soft(0.05 - (u.abs() - 0.12).hypot((v - 0.61) * 1.8)));
            }
            data.push((light, hair));
        }
        Self { w, h, x, y, apart, skin, data }
    }
}

/// Smooth random values at any place, always the same for the same seed.
#[derive(Clone, Copy)]
struct Bumps(u64);

impl Bumps {
    fn corner(self, x: i64, y: i64) -> f32 {
        let mut v = (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (y as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F) ^ self.0;
        v = (v ^ (v >> 29)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        ((v >> 40) as f32 / (1u64 << 24) as f32) * 2.0 - 1.0
    }

    fn at(self, x: f32, y: f32) -> f32 {
        let (x0, y0) = (x.floor(), y.floor());
        let ease = |t: f32| t * t * (3.0 - 2.0 * t);
        let (fx, fy, xi, yi) = (ease(x - x0), ease(y - y0), x0 as i64, y0 as i64);
        let row = |y: i64| self.corner(xi, y) * (1.0 - fx) + self.corner(xi + 1, y) * fx;
        row(yi) * (1.0 - fy) + row(yi + 1) * fy
    }
}

/// How a scene is photographed.
#[derive(Clone, Copy, Debug)]
pub struct Shot {
    /// Movement of the scene in the picture, in pixels.
    pub dx: f32,
    pub dy: f32,
    /// Degrees.
    pub turn: f32,
    pub zoom: f32,
    /// Lens blur every shot has, and what is added to it: gaussian, in pixels.
    pub blur: f32,
    /// Straight-line motion: length in pixels and direction in degrees, clockwise from the horizontal.
    pub motion: (f32, f32),
    pub stops: f32,
    /// Gains of red and blue.
    pub balance: (f32, f32),
    /// Grain at mid grey, as a fraction of white.
    pub grain: f32,
    /// JPEG-like quality, 1..100; 0 for none.
    pub quality: u8,
    pub seed: u64,
}

impl Default for Shot {
    fn default() -> Self {
        Self {
            dx: 0.0,
            dy: 0.0,
            turn: 0.0,
            zoom: 1.0,
            blur: 0.5,
            motion: (0.0, 0.0),
            stops: 0.0,
            balance: (1.0, 1.0),
            grain: 0.008,
            quality: 92,
            seed: 1,
        }
    }
}

impl Shot {
    /// The shots of one stack: any camera, any light, any compression, never softer than a good lens.
    pub fn any(rng: &mut Rng) -> Self {
        Self { grain: rng.range(0.003, 0.025), quality: rng.range(75.0, 97.0) as u8, blur: rng.range(0.35, 0.6), ..Self::default() }
    }

    pub fn softer(&self, by: f32) -> Self {
        Self { blur: self.blur.hypot(by), ..*self }
    }

    /// Another press of the shutter: a new place, new grain, slightly different exposure and white balance.
    pub fn again(&self, rng: &mut Rng, reach: f32) -> Self {
        Self {
            dx: self.dx + rng.range(-reach, reach),
            dy: self.dy + rng.range(-reach, reach),
            turn: self.turn + rng.range(-0.3, 0.3),
            stops: self.stops + rng.range(-0.15, 0.15),
            balance: (self.balance.0 * rng.range(0.97, 1.03), self.balance.1 * rng.range(0.97, 1.03)),
            seed: rng.next(),
            ..*self
        }
    }
}

pub struct Picture {
    pub rgb: Vec<u8>,
    pub w: usize,
    pub h: usize,
    pub faces: Vec<FaceIn>,
    pub focus_point: Option<Rect>,
    pub bias_thirds: Option<i8>,
}

impl Picture {
    pub fn input(&self) -> Input<'_> {
        let Self { rgb, w, h, faces, focus_point, bias_thirds } = self;
        Input { rgb, width: *w, height: *h, faces, focus_point: *focus_point, bias_thirds: *bias_thirds, ..Input::default() }
    }
}

impl Shot {
    /// Where a scene pixel lands, in fractions of the picture.
    pub fn sees(&self, s: &Scene, x: f32, y: f32) -> (f32, f32) {
        let f = FINER as f32;
        let (sin, cos) = self.turn.to_radians().sin_cos();
        let (px, py) = ((x - s.w as f32 / 2.0) / f, (y - s.h as f32 / 2.0) / f);
        let (qx, qy) = ((cos * px - sin * py) * self.zoom + self.dx, (sin * px + cos * py) * self.zoom + self.dy);
        (0.5 + qx / s.frame.0 as f32, 0.5 + qy / s.frame.1 as f32)
    }

    /// A face as a detector would report it: landmarks off by up to `off` pixels.
    pub fn found(&self, s: &Scene, marks: &[(f32, f32); 5], rng: &mut Rng, off: f32) -> FaceIn {
        let (w, h) = (s.frame.0 as f32, s.frame.1 as f32);
        let landmarks = marks.map(|(x, y)| {
            let (x, y) = self.sees(s, x, y);
            (x + rng.range(-off, off) / w, y + rng.range(-off, off) / h)
        });
        let d = (landmarks[1].0 - landmarks[0].0) * w;
        let (x, y) = ((landmarks[0].0 + landmarks[1].0) / 2.0, (landmarks[0].1 + landmarks[1].1) / 2.0);
        let rect = Rect { x0: x - 1.05 * d / w, y0: y - 0.95 * d / h, x1: x + 1.05 * d / w, y1: y + 1.75 * d / h };
        FaceIn { rect, landmarks: Some(landmarks), who: None }
    }

    pub fn take(&self, s: &Scene) -> Picture {
        let (w, h) = s.frame;
        let mut light = self.expose(s);
        if self.blur > 0.0 {
            light = gaussian(&light, w, h, self.blur);
        }
        if self.motion.0 > 0.0 {
            light = smear(&light, w, h, self.motion);
        }
        let rgb = self.develop(s, &light);
        Picture { rgb, w, h, faces: Vec::new(), focus_point: None, bias_thirds: None }
    }

    fn expose(&self, s: &Scene) -> Vec<f32> {
        let (w, h) = s.frame;
        let f = FINER as f32;
        let (sin, cos) = (-self.turn.to_radians()).sin_cos();
        let (sin, cos) = (sin / self.zoom * f, cos / self.zoom * f);
        let mut out = Vec::with_capacity(w * h);
        for y in 0..h {
            for x in 0..w {
                let mut sum = 0.0;
                for (ox, oy) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)] {
                    let (px, py) = (x as f32 + ox - w as f32 / 2.0 - self.dx, y as f32 + oy - h as f32 / 2.0 - self.dy);
                    let (sx, sy) = (cos * px - sin * py + s.w as f32 / 2.0 - 0.5, sin * px + cos * py + s.h as f32 / 2.0 - 0.5);
                    sum += lookup(&s.light, s.w, s.h, sx, sy);
                }
                out.push(sum / 4.0);
            }
        }
        out
    }

    fn develop(&self, s: &Scene, light: &[f32]) -> Vec<u8> {
        let (w, h) = s.frame;
        let gain = self.stops.exp2();
        let gains = [gain * self.balance.0, gain, gain * self.balance.1];
        let mut rng = Rng::new(self.seed);
        let coded: Vec<f32> = (0..=4096)
            .map(|i| {
                let v = i as f32 / 4096.0;
                if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
            })
            .collect();
        let mut rgb = vec![0f32; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                let tint = s.colour(x as f32 / w as f32, y as f32 / h as f32);
                let l = light[y * w + x];
                for c in 0..3 {
                    let v = (l * tint[c] * gains[c]).clamp(0.0, 0.9999) * 4096.0;
                    let (i, f) = (v as usize, v.fract());
                    rgb[(y * w + x) * 3 + c] = coded[i] * (1.0 - f) + coded[i + 1] * f + rng.normal() * self.grain;
                }
            }
        }
        if self.quality > 0 {
            compress(&mut rgb, w, h, self.quality);
        }
        rgb.iter().map(|v| (v * 255.0 + 0.5).clamp(0.0, 255.0) as u8).collect()
    }
}

fn lookup(data: &[f32], w: usize, h: usize, x: f32, y: f32) -> f32 {
    let (x, y) = (x.clamp(0.0, w as f32 - 1.001), y.clamp(0.0, h as f32 - 1.001));
    let (xi, yi) = (x as usize, y as usize);
    let (fx, fy) = (x - xi as f32, y - yi as f32);
    let (a, b) = (&data[yi * w + xi..], &data[(yi + 1) * w + xi..]);
    (a[0] * (1.0 - fx) + a[1] * fx) * (1.0 - fy) + (b[0] * (1.0 - fx) + b[1] * fx) * fy
}

pub fn gaussian(src: &[f32], w: usize, h: usize, sigma: f32) -> Vec<f32> {
    let r = (sigma * 3.5).ceil().max(1.0) as usize;
    let mut k: Vec<f32> = (0..=2 * r).map(|i| (-((i as f32 - r as f32) / sigma).powi(2) / 2.0).exp()).collect();
    let total: f32 = k.iter().sum();
    k.iter_mut().for_each(|v| *v /= total);
    let mut mid = vec![0f32; w * h];
    for (row, out) in src.chunks_exact(w).zip(mid.chunks_exact_mut(w)) {
        for (x, o) in out.iter_mut().enumerate() {
            *o = k.iter().enumerate().map(|(i, v)| v * row[(x + i).saturating_sub(r).min(w - 1)]).sum();
        }
    }
    let mut out = vec![0f32; w * h];
    for (y, row) in out.chunks_exact_mut(w).enumerate() {
        for (i, k) in k.iter().enumerate() {
            let from = (y + i).saturating_sub(r).min(h - 1) * w;
            for (o, v) in row.iter_mut().zip(&mid[from..from + w]) {
                *o += v * k;
            }
        }
    }
    out
}

fn smear(src: &[f32], w: usize, h: usize, (len, angle): (f32, f32)) -> Vec<f32> {
    let steps = (len * 2.0).ceil() as usize + 1;
    let (sin, cos) = angle.to_radians().sin_cos();
    let mut out = Vec::with_capacity(w * h);
    for y in 0..h {
        for x in 0..w {
            let at = |i: usize| (i as f32 / (steps - 1) as f32 - 0.5) * len;
            let sum: f32 = (0..steps).map(|i| lookup(src, w, h, x as f32 + at(i) * cos, y as f32 + at(i) * sin)).sum();
            out.push(sum / steps as f32);
        }
    }
    out
}

/// What JPEG does to brightness: every 8x8 block to frequencies, rounded with the standard table, and back.
fn compress(rgb: &mut [f32], w: usize, h: usize, quality: u8) {
    const TABLE: [u8; 64] = [
        16, 11, 10, 16, 24, 40, 51, 61, 12, 12, 14, 19, 26, 58, 60, 55, 14, 13, 16, 24, 40, 57, 69, 56, 14, 17, 22, 29, 51, 87, 80, 62, 18, 22, 37,
        56, 68, 109, 103, 77, 24, 35, 55, 64, 81, 104, 113, 92, 49, 64, 78, 87, 103, 121, 120, 101, 72, 92, 95, 98, 112, 100, 103, 99,
    ];
    let q = f32::from(quality);
    let scale = if q < 50.0 { 50.0 / q } else { 2.0 - q / 50.0 };
    let table: Vec<f32> = TABLE.iter().map(|v| (f32::from(*v) * scale).round().max(1.0) / 255.0).collect();
    let wave: Vec<f32> = (0..64)
        .map(|i| {
            let (u, x) = ((i / 8) as f32, (i % 8) as f32);
            (if i < 8 { 0.125f32.sqrt() } else { 0.5 }) * ((2.0 * x + 1.0) * u * std::f32::consts::PI / 16.0).cos()
        })
        .collect();
    let turn = |v: &[f32; 64], back: bool| {
        let k = |a: usize, b: usize| if back { wave[b * 8 + a] } else { wave[a * 8 + b] };
        let mut mid = [0f32; 64];
        let mut out = [0f32; 64];
        for (i, m) in mid.iter_mut().enumerate() {
            *m = (0..8).map(|n| v[i / 8 * 8 + n] * k(i % 8, n)).sum();
        }
        for (i, o) in out.iter_mut().enumerate() {
            *o = (0..8).map(|n| mid[n * 8 + i % 8] * k(i / 8, n)).sum();
        }
        out
    };
    for by in 0..h / 8 {
        for bx in 0..w / 8 {
            let mut block = [0f32; 64];
            let at = |i: usize| ((by * 8 + i / 8) * w + bx * 8 + i % 8) * 3;
            for (i, v) in block.iter_mut().enumerate() {
                let p = &rgb[at(i)..at(i) + 3];
                *v = 0.2126 * p[0].clamp(0.0, 1.0) + 0.7152 * p[1].clamp(0.0, 1.0) + 0.0722 * p[2].clamp(0.0, 1.0);
            }
            let mut waves = turn(&block, false);
            for (v, t) in waves.iter_mut().zip(&table) {
                *v = (*v / t).round() * t;
            }
            let back = turn(&waves, true);
            for i in 0..64 {
                for v in &mut rgb[at(i)..at(i) + 3] {
                    *v = v.clamp(0.0, 1.0) + back[i] - block[i];
                }
            }
        }
    }
}

/// How one frame of a stack of portraits differs from the others.
#[derive(Clone, Copy)]
pub struct Pose {
    pub open: f32,
    pub smile: f32,
    pub blur: f32,
}

pub const PLAIN: Pose = Pose { open: 1.0, smile: 0.0, blur: 0.0 };

/// A stack of `people` side by side before a soft background, `apart` pixels between their eyes. They move a little from frame
/// to frame, and so does the camera.
pub fn portraits(rng: &mut Rng, frame: (usize, usize), apart: f32, people: usize, poses: &[Pose]) -> Vec<Frame> {
    let mut back = Scene::blank(frame, 0.15);
    back.noise(rng, 900.0, 150.0, 0.8);
    let base = Shot::any(rng);
    let heads: Vec<Head> = (0..people).map(|_| Head::new(apart * back.finer(), rng.range(0.08, 0.5), rng.next())).collect();
    let shoot = |pose: &Pose| {
        let mut scene = back.clone();
        let shot = base.softer(pose.blur).again(rng, 30.0);
        let mut faces = Vec::new();
        for (i, head) in heads.iter().enumerate() {
            let ((x, y), d) = (scene.place((i as f32 + 0.5) / people as f32, 0.45), apart * scene.finer());
            let look = Look { x: x + rng.range(-0.15, 0.15) * d, y: y + rng.range(-0.15, 0.15) * d, open: pose.open, smile: pose.smile };
            let marks = scene.face(head, &look);
            faces.push(shot.found(&scene, &marks, rng, 1.6));
        }
        measure(&Picture { faces, ..shot.take(&scene) }.input())
    };
    poses.iter().map(shoot).collect()
}
