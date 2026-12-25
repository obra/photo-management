//! Which face is which across the frames of a stack: by where it is once the frames lie on each other, how big it is, what it
//! looks like, and who it is when the caller knows. Two faces that could be swapped are left apart rather than guessed.

use crate::align::Shift;
use crate::face::Face;
use crate::input::Rect;
use crate::measure::Frame;
use crate::summary::Summary;

/// How far a face may have moved between two frames, in widths of the face, and how much further for every frame it was missing.
const REACH: f32 = 0.7;
const REACH_PER_GAP: f32 = 0.25;
const LONGEST_REACH: f32 = 1.5;
/// What every frame a face was missing adds to the cost of matching it: a track that has just been seen goes first.
const GAP: f32 = 0.2;
/// Largest ratio of sizes.
const SIZES: f32 = 1.6;
/// How much better the best match must be than the next.
const CLEAR: f32 = 0.18;
/// A face this much smaller in area than the largest one is somebody in the background, unless it is large by itself.
const BACKGROUND: f32 = 0.2;
const LARGE: f32 = 0.05;

/// Whether two photos can be compared at all.
pub(crate) fn same_kind(a: &Summary, b: &Summary) -> bool {
    a.version == b.version && a.size == b.size && a.source == b.source
}

/// Whether each face belongs to somebody the photo is of, by its size against the largest.
pub(crate) fn prominent(faces: &[Rect]) -> Vec<bool> {
    let largest = faces.iter().map(Rect::area).fold(0.0, f32::max);
    faces.iter().map(|r| r.area() > 0.0 && (r.area() >= largest * BACKGROUND || r.area() >= LARGE)).collect()
}

/// One face seen in one frame, in the coordinates all frames share.
#[derive(Clone, Copy)]
struct Seen {
    x: f32,
    y: f32,
    size: f32,
    who: Option<u64>,
    frame: usize,
    index: usize,
}

/// A face followed across the frames: where it is among each frame's faces.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Track {
    pub faces: Vec<Option<usize>>,
}

/// What tracking needs to know of a stack.
pub(crate) trait Album {
    fn frames(&self) -> usize;
    fn faces(&self, frame: usize) -> Vec<(Rect, Option<u64>)>;
    /// From this frame back to the coordinates all frames share, and the width of the picture over its height.
    fn back(&self, frame: usize) -> Option<Shift>;
    fn aspect(&self) -> f32;
    /// How alike two faces look, -1..1, when the pixels are at hand.
    fn alike(&self, a: (usize, usize), b: (usize, usize)) -> Option<f32>;
}

pub(crate) fn follow(album: &impl Album) -> Vec<Track> {
    let mut last: Vec<Seen> = Vec::new();
    let mut tracks: Vec<Track> = Vec::new();
    for frame in 0..album.frames() {
        let seen = place(album, frame);
        let mut taken = vec![None; seen.len()];
        for (track, face) in matches(album, &last, &seen) {
            taken[face] = Some(track);
        }
        for (s, track) in seen.iter().zip(taken) {
            let track = track.unwrap_or_else(|| {
                tracks.push(Track { faces: vec![None; album.frames()] });
                last.push(*s);
                tracks.len() - 1
            });
            tracks[track].faces[frame] = Some(s.index);
            last[track] = *s;
        }
    }
    tracks
}

fn place(album: &impl Album, frame: usize) -> Vec<Seen> {
    let back = album.back(frame);
    album
        .faces(frame)
        .into_iter()
        .enumerate()
        .filter(|(_, (r, _))| r.area() > 0.0)
        .map(|(index, (r, who))| {
            let r = back.map_or(r, |s| s.map_rect(&r));
            let (x, y) = r.center();
            Seen { x: x * album.aspect(), y, size: (r.width() * album.aspect()).max(1e-4), who, frame, index }
        })
        .collect()
}

/// Pairs of (track, face), nearest first, each used once.
fn matches(album: &impl Album, last: &[Seen], seen: &[Seen]) -> Vec<(usize, usize)> {
    let mut costs: Vec<(f32, usize, usize)> = Vec::new();
    for (t, a) in last.iter().enumerate() {
        for (f, b) in seen.iter().enumerate() {
            if let Some(c) = cost(album, a, b) {
                costs.push((c, t, f));
            }
        }
    }
    costs.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: Vec<(usize, usize)> = Vec::new();
    let (mut tracks, mut faces) = (vec![false; last.len()], vec![false; seen.len()]);
    for &(c, t, f) in &costs {
        if tracks[t] || faces[f] {
            continue;
        }
        (tracks[t], faces[f]) = (true, true);
        let rival = costs.iter().any(|&(d, t2, f2)| {
            let shares = (t2 == t) != (f2 == f);
            let free = if t2 == t { !faces[f2] } else { !tracks[t2] };
            shares && free && d < c + CLEAR
        });
        if !rival {
            out.push((t, f));
        }
    }
    out
}

fn cost(album: &impl Album, a: &Seen, b: &Seen) -> Option<f32> {
    let named = match (a.who, b.who) {
        (Some(p), Some(q)) if p != q => return None,
        (Some(_), Some(_)) => true,
        _ => false,
    };
    if named {
        return Some(-1.0);
    }
    if a.size.max(b.size) / a.size.min(b.size) > SIZES {
        return None;
    }
    let far = (a.x - b.x).hypot(a.y - b.y) / ((a.size + b.size) / 2.0);
    let gap = b.frame.abs_diff(a.frame).saturating_sub(1) as f32;
    let alike = album.alike((a.frame, a.index), (b.frame, b.index)).unwrap_or(1.0);
    (far <= (REACH + REACH_PER_GAP * gap).min(LONGEST_REACH)).then_some(far + 0.6 * (1.0 - alike) + GAP * gap)
}

struct Two<'a>([&'a Frame; 2], Option<Shift>);

impl Album for Two<'_> {
    fn frames(&self) -> usize {
        2
    }

    fn faces(&self, frame: usize) -> Vec<(Rect, Option<u64>)> {
        rects(&self.0[frame].faces)
    }

    fn back(&self, frame: usize) -> Option<Shift> {
        if frame == 0 { None } else { self.1 }
    }

    fn aspect(&self) -> f32 {
        self.0[0].width as f32 / self.0[0].height.max(1) as f32
    }

    fn alike(&self, a: (usize, usize), b: (usize, usize)) -> Option<f32> {
        Some(self.0[a.0].faces.get(a.1)?.alike(self.0[b.0].faces.get(b.1)?))
    }
}

pub(crate) fn rects(faces: &[Face]) -> Vec<(Rect, Option<u64>)> {
    faces.iter().map(|f| (f.rect, f.who)).collect()
}

/// The prominent faces two frames have in common.
pub(crate) fn between(a: &Frame, b: &Frame, shift: Option<&Shift>) -> Vec<(usize, usize)> {
    let main = |f: &Frame| prominent(&f.faces.iter().map(|x| x.rect).collect::<Vec<_>>());
    let (pa, pb) = (main(a), main(b));
    let tracks = follow(&Two([a, b], shift.map(Shift::back)));
    let both = tracks.iter().filter_map(|t| t.faces[0].zip(t.faces[1]));
    both.filter(|(i, j)| pa[*i] || pb[*j]).collect()
}
