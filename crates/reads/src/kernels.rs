//! The per-pixel part: brightness, two gradients at two scales, and the noise estimate. Whole numbers in 16 bits, so that a
//! 2048 px picture stays in cache row by row and the loops vectorise.

/// Brightness is held as 0..510 (half levels), which keeps every intermediate of [`sobel`] inside 16 bits.
pub(crate) const WHITE: f32 = 510.0;
/// One unit of [`sobel`]'s output on the fine plane, as a fraction of white per pixel.
const FINE_UNIT: f32 = 1.0 / (128.0 * WHITE);
/// The same for the half-size plane: its pixels are two apart.
const COARSE_UNIT: f32 = 1.0 / (256.0 * WHITE);
/// Energy that noise of standard deviation 1 puts into the gradient, at each scale (the kernels' sums of squares).
pub(crate) const FINE_NOISE: f32 = 0.085_449;
pub(crate) const COARSE_NOISE: f32 = 0.001_285_5;
/// Weakest coarse gradient that counts as an edge, as a fraction of white per pixel: one 8-bit level.
const EDGE_FLOOR: f32 = 0.004;

#[derive(Clone, Default)]
pub(crate) struct Plane {
    pub w: usize,
    pub h: usize,
    pub data: Vec<i16>,
}

impl Plane {
    pub fn row(&self, y: isize) -> &[i16] {
        let y = y.clamp(0, self.h as isize - 1) as usize;
        &self.data[y * self.w..(y + 1) * self.w]
    }

    fn around(&self, y: usize) -> [&[i16]; 5] {
        let y = y as isize;
        [self.row(y - 2), self.row(y - 1), self.row(y), self.row(y + 1), self.row(y + 2)]
    }

    pub fn at(&self, x: isize, y: isize) -> f32 {
        f32::from(self.row(y)[x.clamp(0, self.w as isize - 1) as usize])
    }

    /// Brightness between pixels, 0..1.
    pub fn sample(&self, x: f32, y: f32) -> f32 {
        let (x0, y0) = (x.floor(), y.floor());
        let (fx, fy, xi, yi) = (x - x0, y - y0, x0 as isize, y0 as isize);
        let top = self.at(xi, yi) * (1.0 - fx) + self.at(xi + 1, yi) * fx;
        let bottom = self.at(xi, yi + 1) * (1.0 - fx) + self.at(xi + 1, yi + 1) * fx;
        (top * (1.0 - fy) + bottom * fy) / WHITE
    }
}

pub(crate) fn luma(rgb: &[u8], w: usize, h: usize) -> Plane {
    let mut data = vec![0i16; w * h];
    for (out, px) in data.chunks_exact_mut(w).zip(rgb.chunks_exact(w * 3)) {
        for (o, p) in out.iter_mut().zip(px.as_chunks::<3>().0) {
            *o = ((u32::from(p[0]) * 109 + u32::from(p[1]) * 366 + u32::from(p[2]) * 37 + 128) >> 8) as i16;
        }
    }
    Plane { w, h, data }
}

/// Averages `step` by `step` pixels, keeping the units.
pub(crate) fn shrink(src: &Plane, step: usize) -> Plane {
    let (w, h) = (src.w / step, src.h / step);
    let mut data = Vec::with_capacity(w * h);
    let mut sums = vec![0i32; w];
    let half = (step * step / 2) as i32;
    let area = (step * step).max(1) as i32;
    for y in 0..h {
        sums.fill(half);
        for dy in 0..step {
            for (s, px) in sums.iter_mut().zip(src.row((y * step + dy) as isize).chunks_exact(step)) {
                *s += px.iter().map(|&v| i32::from(v)).sum::<i32>();
            }
        }
        data.extend(sums.iter().map(|s| (s / area) as i16));
    }
    Plane { w, h, data }
}

/// Smooths with 1 4 6 4 1 in both directions.
fn smooth(src: &Plane) -> Plane {
    let w = src.w;
    let mut data = vec![0i16; w * src.h];
    let mut mid = vec![0i16; w + 4];
    for (y, out) in data.chunks_exact_mut(w.max(1)).enumerate() {
        let [a, b, c, d, e] = src.around(y);
        for (x, m) in mid[2..w + 2].iter_mut().enumerate() {
            *m = a[x] + e[x] + 4 * (b[x] + d[x]) + 6 * c[x];
        }
        (mid[0], mid[1]) = (mid[2], mid[2]);
        (mid[w + 2], mid[w + 3]) = (mid[w + 1], mid[w + 1]);
        for (o, m) in out.iter_mut().zip(mid.windows(5)) {
            let sum = i32::from(m[0]) + i32::from(m[4]) + 4 * (i32::from(m[1]) + i32::from(m[3])) + 6 * i32::from(m[2]);
            *o = ((sum + 128) >> 8) as i16;
        }
    }
    Plane { w, h: src.h, data }
}

/// The picture at the two scales everything about sharpness is read from.
pub(crate) struct Scales {
    pub fine: Plane,
    /// Half the size and smoothed: fine detail is gone, so what is an edge here does not depend on blur or grain.
    pub coarse: Plane,
    /// Grain, as a fraction of white. JPEG flattens quiet areas, so this is what the noise is at least.
    pub noise: f32,
    /// Diagnostic only: quiet-tenth high-frequency proxy when enough ordinary-luminance blocks exist.
    pub noise_proxy: Option<f32>,
}

impl Scales {
    pub fn new(fine: Plane) -> Self {
        let (noise, noise_proxy) = noise(&fine);
        let coarse = smooth(&shrink(&fine, 2));
        Self { fine, coarse, noise, noise_proxy }
    }

    /// The piece at `x`, `y` of `w` by `h` half-size pixels.
    pub fn crop(&self, x: usize, y: usize, w: usize, h: usize) -> Part {
        let (left, top) = (x.min(3), y.min(3));
        let (x0, y0) = (x - left, y - top);
        let (x1, y1) = ((x + w + 3).min(self.coarse.w), (y + h + 3).min(self.coarse.h));
        let cut = |p: &Plane, k: usize| {
            let data = (y0 * k..y1 * k).flat_map(|y| &p.row(y as isize)[x0 * k..x1 * k]).copied().collect();
            Plane { w: (x1 - x0) * k, h: (y1 - y0) * k, data }
        };
        Part {
            scales: Scales { fine: cut(&self.fine, 2), coarse: cut(&self.coarse, 1), noise: self.noise, noise_proxy: self.noise_proxy },
            left,
            top,
        }
    }

    /// Smallest squared coarse gradient, in raw units, that is an edge and not grain.
    fn edge(&self) -> f32 {
        let floor = (6.0 * COARSE_NOISE.sqrt() * self.noise.max(0.004)).max(EDGE_FLOOR) / COARSE_UNIT;
        floor * floor
    }

    /// Walks half-size rows `y0..y1` and gives each row's sums to `each`.
    pub fn rows(&self, y0: usize, y1: usize, row: &mut Row, mut each: impl FnMut(usize, &Row)) {
        row.fit(self.coarse.w);
        let edge = self.edge();
        for y in y0..y1.min(self.coarse.h) {
            row.fine(&self.fine, y);
            row.coarse(&self.coarse, y, edge);
            each(y, row);
        }
    }
}

/// A piece of a picture, with enough around it for the kernels.
pub(crate) struct Part {
    pub scales: Scales,
    /// Where the piece asked for starts inside `scales`, in half-size pixels.
    pub left: usize,
    pub top: usize,
}

/// One half-size row of the structure tensor (xx, xy, yy) at both scales, zero away from edges, and scratch space to make it.
#[derive(Default)]
pub(crate) struct Row {
    /// 1 on an edge, 0 elsewhere.
    pub on: Vec<f32>,
    pub fine: [Vec<f32>; 3],
    pub coarse: [Vec<f32>; 3],
    smooth: Vec<i16>,
    slope: Vec<i16>,
    gx: Vec<i16>,
    gy: Vec<i16>,
}

impl Row {
    fn fit(&mut self, w: usize) {
        for v in std::iter::once(&mut self.on).chain(&mut self.fine).chain(&mut self.coarse) {
            v.clear();
            v.resize(w, 0.0);
        }
    }

    fn sobel(&mut self, plane: &Plane, y: usize) {
        let w = plane.w;
        for v in [&mut self.smooth, &mut self.slope, &mut self.gx, &mut self.gy] {
            v.resize(w, 0);
        }
        sobel(plane.around(y), &mut self.smooth, &mut self.slope, &mut self.gx, &mut self.gy);
    }

    fn fine(&mut self, plane: &Plane, y: usize) {
        for v in &mut self.fine {
            v.fill(0.0);
        }
        let unit = FINE_UNIT * FINE_UNIT / 4.0;
        for line in [2 * y, 2 * y + 1] {
            self.sobel(plane, line);
            let [xx, xy, yy] = &mut self.fine;
            for ((((gx, gy), xx), xy), yy) in self.gx.as_chunks::<2>().0.iter().zip(self.gy.as_chunks::<2>().0).zip(xx).zip(xy).zip(yy) {
                let (ax, bx, ay, by) = (f32::from(gx[0]), f32::from(gx[1]), f32::from(gy[0]), f32::from(gy[1]));
                *xx += (ax * ax + bx * bx) * unit;
                *xy += (ax * ay + bx * by) * unit;
                *yy += (ay * ay + by * by) * unit;
            }
        }
    }

    fn coarse(&mut self, plane: &Plane, y: usize, edge: f32) {
        self.sobel(plane, y);
        let unit = COARSE_UNIT * COARSE_UNIT;
        let [xx, xy, yy] = &mut self.coarse;
        for (((((gx, gy), on), xx), xy), yy) in self.gx.iter().zip(&self.gy).zip(&mut self.on).zip(xx).zip(xy).zip(yy) {
            let (x, y) = (f32::from(*gx), f32::from(*gy));
            *on = if x * x + y * y > edge { 1.0 } else { 0.0 };
            let k = *on * unit;
            *xx = x * x * k;
            *xy = x * y * k;
            *yy = y * y * k;
        }
        for v in &mut self.fine {
            for (a, on) in v.iter_mut().zip(&self.on) {
                *a *= on;
            }
        }
    }
}

/// 5x5 Sobel: 1 4 6 4 1 one way, -1 -2 0 2 1 the other. The two outermost columns are left at zero.
fn sobel(rows: [&[i16]; 5], smooth: &mut [i16], slope: &mut [i16], gx: &mut [i16], gy: &mut [i16]) {
    let w = gx.len();
    let [a, b, c, d, e] = rows.map(|r| &r[..w]);
    let (smooth, slope) = (&mut smooth[..w], &mut slope[..w]);
    for x in 0..w {
        smooth[x] = a[x] + e[x] + 4 * (b[x] + d[x]) + 6 * c[x];
        slope[x] = e[x] - a[x] + 2 * (d[x] - b[x]);
    }
    gx.fill(0);
    gy.fill(0);
    if w < 5 {
        return;
    }
    for (o, s) in gx[2..w - 2].iter_mut().zip(smooth.windows(5)) {
        *o = s[4] - s[0] + 2 * (s[3] - s[1]);
    }
    for (o, s) in gy[2..w - 2].iter_mut().zip(slope.windows(5)) {
        *o = s[0] + s[4] + 4 * (s[1] + s[3]) + 6 * s[2];
    }
}

/// Grain from the quietest tenth of 32 px blocks, by the response to a kernel that ignores ramps and straight edges.
fn noise(p: &Plane) -> (f32, Option<f32>) {
    const BLOCK: usize = 32;
    let across = p.w.saturating_sub(2) / BLOCK;
    let mut found: Vec<f32> = Vec::with_capacity(across * (p.h / BLOCK));
    let mut dark: Vec<f32> = Vec::new();
    let mut sums = vec![0i32; across];
    let mut light = vec![0i32; across];
    let mut diff = vec![0i16; p.w];
    for by in 0..p.h.saturating_sub(2) / BLOCK {
        sums.fill(0);
        light.fill(0);
        for dy in (0..BLOCK).step_by(2) {
            let y = (by * BLOCK + dy) as isize;
            let (a, b, c) = (p.row(y), p.row(y + 1), p.row(y + 2));
            for (x, d) in diff[..p.w - 2].iter_mut().enumerate() {
                let up = a[x] - 2 * a[x + 1] + a[x + 2];
                let mid = b[x] - 2 * b[x + 1] + b[x + 2];
                let down = c[x] - 2 * c[x + 1] + c[x + 2];
                *d = (up - 2 * mid + down).abs();
            }
            for ((s, l), (d, m)) in sums.iter_mut().zip(&mut light).zip(diff.as_chunks::<BLOCK>().0.iter().zip(b.as_chunks::<BLOCK>().0)) {
                *s += d.iter().map(|&v| i32::from(v)).sum::<i32>();
                *l += i32::from(m[BLOCK / 2]);
            }
        }
        let rows = (BLOCK / 2) as i32;
        // A block that is clipped to white has no grain left to measure, and one in deep shadow has much more or much less of
        // it than the rest of the picture.
        for (s, l) in sums.iter().zip(&light) {
            match l / rows {
                32..500 => found.push(*s as f32),
                4..32 => dark.push(*s as f32),
                _ => {}
            }
        }
    }
    let supported = found.len() >= 10;
    if !supported {
        found.append(&mut dark);
    }
    if found.is_empty() {
        return (0.0, None);
    }
    let tenth = found.len() / 10;
    let (_, v, _) = found.select_nth_unstable_by(tenth, f32::total_cmp);
    let mean = *v / (BLOCK * BLOCK / 2) as f32;
    let estimate = (std::f32::consts::FRAC_PI_2).sqrt() * mean / 6.0 / WHITE;
    (estimate, supported.then_some(estimate))
}
