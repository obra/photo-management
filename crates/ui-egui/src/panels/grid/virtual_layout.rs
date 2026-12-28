//! Large-grid geometry: index sections, use f64 global offsets, and measure only bounded
//! local sections. Paint positions are translated relative to the viewport before f32 conversion.

use egui::Rect;
use lightcraft_catalog::{Catalog, DateRun, GroupBy, PhotoId, SortKey};
use std::sync::Arc;

use super::{GridLayout, GridStats, gallery_gap, shape_of};

/// One row cannot wrap across a virtual section boundary. 256 bounds the maximum
/// work on a new section even for a million-photo day or an undated list.
pub(super) const SECTION: usize = 256;
const RETAIN: usize = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct LayoutKey {
    pub generation: u64,
    pub width: u32,
    pub target: u32,
    pub square: bool,
    pub date: Option<SortKey>,
    pub by: GroupBy,
    pub inset: u32,
    pub style: super::GalleryStyle,
}

#[derive(Clone)]
pub(super) struct Measured {
    pub layout: GridLayout,
    pub runs: Vec<DateRun>,
}

struct Part {
    height: f64,
    measured: Option<Arc<Measured>>,
    used: u64,
}

/// One global prefix array, at most one entry per section, not per photo.
/// Measurement keeps only the most recently viewed geometry (heights remain exact).
pub(super) struct Sections {
    pub key: LayoutKey,
    pub ids: Arc<[PhotoId]>,
    parts: Vec<Part>,
    offsets: Vec<f64>,
    clock: u64,
}

impl Sections {
    pub fn new(key: LayoutKey, ids: Arc<[PhotoId]>) -> Self {
        let width = f32::from_bits(key.width).max(1.0) as f64;
        let target = f32::from_bits(key.target).max(1.0) as f64;
        let gap = f64::from(gallery_gap(key.square));
        let per_row = ((width + gap) / (target * if key.square { 1.0 } else { 1.5 } + gap)).floor().max(1.0);
        let parts = (0..ids.len())
            .step_by(SECTION)
            .map(|start| {
                let n = (ids.len() - start).min(SECTION);
                let rows = (n as f64 / per_row).ceil();
                let height = (rows * (target + gap + if key.square { 0.0 } else { f64::from(super::CAPTION_H) })
                    + if key.date.is_some() && key.by != GroupBy::None { 48.0 } else { 4.0 })
                .max(1.0);
                Part { height, measured: None, used: 0 }
            })
            .collect();
        let mut result = Self { key, ids, parts, offsets: Vec::new(), clock: 0 };
        result.reindex();
        result
    }

    fn reindex(&mut self) {
        self.offsets.clear();
        self.offsets.push(0.0);
        for p in &self.parts {
            self.offsets.push(self.offsets.last().copied().unwrap_or(0.0) + p.height);
        }
    }

    pub fn total(&self) -> f64 {
        self.offsets.last().copied().unwrap_or(0.0)
    }
    pub fn len(&self) -> usize {
        self.parts.len()
    }
    pub fn start(&self, section: usize) -> f64 {
        self.offsets.get(section).copied().unwrap_or(self.total())
    }
    pub fn at(&self, y: f64) -> usize {
        self.offsets.partition_point(|top| *top <= y).saturating_sub(1).min(self.parts.len().saturating_sub(1))
    }

    pub fn measure(&mut self, section: usize, cat: &Catalog, stats: &mut GridStats) -> Option<Arc<Measured>> {
        self.clock += 1;
        let p = self.parts.get_mut(section)?;
        p.used = self.clock;
        if let Some(m) = &p.measured {
            return Some(m.clone());
        }
        let from = section * SECTION;
        let ids = self.ids.get(from..(from + SECTION).min(self.ids.len()))?;
        let aspects: Vec<_> = ids.iter().map(|id| if self.key.square { 1.0 } else { shape_of(cat, *id) }).collect();
        let mut runs: Vec<DateRun> = Vec::new();
        if let Some(sort) = self.key.date.filter(|_| self.key.by != GroupBy::None) {
            let by = if self.key.by == GroupBy::Auto { GroupBy::Day } else { self.key.by };
            // Groups are local to this section. The UI calls them section counts, not
            // library-wide counts, even when a long day spans several sections.
            for (i, id) in ids.iter().copied().enumerate() {
                let key = cat.date_group(id, sort, by);
                if let Some(run) = runs.last_mut().filter(|run| run.key == key) {
                    run.count += 1;
                } else {
                    runs.push(DateRun { label: key.clone(), key, start: i, count: 1 });
                }
            }
        }
        let spans: Vec<_> = runs.iter().map(|r| (r.start, r.count)).collect();
        let measured = Arc::new(Measured {
            layout: super::layout_with_style(
                &aspects,
                &spans,
                f32::from_bits(self.key.width),
                f32::from_bits(self.key.target),
                self.key.square,
                f32::from_bits(self.key.inset),
                self.key.style,
            ),
            runs,
        });
        stats.photos_read += ids.len() as u64;
        let height = f64::from(measured.layout.height).max(1.0);
        let changed = p.height != height;
        p.height = height;
        p.measured = Some(measured.clone());
        if changed {
            self.reindex();
        }
        Some(measured)
    }

    pub fn trim(&mut self, first: usize, last: usize) {
        let mut cached: Vec<_> =
            self.parts.iter().enumerate().filter(|(i, p)| (*i < first || *i > last) && p.measured.is_some()).map(|(i, p)| (p.used, i)).collect();
        if cached.len() <= RETAIN {
            return;
        }
        cached.sort_unstable();
        let remove = cached.len() - RETAIN;
        for (_, i) in cached.into_iter().take(remove) {
            self.parts[i].measured = None;
        }
    }

    /// Paint a local rect with full point precision irrespective of its absolute f64 position.
    pub fn relative(&self, sec: usize, rect: Rect, scroll: f64) -> Rect {
        rect.translate(egui::vec2(0.0, (self.start(sec) - scroll) as f32))
    }

    /// Approximate index at an unmeasured global position; use actual row geometry
    /// once refined. Exact here means the current section geometry, not the whole rail.
    pub fn index_at(&self, y: f64) -> (usize, bool) {
        let s = self.at(y);
        let local = (y - self.start(s)).max(0.0);
        let start = s * SECTION;
        let n = (self.ids.len().saturating_sub(start)).min(SECTION);
        if let Some(m) = self.cached(s) {
            let i = m.layout.rows.partition_point(|r| f64::from(r.bottom) < local);
            let at = m.layout.rows.get(i).or_else(|| m.layout.rows.last()).map_or(0, |r| r.start);
            return (start + at, true);
        }
        let fraction = (local / (self.start(s + 1) - self.start(s)).max(1.0)).clamp(0.0, 0.999999);
        (start + (n as f64 * fraction) as usize, false)
    }

    pub fn offset_for_index(&self, index: usize) -> f64 {
        let s = (index / SECTION).min(self.parts.len().saturating_sub(1));
        if let Some(m) = self.cached(s)
            && let Some(r) = m.layout.cells.get(index % SECTION)
        {
            return self.start(s) + f64::from(r.top());
        }
        let n = (self.ids.len().saturating_sub(s * SECTION)).clamp(1, SECTION);
        self.start(s) + (self.start(s + 1) - self.start(s)) * ((index % SECTION) as f64 / n as f64)
    }

    pub fn cached(&self, section: usize) -> Option<&Measured> {
        self.parts.get(section)?.measured.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn section_refinement_keeps_anchor_offset_and_true_aspect() {
        let ids: Arc<[PhotoId]> = (1..=1024).map(PhotoId).collect::<Vec<_>>().into();
        let key = LayoutKey {
            generation: 1,
            width: 800.0f32.to_bits(),
            target: 180.0f32.to_bits(),
            square: false,
            date: None,
            by: GroupBy::None,
            inset: 4.0f32.to_bits(),
            style: super::super::GalleryStyle::Natural,
        };
        let mut sections = Sections::new(key, ids);
        let mut stats = GridStats::default();
        let m = sections.measure(2, &Catalog::new(), &mut stats).unwrap();
        let r = m.layout.cells[8];
        let pin = sections.start(2);
        let scroll = pin + f64::from(r.top()) - 13.0;
        let before = sections.relative(2, r, scroll);
        sections.measure(0, &Catalog::new(), &mut stats);
        let corrected = scroll + sections.start(2) - pin;
        let after = sections.relative(2, r, corrected);
        assert!((before.top() - after.top()).abs() < 0.001);
        assert!((r.width() / r.height() - 1.5).abs() < 0.001);
        assert_eq!(stats.photos_read, 512);
    }

    #[test]
    fn million_photo_offsets_preserve_single_point_motion_at_bottom() {
        let ids: Arc<[PhotoId]> = (1..=1_000_000).map(PhotoId).collect::<Vec<_>>().into();
        let key = LayoutKey {
            generation: 1,
            width: 800.0f32.to_bits(),
            target: 280.0f32.to_bits(),
            square: false,
            date: None,
            by: GroupBy::None,
            inset: 4.0f32.to_bits(),
            style: super::super::GalleryStyle::Natural,
        };
        let mut sections = Sections::new(key, ids);
        assert!(sections.total() > f64::from(1u32 << 24));
        let last = sections.len() - 1;
        let mut stats = GridStats::default();
        let m = sections.measure(last, &Catalog::new(), &mut stats).unwrap();
        let y = sections.total() - 100.0;
        let r = *m.layout.cells.last().unwrap();
        let a = sections.relative(last, r, y);
        let b = sections.relative(last, r, y + 1.0);
        assert_eq!(a.top() - b.top(), 1.0);
        assert!(stats.photos_read <= SECTION as u64);
        assert!(sections.len() < 4000);
    }
}
