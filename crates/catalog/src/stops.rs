//! The library's stops: which photos are one thing to look at (docs/design.md, *Stops*).
//!
//! [`lightcraft_cull::stops`] says what a stop is; here it is asked about the photos the library shows, with the facts the
//! columns have of them ([`crate::columns`]). The partition is made once and then kept up: what the ops since changed is
//! looked at again, and everything else stays as it was, so a flag costs nothing and a capture time what is around it.
//!
//! A photo whose capture time doesn't say the second is a stop of its own: a thousand scans dated `1987` are no burst.
//! A stack made by hand is one stop when at least two of its photos are in the library; with fewer there is nothing to
//! keep together, and the photo that is left goes where the clock puts it (a raw stacked with its own JPEG is such a one).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use lightcraft_cull::Key;
use lightcraft_cull::stops::{Hint, Shot, Stops, looks_alike, split};

use crate::columns::facts::bit;
use crate::columns::{self, Chunk, Columns, ROWS, TimeKey, in_library};
use crate::{Aspects, Catalog, PhotoId, StackId};

const DAY_MS: i64 = 86_400_000;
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
        let (stops, changed) = followed.unwrap_or_else(|| (Arc::new(self.split_stops(&alike)), true));
        state.generation += u64::from(changed);
        state.made = Some(Made { stops: stops.clone(), columns: columns.generation, revision: self.revision });
        (stops, state.generation)
    }

    /// `made` after the ops since, and whether they came out differently. `None`: too much changed, or nobody knows what.
    fn follow_stops(&self, made: Made, hashed: Vec<PhotoId>, alike: &dyn Fn(Key, Key) -> Option<bool>) -> Option<(Arc<Stops>, bool)> {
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
            return Some((made.stops, false));
        }
        if columns.odd_stacks {
            return None;
        }
        let mut changed = self.photos_changed_since(made.revision, READS)?;
        changed.extend(hashed);
        if changed.is_empty() {
            return Some((made.stops, false));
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
            columns.shot(&mut clock.borrow_mut(), columns.chunks.get(row / ROWS)?, row % ROWS, self.hand_of(id))
        };
        let mut stops = made.stops;
        let patches = Arc::make_mut(&mut stops).replace(&keys, &facts, alike);
        Some((stops, !patches.is_empty()))
    }

    /// The number of the hand-made stack that keeps `id` together with another photo the library shows.
    fn hand_of(&self, id: PhotoId) -> Option<u32> {
        let columns = self.columns();
        let stack = self.stack(self.stack_id_of(id)?)?;
        let shown = |id: &&PhotoId| columns.row_of(**id).is_some_and(|row| in_library(columns.tags_at(row)));
        (stack.photos.iter().filter(shown).take(2).count() == 2).then(|| hand(stack.id))
    }

    fn split_stops(&self, alike: &dyn Fn(Key, Key) -> Option<bool>) -> Stops {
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
        let stops = split(&shots.concat(), &self.settings.stop_rules(), alike);
        log::info!("catalog: {} stops of {} photos made in {:.1} ms", stops.len(), stops.photos(), t.elapsed().as_secs_f64() * 1e3);
        stops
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
