//! Light: what is blown out, black or lit at all, where, and how bright things are in stops.

use crate::input::{Input, Rect};

/// Side of a cell in picture pixels; the same cells sharpness is summed over.
const CELL: usize = 16;
/// Every second pixel of every second row is enough to say how much of a cell is in a range.
const SAMPLES: u8 = (CELL / 2 * (CELL / 2)) as u8;
/// A pixel is blown when two of its three channels are this high: one alone is a strong colour, not lost detail.
const BLOWN: u8 = 250;
const BLACK: u8 = 4;
/// The same as [`BLOWN`], a fifth of a stop earlier: what is still under this is well clear of being blown.
const NEARLY_BLOWN: u8 = 235;
/// A channel this high is more than a dark grey.
const LIT: u8 = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Range {
    Blown,
    NearlyBlown,
    Black,
    Lit,
}

/// How many of each cell's samples are in each [`Range`].
#[derive(Clone, Default)]
pub(crate) struct Tone {
    w: usize,
    h: usize,
    cells: Vec<[u8; 4]>,
}

/// The brightest of the three channels and the one after it.
fn top_two(p: &[u8]) -> (u8, u8) {
    let (high, low) = (p[0].max(p[1]), p[0].min(p[1]));
    (high.max(p[2]), low.max(high.min(p[2])))
}

pub(crate) fn is_blown(p: &[u8]) -> bool {
    top_two(p).1 >= BLOWN
}

impl Tone {
    pub fn of(input: &Input) -> Self {
        let (w, h) = (input.width / CELL, input.height / CELL);
        let mut cells = vec![[0u8; 4]; w * h];
        for y in (0..h * CELL).step_by(2) {
            let row = &input.rgb[y * input.width * 3..(y + 1) * input.width * 3];
            for (cell, px) in cells[y / CELL * w..].iter_mut().zip(row.as_chunks::<{ CELL * 3 }>().0) {
                for p in px.as_chunks::<6>().0 {
                    let (first, second) = top_two(p);
                    cell[Range::Blown as usize] += u8::from(second >= BLOWN);
                    cell[Range::NearlyBlown as usize] += u8::from(second >= NEARLY_BLOWN);
                    cell[Range::Black as usize] += u8::from(first <= BLACK);
                    cell[Range::Lit as usize] += u8::from(first >= LIT);
                }
            }
        }
        Self { w, h, cells }
    }

    /// Share of an area that is in a range.
    pub fn share(&self, area: &Rect, range: Range) -> f32 {
        let span = |a: f32, b: f32, n: usize| {
            let from = ((a * n as f32) as usize).min(n);
            (from, ((b * n as f32).ceil() as usize).clamp(from, n))
        };
        let ((x0, x1), (y0, y1)) = (span(area.x0, area.x1, self.w), span(area.y0, area.y1, self.h));
        let sum: u32 = (y0..y1).flat_map(|y| &self.cells[y * self.w + x0..y * self.w + x1]).map(|c| u32::from(c[range as usize])).sum();
        sum as f32 / (((x1 - x0) * (y1 - y0)).max(1) as f32 * f32::from(SAMPLES))
    }

    /// Share of the picture taken by the largest connected area that is mostly in a range. Glints and lamps stay small.
    pub fn largest(&self, range: Range) -> f32 {
        let on: Vec<bool> = self.cells.iter().map(|c| c[range as usize] > SAMPLES / 2).collect();
        largest(&on, self.w).len() as f32 / self.cells.len().max(1) as f32
    }
}

/// The largest group of marked places that touch, corners included, on a grid `w` wide.
pub(crate) fn largest(on: &[bool], w: usize) -> Vec<usize> {
    let mut left = on.to_vec();
    let mut best = Vec::new();
    let mut queue = Vec::new();
    for start in 0..on.len() {
        if !std::mem::take(&mut left[start]) {
            continue;
        }
        queue.push(start);
        let mut found = Vec::new();
        while let Some(at) = queue.pop() {
            found.push(at);
            let (x, y) = (at % w, at / w);
            for ny in y.saturating_sub(1)..=y + 1 {
                for nx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                    if left.get(ny * w + nx).copied().unwrap_or(false) {
                        left[ny * w + nx] = false;
                        queue.push(ny * w + nx);
                    }
                }
            }
        }
        if found.len() > best.len() {
            best = found;
        }
    }
    best
}

/// sRGB-coded brightness (0..1) to stops below white. In the last few levels before black a step is a stop and means nothing,
/// so everything down there counts as equally dark.
pub(crate) fn stops(level: f32) -> f32 {
    let linear = if level <= 0.040_45 { level / 12.92 } else { ((level + 0.055) / 1.055).powf(2.4) };
    linear.max(0.003).log2()
}
