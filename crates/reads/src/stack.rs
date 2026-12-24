//! The frames of a stack ready to be compared with each other, from pixels or from what was stored.

use crate::align::Shift;
use crate::compare::{self, Delta, Region};
use crate::input::Rect;
use crate::measure::Frame;
use crate::smear::Softness;
use crate::stats::middle;
use crate::summary::{Summary, unpack};
use crate::track::{Album, Track, follow, prominent, rects, same_kind};
use crate::verdict::Reading;

/// Stored numbers are coarse and the frames are not lined up, so they must differ more to mean something.
const STORED_FLOOR: f32 = 0.12;
pub(crate) const STORED_FACE_FLOOR: f32 = 0.2;

pub(crate) struct Stack<'a> {
    summaries: Vec<Option<&'a Summary>>,
    pixels: Option<Vec<Option<&'a Frame>>>,
    /// Whether a frame has the size and source most others have.
    fits: Vec<bool>,
    /// From the first comparable frame to each.
    shifts: Vec<Option<Shift>>,
    middle: Option<usize>,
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
        let mut out = Self { shifts: vec![None; summaries.len()], summaries, pixels, fits, middle: None, tracks: Vec::new(), main };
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

    /// A frame from the middle of the stack that others can be compared with.
    pub fn middle(&self) -> Option<usize> {
        self.middle
    }

    pub fn frame(&self, i: usize) -> Option<&'a Frame> {
        self.pixels.as_ref()?.get(i).copied().flatten()
    }

    /// Finds how every frame lies against the middle one, going outwards so that a camera that follows its subject is followed too.
    fn line_up(&mut self) {
        let fitting: Vec<usize> = (0..self.len()).filter(|i| self.fits[*i]).collect();
        let Some(&middle) = fitting.get(fitting.len() / 2) else { return };
        self.middle = Some(middle);
        let Some(base) = self.frame(middle) else { return };
        self.shifts[middle] = Some(Shift::none(base.width as f32 / base.height.max(1) as f32));
        let at = fitting.len() / 2;
        for side in [fitting[at..].to_vec(), fitting[..=at].iter().rev().copied().collect()] {
            for step in side.windows(2) {
                let Some((near, frame)) = self.frame(step[0]).zip(self.frame(step[1])) else { continue };
                let direct = compare::align(base, frame);
                self.shifts[step[1]] = direct.or_else(|| Some(self.shifts[step[0]]?.then(&compare::align(near, frame)?)));
            }
        }
    }

    pub fn shift(&self, a: usize, b: usize) -> Option<Shift> {
        Some(self.shifts[a]?.back().then(&self.shifts[b]?))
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
            None => stored(self.summary(i)?, self.summary(j)?, &same),
        }
    }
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
    let elsewhere = share(1.0) && share(-1.0);
    let m = middle(&mut lead);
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
        let size = self.middle.and_then(|m| self.summaries[m]).map_or((1, 1), Summary::size);
        f32::from(size.0) / f32::from(size.1.max(1))
    }

    fn alike(&self, a: (usize, usize), b: (usize, usize)) -> Option<f32> {
        Some(self.frame(a.0)?.faces.get(a.1)?.alike(self.frame(b.0)?.faces.get(b.1)?))
    }
}
