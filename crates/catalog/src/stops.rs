//! The library's stops: which photos are one thing to look at (docs/design.md, *Stops*).
//!
//! [`lightcraft_cull::stops`] says what a stop is; here it is asked about the photos the library shows, with the facts the
//! columns have of them ([`crate::columns`]). The partition is made once and then kept up: what the ops since changed is
//! looked at again, and everything else stays as it was, so a flag costs nothing and a capture time what is around it.
//!
//! A photo whose capture time doesn't say the second is a stop of its own: a thousand scans dated `1987` are no burst.
//! A stack made by hand is one stop when at least two of its photos are in the library; with fewer there is nothing to
//! keep together, and the photo that is left goes where the clock puts it (a raw stacked with its own JPEG is such a one).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use lightcraft_cull::Key;
use lightcraft_cull::stops::{Hint, Shot, Stops, looks_alike, split};

use crate::columns::facts::bit;
use crate::columns::{self, Chunk, Columns, ROWS, TimeKey, in_library};
use crate::{Aspects, Catalog, MediaKind, Photo, PhotoId, Source, StackId};

const DAY_MS: i64 = 86_400_000;
// A missing serial is inferred only across the ordinary short camera burst gap.
const MAX_LANE_GAP_MS: i64 = 2_000;
const LANE_READS: Aspects = Aspects::CAPTURED.with(Aspects::FILE).with(Aspects::META).with(Aspects::PRESENCE);
/// No stack made by hand.
const NO_HAND: u32 = u32::MAX;

/// What of a photo decides its stop.
pub(crate) const READS: Aspects =
    Aspects::CAPTURED.with(Aspects::FILE).with(Aspects::META).with(Aspects::ANALYSIS).with(Aspects::PRESENCE).with(Aspects::STACK);

/// The stops last asked for.
#[derive(Default)]
pub(crate) struct Kept(Mutex<State>);

#[derive(Clone, Default)]
struct State {
    made: Option<Made>,
    /// The look-alike hashes, and the photos that got another one since the stops were made.
    hashes: Arc<HashMap<PhotoId, u64>>,
    hashed: Vec<PhotoId>,
    /// Counts up whenever the stops come out differently.
    generation: u64,
    /// Cheap input epoch for a detached consumer that must not compute the
    /// whole stop partition on the UI thread.
    look_revision: u64,
}

#[derive(Clone)]
struct Made {
    stops: Arc<Stops>,
    /// Of the columns whose numbers for folders and cameras these are made with.
    columns: u64,
    /// The catalog's when these were its stops.
    revision: u64,
    /// Temporary effective bodies, never written into a photo's metadata or the columns.
    lanes: Arc<Lanes>,
}

impl Clone for Kept {
    fn clone(&self) -> Self {
        Kept(Mutex::new(self.lock().clone()))
    }
}

impl Kept {
    fn lock(&self) -> MutexGuard<'_, State> {
        // (what a thread that panicked left has no stops, or whole ones)
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Capture times as the splitter counts them. Photos beside each other are mostly of one day.
#[derive(Default)]
struct Clock {
    day: u64,
    starts_at: i64,
}

impl Clock {
    /// Milliseconds on the camera's own clock, a part that isn't said as the first it can be; and whether it says all
    /// of them down to the second. `None`: no time.
    fn read(&mut self, key: TimeKey) -> Option<(i64, bool)> {
        if key <= 1 {
            return None;
        }
        let part = |at: u32, mask: u64| i64::try_from(key >> at & mask).unwrap_or(0);
        let day = columns::day_of(key);
        if day != self.day || self.day == 0 {
            let first = chrono::NaiveDate::from_ymd_opt(
                i32::try_from(key >> columns::YEAR_AT).ok()?,
                u32::try_from(part(columns::MONTH_AT, 0xF).max(1)).ok()?,
                1,
            )?;
            let days = (first - chrono::NaiveDate::default()).num_days() + (part(columns::DAY_AT, 0x1F) - 1).max(0);
            (self.day, self.starts_at) = (day, days * DAY_MS);
        }
        let of_day = |at, mask, ms: i64| (part(at, mask) - 1).max(0) * ms;
        let seconds = part(columns::SECOND_AT, 0x3F);
        // (the bits below the seconds hold tenths of a microsecond)
        let fraction = part(0, (1 << columns::SECOND_AT) - 1) / 10_000;
        let hours = of_day(columns::HOUR_AT, 0x1F, 3_600_000);
        let at = self.starts_at + hours + of_day(columns::MINUTE_AT, 0x3F, 60_000) + (seconds - 1).max(0) * 1000 + fraction;
        Some((at, seconds > 0))
    }
}

/// The last number in a file's name but for its extension: the camera's counter.
fn file_number(name: &str) -> Option<u32> {
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem).as_bytes();
    let end = stem.iter().rposition(u8::is_ascii_digit)? + 1;
    let start = stem.get(..end)?.iter().rposition(|b| !b.is_ascii_digit()).map_or(0, |i| i + 1);
    // (of a longer number, such as a time, the end)
    let digits = stem.get(start.max(end.saturating_sub(9))..end)?;
    Some(digits.iter().fold(0, |n, b| n * 10 + u32::from(b - b'0')))
}

/// A filename counter with its exact (case-insensitive) prefix, suffix and width.
/// Reject very long digit runs instead of treating their last nine digits as a camera's counter.
fn counter_pattern(name: &str) -> Option<(String, String, usize, u32)> {
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let bytes = stem.as_bytes();
    let end = bytes.iter().rposition(u8::is_ascii_digit)? + 1;
    let start = bytes[..end].iter().rposition(|b| !b.is_ascii_digit()).map_or(0, |at| at + 1);
    let width = end - start;
    if !(1..=9).contains(&width) || (start == 0 && end == stem.len()) {
        return None;
    }
    Some((stem[..start].to_lowercase(), stem[end..].to_lowercase(), width, stem[start..end].parse().ok()?))
}

/// Unlike the displayed clock, inference only uses a complete, valid capture timestamp.
/// The catalog has no persisted capture provenance yet: nonzero subseconds somewhere in
/// the connected sequence are required below as additional evidence against copied mtimes.
/// Retain the offset (if present) to abstain at a clock-basis discontinuity.
fn lane_clock(photo: &Photo) -> Option<(bool, Option<i32>)> {
    let time = photo.captured.as_deref()?.trim();
    let bytes = time.as_bytes();
    if bytes.len() < 19
        || !bytes[..19].iter().enumerate().all(|(i, b)| match i {
            4 | 7 => *b == b'-',
            10 => *b == b'T',
            13 | 16 => *b == b':',
            _ => b.is_ascii_digit(),
        })
    {
        return None;
    }
    if let Ok(clock) = chrono::DateTime::parse_from_rfc3339(time) {
        return Some((clock.timestamp_subsec_millis() > 0, Some(clock.offset().local_minus_utc())));
    }
    let clock = chrono::NaiveDateTime::parse_from_str(time, "%Y-%m-%dT%H:%M:%S%.f").ok()?;
    Some((clock.and_utc().timestamp_subsec_millis() > 0, None))
}

fn serial_missing(photo: &Photo) -> bool {
    !photo.meta.serial_number.trim().chars().any(|c| c != '0')
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct CameraModel {
    make: String,
    model: String,
}

impl CameraModel {
    fn new(photo: &Photo) -> Option<Self> {
        if photo.kind == MediaKind::Video || photo.meta.camera.trim().is_empty() {
            return None;
        }
        Some(Self { make: photo.meta.make.trim().to_lowercase(), model: photo.meta.camera.trim().to_lowercase() })
    }
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct CameraScope {
    folder: u32,
    model: CameraModel,
}

type ModelScope = (u32, String);

impl CameraScope {
    fn without_make(&self) -> ModelScope {
        (self.folder, self.model.model.clone())
    }

    fn new(photo: &Photo, shot: &Shot, model: CameraModel) -> Option<Self> {
        let Source::File { path } = &photo.source else { return None };
        let at = path.rfind(['/', '\\'])? + 1;
        if matches!(&path[at..], "" | "." | "..") {
            return None;
        }
        Some(Self { folder: shot.folder, model })
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct LanePattern {
    scope: CameraScope,
    prefix: String,
    suffix: String,
    width: usize,
}

struct LaneCandidate {
    pattern: LanePattern,
    key: PhotoId,
    at: i64,
    number: u32,
    body: Option<u32>,
    fractional: bool,
    offset: Option<i32>,
}

impl LaneCandidate {
    fn new(photo: &Photo, shot: &Shot) -> Option<Self> {
        if shot.clock_untrusted {
            return None;
        }
        let scope = CameraScope::new(photo, shot, CameraModel::new(photo)?)?;
        let clock = lane_clock(photo)?;
        Self::with_clock(photo, shot, scope, clock)
    }

    fn with_clock(photo: &Photo, shot: &Shot, scope: CameraScope, (fractional, offset): (bool, Option<i32>)) -> Option<Self> {
        let (prefix, suffix, width, number) = counter_pattern(&photo.file_name)?;
        Some(Self {
            pattern: LanePattern { scope, prefix, suffix, width },
            key: photo.id,
            at: shot.at_ms?,
            number,
            body: (!serial_missing(photo)).then_some(shot.body),
            fractional,
            offset,
        })
    }
}

/// Known actual-camera evidence independent of filenames.
#[derive(Default)]
struct KnownTimeline {
    samples: Vec<KnownSample>,
}

struct KnownSample {
    at: i64,
    body: u32,
    /// First following index with a different body, or len. Enables distinct
    /// body range checks without rescanning a dense interval for each filename pattern.
    same_until: usize,
}

#[derive(PartialEq, Eq)]
enum NearbyBodies {
    None,
    One(u32),
    Many,
}

impl KnownTimeline {
    fn push(&mut self, at: i64, body: u32) {
        self.samples.push(KnownSample { at, body, same_until: 0 });
    }

    fn finish(&mut self) {
        self.samples.sort_unstable_by_key(|sample| (sample.at, sample.body));
        let mut until = self.samples.len();
        for i in (0..self.samples.len()).rev() {
            if self.samples.get(i + 1).is_some_and(|next| next.body != self.samples[i].body) {
                until = i + 1;
            }
            self.samples[i].same_until = until;
        }
    }

    fn nearby(&self, start: i64, end: i64) -> NearbyBodies {
        let lo = self.samples.partition_point(|sample| sample.at < start);
        let hi = self.samples.partition_point(|sample| sample.at <= end);
        if lo >= hi {
            NearbyBodies::None
        } else if self.samples[lo].same_until < hi {
            NearbyBodies::Many
        } else {
            NearbyBodies::One(self.samples[lo].body)
        }
    }
}

#[derive(Default)]
struct LaneEvidence {
    timelines: BTreeMap<CameraScope, KnownTimeline>,
    /// Separate veto-only evidence for compatible absent make. Never use these
    /// broader keys to establish a positive filename/clock sequence.
    all_makes: BTreeMap<ModelScope, KnownTimeline>,
    unknown_make: BTreeMap<ModelScope, KnownTimeline>,
    /// The legacy body interner keys known serials without the make/model. Never
    /// extend a body whose serial names incompatible visible camera models.
    incompatible: HashSet<u32>,
}

impl LaneEvidence {
    fn nearby(&self, scope: &CameraScope, start: i64, end: i64) -> NearbyBodies {
        self.timelines.get(scope).map_or(NearbyBodies::None, |timeline| timeline.nearby(start, end))
    }

    /// Veto an otherwise-positive exact-pattern alias when nearby known
    /// photos of the same model leave the make ambiguous. A blank candidate
    /// make must account for every known make; a known candidate make only
    /// needs the otherwise excluded known rows whose make is blank.
    fn compatible_make_veto(&self, scope: &CameraScope, start: i64, end: i64, body: u32) -> bool {
        let index = if scope.model.make.is_empty() { &self.all_makes } else { &self.unknown_make };
        match index.get(&scope.without_make()).map_or(NearbyBodies::None, |timeline| timeline.nearby(start, end)) {
            NearbyBodies::None => false,
            NearbyBodies::One(other) => other != body,
            NearbyBodies::Many => true,
        }
    }
}

/// Index actual camera identities across all visible known rows. All valid clocks
/// in a relevant camera scope enter the time index, regardless of filename/counter.
/// Only rows with matching counter patterns enter positive sequence inference.
fn known_evidence(catalog: &Catalog, columns: &Columns, shots: &[Shot], missing: &[LaneCandidate]) -> (LaneEvidence, Vec<LaneCandidate>) {
    let patterns: BTreeSet<_> = missing.iter().map(|entry| &entry.pattern).collect();
    let scopes: BTreeSet<_> = missing.iter().map(|entry| &entry.pattern.scope).collect();
    // Allocate broader evidence only for model/folder keys of actual missing
    // serial candidates. Each clock can enter at most two extra timelines.
    let want_all: BTreeSet<_> = scopes.iter().filter(|scope| scope.model.make.is_empty()).map(|scope| scope.without_make()).collect();
    let want_blank: BTreeSet<_> = scopes.iter().filter(|scope| !scope.model.make.is_empty()).map(|scope| scope.without_make()).collect();
    let mut evidence = LaneEvidence::default();
    let mut models: HashMap<u32, CameraModel> = HashMap::new();
    let mut known = Vec::new();
    for shot in shots.iter().filter(|shot| columns.pools.body.get(shot.body).starts_with('#')) {
        let Some(photo) = catalog.photo(PhotoId(shot.key)) else { continue };
        let Some(model) = CameraModel::new(photo) else { continue };
        let first = models.entry(shot.body).or_insert_with(|| model.clone());
        if first.model != model.model || (!first.make.is_empty() && !model.make.is_empty() && first.make != model.make) {
            evidence.incompatible.insert(shot.body);
        } else if first.make.is_empty() {
            // Missing make says nothing. Retain an observed make so a later
            // incompatible nonempty make is still detected for the serial.
            first.make.clone_from(&model.make);
        }
        // Serial/model metadata remains collision evidence, but a filesystem
        // clock proves neither proximity nor a consecutive capture. Exclude
        // it before ALL exact and compatible-make time index inserts.
        if shot.clock_untrusted {
            continue;
        }
        let Some(scope) = CameraScope::new(photo, shot, model) else { continue };
        let model_scope = scope.without_make();
        let exact = scopes.contains(&scope);
        let all = want_all.contains(&model_scope);
        let blank = scope.model.make.is_empty() && want_blank.contains(&model_scope);
        if !(exact || all || blank) {
            continue;
        }
        let Some(at) = shot.at_ms else { continue };
        let Some(clock) = lane_clock(photo) else { continue };
        if all {
            evidence.all_makes.entry(model_scope.clone()).or_default().push(at, shot.body);
        }
        if blank {
            evidence.unknown_make.entry(model_scope).or_default().push(at, shot.body);
        }
        if !exact {
            continue;
        }
        evidence.timelines.entry(scope.clone()).or_default().push(at, shot.body);
        if let Some(candidate) = LaneCandidate::with_clock(photo, shot, scope, clock)
            && patterns.contains(&candidate.pattern)
        {
            known.push(candidate);
        }
    }
    evidence.timelines.values_mut().for_each(KnownTimeline::finish);
    evidence.all_makes.values_mut().for_each(KnownTimeline::finish);
    evidence.unknown_make.values_mut().for_each(KnownTimeline::finish);
    (evidence, known)
}

/// A purely derived override: a missing body may be attached to one observed camera,
/// or in an ambiguous local sequence isolated instead of forming a spurious third camera.
enum LaneBody {
    Inferred(u32),
    Isolated(u32),
}

#[derive(Default)]
struct Lanes {
    bodies: HashMap<PhotoId, LaneBody>,
    /// A currently visible missing-serial candidate, whether or not it has enough evidence.
    /// Later camera metadata may change this candidate's entire component.
    missing: bool,
}

impl Lanes {
    fn infer(catalog: &Catalog, columns: &Columns, shots: &[Shot]) -> Self {
        let candidate = |shot: &Shot| LaneCandidate::new(catalog.photo(PhotoId(shot.key))?, shot);
        // The overwhelmingly common no-candidate case does not allocate a sorted index of
        // the whole library. Look only at currently visible model-only lanes first.
        let missing: Vec<_> = shots.iter().filter(|shot| columns.pools.body.get(shot.body).starts_with('=')).filter_map(candidate).collect();
        if missing.is_empty() {
            return Self::default();
        }

        let (evidence, known) = known_evidence(catalog, columns, shots, &missing);
        let mut candidates = missing;
        candidates.extend(known);
        candidates.sort_unstable_by(|a, b| a.pattern.cmp(&b.pattern).then_with(|| (a.at, a.number, a.key).cmp(&(b.at, b.number, b.key))));

        let rules = catalog.settings.stop_rules();
        let gap = rules.gap_ms.clamp(0, MAX_LANE_GAP_MS);
        let mut lanes = Self { missing: true, ..Default::default() };
        // These temporary isolated bodies must not collide with any interned real body.
        // Rebuild them whenever camera/clock/file/presence evidence changes.
        let floor = columns.pools.body.len();
        let mut next_isolated = u32::MAX;
        for component in candidates.chunk_by(|a, b| a.pattern == b.pattern && b.at.saturating_sub(a.at) <= gap) {
            lanes.component(component, &rules, &evidence, floor, &mut next_isolated);
        }
        lanes
    }

    fn component(
        &mut self,
        component: &[LaneCandidate],
        rules: &lightcraft_cull::stops::Rules,
        evidence: &LaneEvidence,
        floor: usize,
        next_isolated: &mut u32,
    ) {
        let Some(first) = component.first() else { return };
        let Some(last) = component.last() else { return };
        let gap = rules.gap_ms.clamp(0, MAX_LANE_GAP_MS);
        let start = first.at.saturating_sub(gap);
        let end = last.at.saturating_add(gap);
        let nearby = evidence.nearby(&first.pattern.scope, start, end);
        if nearby == NearbyBodies::Many {
            // Different local serials make these missing identities ambiguous,
            // even when neither known filename is in this exact pattern.
            self.isolate(component, floor, next_isolated);
            return;
        }
        // A nearby actual camera alone is not positive evidence: its counter
        // must be in this exact component, not merely in the same folder.
        let Some(body) = component.iter().find_map(|entry| entry.body) else { return };
        if nearby != NearbyBodies::One(body) {
            return;
        }
        // Do not split a long or ambiguous component into chunks that could hide competing
        // evidence. Duplicate numbers, skipped counters, mixed clock offsets, and a missing
        // fractional clock witness all abstain; ordinary model-only grouping remains unchanged.
        if component.len() > rules.max_frames
            || last.at.saturating_sub(first.at) > rules.max_span_ms
            || !component.iter().any(|entry| entry.fractional)
            || !component.iter().all(|entry| entry.offset == first.offset)
            || !component.windows(2).all(|pair| pair[1].number == pair[0].number.saturating_add(1))
        {
            return;
        }
        // A collided serial interner lane or a nearby compatible absent-make
        // competitor cannot gain a missing member. These are extra vetoes
        // only if the sequence would otherwise qualify for an alias. Don't
        // split pre-existing model-only groups lacking positive evidence.
        if evidence.incompatible.contains(&body) || evidence.compatible_make_veto(&first.pattern.scope, start, end, body) {
            self.isolate(component, floor, next_isolated);
            return;
        }
        for entry in component.iter().filter(|entry| entry.body.is_none()) {
            self.bodies.insert(entry.key, LaneBody::Inferred(body));
        }
    }

    fn isolate(&mut self, component: &[LaneCandidate], floor: usize, next_isolated: &mut u32) {
        for entry in component.iter().filter(|entry| entry.body.is_none()) {
            if (*next_isolated as usize) < floor {
                break;
            }
            self.bodies.insert(entry.key, LaneBody::Isolated(*next_isolated));
            let Some(next) = next_isolated.checked_sub(1) else { break };
            *next_isolated = next;
        }
    }

    fn apply(&self, shot: &mut Shot) {
        // Keep a positively inferred camera identity on explicit Join and Break
        // rows so those hints affect the camera's actual adjacent frames. Isolation
        // is only an automatic abstention, not evidence of a different camera;
        // explicit hints there retain the ordinary underlying model lane. A
        // hand-made stack remains separate and its body is not overridden.
        if shot.hand.is_none() {
            match self.bodies.get(&PhotoId(shot.key)) {
                Some(LaneBody::Inferred(body)) => shot.body = *body,
                Some(LaneBody::Isolated(body)) if shot.hint == Hint::None => shot.body = *body,
                _ => {}
            }
        }
    }
}

impl Columns {
    /// The facts of the photo in row `i` of `chunk`; `None` when the library doesn't show it.
    fn shot(&self, clock: &mut Clock, chunk: &Chunk, i: usize, hand: Option<u32>) -> Option<Shot> {
        chunk.tags.get(i).filter(|tags| in_library(**tags))?;
        let bits = *chunk.facts.bits.get(i)?;
        let time = clock.read(*chunk.captured.get(i)?);
        let hint = match bits & (bit::BREAK | bit::JOIN) {
            0 if time.is_some_and(|(_, to_the_second)| !to_the_second) => Hint::Break,
            0 => Hint::None,
            bit::BREAK => Hint::Break,
            _ => Hint::Join,
        };
        Some(Shot {
            key: chunk.ids.get(i)?.0,
            at_ms: time.map(|(at, _)| at),
            clock_untrusted: bits & bit::CLOCK_UNTRUSTED != 0,
            recorded_offset_seconds: chunk.facts.recorded_offset_seconds(i),
            body: *chunk.body.get(i)?,
            folder: self.folders.first(*chunk.folder.get(i)?),
            number: columns::parts(chunk.text_of(i)).next().and_then(file_number),
            bias_thirds: (bits & bit::BIASED != 0).then_some((bits & bit::BIAS) as u8 as i8),
            hint,
            hand,
        })
    }
}

/// A stack's number for the splitter, which has them shorter.
fn hand(stack: StackId) -> u32 {
    u32::try_from(stack.0).unwrap_or(NO_HAND - 1)
}

impl Catalog {
    /// The library's stops, as it is now. The same `Arc` as long as they are the same.
    pub fn stops(&self) -> Arc<Stops> {
        self.stops_now().0
    }

    /// Counts up when the stops come out differently: what was made from them is still right while it stays.
    pub fn stops_generation(&self) -> u64 {
        self.stops_now().1
    }

    /// Changes when survey look-alike input changes, independently of catalog
    /// revision. Reading this does not work out or rebuild the stop partition.
    pub fn look_hash_revision(&self) -> u64 {
        self.kept.stops.lock().look_revision
    }

    /// Whether all supplied photographs have a currently loaded visual
    /// fingerprint. An absent fingerprint is not evidence of dissimilarity.
    pub fn has_look_hashes(&self, ids: impl IntoIterator<Item = PhotoId>) -> bool {
        let state = self.kept.stops.lock();
        ids.into_iter().all(|id| state.hashes.contains_key(&id))
    }

    /// The stop of a photo in [`Catalog::stops`]; `None` for a photo the library doesn't show.
    pub fn stop_of(&self, id: PhotoId) -> Option<usize> {
        self.stops().stop_of(id.0)
    }

    /// What the pictures look like: photos with alike hashes taken within minutes are one stop
    /// ([`lightcraft_cull::stops::looks_alike`]). Replaces all there were; [`Catalog::add_look_hashes`] adds some.
    pub fn set_look_hashes(&self, hashes: Arc<HashMap<PhotoId, u64>>) {
        let mut state = self.kept.stops.lock();
        if Arc::ptr_eq(&state.hashes, &hashes) {
            return;
        }
        state.look_revision = state.look_revision.wrapping_add(1);
        if state.made.is_some() {
            let old = state.hashes.clone();
            let gone = old.keys().filter(|id| !hashes.contains_key(id));
            let new = hashes.iter().filter(|(id, hash)| old.get(id) != Some(hash)).map(|(id, _)| id);
            state.hashed.extend(gone.chain(new));
        }
        state.hashes = hashes;
    }

    /// The hashes of a few more photos, or their new ones, as the pictures are read.
    pub fn add_look_hashes(&self, hashes: &[(PhotoId, u64)]) {
        let mut state = self.kept.stops.lock();
        let state = &mut *state;
        let known = Arc::make_mut(&mut state.hashes);
        let made = state.made.is_some();
        let mut changed = false;
        for (id, hash) in hashes {
            if known.insert(*id, *hash) != Some(*hash) {
                changed = true;
                if made {
                    state.hashed.push(*id);
                }
            }
        }
        if changed {
            state.look_revision = state.look_revision.wrapping_add(1);
        }
    }

    /// Drop a derived fingerprint without changing the catalog or history.
    pub fn remove_look_hash(&self, id: PhotoId) {
        let mut state = self.kept.stops.lock();
        if Arc::make_mut(&mut state.hashes).remove(&id).is_some() {
            state.hashed.push(id);
            state.look_revision = state.look_revision.wrapping_add(1);
        }
    }

    pub(crate) fn stops_now(&self) -> (Arc<Stops>, u64) {
        let columns = self.columns();
        let mut state = self.kept.stops.lock();
        let state = &mut *state;
        let hashed = std::mem::take(&mut state.hashed);
        let hashes = state.hashes.clone();
        let alike = |a: Key, b: Key| {
            let hash = |key| hashes.get(&PhotoId(key)).copied();
            Some(looks_alike(hash(a)?, hash(b)?))
        };
        let followed = state.made.take().and_then(|made| self.follow_stops(made, hashed, &alike));
        let (stops, changed, lanes) = followed.unwrap_or_else(|| {
            let (stops, lanes) = self.split_stops(&alike);
            (Arc::new(stops), true, Arc::new(lanes))
        });
        state.generation += u64::from(changed);
        state.made = Some(Made { stops: stops.clone(), columns: columns.generation, revision: self.revision, lanes });
        (stops, state.generation)
    }

    /// `made` after the ops since, and whether they came out differently. `None`: too much changed, or nobody knows what.
    fn follow_stops(&self, made: Made, hashed: Vec<PhotoId>, alike: &dyn Fn(Key, Key) -> Option<bool>) -> Option<(Arc<Stops>, bool, Arc<Lanes>)> {
        let columns = self.columns();
        if made.columns != columns.generation || *made.stops.rules() != self.settings.stop_rules() {
            return None;
        }
        // A freshly loaded catalog has a new revision range and no usable
        // history before it. An already derived partition for this very
        // revision does not need that history, provided neither its columns,
        // rules nor look inputs have changed. Even an odd stack snapshot is
        // deterministic until an actual input changes; keep the conservative
        // rebuild below for mutations.
        if made.revision == self.revision && hashed.is_empty() {
            return Some((made.stops, false, made.lanes));
        }
        if columns.odd_stacks {
            return None;
        }
        // Effective bodies depend on their neighbors. Until bounded component patching is
        // implemented, rebuild once on relevant edits only when an old or newly changed
        // visible missing-serial candidate exists. Look-only updates reuse the lane map.
        if made.revision != self.revision
            && self.photo_aspects_since(made.revision)?.any_of(LANE_READS)
            && (made.lanes.missing || self.new_lane_candidate(made.revision, columns)?)
        {
            return None;
        }
        let mut changed = self.photos_changed_since(made.revision, READS)?;
        changed.extend(hashed);
        if changed.is_empty() {
            return Some((made.stops, false, made.lanes));
        }
        // (whether a stack made by hand counts depends on how many of its photos are there)
        let stacks: std::collections::HashSet<StackId> = changed.iter().filter_map(|id| self.stack_id_of(*id)).collect();
        changed.extend(stacks.into_iter().filter_map(|id| self.stack(id)).flat_map(|s| s.photos.iter().copied()));
        if changed.len() > made.stops.photos() / 16 + 64 {
            return None;
        }
        let keys: Vec<Key> = changed.iter().map(|id| id.0).collect();
        let clock = std::cell::RefCell::new(Clock::default());
        let facts = |key: Key| {
            let id = PhotoId(key);
            let row = columns.row_of(id)?;
            let mut shot = columns.shot(&mut clock.borrow_mut(), columns.chunks.get(row / ROWS)?, row % ROWS, self.hand_of(id))?;
            made.lanes.apply(&mut shot);
            Some(shot)
        };
        let mut stops = made.stops;
        let patches = Arc::make_mut(&mut stops).replace(&keys, &facts, alike);
        Some((stops, !patches.is_empty(), made.lanes))
    }

    fn new_lane_candidate(&self, revision: u64, columns: &Columns) -> Option<bool> {
        let mut clock = Clock::default();
        let changed = self.photos_changed_since(revision, LANE_READS)?;
        Some(changed.into_iter().any(|id| {
            let Some(photo) = self.photo(id).filter(|photo| serial_missing(photo)) else { return false };
            let Some(row) = columns.row_of(id) else { return false };
            let Some(chunk) = columns.chunks.get(row / ROWS) else { return false };
            columns.shot(&mut clock, chunk, row % ROWS, None).is_some_and(|shot| LaneCandidate::new(photo, &shot).is_some())
        }))
    }

    /// The number of the hand-made stack that keeps `id` together with another photo the library shows.
    fn hand_of(&self, id: PhotoId) -> Option<u32> {
        let columns = self.columns();
        let stack = self.stack(self.stack_id_of(id)?)?;
        let shown = |id: &&PhotoId| columns.row_of(**id).is_some_and(|row| in_library(columns.tags_at(row)));
        (stack.photos.iter().filter(shown).take(2).count() == 2).then(|| hand(stack.id))
    }

    fn split_stops(&self, alike: &dyn Fn(Key, Key) -> Option<bool>) -> (Stops, Lanes) {
        let t = web_time::Instant::now();
        let columns = self.columns();
        let hands = self.hands();
        let at: Vec<usize> = (0..columns.chunks.len()).collect();
        let shots = columns::in_parts(&at, 8, |chunks| {
            let mut clock = Clock::default();
            let mut shots = Vec::with_capacity(chunks.len() * ROWS);
            for (at, chunk) in chunks.iter().filter_map(|at| Some((*at, columns.chunks.get(*at)?))) {
                shots.extend((0..chunk.len()).filter_map(|i| {
                    let hand = hands.get(at * ROWS + i).copied().filter(|hand| *hand != NO_HAND);
                    columns.shot(&mut clock, chunk, i, hand)
                }));
            }
            shots
        });
        let mut shots = shots.concat();
        let lanes = Lanes::infer(self, columns, &shots);
        for shot in &mut shots {
            lanes.apply(shot);
        }
        let stops = split(&shots, &self.settings.stop_rules(), alike);
        log::info!("catalog: {} stops of {} photos made in {:.1} ms", stops.len(), stops.photos(), t.elapsed().as_secs_f64() * 1e3);
        (stops, lanes)
    }

    /// [`Catalog::hand_of`] by row; empty when nothing is stacked by hand.
    fn hands(&self) -> Vec<u32> {
        if self.stacks.is_empty() {
            return Vec::new();
        }
        let columns = self.columns();
        let mut hands = vec![NO_HAND; columns.len()];
        // (a photo that a damaged catalog has in two stacks is in the first)
        for (id, stack) in &self.stacks {
            for row in stack.photos.iter().filter_map(|p| columns.row_of(*p)) {
                if let Some(at) = hands.get_mut(row).filter(|at| **at == NO_HAND) {
                    *at = hand(*id);
                }
            }
        }
        for (id, stack) in &self.stacks {
            let mut rows: Vec<usize> =
                stack.photos.iter().filter_map(|p| columns.row_of(*p)).filter(|row| hands.get(*row) == Some(&hand(*id))).collect();
            rows.sort_unstable();
            rows.dedup();
            if rows.iter().filter(|row| in_library(columns.tags_at(**row))).count() < 2 {
                rows.into_iter().filter_map(|row| hands.get_mut(row).map(|at| *at = NO_HAND)).count();
            }
        }
        hands
    }
}
