//! The engine's culling run. The catalog is the only owner of decisions;
//! the run retains membership, navigation and what the user has seen.

use lightcraft_catalog::{Aspects, Catalog, Flag, Op, PhotoId};
use lightcraft_cull::run::{Commit, Mark, Moved, Run};
use lightcraft_cull::stops::Stops;
use lightcraft_cull::taste::{Lesson, Traits};
use std::sync::Arc;

use crate::{Result, Session};

pub const DIR: &str = "cull-runs";
#[cfg(not(target_arch = "wasm32"))]
mod persistence;

#[derive(Debug)]
pub struct CullRun {
    pub serial: u64,
    pub name: String,
    pub(crate) run: Run,
    frozen: Arc<Stops>,
    pub(crate) revision: u64,
    pub(crate) plain: bool,
    pub(crate) source: String,
    pub(crate) board: Option<lightcraft_cull::board::Board>,
    entered: web_time::Instant,
    taste_input: Option<TasteInput>,
    #[cfg(not(target_arch = "wasm32"))]
    writer: Option<persistence::Writer>,
}

#[derive(Clone, Debug)]
pub(crate) struct CursorSwap {
    pub serial: u64,
    pub before: Option<u64>,
    pub after: Option<u64>,
    lesson: Option<(u64, Lesson)>,
    learn_again: bool,
    partition: Option<(Arc<Stops>, Arc<Stops>)>,
}

#[derive(Debug)]
struct TasteInput {
    frames: Vec<PhotoId>,
    traits: Vec<Traits>,
    tied: Vec<usize>,
    led: bool,
}

pub(crate) fn mark(catalog: &Catalog, key: u64) -> Mark {
    match catalog.photo(PhotoId(key)).map(|p| p.flag) {
        Some(Flag::Pick) => Mark::Pick,
        Some(Flag::Reject) => Mark::Reject,
        _ => Mark::None,
    }
}

pub(crate) fn flag(mark: Mark) -> Flag {
    match mark {
        Mark::None => Flag::None,
        Mark::Pick => Flag::Pick,
        Mark::Reject => Flag::Reject,
    }
}

/// Make an explicit user's decision, including the companion when pairing is
/// enabled. Deduplicate so a gesture remains one batch even in a large selection.
pub(crate) fn flag_ops(catalog: &Catalog, marks: impl IntoIterator<Item = (u64, Mark)>) -> Vec<Op> {
    let mut touched = std::collections::BTreeSet::new();
    marks
        .into_iter()
        .flat_map(|(key, mark)| targets(catalog, key).into_iter().map(move |id| (id, flag(mark))))
        .filter_map(|(id, flag)| {
            let p = catalog.photo(id)?;
            (p.in_library() && p.flag != flag && touched.insert(id)).then_some(Op::SetFlag { id, flag })
        })
        .collect()
}

pub(crate) fn targets(catalog: &Catalog, key: u64) -> Vec<PhotoId> {
    let lead = catalog.shown_for(PhotoId(key));
    std::iter::once(lead).chain(catalog.companions(lead).iter().copied()).collect()
}

impl CullRun {
    pub fn run(&self) -> &Run {
        &self.run
    }

    pub fn save_problem(&self) -> Option<String> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.writer.as_ref().and_then(persistence::Writer::problem)
        }
        #[cfg(target_arch = "wasm32")]
        {
            None
        }
    }

    pub fn staged(&self) -> Option<u64> {
        self.run.staged().filter(|key| self.run.shows(*key))
    }

    pub fn plan(&self) -> Option<Commit> {
        self.staged()?;
        self.run.plan_commit()
    }

    fn set_partition(&mut self, stops: Arc<Stops>, catalog: &Catalog) {
        self.run.restack((*stops).clone());
        self.run.drop_photos(&|key| !catalog.photo(PhotoId(key)).is_some_and(|p| p.in_library()));
        self.frozen = stops;
        self.board = None;
        self.taste_input = None;
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(writer) = &self.writer {
            writer.repartition(self.frozen.freeze());
        }
    }

    pub(crate) fn sync(&mut self, catalog: &Catalog) {
        if self.revision == catalog.revision {
            return;
        }
        let changed = catalog.photos_changed_since(self.revision, Aspects::FLAG.with(Aspects::PRESENCE));
        let keys: Vec<u64> = changed.map_or_else(|| self.frozen.all().to_vec(), |ids| ids.into_iter().map(|id| id.0).collect());
        let gone: std::collections::HashSet<u64> = keys
            .iter()
            .copied()
            .filter(|key| self.run.stops().position(*key).is_some() && !catalog.photo(PhotoId(*key)).is_some_and(|p| p.in_library()))
            .collect();
        let came_back = keys.iter().any(|key| {
            self.frozen.position(*key).is_some()
                && self.run.stops().position(*key).is_none()
                && catalog.photo(PhotoId(*key)).is_some_and(|photo| photo.in_library())
        });
        if came_back {
            self.run.restack((*self.frozen).clone());
            self.run.drop_photos(&|key| !catalog.photo(PhotoId(key)).is_some_and(|photo| photo.in_library()));
            self.board = None;
        } else if !gone.is_empty() {
            self.run.drop_photos(&|key| gone.contains(&key));
            self.board = None;
        }
        self.run.sync(&keys, |key| mark(catalog, key));
        self.revision = catalog.revision;
        if let Some(board) = &mut self.board {
            board.refresh(&self.run);
        }
    }
}

impl Session {
    pub(crate) fn sync_cull(&mut self) {
        if let Some(run) = &mut self.cull_run {
            run.sync(&self.catalog);
        }
    }

    pub(crate) fn cull_cursor(&self) -> Option<(u64, Option<u64>)> {
        self.cull_run.as_ref().map(|r| (r.serial, r.run.staged()))
    }

    pub(crate) fn remember_cull_cursor(&mut self, before: Option<(u64, Option<u64>)>, changed: bool) {
        if !changed {
            return;
        }
        let Some((serial, before)) = before else { return };
        let Some((now, after)) = self.cull_cursor() else { return };
        if serial == now
            && let Some(entry) = self.undo.last_mut()
        {
            entry.cull_cursor = Some(CursorSwap { serial, before, after, lesson: None, learn_again: false, partition: None });
        }
    }

    pub(crate) fn put_back_cull_cursor(&mut self, cursor: Option<CursorSwap>) -> Option<CursorSwap> {
        self.sync_cull();
        let cursor = cursor?;
        if let Some(r) = &mut self.cull_run
            && r.serial == cursor.serial
        {
            if let Some((before, _)) = &cursor.partition {
                r.set_partition(Arc::clone(before), &self.catalog);
            }
            if let Some(key) = cursor.before {
                r.run.go_to(key);
            }
        }
        if let Some((id, lesson)) = &cursor.lesson {
            if cursor.learn_again {
                self.cull_taste.committed(*id, lesson.clone());
            } else {
                self.cull_taste.take_back(*id);
            }
        }
        Some(CursorSwap {
            serial: cursor.serial,
            before: cursor.after,
            after: cursor.before,
            lesson: cursor.lesson,
            learn_again: !cursor.learn_again,
            partition: cursor.partition.map(|(before, after)| (after, before)),
        })
    }

    /// Create a new run, or resume its frozen membership when called for the same source.
    pub fn start_cull(&mut self, ids: &[PhotoId], name: String, source: String, restart: bool) -> Result<()> {
        if !restart && self.cull_run.as_ref().is_some_and(|run| run.source == source) {
            return Ok(());
        }
        let keys: Vec<u64> = ids.iter().map(|id| self.catalog.shown_for(*id).0).collect();
        let stops = self.catalog.stops().restrict_to(&keys);
        if self.xmp.auto_write {
            self.catalog.warm_sidecar_stems();
        }
        self.start_cull_stops(stops, name, source, restart)
    }

    pub(crate) fn start_cull_stops(&mut self, stops: lightcraft_cull::stops::Stops, name: String, source: String, restart: bool) -> Result<()> {
        if !restart && self.cull_run.as_ref().is_some_and(|run| run.source == source) {
            return Ok(());
        }
        self.flush_cull()?;
        let time = web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).map_or(0, |t| t.as_micros().min(u128::from(u64::MAX)) as u64);
        self.cull_serial = self.cull_serial.saturating_add(1).max(time);
        let mut run = CullRun {
            serial: self.cull_serial,
            name,
            source,
            frozen: Arc::new(stops.clone()),
            run: Run::new(stops, |key| mark(&self.catalog, key)),
            revision: self.catalog.revision,
            plain: false,
            board: None,
            entered: web_time::Instant::now(),
            taste_input: None,
            #[cfg(not(target_arch = "wasm32"))]
            writer: None,
        };
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(lib) = self.library.as_ref().filter(|lib| lib.on_disk) {
            let membership = persistence::Membership {
                serial: run.serial,
                name: run.name.clone(),
                source: run.source.clone(),
                partition: run.run.stops().freeze(),
            };
            let mut position = run.run.save_position();
            position.seen = run.run.staged().into_iter().collect();
            let checkpoint =
                persistence::Checkpoint { serial: run.serial, position, plain: false, pace: self.cull_pace.clone(), taste: self.cull_taste.clone() };
            run.writer = Some(
                persistence::Writer::start(&lib.dir, membership, checkpoint, true)
                    .map_err(|e| crate::EngineError::Other(format!("cannot start saving cull run: {e}")))?,
            );
        }
        run.run.drain_state_changes();
        self.cull_run = Some(run);
        Ok(())
    }

    /// Restore only current library members; a lost metadata file cannot change a flag.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn restore_cull(&mut self) {
        let Some(lib) = self.library.as_ref().filter(|lib| lib.on_disk) else { return };
        let restored = persistence::load(&lib.dir);
        let (membership, checkpoint) = match restored {
            Ok(Some(saved)) => saved,
            Ok(None) => return,
            Err(e) => {
                log::warn!("cull run could not be resumed: {e}");
                return;
            }
        };
        self.cull_serial = self.cull_serial.max(membership.serial);
        let Some(stops) = membership.partition.clone().into_stops() else {
            log::warn!("cull run is damaged; refusing its partition");
            return;
        };
        let frozen = Arc::new(stops.clone());
        let mut run = Run::restore(stops, &checkpoint.position, |key| mark(&self.catalog, key));
        run.drop_photos(&|key| !self.catalog.photo(PhotoId(key)).is_some_and(|photo| photo.in_library()));
        let serial = membership.serial;
        let name = membership.name.clone();
        let source = membership.source.clone();
        let plain = checkpoint.plain;
        self.cull_pace = checkpoint.pace.clone();
        self.cull_taste = checkpoint.taste.clone();
        let writer = match persistence::Writer::start(&lib.dir, membership, checkpoint, false) {
            Ok(writer) => Some(writer),
            Err(e) => {
                log::warn!("cull run cannot be saved: {e}");
                None
            }
        };
        self.cull_run = Some(CullRun {
            serial,
            name,
            source,
            run,
            frozen,
            revision: self.catalog.revision,
            plain,
            writer,
            board: None,
            entered: web_time::Instant::now(),
            taste_input: None,
        });
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn restore_cull(&mut self) {}

    pub(crate) fn queue_cull(&mut self) {
        let Some(cull) = &mut self.cull_run else { return };
        let states = cull.run.drain_state_changes();
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(writer) = &cull.writer {
            writer.update(cull.run.save_position(), cull.plain, states, self.cull_pace.clone(), self.cull_taste.clone());
        }
        #[cfg(target_arch = "wasm32")]
        let _ = states;
    }

    pub(crate) fn flush_cull(&mut self) -> Result<()> {
        self.cull_taste.settle();
        self.queue_cull();
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(writer) = self.cull_run.as_ref().and_then(|cull| cull.writer.as_ref()) {
            writer.flush().map_err(|e| crate::EngineError::Other(format!("cull run place not saved: {e}")))?;
        }
        Ok(())
    }

    /// Skipped photos in the open run, not necessarily the current grid source.
    pub fn cull_skipped(&self) -> Option<usize> {
        self.cull_run.as_ref().map(|cull| cull.run.counts().skipped)
    }

    pub fn cull_warm(&self, stops_ahead: usize) -> Vec<PhotoId> {
        self.cull_run.as_ref().map_or_else(Vec::new, |cull| cull.run.warm(stops_ahead).into_iter().map(PhotoId).collect())
    }

    /// Recommendations are about a frozen stop, never a reason to write a decision.
    pub fn cull_recommend(&mut self, first: PhotoId, best: Option<PhotoId>) {
        if let Some(cull) = &mut self.cull_run
            && !cull.plain
            && let Some(stop) = cull.run.stops().stop_of(first.0)
            && cull.run.stops().first(stop) == Some(first.0)
        {
            let best = best.filter(|id| cull.run.stops().frames(stop).contains(&id.0));
            cull.run.set_best(stop as u32, best.map(|id| id.0));
        }
    }

    /// The survey supplies facts already measured, in the frozen stop order.
    /// Taste can break a tie only after its own validation; never clear verdicts.
    pub fn cull_taste_inputs(&mut self, first: PhotoId, frames: &[PhotoId], traits: Vec<Traits>, tied: Vec<usize>) -> Option<PhotoId> {
        let cull = self.cull_run.as_mut()?;
        let stop = cull.run.stops().stop_of(first.0)?;
        if cull.run.stops().first(stop) != Some(first.0)
            || frames.len() != traits.len()
            || cull.run.stops().frames(stop).iter().copied().ne(frames.iter().map(|id| id.0))
            || cull.run.stops().why(stop) == lightcraft_cull::stops::Why::Bracket
            || tied.is_empty()
            || tied.iter().any(|i| *i >= frames.len())
        {
            return None;
        }
        let named = if cull.plain || tied.len() < 2 { None } else { self.cull_taste.name(&traits, &tied) };
        let best = named.as_ref().and_then(|n| frames.get(n.frame)).copied();
        if cull.run.place().stop as usize == stop {
            cull.taste_input = Some(TasteInput { frames: frames.to_vec(), traits, tied, led: best.is_some() });
        }
        best
    }

    pub(crate) fn cull_lesson(&self, plan: &Commit) -> Option<Lesson> {
        let cull = self.cull_run.as_ref()?;
        let input = cull.taste_input.as_ref()?;
        let run = cull.run();
        if run.stops().why(plan.stop as usize) == lightcraft_cull::stops::Why::Bracket
            || run.stops().frames(plan.stop as usize).iter().copied().ne(input.frames.iter().map(|id| id.0))
        {
            return None;
        }
        let shown: Vec<usize> = input.frames.iter().enumerate().filter(|(_, id)| run.shows(id.0)).map(|(i, _)| i).collect();
        let kept = shown
            .iter()
            .enumerate()
            .filter(|(_, i)| {
                let key = input.frames[**i].0;
                key == plan.keep || plan.also_kept.contains(&key)
            })
            .map(|(i, _)| i)
            .collect();
        let tied = shown.iter().enumerate().filter(|(_, i)| input.tied.contains(i)).map(|(i, _)| i).collect();
        let only_one_seen = shown.iter().filter(|i| run.is_seen(input.frames[**i].0)).count() < 2;
        Some(Lesson { frames: shown.iter().map(|i| input.traits[*i]).collect(), kept, tied, led: input.led, only_one_seen })
    }

    pub(crate) fn cull_learn(&mut self, lesson: Option<Lesson>, changed: bool) {
        let Some(lesson) = lesson.filter(|_| changed) else { return };
        let id = self.commits();
        self.cull_taste.committed(id, lesson.clone());
        if let Some(cursor) = self.undo.last_mut().and_then(|entry| entry.cull_cursor.as_mut()) {
            cursor.lesson = Some((id, lesson));
        }
    }

    pub(crate) fn cull_restack(&mut self) {
        let Some(cull) = &mut self.cull_run else { return };
        let before = Arc::clone(&cull.frozen);
        let after = Arc::new(self.catalog.stops().restrict_to(before.all()));
        cull.set_partition(Arc::clone(&after), &self.catalog);
        if let Some(cursor) = self.undo.last_mut().and_then(|entry| entry.cull_cursor.as_mut()) {
            cursor.partition = Some((before, after));
        }
    }

    pub(crate) fn cull_flags(&mut self, marks: impl IntoIterator<Item = (u64, Mark)>, label: &str) -> Result<bool> {
        let ops = flag_ops(&self.catalog, marks);
        if ops.is_empty() {
            return Ok(false);
        }
        self.commit(label, Op::Batch { ops })?;
        Ok(true)
    }

    pub(crate) fn cull_paced(&mut self, before: u32, finished: bool, frames: usize) {
        if let Some(cull) = &mut self.cull_run {
            if finished || cull.run.place().stop != before {
                self.cull_pace.stop_done(frames, cull.entered.elapsed().as_secs_f64());
                cull.entered = web_time::Instant::now();
            }
        }
    }

    pub(crate) fn cull_moved(&mut self, f: impl FnOnce(&mut Run) -> Moved) -> Option<Moved> {
        self.sync_cull();
        self.cull_run.as_mut().map(|r| {
            let stop = r.run.place().stop;
            let moved = f(&mut r.run);
            if r.run.place().stop != stop {
                r.entered = web_time::Instant::now();
            }
            moved
        })
    }
}
