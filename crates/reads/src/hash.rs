//! A 64-bit fingerprint of what a picture looks like as a whole: the signs of its slowest waves.

use crate::kernels::Plane;

/// Two pictures whose fingerprints differ in at most this many of the 64 bits look alike: the same subject in nearly the same
/// framing. As measured by `examples/reads_bench.rs`, saving again, a stop of light, other colours, blur and a turn of 1.5
/// degrees stay within 8 bits and a move of 2 % within about 10; different scenes start at 22.
pub const LOOK_ALIKE: u32 = 10;

const SIDE: usize = 32;
const WAVES: usize = 9;

/// How many bits two fingerprints differ in.
pub fn apart(a: u64, b: u64) -> u32 {
    (a ^ b).count_ones()
}

/// `None` for a picture with nothing in it, such as a frame shot with the lens cap on: all of those would look alike.
pub(crate) fn hash(small: &Plane) -> Option<u64> {
    if small.w < SIDE || small.h < SIDE {
        return None;
    }
    let grid = squared(small);
    let mut waves = [0f32; WAVES * WAVES];
    let table: Vec<f32> =
        (0..WAVES * SIDE).map(|i| ((i / SIDE) as f32 * ((i % SIDE) as f32 + 0.5) * std::f32::consts::PI / SIDE as f32).cos()).collect();
    let mut mid = [0f32; WAVES * SIDE];
    for (y, row) in grid.as_chunks::<SIDE>().0.iter().enumerate() {
        for u in 0..WAVES {
            mid[u * SIDE + y] = row.iter().zip(&table[u * SIDE..]).map(|(a, b)| a * b).sum();
        }
    }
    for (u, col) in mid.as_chunks::<SIDE>().0.iter().enumerate() {
        for v in 0..WAVES {
            waves[v * WAVES + u] = col.iter().zip(&table[v * SIDE..]).map(|(a, b)| a * b).sum();
        }
    }
    // The 64 slowest waves after the average, by how many half-turns they make.
    let mut order: Vec<usize> = (1..WAVES * WAVES).collect();
    order.sort_by_key(|i| (i % WAVES + i / WAVES, i % WAVES));
    order.truncate(64);
    let mut values: Vec<f32> = order.iter().map(|&i| waves[i]).collect();
    let strength = values.iter().map(|v| v.abs()).sum::<f32>() / 64.0;
    if strength < FLAT {
        return None;
    }
    let (_, middle, _) = values.select_nth_unstable_by(32, f32::total_cmp);
    let middle = *middle;
    Some(order.iter().enumerate().fold(0, |bits, (n, &i)| bits | (u64::from(waves[i] > middle) << n)))
}

/// Mean strength of the waves under which there is nothing to recognise: about half a level of an 8-bit picture.
const FLAT: f32 = 60.0;

/// The picture averaged down to 32 by 32, whatever its shape.
fn squared(p: &Plane) -> Vec<f32> {
    let mut out = Vec::with_capacity(SIDE * SIDE);
    let part = |i: usize, n: usize| (i * n / SIDE, ((i + 1) * n / SIDE).max(i * n / SIDE + 1));
    for y in 0..SIDE {
        let (y0, y1) = part(y, p.h);
        for x in 0..SIDE {
            let (x0, x1) = part(x, p.w);
            let sum: i32 = (y0..y1).flat_map(|y| &p.row(y as isize)[x0..x1]).map(|v| i32::from(*v)).sum();
            out.push(sum as f32 / ((x1 - x0) * (y1 - y0)) as f32);
        }
    }
    out
}
