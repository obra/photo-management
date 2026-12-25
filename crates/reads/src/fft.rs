//! A 128-point Fourier transform, only for finding how far one small picture has moved against another.

use crate::kernels::Plane;

pub(crate) const SIDE: usize = 128;
type Complex = (f32, f32);
/// Row by row, `SIDE` by `SIDE`; empty for a picture too small to line up.
pub(crate) type Spectrum = Vec<Complex>;

struct Turns([Complex; SIDE / 2]);

impl Turns {
    fn new() -> Self {
        Self(std::array::from_fn(|i| {
            let (sin, cos) = (-2.0 * std::f32::consts::PI * i as f32 / SIDE as f32).sin_cos();
            (cos, sin)
        }))
    }

    fn line(&self, v: &mut [Complex; SIDE]) {
        for i in 0..SIDE {
            let j = i.reverse_bits() >> (usize::BITS - SIDE.trailing_zeros());
            if j > i {
                v.swap(i, j);
            }
        }
        let mut half = 1;
        while half < SIDE {
            let stride = SIDE / (2 * half);
            for start in (0..SIDE).step_by(2 * half) {
                for k in 0..half {
                    let (c, s) = self.0[k * stride];
                    let (re, im) = v[start + k + half];
                    let t = (re * c - im * s, re * s + im * c);
                    let u = v[start + k];
                    v[start + k] = (u.0 + t.0, u.1 + t.1);
                    v[start + k + half] = (u.0 - t.0, u.1 - t.1);
                }
            }
            half *= 2;
        }
    }

    fn plane(&self, data: &mut [Complex]) {
        let mut line = [(0.0, 0.0); SIDE];
        for row in data.as_chunks_mut::<SIDE>().0 {
            line.copy_from_slice(row);
            self.line(&mut line);
            row.copy_from_slice(&line);
        }
        for x in 0..SIDE {
            for (y, v) in line.iter_mut().enumerate() {
                *v = data[y * SIDE + x];
            }
            self.line(&mut line);
            for (y, v) in line.iter().enumerate() {
                data[y * SIDE + x] = *v;
            }
        }
    }
}

/// Fades the picture out towards its borders, which would otherwise look like the strongest edges in it.
fn fade(i: usize, n: usize) -> f32 {
    let t = (i.min(n - 1 - i) as f32 + 0.5) / (n as f32 * 0.2);
    if t >= 1.0 { 1.0 } else { 0.5 - 0.5 * (std::f32::consts::PI * t).cos() }
}

pub(crate) fn spectrum(p: &Plane) -> Spectrum {
    if p.w < 16 || p.h < 16 || p.w > SIDE || p.h > SIDE {
        return Vec::new();
    }
    let mut data = vec![(0.0, 0.0); SIDE * SIDE];
    for y in 0..p.h {
        let fy = fade(y, p.h);
        for (x, v) in p.row(y as isize).iter().enumerate() {
            data[y * SIDE + x].0 = f32::from(*v) * fy * fade(x, p.w);
        }
    }
    Turns::new().plane(&mut data);
    data
}

/// The most likely movements of `b` against `a`, in pixels of the plane, best first.
pub(crate) fn peaks(a: &Spectrum, b: &Spectrum, count: usize) -> Vec<(f32, f32)> {
    if a.len() != SIDE * SIDE || b.len() != a.len() {
        return Vec::new();
    }
    let mut data: Vec<Complex> = Vec::with_capacity(a.len());
    for (i, (p, q)) in a.iter().zip(b).enumerate() {
        let wave = |k: usize| k.min(SIDE - k) as f32 / SIDE as f32;
        let (u, v) = (wave(i % SIDE), wave(i / SIDE));
        // conj(a) * b, then conjugated so that the forward transform below runs backwards.
        let (re, im) = (p.0 * q.0 + p.1 * q.1, p.0 * q.1 - p.1 * q.0);
        let k = (-(u * u + v * v) * 20.0).exp() / (re * re + im * im).sqrt().max(1e-6);
        data.push((re * k, -im * k));
    }
    Turns::new().plane(&mut data);
    let mut out: Vec<(f32, f32)> = Vec::with_capacity(count);
    let mut score: Vec<f32> = data.iter().map(|v| v.0).collect();
    for _ in 0..count {
        let Some((at, _)) = score.iter().enumerate().max_by(|x, y| x.1.total_cmp(y.1)) else { break };
        out.push(refine(&data, at));
        for dy in 0..5 {
            for dx in 0..5 {
                score[(at / SIDE + SIDE - 2 + dy) % SIDE * SIDE + (at % SIDE + SIDE - 2 + dx) % SIDE] = f32::MIN;
            }
        }
    }
    out
}

/// The top of the parabola through a peak and its neighbours.
fn refine(data: &[Complex], at: usize) -> (f32, f32) {
    let (x, y) = (at % SIDE, at / SIDE);
    let value = |x: usize, y: usize| data[(y % SIDE) * SIDE + x % SIDE].0;
    let top = |l: f32, m: f32, r: f32| {
        let bend = l - 2.0 * m + r;
        if bend < 0.0 { ((l - r) / (2.0 * bend)).clamp(-0.5, 0.5) } else { 0.0 }
    };
    let m = value(x, y);
    let fx = top(value(x + SIDE - 1, y), m, value(x + 1, y));
    let fy = top(value(x, y + SIDE - 1), m, value(x, y + 1));
    let signed = |k: usize| if k >= SIDE / 2 { k as f32 - SIDE as f32 } else { k as f32 };
    (signed(x) + fx, signed(y) + fy)
}
