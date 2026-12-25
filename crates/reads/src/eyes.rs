//! How open an eye looks. Five landmarks say where the eyes are and nothing about the lids, so this is read from the pixels: an
//! open eye is a dark disc with something brighter on both sides and upright edges between them; a closed one is a thin dark
//! line across. The number says nothing by itself. It is only compared with the same eye of the same person in other frames,
//! and what comes of it is never more than "may".

use crate::face::Seat;
use crate::kernels::Plane;
use crate::stats::rank;

const COLS: usize = 29;
const ROWS: usize = 19;
/// Spacing of the samples, in distances between the eyes.
const STEP: f32 = 0.024;
/// How far the disc is looked for around where the landmark says the eye is, in samples.
const REACH: (usize, usize) = (4, 3);
/// Skin darker than this (sRGB-coded) has too little left in it to see an eye.
const DARK_SKIN: f32 = 0.08;

/// The eye at `u` distances along the eye line. About 1 for an open eye and half of it for a closed one, but it differs from
/// person to person by more than that.
pub(crate) fn open(luma: &Plane, seat: &Seat, u: f32) -> Option<f32> {
    let mut patch = [0f32; COLS * ROWS];
    for (i, v) in patch.iter_mut().enumerate() {
        let (c, r) = ((i % COLS) as f32 - (COLS / 2) as f32, (i / COLS) as f32 - (ROWS / 2) as f32);
        let (x, y) = seat.at(u + c * STEP, r * STEP);
        if x < 1.0 || y < 1.0 || x >= luma.w as f32 - 2.0 || y >= luma.h as f32 - 2.0 {
            return None;
        }
        *v = luma.sample(x, y);
    }
    let skin = rank(&mut patch.to_vec(), 0.8);
    (skin > DARK_SKIN).then(|| (disc(&patch, skin) / 0.3 * sides(&patch) / 0.45).sqrt())
}

/// How much darker the best place for an iris is than what lies left and right of it, as a share of the skin's brightness.
fn disc(patch: &[f32], skin: f32) -> f32 {
    let mut best = 0f32;
    for r in ROWS / 2 - REACH.1..=ROWS / 2 + REACH.1 {
        let mut column = [0f32; COLS];
        for row in patch[(r - 2) * COLS..(r + 3) * COLS].as_chunks::<COLS>().0 {
            for (c, v) in column.iter_mut().zip(row) {
                *c += ((skin - v) / skin).clamp(0.0, 1.0) / 5.0;
            }
        }
        let mean = |a: usize, b: usize| column[a..b].iter().sum::<f32>() / (b - a) as f32;
        for c in COLS / 2 - REACH.0..=COLS / 2 + REACH.0 {
            best = best.max(mean(c - 2, c + 3) - (mean(c - 7, c - 4) + mean(c + 5, c + 8)) / 2.0);
        }
    }
    best
}

/// Upright edges against level ones: an iris has sides, a lash line has none.
fn sides(patch: &[f32]) -> f32 {
    let (mut across, mut down) = (0.0, 1e-6);
    for r in ROWS / 2 - 5..=ROWS / 2 + 5 {
        for c in COLS / 2 - 9..=COLS / 2 + 9 {
            let at = |r: usize, c: usize| patch[r * COLS + c];
            across += (at(r, c + 1) - at(r, c - 1)).powi(2);
            down += (at(r + 1, c) - at(r - 1, c)).powi(2);
        }
    }
    (across / down).min(3.0)
}
