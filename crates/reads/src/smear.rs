//! Which way detail was lost. Missed focus takes it in all directions alike, movement only along its path.

use crate::cells::Sums;

/// The structure tensors of an area, each tile weighing the same.
#[derive(Clone, Copy, Default)]
pub(crate) struct Tensors {
    pub fine: [f32; 3],
    pub coarse: [f32; 3],
}

impl Tensors {
    pub fn add(&mut self, s: &Sums, noise: f32) {
        let (fine, coarse) = s.clean(noise);
        let size = coarse[0] + coarse[2];
        if size > 0.0 {
            for i in 0..3 {
                self.fine[i] += fine[i] / size;
                self.coarse[i] += coarse[i] / size;
            }
        }
    }
}

/// Detail kept along the direction that lost most of it, and across that direction, with the direction in degrees.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Kept {
    pub along: f32,
    pub across: f32,
    pub angle: f32,
}

/// Edges this much stronger one way than the other count as running in one direction only.
const ONE_WAY: f64 = 8.0;

impl Kept {
    /// How the energies of `now` compare with those of `before`, direction by direction. `None` when `before` has edges in
    /// one direction only: nothing can be said about the other.
    pub fn of(now: &[f32; 3], before: &[f32; 3]) -> Option<Self> {
        let [a, b, c] = before.map(f64::from);
        let [p, q, r] = now.map(f64::from);
        let det = a * c - b * b;
        let trace = a + c;
        let spread = (trace * trace / 4.0 - det).max(0.0).sqrt();
        if trace <= 0.0 || det <= 0.0 || trace / 2.0 + spread > ONE_WAY * (trace / 2.0 - spread) {
            return None;
        }
        // Eigenvalues of before^-1 * now.
        let m = [(c * p - b * q) / det, (c * q - b * r) / det, (a * q - b * p) / det, (a * r - b * q) / det];
        let half = (m[0] + m[3]) / 2.0;
        let gap = (half * half - (m[0] * m[3] - m[1] * m[2])).max(0.0).sqrt();
        let (along, across) = (half - gap, half + gap);
        if along <= 0.0 {
            return None;
        }
        // An eigenvector solves either row; the longer of the two is the better conditioned.
        let (u, v) = ((m[1], along - m[0]), (along - m[3], m[2]));
        let (x, y) = if u.0.hypot(u.1) > v.0.hypot(v.1) { u } else { v };
        let angle = y.atan2(x).to_degrees().rem_euclid(180.0);
        Some(Self { along: along as f32, across: across as f32, angle: angle as f32 })
    }

    pub fn evenness(&self) -> f32 {
        self.along / self.across
    }
}

/// Why one frame is softer than another.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Softness {
    /// Movement during the exposure, in degrees clockwise from level, 0..180.
    Motion { angle: f32 },
    /// Out of focus.
    Focus,
    /// Softer, but not clearly one or the other.
    Unclear,
}

impl Softness {
    /// Loss in every direction alike is focus. Movement keeps most of the detail across its path; a little is lost there too,
    /// because few edges run exactly along it, so the two losses are compared with each other. When next to nothing is left
    /// either way, what is left says nothing. `halves` are every second tile: a few edges that happen to run one way are not
    /// spread evenly, but a movement shows the same direction in both.
    pub(crate) fn of(kept: Option<Kept>, halves: [Option<Kept>; 2]) -> Self {
        let Some(k) = kept else { return Self::Unclear };
        let same_way = |h: &Kept| ((h.angle - k.angle + 90.0).rem_euclid(180.0) - 90.0).abs() < 30.0;
        let agrees = |h: Option<Kept>| h.is_some_and(|h| h.evenness() < 0.92 && same_way(&h));
        let alike = k.across.min(0.999).ln() / k.along.min(0.998).ln();
        if k.evenness() < 0.85 && alike < 0.62 && k.across > 0.45 {
            if halves.into_iter().all(agrees) { Self::Motion { angle: k.angle } } else { Self::Unclear }
        } else if k.evenness() > 0.88 && alike > 0.66 {
            Self::Focus
        } else {
            Self::Unclear
        }
    }
}
