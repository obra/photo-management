//! The frames of a stack ready to be compared with each other, from pixels or from what was stored.

use crate::align::Shift;
use crate::compare::{self, Delta, Region};
use crate::hash::apart;
use crate::input::Rect;
use crate::measure::Frame;
use crate::smear::Softness;
use crate::stats::middle;
use crate::summary::{Summary, unpack};
use crate::track::{Album, Track, follow, prominent, rects, same_kind};
use crate::verdict::Reading;
use std::cmp::Reverse;

/// Fingerprints further apart than this show different scenes. Related photos differ by more than the look-alikes do.
const ANOTHER_SCENE: u32 = 20;
/// Stored numbers are coarse and the frames are not lined up, so they must differ more to mean something.
const STORED_FLOOR: f32 = 0.12;
pub(crate) const STORED_FACE_FLOOR: f32 = 0.2;

pub(crate) struct Stack<'a> {
    summaries: Vec<Option<&'a Summary>>,
    pixels: Option<Vec<Option<&'a Frame>>>,
    /// Whether a frame has the size and source most others have.
    fits: Vec<bool>,
    /// The frame that looks most like all others: they are lined up with it.
    base: Option<usize>,
    /// From the base to each.
    shifts: Vec<Option<Shift>>,
    pub tracks: Vec<Track>,
    /// For each frame, whether each of its faces is prominent.
    pub main: Vec<Vec<bool>>,
}

impl<'a> Stack<'a> {
    pub fn new(readings: &[Reading<'a>]) -> Self {
        let summaries: Vec<Option<&Summary>> = readings
            .iter()
            .map(|r| match r {
                Reading::Missing => None,
                Reading::Stored(s) => Some(*s),
                Reading::Full(f) => Some(&f.summary),
            })
            .map(|s| s.filter(|s| s.is_current()))
            .collect();
        let full = !readings.iter().any(|r| matches!(r, Reading::Stored(_)));
        let frame = |r: &Reading<'a>| if let Reading::Full(f) = r { Some(*f) } else { None };
        let pixels = full.then(|| readings.iter().map(frame).collect::<Vec<_>>());
        let fits = fitting(&summaries);
        let main =
            summaries.iter().map(|s| s.map(|s| prominent(&s.faces.iter().map(|f| f.rect()).collect::<Vec<_>>())).unwrap_or_default()).collect();
        let mut out = Self { shifts: vec![None; summaries.len()], summaries, pixels, fits, base: None, tracks: Vec::new(), main };
        out.line_up();
        out.tracks = follow(&out);
        out
    }

    pub fn len(&self) -> usize {
        self.summaries.len()
    }

    /// How many frames were read.
    pub fn read(&self) -> usize {
        self.summaries.iter().flatten().count()
    }

    pub fn has_pixels(&self) -> bool {
        self.pixels.is_some()
    }

    pub fn summary(&self, i: usize) -> Option<&'a Summary> {
        self.summaries[i]
    }

    /// The frame to start comparing from.
    pub fn base(&self) -> Option<usize> {
        self.base
    }

    /// Whether a frame shows what the stack is of, so that its light can be held against the others'.
    pub fn same_scene(&self, i: usize) -> bool {
        let Some(base) = self.base.filter(|_| self.fits[i]) else { return false };
        i == base || if self.has_pixels() { self.shifts[i].is_some() } else { self.look_related(base, i) }
    }

    fn look_related(&self, i: usize, j: usize) -> bool {
        let look = |i: usize| self.summaries[i].and_then(Summary::look);
        self.summaries[i].zip(self.summaries[j]).is_some_and(|(a, b)| {
            look(i).zip(look(j)).is_some_and(|(p, q)| apart(p, q) <= ANOTHER_SCENE || (apart(p, q) <= 28 && coarse_alike(a, b)))
        })
    }

    /// The light was changed on purpose from each frame to the next.
    pub fn is_bracket(&self) -> bool {
        let steps: Vec<Option<i8>> = self.summaries.iter().map(|s| s.and_then(Summary::bias)).collect();
        steps.len() >= 3 && steps.windows(2).all(|w| w[0].zip(w[1]).is_some_and(|(p, q)| p != q))
    }

    pub fn frame(&self, i: usize) -> Option<&'a Frame> {
        self.pixels.as_ref()?.get(i).copied().flatten()
    }

    /// Finds how every frame lies against the base, going outwards so that a camera that follows its subject is followed too.
    fn line_up(&mut self) {
        let fitting: Vec<usize> = (0..self.len()).filter(|i| self.fits[*i]).collect();
        let related = |i: usize| fitting.iter().filter(|j| self.look_related(i, **j)).count();
        let off = |at: usize| (at * 2 + 1).abs_diff(fitting.len());
        let Some(at) = (0..fitting.len()).max_by_key(|at| (related(fitting[*at]), Reverse(off(*at)))) else { return };
        self.base = Some(fitting[at]);
        let Some(base) = self.frame(fitting[at]) else { return };
        for side in [fitting[at..].to_vec(), fitting[..=at].iter().rev().copied().collect()] {
            let mut last = (base, Shift::none(base.width as f32 / base.height.max(1) as f32));
            self.shifts[side[0]] = Some(last.1);
            for i in &side[1..] {
                let Some(frame) = self.frame(*i) else { continue };
                let found = compare::align(base, frame).or_else(|| Some(last.1.then(&compare::align(last.0, frame)?)));
                if let Some(shift) = found {
                    last = (frame, shift);
                }
                self.shifts[*i] = found;
            }
        }
    }

    pub fn shift(&self, a: usize, b: usize) -> Option<Shift> {
        Some(self.shifts[a]?.back().then(&self.shifts[b]?))
    }

    pub fn compatible(&self, i: usize, j: usize) -> bool {
        self.fits[i] && self.fits[j]
    }

    pub fn related(&self, i: usize, j: usize) -> bool {
        self.compatible(i, j) && (self.shift(i, j).is_some() || self.look_related(i, j))
    }

    /// `i` against every other frame: positive where `i` is sharper.
    pub fn against(&self, i: usize) -> Vec<Option<Delta>> {
        (0..self.len()).map(|j| if i == j { None } else { self.compare(i, j) }).collect()
    }

    pub fn compare(&self, i: usize, j: usize) -> Option<Delta> {
        if !self.fits[i] || !self.fits[j] {
            return None;
        }
        let main = |f: usize, n: usize| self.main[f].get(n).copied().unwrap_or(false);
        let same: Vec<(usize, usize)> =
            self.tracks.iter().filter_map(|t| t.faces[i].zip(t.faces[j])).filter(|(a, b)| main(i, *a) || main(j, *b)).collect();
        match self.frame(i).zip(self.frame(j)) {
            Some((a, b)) => compare::between(a, b, self.shift(i, j), &same),
            None if self.look_related(i, j) => stored(self.summary(i)?, self.summary(j)?, &same),
            None => None,
        }
    }
}

/// A low-resolution luminance pattern survives blur and minor pans better than the fine fingerprint.
fn coarse_alike(a: &Summary, b: &Summary) -> bool {
    let unpack = |s: &Summary| {
        (0..crate::summary::GRID.0 * crate::summary::GRID.1).map(|i| f32::from((s.luminance[i / 2] >> (4 * (i % 2))) & 15)).collect::<Vec<_>>()
    };
    let (a, b) = (unpack(a), unpack(b));
    let mean = |xs: &[f32]| xs.iter().sum::<f32>() / xs.len() as f32;
    let (ma, mb) = (mean(&a), mean(&b));
    let (mut aa, mut bb, mut ab) = (0.0, 0.0, 0.0);
    for (x, y) in a.iter().zip(&b) {
        let (x, y) = (x - ma, y - mb);
        aa += x * x;
        bb += y * y;
        ab += x * y;
    }
    aa >= 1.0 && bb >= 1.0 && ab > 0.75 * (aa * bb).sqrt()
}

/// Which frames share the most common size and source.
fn fitting(all: &[Option<&Summary>]) -> Vec<bool> {
    let count = |s: &Summary| all.iter().flatten().filter(|o| same_kind(o, s)).count();
    let mut best: Option<(&Summary, usize)> = None;
    for s in all.iter().flatten() {
        let n = count(s);
        if best.is_none_or(|(_, most)| n > most) {
            best = Some((s, n));
        }
    }
    all.iter().map(|s| s.zip(best).is_some_and(|(s, (b, _))| same_kind(s, b))).collect()
}

/// Two frames by their stored numbers: matching faces, then the focus point, then the coarse grid.
fn stored(a: &Summary, b: &Summary, faces: &[(usize, usize)]) -> Option<Delta> {
    let delta = |region, detail: f32, floor, tiles| Delta {
        region,
        detail,
        floor,
        tiles,
        elsewhere: false,
        softness: Softness::Unclear,
        around: None,
        shift: None,
    };
    let on_faces: Vec<f32> = faces.iter().filter_map(|(i, j)| Some(unpack(a.faces.get(*i)?.detail)? - unpack(b.faces.get(*j)?.detail)?)).collect();
    if let Some(most) = on_faces.iter().copied().reduce(|p, q| if q.abs() > p.abs() { q } else { p }) {
        let split = on_faces.iter().any(|d| *d > STORED_FACE_FLOOR) && on_faces.iter().any(|d| *d < -STORED_FACE_FLOOR);
        return Some(Delta { elsewhere: split, ..delta(Region::Face, most, STORED_FACE_FLOOR, on_faces.len()) });
    }
    if let Some((p, q)) = unpack(a.focus_detail).zip(unpack(b.focus_detail)) {
        return Some(delta(Region::FocusPoint, p - q, STORED_FLOOR * 1.5, 1));
    }
    let cells: Vec<(f32, f32)> = a.grid.iter().zip(&b.grid).filter_map(|(p, q)| unpack(*p).zip(unpack(*q))).collect();
    let best = cells.iter().map(|(p, q)| p.max(*q)).fold(f32::MIN, f32::max);
    let mut lead: Vec<f32> = cells.iter().filter(|(p, q)| p.max(*q) > best - 0.7).map(|(p, q)| p - q).collect();
    if lead.len() < 4 {
        return None;
    }
    let share = |side: f32| lead.iter().filter(|d| **d * side > STORED_FLOOR * 1.5).count() * 5 >= lead.len();
    let mut elsewhere = share(1.0) && share(-1.0);
    let m = middle(&mut lead);
    // Read small local patches independently of the coarse region: a connected
    // pair going the other way is evidence to wait for pixels, not to praise the background.
    let (leading, other) = if m.value >= 0.0 { (a, b) } else { (b, a) };
    let band = |s: &Summary, i: usize| (s.local[i / 4] >> (2 * (i % 4))) & 3;
    let opposed: Vec<bool> = (0..4 * crate::summary::GRID.0 * crate::summary::GRID.1)
        .map(|i| {
            let (p, q) = (band(leading, i), band(other, i));
            p != 0 && q > p
        })
        .collect();
    elsewhere |= crate::tone::largest(&opposed, 2 * crate::summary::GRID.0).len() >= 2;
    Some(Delta { elsewhere, ..delta(Region::Whole, m.value, STORED_FLOOR.max(2.5 * m.error), m.count) })
}

impl Album for Stack<'_> {
    fn frames(&self) -> usize {
        self.len()
    }

    fn faces(&self, frame: usize) -> Vec<(Rect, Option<u64>)> {
        if !self.fits[frame] {
            return Vec::new();
        }
        match (self.frame(frame), self.summaries[frame]) {
            (Some(f), _) => rects(&f.faces),
            (None, Some(s)) => s.faces.iter().map(|f| (f.rect(), None)).collect(),
            (None, None) => Vec::new(),
        }
    }

    fn back(&self, frame: usize) -> Option<Shift> {
        self.shifts[frame].map(|s| s.back())
    }

    fn aspect(&self) -> f32 {
        let size = self.base.and_then(|m| self.summaries[m]).map_or((1, 1), Summary::size);
        f32::from(size.0) / f32::from(size.1.max(1))
    }

    fn alike(&self, a: (usize, usize), b: (usize, usize)) -> Option<f32> {
        Some(self.frame(a.0)?.faces.get(a.1)?.alike(self.frame(b.0)?.faces.get(b.1)?))
    }
}
