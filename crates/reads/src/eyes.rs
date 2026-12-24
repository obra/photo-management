//! How open an eye looks. Five landmarks say where the eyes are and nothing about the lids, so this is read from the pixels: an
//! open eye is a tall dark spot with sides (the iris), a closed one a thin dark line (the lashes). The number says nothing by
//! itself; it is only compared with the same eye of the same person in other frames, and what comes of it is never more than "may".

use crate::face::Seat;
use crate::kernels::Plane;
use crate::stats::rank;

const COLS: usize = 27;
const ROWS: usize = 23;
/// Spacing of the samples, in distances between the eyes.
const STEP: f32 = 0.024;
/// Least difference between skin and the darkest part, as a share of white: with less there is nothing to see.
const CONTRAST: f32 = 0.06;

/// The eye at `u` distances along the eye line: about 0.2 for a lash line, about 1 for a wide open eye.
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
    let dark = rank(&mut patch.to_vec(), 0.04);
    if skin - dark < CONTRAST {
        return None;
    }
    // Darkness of each sample, 0 for skin and 1 for the darkest part.
    let depth = patch.map(|v| ((skin - v) / (skin - dark)).clamp(0.0, 1.0));
    let (cx, cy) = centre(&depth);
    let tall = height(&depth, cx, cy);
    let sides = sides(&patch, cx, cy);
    Some(0.5 * (tall / 0.16) + 0.5 * sides)
}

/// Middle of the darkest part, leaning towards where the landmark says the eye is: a brow is dark as well.
fn centre(depth: &[f32]) -> (f32, f32) {
    let (mut sx, mut sy, mut s) = (0.0, 0.0, 1e-6);
    for (i, d) in depth.iter().enumerate() {
        let (c, r) = ((i % COLS) as f32 - (COLS / 2) as f32, (i / COLS) as f32 - (ROWS / 2) as f32);
        let near = (-(c * c / 60.0 + r * r / 16.0)).exp();
        let k = d.powi(3) * near;
        (sx, sy, s) = (sx + c * k, sy + r * k, s + k);
    }
    (sx / s + (COLS / 2) as f32, sy / s + (ROWS / 2) as f32)
}

/// How tall the dark part is through its middle, in distances between the eyes.
fn height(depth: &[f32], cx: f32, cy: f32) -> f32 {
    let column = |c: usize| -> f32 {
        let at = |r: usize| depth[r * COLS + c];
        let middle = (cy.round() as usize).clamp(1, ROWS - 2);
        let start = (middle - 1..=middle + 1).max_by(|a, b| at(*a).total_cmp(&at(*b))).unwrap_or(middle);
        let up = (0..=start).rev().take_while(|r| at(*r) > 0.5).count();
        let down = (start + 1..ROWS).take_while(|r| at(*r) > 0.5).count();
        (up + down) as f32 * STEP
    };
    let first = (cx.round() as usize).clamp(3, COLS - 4) - 3;
    let mut tall: Vec<f32> = (first..first + 7).map(column).collect();
    rank(&mut tall, 0.6)
}

/// Upright edges against level ones around the middle: an iris has sides, a lash line has none.
fn sides(patch: &[f32], cx: f32, cy: f32) -> f32 {
    let (cx, cy) = ((cx.round() as usize).clamp(9, COLS - 10), (cy.round() as usize).clamp(5, ROWS - 6));
    let (mut across, mut down) = (0.0, 1e-6);
    for r in cy - 4..=cy + 4 {
        for c in cx - 8..=cx + 8 {
            let at = |r: usize, c: usize| patch[r * COLS + c];
            across += (at(r, c + 1) - at(r, c - 1)).powi(2);
            down += (at(r + 1, c) - at(r - 1, c)).powi(2);
        }
    }
    (across / down).min(2.0)
}
