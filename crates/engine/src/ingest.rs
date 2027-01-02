//! Adding an archive in place: folders with a million photos on drives that are slow, asleep or half broken become part of
//! the library without a copy of a file being made, over hours, and without losing count.
//!
//! - **Finding** ([`plan`]): one walk for each drive, over [`crate::walk::stream`], with no limit on how much there is.
//! - **Reading** ([`lanes`], [`disk`]): every drive has readers of its own, as many as it bears. A photo's header is read,
//!   not the photo ([`crate::files::probe_header`]); a file the library knows costs one question to the drive. A read that
//!   never returns holds up nobody.
//! - **Adding** ([`run`]): the session takes in what was read when it is asked to ([`pump`], every few frames) and adds it in
//!   large lots, as the app's own bookkeeping. The whole import is one step of the history ([`undo`]).
//! - **Accounting** ([`ledger`]): every photo found was added, was there already or was refused, each with its reason, in a
//!   record beside the library. An import that is cut short goes on from it.
//! - **Reading whole files** comes later and elsewhere ([`hashing`]).
//!
//! A photo added this way is known by its quick hash ([`crate::files::quick_hash`]) from then on, whatever is learned
//! about it later ([`crate::media::content_key`]).

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::{EngineError, Result, Session};

pub mod disk;
pub mod hashing;
mod lanes;
pub mod ledger;
mod plan;
mod report;
mod run;
pub(crate) mod undo;
pub mod volume;

#[cfg(test)]
mod tests;

pub use lanes::Reading;
pub use report::Format;

use ledger::{Asked, Ledger, Shelf, Status};
use run::{Run, Setup};

/// Views show new photos this often while an import is under way.
const SHOW_EVERY: Duration = Duration::from_millis(500);

/// The changes to the library that are an import's alone: a view may show them a moment later.
#[derive(Debug, Default)]
pub(crate) struct Arrivals {
    /// The revisions between which nothing else changed.
    between: Option<(u64, u64)>,
    /// When a view last had to be worked out while photos arrived.
    shown: Option<Instant>,
}

impl Arrivals {
    fn note(&mut self, before: u64, after: u64) {
        let from = self.between.filter(|(_, to)| *to == before).map_or(before, |(from, _)| from);
        self.between = Some((from, after));
    }

    fn end(&mut self) {
        *self = Arrivals::default();
    }

    /// Whether a view of revision `shown` may stay although the library is at `now`.
    pub fn can_wait(&self, shown: u64, now: u64) -> bool {
        let ours = shown != now && self.between.is_some_and(|(from, to)| from <= shown && to == now);
        ours && self.shown.is_some_and(|at| at.elapsed() < SHOW_EVERY)
    }

    /// A view is worked out now.
    pub fn show(&mut self) {
        self.shown = self.between.map(|_| Instant::now());
    }
}

/// Imports in the session.
pub(crate) struct Ingest {
    shelf: Shelf,
    /// The library the records are of.
    library: Option<Arc<()>>,
    run: Option<Run>,
    /// Imports that begin when the ones before them are done.
    next: VecDeque<u32>,
    /// How the import that ended last stands.
    last: Option<Value>,
    pub arrivals: Arrivals,
    disk: Arc<dyn disk::Disk>,
    patience: lanes::Patience,
    /// Finished ingest root hints are stable until that import is retried or a library changes.
    archive_roots: std::collections::BTreeMap<u32, ArchiveMarks>,
}

impl Default for Ingest {
    fn default() -> Self {
        Ingest {
            shelf: Shelf::default(),
            library: None,
            run: None,
            next: VecDeque::new(),
            last: None,
            arrivals: Arrivals::default(),
            disk: Arc::new(disk::Files::default()),
            patience: lanes::Patience::default(),
            archive_roots: Default::default(),
        }
    }
}

/// Follow the session's library: an import into another one ends where it is (its record says how far it got).
fn follow_library(s: &mut Session) {
    if s.ingest.library.as_ref().is_some_and(|l| Arc::ptr_eq(l, &s.library_identity)) {
        return;
    }
    let dir = s.library.as_ref().filter(|l| l.on_disk).map(|l| l.dir.as_path());
    s.ingest.shelf = Shelf::of(dir);
    s.ingest.library = Some(Arc::clone(&s.library_identity));
    s.ingest.run = None;
    s.ingest.next.clear();
    s.ingest.last = None;
    s.ingest.arrivals.end();
    s.ingest.archive_roots.clear();
}

/// A library was opened.
pub(crate) fn library_opened(s: &mut Session) {
    follow_library(s);
    s.ingest.shelf.opened(s.catalog.next_photo_id().0);
}

fn no_record(e: std::io::Error) -> EngineError {
    EngineError::Other(format!("the record of the import can't be read: {e}"))
}

/// What [`start`] is asked for.
#[derive(Clone, Debug, Default)]
pub struct Request {
    pub paths: Vec<String>,
    /// More folder and file names (or whole paths) to stay out of.
    pub exclude: Vec<String>,
    pub keywords: Vec<String>,
    pub album: Option<u64>,
}

/// Add the photos in the folders of `request`, where they are. Returns the import's number. It begins now, or when the one
/// under way is done.
pub fn start(s: &mut Session, request: Request) -> Result<u32> {
    s.refuse_during_path_publication("ingest.start")?;
    follow_library(s);
    // (photos keep the number of an import whose record was deleted)
    let highest = s.catalog.photos().filter_map(|p| p.ingest).max().unwrap_or(0).max(s.ingest.shelf.ids().last().copied().unwrap_or(0));
    let now = (s.clock)();
    let asked = Asked {
        id: highest + 1,
        stamp: now.clone(),
        paths: request.paths,
        exclude: request.exclude,
        keywords: request.keywords,
        album: request.album,
        ..Default::default()
    };
    let ledger = s.ingest.shelf.create(asked, &now).map_err(|e| EngineError::Other(format!("the record of the import can't be written: {e}")))?;
    let id = ledger.account.asked.id;
    if s.ingest.run.is_some() || !s.ingest.next.is_empty() {
        s.ingest.next.push_back(id);
        if s.ingest.run.is_none() {
            start_next(s);
        }
    } else {
        begin(s, ledger, false)?;
    }
    Ok(id)
}

pub(crate) fn has_pending(s: &Session) -> bool {
    s.ingest.run.is_some() || !s.ingest.next.is_empty()
}

fn begin(s: &mut Session, ledger: Ledger, again: bool) -> Result<()> {
    s.refuse_during_path_publication("ingest.start")?;
    if ledger.account.asked.version < 2 && ledger.account.status != Status::Waiting {
        return Err(EngineError::Other("this import record predates durable drive identities; choose its folders again instead of resuming".into()));
    }
    let id = ledger.account.asked.id;
    s.ingest.archive_roots.remove(&id);
    let setup = Setup { disk: Arc::clone(&s.ingest.disk), patience: s.ingest.patience, again };
    undo::begin(s, id)?;
    s.ingest.run = Some(Run::begin(s, ledger, setup)?);
    Ok(())
}

/// Take in what was read since the last call and add it to the library: cheap when there is nothing. `budget`: for at most
/// so long. Returns whether an import is under way.
pub fn pump(s: &mut Session, budget: Option<Duration>) -> bool {
    if s.path_publication_busy() {
        return has_pending(s); // leave the ledger and every ready item queued
    }
    follow_library(s);
    // (an edit in progress is left alone: the readers wait)
    if s.interaction.is_some() && budget.is_some() {
        return s.ingest.run.is_some();
    }
    let Some(mut run) = s.ingest.run.take() else { return start_next(s) };
    let Some(ended) = run.step(s, budget) else {
        s.ingest.run = Some(run);
        return true;
    };
    run.end(s, &ended);
    s.ingest.last = Some(run.account().summary());
    log::info!("import {}: {:?} {}, {:?}", run.id, ended.status, ended.why, run.tally());
    drop(run);
    start_next(s)
}

fn start_next(s: &mut Session) -> bool {
    if s.path_publication_busy() {
        return has_pending(s);
    }
    while let Some(id) = s.ingest.next.pop_front() {
        let begun = s.ingest.shelf.open(id).map_err(no_record).and_then(|ledger| begin(s, ledger, false));
        match begun {
            Ok(()) => return true,
            Err(e) => log::error!("import {id} could not begin: {e}"),
        }
    }
    false
}

/// Do all there is to do, for a caller that has nothing else to do meanwhile (a script).
pub fn finish(s: &mut Session) {
    while !is_paused(s) && pump(s, None) {
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// A synchronous wait would not make progress behind this import.
pub(crate) fn is_paused(s: &Session) -> bool {
    s.path_publication_busy() || s.ingest.run.as_ref().is_some_and(Run::is_paused)
}

/// Stop reading for now. `false`: nothing is under way.
pub fn pause(s: &mut Session) -> bool {
    follow_library(s);
    let Some(mut run) = s.ingest.run.take() else { return false };
    run.pause(s, true);
    s.ingest.run = Some(run);
    true
}

/// Go on with the import that is paused, or with one that was interrupted (`id`, else the latest). Returns its number.
pub fn resume(s: &mut Session, id: Option<u32>) -> Result<u32> {
    s.refuse_during_path_publication("ingest.resume")?;
    follow_library(s);
    if let Some(mut run) = s.ingest.run.take() {
        let now = run.id;
        if id.is_none_or(|id| id == now) {
            run.pause(s, false);
            s.ingest.run = Some(run);
            return Ok(now);
        }
        s.ingest.run = Some(run);
    }
    let ledger = match id {
        Some(id) => s.ingest.shelf.open(id).map_err(no_record)?,
        None => {
            let open = s.ingest.shelf.ids().into_iter().rev().filter_map(|id| s.ingest.shelf.open(id).ok());
            open.into_iter().find(|l| l.account.status.is_open()).ok_or_else(|| EngineError::Other("no import was interrupted".into()))?
        }
    };
    if !ledger.account.status.is_open() {
        return Err(EngineError::Other("that import is finished: to look for new photos, add its folders again".into()));
    }
    go_on(s, ledger, false)
}

/// Try the files that import `id` refused, and the folders it could not list, again. Returns how many.
pub fn retry(s: &mut Session, id: u32) -> Result<u64> {
    s.refuse_during_path_publication("ingest.retry")?;
    follow_library(s);
    if s.ingest.run.as_ref().is_some_and(|r| r.id == id) {
        return Err(EngineError::Other("that import is still under way".into()));
    }
    let ledger = s.ingest.shelf.open(id).map_err(no_record)?;
    if ledger.account.status != Status::Finished {
        return Err(EngineError::Other("resume an interrupted import before retrying its refused files".into()));
    }
    let tally = ledger.account.tally();
    let again = tally.refused + tally.unreadable_folders;
    if again > 0 {
        if s.ingest.run.is_some() {
            return Err(EngineError::Other("another import is under way: try again when it is done".into()));
        }
        go_on(s, ledger, true)?;
    }
    Ok(again)
}

fn go_on(s: &mut Session, ledger: Ledger, again: bool) -> Result<u32> {
    let id = ledger.account.asked.id;
    if s.ingest.run.is_none() {
        begin(s, ledger, again)?;
    } else if !s.ingest.next.contains(&id) {
        s.ingest.next.push_back(id);
    }
    Ok(id)
}

/// End the import that is under way; what it added stays. `None`: nothing is under way.
pub fn cancel(s: &mut Session) -> Option<u32> {
    follow_library(s);
    let mut run = s.ingest.run.take()?;
    run.end(s, &run::Ended { status: Status::Cancelled, why: String::new() });
    s.ingest.last = Some(run.account().summary());
    let id = run.id;
    drop(run);
    start_next(s);
    Some(id)
}

/// End import `id` if it is under way or waits, whatever it had read and not added yet.
fn stop(s: &mut Session, id: u32) {
    s.ingest.next.retain(|n| *n != id);
    if s.ingest.run.as_ref().is_some_and(|r| r.id == id) {
        s.ingest.run = None;
        s.ingest.arrivals.end();
    }
}

/// The latest retry was undone, but older photos from that import are still present.
fn invalidate_from(s: &mut Session, id: u32, first: u64) {
    let at = (s.clock)();
    let update = s.ingest.shelf.open(id).and_then(|mut ledger| {
        ledger.invalidate_from(first)?;
        ledger.status(Status::Interrupted, &at, "The latest retry was undone", false)?;
        s.ingest.last = s.ingest.last.take().map(|last| if last["id"] == id { ledger.account.summary() } else { last });
        Ok(())
    });
    if let Err(e) = update {
        log::warn!("the record of import {id} can't be written: {e}");
    }
}

fn set_status(s: &mut Session, id: u32, status: impl FnOnce(Status) -> Status) {
    let at = (s.clock)();
    let set = s.ingest.shelf.open(id).and_then(|mut ledger| {
        let before = ledger.account.before;
        ledger.status(status(before), &at, "", false)?;
        s.ingest.last = s.ingest.last.take().map(|last| if last["id"] == id { ledger.account.summary() } else { last });
        Ok(())
    });
    if let Err(e) = set {
        log::warn!("the record of import {id} can't be written: {e}");
    }
}

/// How the import under way stands, and which wait.
pub fn state(s: &mut Session) -> Value {
    follow_library(s);
    let mut out = match (&s.ingest.run, &s.ingest.last) {
        (Some(run), _) => run.state(),
        (None, Some(last)) => json!({"active": false, "last": last}),
        (None, None) => json!({"active": false}),
    };
    out["next"] = json!(s.ingest.next);
    out
}

/// Read-only archive identity hints, scoped to the import that produced a photo.
#[derive(Clone)]
pub(crate) struct ArchiveMarks {
    pub stamp: String,
    pub roots: std::collections::BTreeMap<String, String>,
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn archive_marks(s: &mut Session) -> std::collections::BTreeMap<u32, ArchiveMarks> {
    let ids: std::collections::BTreeSet<_> = s.catalog.photos().filter_map(|p| p.ingest).collect();
    archive_marks_for(s, ids)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn archive_marks_for(s: &mut Session, ids: std::collections::BTreeSet<u32>) -> std::collections::BTreeMap<u32, ArchiveMarks> {
    follow_library(s);
    ids.into_iter()
        .filter_map(|id| {
            if let Some(run) = s.ingest.run.as_ref().filter(|r| r.id == id) {
                let account = run.account();
                return Some((id, ArchiveMarks { stamp: account.asked.stamp.clone(), roots: account.roots.clone() }));
            }
            if let Some(cached) = s.ingest.archive_roots.get(&id) {
                return Some((id, cached.clone()));
            }
            let a = account(s, id).ok()?;
            let mark = ArchiveMarks { stamp: a.asked.stamp, roots: a.roots };
            if a.status == Status::Finished || a.status == Status::Undone {
                s.ingest.archive_roots.insert(id, mark.clone());
            }
            Some((id, mark))
        })
        .collect()
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn archive_disk(s: &Session) -> Arc<dyn disk::Disk> {
    Arc::clone(&s.ingest.disk)
}

/// Read persisted root marks from a captured native library on an inventory worker.
/// No mutable Session, catalog, or import ledger is handed to the worker.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn archive_marks_on_disk(dir: &std::path::Path, ids: std::collections::BTreeSet<u32>) -> std::collections::BTreeMap<u32, ArchiveMarks> {
    let shelf = Shelf::of(Some(dir));
    ids.into_iter()
        .filter_map(|id| {
            let ledger = shelf.open(id).ok()?;
            Some((id, ArchiveMarks { stamp: ledger.account.asked.stamp, roots: ledger.account.roots }))
        })
        .collect()
}

/// Every import of the library, the latest first.
pub fn sessions(s: &mut Session) -> Vec<Value> {
    follow_library(s);
    let ids = s.ingest.shelf.ids();
    ids.into_iter().rev().filter_map(|id| Some(summary(s, &account(s, id).ok()?))).collect()
}

fn account(s: &Session, id: u32) -> Result<ledger::Account> {
    if let Some(run) = s.ingest.run.as_ref().filter(|r| r.id == id) {
        return Ok(run.account().clone());
    }
    Ok(s.ingest.shelf.open(id).map_err(no_record)?.account)
}

/// An account as others see it: one that says it runs, and doesn't, was interrupted.
fn summary(s: &Session, account: &ledger::Account) -> Value {
    let mut out = account.summary();
    let id = account.asked.id;
    if account.status == Status::Running && s.ingest.run.as_ref().is_none_or(|r| r.id != id) {
        out["status"] = json!(Status::Interrupted);
    }
    out
}

/// What became of every file of import `id`.
pub fn report(s: &mut Session, id: u32, format: Format) -> Result<Value> {
    follow_library(s);
    let account = account(s, id)?;
    let summary = summary(s, &account);
    Ok(report::write(&account, summary, format))
}

/// Read history off the owner thread; a running import contributes only its
/// current in-memory summary, not a scan or a clone of its full ledger.
pub fn sessions_job(s: &mut Session) -> impl FnOnce() -> Vec<Value> + Send + use<> {
    follow_library(s);
    let shelf = s.ingest.shelf.clone();
    let active = s.ingest.run.as_ref().map(|r| (r.id, r.account().summary()));
    move || {
        shelf
            .ids()
            .into_iter()
            .rev()
            .filter_map(|id| {
                if let Some((running, summary)) = &active
                    && *running == id
                {
                    return Some(summary.clone());
                }
                let account = shelf.open(id).ok()?.account;
                let mut out = account.summary();
                if account.status == Status::Running {
                    out["status"] = json!(Status::Interrupted);
                }
                Some(out)
            })
            .collect()
    }
}

/// Read a completed/interrupted receipt off the owner thread. The active
/// import's progress is provided by state; do not clone its unbounded account.
pub fn receipt_job(s: &mut Session, id: u32) -> Result<impl FnOnce() -> Result<Value> + Send + use<>> {
    follow_library(s);
    if s.ingest.run.as_ref().is_some_and(|r| r.id == id) {
        return Err(EngineError::Other("the import is still running; its receipt is available when it stops".into()));
    }
    let shelf = s.ingest.shelf.clone();
    Ok(move || {
        let account = shelf.open(id).map_err(no_record)?.account;
        let mut summary = account.summary();
        if account.status == Status::Running {
            summary["status"] = json!(Status::Interrupted);
        }
        Ok(report::write(&account, summary, Format::default()))
    })
}

#[cfg(test)]
impl Session {
    /// Read from `disk` in place of the computer's, waiting `patience` for a drive that is silent.
    pub(crate) fn ingest_from(&mut self, disk: Arc<dyn disk::Disk>, stall: Duration, give_up: Duration) {
        self.ingest.disk = disk;
        self.ingest.patience = lanes::Patience { stall, give_up };
    }
}
