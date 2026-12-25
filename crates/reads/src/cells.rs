use crate::kernels::{COARSE_NOISE, FINE_NOISE, Row, Scales};

/// Side of a cell, in half-size pixels: 16 px of the picture.
pub(crate) const CELL: usize = 8;
/// Side of a tile, in cells: 64 px of the picture.
pub(crate) const TILE: usize = 4;
/// Edge pixels (half size) a tile of the frame needs before its sharpness means anything.
pub(crate) const ENOUGH: f32 = 50.0;

/// What was summed over an area: how much of it is edge, and the structure tensor (xx, xy, yy) at both scales.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Sums {
    pub n: f32,
    pub fine: [f32; 3],
    pub coarse: [f32; 3],
}

impl Sums {
    pub fn add(&mut self, o: &Self, k: f32) {
        self.n += o.n * k;
        for i in 0..3 {
            self.fine[i] += o.fine[i] * k;
            self.coarse[i] += o.coarse[i] * k;
        }
    }

    /// The tensors with the grain's share taken out.
    pub fn clean(&self, noise: f32) -> ([f32; 3], [f32; 3]) {
        let grain = self.n * noise * noise / 2.0;
        let ([a, b, c], [d, e, f]) = (self.fine, self.coarse);
        ([a - grain * FINE_NOISE, b, c - grain * FINE_NOISE], [d - grain * COARSE_NOISE, e, f - grain * COARSE_NOISE])
    }

    /// How much fine detail the edges carry: ln(fine energy / coarse energy). Contrast and exposure cancel out; higher is sharper.
    pub fn detail(&self, noise: f32, enough: f32) -> Option<f32> {
        if self.n < enough {
            return None;
        }
        let (fine, coarse) = self.clean(noise);
        let (a, c) = (fine[0] + fine[2], coarse[0] + coarse[2]);
        (a > 0.0 && c > 0.0).then(|| (a / c).ln())
    }
}

/// The whole picture in cells of 16 px, so that two frames can be lined up to a fraction of a tile afterwards.
#[derive(Clone, Debug, Default)]
pub(crate) struct Cells {
    pub w: usize,
    pub h: usize,
    pub sums: Vec<Sums>,
}

impl Cells {
    pub fn of(scales: &Scales, row: &mut Row) -> Self {
        let (w, h) = (scales.coarse.w / CELL, scales.coarse.h / CELL);
        let mut sums = vec![Sums::default(); w * h];
        scales.rows(0, h * CELL, row, |y, r| {
            let line = &mut sums[y / CELL * w..(y / CELL + 1) * w];
            gather(line, &r.on, |s| &mut s.n);
            for i in 0..3 {
                gather(line, &r.fine[i], |s| &mut s.fine[i]);
                gather(line, &r.coarse[i], |s| &mut s.coarse[i]);
            }
        });
        Self { w, h, sums }
    }

    /// Sums over a rectangle in cells, which may start and end between them. `None` when it leaves the picture.
    pub fn over(&self, x0: f32, y0: f32, x1: f32, y1: f32) -> Option<Sums> {
        if !(x0 >= 0.0 && y0 >= 0.0 && x1 <= self.w as f32 && y1 <= self.h as f32) {
            return None;
        }
        let mut out = Sums::default();
        for y in y0 as usize..(y1.ceil() as usize).min(self.h) {
            let ky = (y1.min(y as f32 + 1.0) - y0.max(y as f32)).max(0.0);
            for x in x0 as usize..(x1.ceil() as usize).min(self.w) {
                let kx = (x1.min(x as f32 + 1.0) - x0.max(x as f32)).max(0.0);
                out.add(&self.sums[y * self.w + x], kx * ky);
            }
        }
        Some(out)
    }
}

fn gather(line: &mut [Sums], values: &[f32], part: impl Fn(&mut Sums) -> &mut f32) {
    for (s, v) in line.iter_mut().zip(values.as_chunks::<CELL>().0) {
        *part(s) += v.iter().sum::<f32>();
    }
}
