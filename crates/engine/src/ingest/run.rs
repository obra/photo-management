//! An import under way: what the readers do with a file, and what the session makes of it.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, sync_channel};
use std::time::{Duration, Instant};

use lightcraft_catalog::{Op, Photo, PhotoId, Source};
use serde_json::{Value, json};

use super::disk::{Disk, Probed, Refusal, Why, native_name, record_name, text_path};
use super::lanes::{InHand, Patience, Reading, Shared};
use super::ledger::{Account, CopyOf, FolderLine, Ledger, Refused, Status, Tally, merge};
use super::plan::{Context, Crew, Root, Twins, name_key, path_key, quick_key};
use crate::activity::{Cancel, TaskGuard};
use crate::originals::SourceAdmissionScope;
use crate::sidecar::SidecarData;
use crate::{Result, Session};

/// Photos added to the library at once.
const COMMIT_EVERY: usize = 2000;
/// What was read is added at least this often.
const COMMIT_AFTER: Duration = Duration::from_millis(200);
/// Messages between the readers and the session: a session that is busy makes the readers wait here.
const MOST_MESSAGES: usize = 4096;
/// Files taken in out of turn while one before them is still being read; with more, that one is not waited for.
const MOST_EARLY: usize = 8192;
/// An import whose drives went silent or away ends when nothing came for this long.
const QUIET: Duration = Duration::from_millis(300);

/// A file for a reader.
#[derive(Debug)]
pub(super) struct Job {
    /// Its place among the files of its drive.
    pub seq: u64,
    pub folder: u32,
    pub path: PathBuf,
    pub task: Task,
}

impl Job {
    pub fn new(folder: u32, path: PathBuf, task: Task) -> Job {
        Job { seq: 0, folder, path, task }
    }
}

#[derive(Debug)]
pub(super) enum Task {
    /// See whether the library has it, and else what it is.
    Look { sidecar: Option<PathBuf> },
    /// Its ends are those of a photo the library has at `with`: compare more of them.
    Compare { fresh: Box<Fresh>, with: String },
}

/// A photo the library does not have at its path.
#[derive(Debug)]
pub(super) struct Fresh {
    path: String,
    probed: Probed,
    sidecar: Option<SidecarData>,
    modified: Option<i64>,
}

#[derive(Debug)]
pub(super) enum Outcome {
    /// The library has a photo at this path.
    Here {
        id: PhotoId,
        ours: bool,
        local: bool,
        changed: bool,
    },
    Fresh(Box<Fresh>),
    /// It was compared with a photo it looked like: that photo, when they are alike.
    Compared(Box<Fresh>, Option<String>),
    Refused(Refusal),
}

pub(super) enum Message {
    /// What the library has, before anything else.
    Library(Twins),
    RootMark {
        path: String,
        mark: String,
    },
    DriveMissing(String),
    /// A folder was listed: its photos follow, one by one. `again`: only these of it, refused before.
    Folder {
        number: u32,
        line: Box<FolderLine>,
        again: Option<Vec<String>>,
    },
    Unreadable {
        folder: String,
        why: String,
    },
    Looked {
        job: InHand,
        outcome: Outcome,
    },
    /// The drive is gone: the file is as good as never looked at.
    Left,
    Compared {
        job: InHand,
        fresh: Box<Fresh>,
        alike: Option<String>,
    },
}

/// What a reader does with one file.
pub(super) fn work(job: Job, cx: &Context, lane: &Shared, reading: &Reading) -> Message {
    let hand = InHand { lane: lane.index, seq: job.seq, folder: job.folder, path: job.path };
    reading.begin(hand.clone());
    match job.task {
        Task::Look { sidecar } => match look(cx, &hand.path, sidecar, reading) {
            // (asked only when something is wrong: one look at the folder that was chosen)
            Outcome::Refused(r) if matches!(r.why, Why::Gone | Why::Unreadable) && !cx.attached(&hand.path) => {
                lane.gone.store(true, Ordering::Relaxed);
                Message::Left
            }
            outcome => Message::Looked { job: hand, outcome },
        },
        Task::Compare { fresh, with } => {
            // An unavailable earlier file is not evidence that the newly found file is a copy.
            // Keep the new path rather than silently ignoring a potentially recoverable photo.
            match cx.disk.alike(&hand.path, Path::new(&with), reading) {
                Err(_) if !cx.attached(&hand.path) => {
                    lane.gone.store(true, Ordering::Relaxed);
                    Message::Left
                }
                result => Message::Compared { job: hand, fresh, alike: result.unwrap_or(false).then_some(with) },
            }
        }
    }
}

fn look(cx: &Context, path: &Path, sidecar: Option<PathBuf>, reading: &Reading) -> Outcome {
    let Some(text) = text_path(path) else { return Outcome::Refused(Refusal::new(Why::Name, "")) };
    let stat = match cx.disk.stat(path) {
        Ok(stat) => stat,
        Err(e) => return Outcome::Refused(e.into()),
    };
    if let Some(k) = cx.known.get().and_then(|known| known.get(&path_key(&text))) {
        if k.deleted {
            return Outcome::Refused(Refusal::new(Why::Deleted, ""));
        }
        let aged = matches!((k.modified, stat.modified), (Some(then), Some(now)) if then != now);
        return Outcome::Here { id: k.id, ours: k.ours, local: k.local, changed: aged || k.size != stat.size };
    }
    let mut probed = match cx.disk.probe(path, reading) {
        Ok(probed) => probed,
        Err(refusal) => return Outcome::Refused(refusal),
    };
    reading.alive();
    let (sidecar, _) = crate::import::import_sidecar(&text, &mut probed.info, sidecar, cx.frame, false);
    // Header reads may race with a photographer moving or replacing files. A second
    // metadata read for new files (not the fast known-file path) detects ordinary races.
    match cx.disk.stat(path) {
        Ok(after) if after != stat || probed.info.file_size != stat.size => {
            return Outcome::Refused(Refusal::new(Why::ChangedDuringRead, ""));
        }
        Err(error) => return Outcome::Refused(error.into()),
        Ok(_) => {}
    }
    Outcome::Fresh(Box::new(Fresh { path: text, probed, sidecar, modified: stat.modified }))
}

/// Puts what the readers of one drive send back in the order of the files: the library is then the same whichever read
/// ended first, copies included. A read that hangs is not waited for.
#[derive(Default)]
struct Turns {
    next: u64,
    early: BTreeMap<u64, (InHand, Outcome)>,
    /// Files that hang, and are taken in whenever they come.
    passed: HashSet<u64>,
}

impl Turns {
    fn arrive(&mut self, job: InHand, outcome: Outcome, out: &mut VecDeque<(InHand, Outcome)>) {
        if self.passed.remove(&job.seq) && job.seq < self.next {
            out.push_back((job, outcome));
        } else if job.seq >= self.next {
            self.early.insert(job.seq, (job, outcome));
            if self.early.len() > MOST_EARLY {
                self.passed.insert(self.next);
            }
            self.advance(out);
        }
        // (else it was given up already)
    }

    fn hangs(&mut self, seq: u64, out: &mut VecDeque<(InHand, Outcome)>) {
        if seq >= self.next && !self.early.contains_key(&seq) {
            self.passed.insert(seq);
            self.advance(out);
        }
    }

    /// Whether the file was still waited for.
    fn give_up(&mut self, seq: u64) -> bool {
        self.passed.remove(&seq)
    }

    fn advance(&mut self, out: &mut VecDeque<(InHand, Outcome)>) {
        loop {
            if let Some(turn) = self.early.remove(&self.next) {
                self.passed.remove(&self.next);
                out.push_back(turn);
            } else if !self.passed.contains(&self.next) {
                return;
            }
            self.next += 1;
        }
    }
}

/// A folder some of whose photos are still being read.
struct Open {
    line: FolderLine,
    waiting: u64,
    again: Option<Vec<String>>,
    /// Names actually settled during a retry, for writing partial results safely.
    settled: Vec<String>,
}

/// How fast it goes: files done at moments of the last ten seconds.
#[derive(Default)]
struct Pace(VecDeque<(Instant, u64)>);

impl Pace {
    fn note(&mut self, done: u64) {
        let now = Instant::now();
        if self.0.back().is_none_or(|(at, _)| now.duration_since(*at) >= Duration::from_millis(500)) {
            self.0.push_back((now, done));
        }
        while self.0.len() > 2 && self.0.front().is_some_and(|(at, _)| now.duration_since(*at) > Duration::from_secs(10)) {
            self.0.pop_front();
        }
    }

    fn per_second(&self) -> f64 {
        let (Some((from, a)), Some((to, b))) = (self.0.front(), self.0.back()) else { return 0.0 };
        let seconds = to.duration_since(*from).as_secs_f64();
        if seconds > 0.0 { b.saturating_sub(*a) as f64 / seconds } else { 0.0 }
    }
}

/// The import under way.
pub(super) struct Run {
    pub id: u32,
    crew: Arc<Crew>,
    rx: Receiver<Message>,
    /// The person pressed the row's ✕.
    stopped: Arc<AtomicBool>,
    row: TaskGuard,
    ledger: Ledger,
    options: crate::import::ImportOptions,
    twins: Twins,
    open: HashMap<u32, Open>,
    turns: HashMap<usize, Turns>,
    /// Files compared with a photo they look like, by drive and place.
    comparing: HashSet<(usize, u64)>,
    /// Photos to add with the next commit, each with its folder.
    batch: Vec<(u32, Box<Photo>)>,
    /// Photos so far only looked at in Local, to be taken into the library.
    promote: Vec<(u32, PhotoId)>,
    /// Folders every photo of which is accounted for, to be written down.
    done: Vec<u32>,
    unreadable: Vec<(String, String)>,
    for_album: Vec<PhotoId>,
    /// The photos numbered below this were looked at: those above it that aren't ours came from elsewhere meanwhile.
    seen: u64,
    /// Photos others added while this import was under way, by path.
    others: HashMap<u128, PhotoId>,
    tally: Tally,
    pace: Pace,
    paused: bool,
    committed: Instant,
    quiet: Option<Instant>,
    unavailable_roots: Vec<String>,
    record_failure: Option<String>,
    denoiser: Option<lightcraft_develop::DenoiseModelPin>,
}

impl Drop for Run {
    fn drop(&mut self) {
        self.crew.stop.store(true, Ordering::Relaxed);
        self.crew.wake();
    }
}

/// What an import that ended says.
pub(super) struct Ended {
    pub status: Status,
    pub why: String,
}

/// What a run needs that is not the session's.
pub(super) struct Setup {
    pub disk: Arc<dyn Disk>,
    pub patience: Patience,
    /// Only what was refused before.
    pub again: bool,
}

impl Run {
    /// Start (or go on with) the import `ledger` is the record of.
    pub fn begin(s: &mut Session, mut ledger: Ledger, setup: Setup) -> Result<Run> {
        let asked = ledger.account.asked.clone();
        let roots = if setup.again { again(&ledger.account) } else { Root::chosen(&asked.paths) };
        ledger.status(Status::Running, &(s.clock)(), "", !setup.again).map_err(record_error)?;
        let library = s.library.as_ref().filter(|l| l.on_disk).map(|l| l.dir.clone());
        let mut context = Context::new(setup.disk, asked.id, library, s.xmp.naming, s.xmp.region_frame);
        context.expected_roots = ledger.account.roots.clone();
        context.leave_out = crate::walk::LeaveOut::new(&asked.exclude);
        // (a folder that could be listed in part only is gone through again)
        context.done = ledger.account.folders.values().filter(|l| !l.partial && !l.incomplete).map(|l| (l.folder.clone(), l.names.clone())).collect();
        let (tx, rx) = sync_channel(MOST_MESSAGES);
        let crew = Arc::new(Crew::new(context, tx, setup.patience));
        let photos: Vec<Arc<Photo>> = s.catalog.photos().cloned().collect();
        // an import that was interrupted before its album had everything
        let album = asked.album.and_then(|a| s.catalog.album(lightcraft_catalog::AlbumId(a)));
        let in_album: HashSet<PhotoId> = album.map(|a| a.photos.iter().copied().collect()).unwrap_or_default();
        let for_album = match album {
            Some(_) => photos.iter().filter(|p| p.ingest == Some(asked.id) && !in_album.contains(&p.id)).map(|p| p.id).collect(),
            None => Vec::new(),
        };
        let stopped = Arc::new(AtomicBool::new(false));
        let row = s.activity.start("ingest", "Adding photos", Cancel::Flag(Arc::clone(&stopped)));
        crew.begin(roots, photos).map_err(|e| crate::EngineError::Other(format!("the import could not be started: {e}")))?;
        let tally = ledger.account.tally();
        Ok(Run {
            id: asked.id,
            crew,
            rx,
            stopped,
            row,
            ledger,
            options: crate::import::ImportOptions { keywords: asked.keywords, ..Default::default() },
            twins: Twins::default(),
            open: HashMap::new(),
            turns: HashMap::new(),
            comparing: HashSet::new(),
            batch: Vec::new(),
            promote: Vec::new(),
            done: Vec::new(),
            unreadable: Vec::new(),
            for_album,
            seen: s.catalog.next_photo_id().0,
            others: HashMap::new(),
            tally,
            pace: Pace::default(),
            paused: false,
            committed: Instant::now(),
            quiet: None,
            unavailable_roots: Vec::new(),
            record_failure: None,
            denoiser: None,
        })
    }

    pub fn pause(&mut self, s: &Session, paused: bool) {
        self.paused = paused;
        self.crew.pause.store(paused, Ordering::Relaxed);
        self.crew.wake();
        let status = if paused { Status::Paused } else { Status::Running };
        self.row.detail(if paused { "Paused" } else { "" });
        if let Err(e) = self.ledger.status(status, &(s.clock)(), "", false) {
            log::warn!("the record of import {} can't be written: {e}", self.id);
        }
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    pub fn account(&self) -> &Account {
        &self.ledger.account
    }

    /// Take in what the readers sent, for at most `budget`, and add it to the library when it is time. `Some` when the
    /// import is over.
    pub fn step(&mut self, s: &mut Session, budget: Option<Duration>) -> Option<Ended> {
        let begun = Instant::now();
        #[cfg(test)]
        let source_scope = crate::originals::mark_source_admission_scope();
        let mut admission = SourceAdmissionScope::default();
        let walked = self.crew.walks().ended;
        self.note_others(s);
        let mut turns = VecDeque::new();
        let mut empty = false;
        while !empty && budget.is_none_or(|b| begun.elapsed() < b) {
            match self.rx.try_recv() {
                Ok(message) => self.take_in(message, &mut turns),
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => empty = true,
            }
            while let Some((job, outcome)) = turns.pop_front() {
                self.settle(s, job, outcome, &mut admission);
            }
            if self.batch.len() >= COMMIT_EVERY {
                break;
            }
        }
        if let Some(why) = self.record_failure.take() {
            self.batch.clear();
            self.promote.clear();
            return Some(Ended { status: Status::Interrupted, why });
        }
        self.look_after(&mut turns);
        while let Some((job, outcome)) = turns.pop_front() {
            self.settle(s, job, outcome, &mut admission);
        }
        let over = empty.then(|| self.over(walked)).flatten();
        #[cfg(unix)]
        drop(admission);
        #[cfg(test)]
        drop(source_scope); // Commit is a distinct fresh owner scope.
        let due = self.batch.len() >= COMMIT_EVERY || self.committed.elapsed() >= COMMIT_AFTER || over.is_some();
        if due && let Err(e) = self.commit(s, false) {
            return Some(Ended { status: Status::Interrupted, why: e.to_string() });
        }
        self.seen = s.catalog.next_photo_id().0;
        self.show();
        if self.stopped.load(Ordering::Relaxed) {
            return Some(Ended { status: Status::Cancelled, why: String::new() });
        }
        over
    }

    fn show(&mut self) {
        let done = self.tally.found - self.tally.waiting();
        self.pace.note(done);
        self.row.progress(done, if self.crew.walks().ended { self.tally.found } else { 0 });
    }

    /// Photos that others (another import, a folder that was synchronized) added since the last step.
    fn note_others(&mut self, s: &Session) {
        let from = self.seen.saturating_sub(1);
        if s.catalog.next_photo_id().0 == self.seen {
            return;
        }
        for p in s.catalog.photos_after(Some(PhotoId(from))).filter(|p| p.ingest != Some(self.id)) {
            if let Source::File { path } = &p.source {
                self.others.insert(path_key(path), p.id);
            }
        }
    }

    fn take_in(&mut self, message: Message, turns: &mut VecDeque<(InHand, Outcome)>) {
        self.quiet = None;
        match message {
            Message::Library(twins) => self.twins = twins,
            Message::RootMark { path, mark } => {
                if !self.ledger.account.roots.contains_key(&path)
                    && let Err(e) = self.ledger.root_mark(path, mark)
                {
                    self.record_failure = Some(e.to_string());
                }
            }
            Message::DriveMissing(path) => {
                if !self.unavailable_roots.contains(&path) {
                    self.unavailable_roots.push(path);
                }
            }
            Message::Folder { number, line, again } => self.folder(number, *line, again),
            Message::Unreadable { folder, why } => {
                if !self.ledger.account.unreadable.contains_key(&folder) {
                    self.tally.unreadable_folders += 1;
                }
                self.unreadable.push((folder, why));
            }
            Message::Looked { job, outcome } => self.turns_of(job.lane).arrive(job, outcome, turns),
            Message::Left => {}
            Message::Compared { job, fresh, alike } => {
                // (not waited for any more: it was given up)
                if self.comparing.remove(&(job.lane, job.seq)) {
                    turns.push_back((job, Outcome::Compared(fresh, alike)));
                }
            }
        }
    }

    fn turns_of(&mut self, lane: usize) -> &mut Turns {
        self.turns.entry(lane).or_default()
    }

    /// A folder was listed: count its photos, and what an earlier run knew of it no more.
    fn folder(&mut self, number: u32, line: FolderLine, again: Option<Vec<String>>) {
        let before = self.ledger.account.folders.get(&line.folder);
        match (&again, before) {
            (Some(names), Some(before)) => {
                let known = before.refused.iter().filter(|r| names.contains(&r.name)).count() as u64;
                self.tally.found -= known;
                self.tally.refused -= known;
                self.tally.folders -= 1;
            }
            (None, Some(before)) => self.tally.take(before),
            (_, None) => {}
        }
        if self.ledger.account.unreadable.contains_key(&line.folder) {
            self.tally.unreadable_folders -= 1;
        }
        self.tally.add(&line);
        let waiting = line.files;
        self.open.insert(number, Open { line, waiting, again, settled: Vec::new() });
        if waiting == 0 {
            self.done.push(number);
        }
    }

    /// Say what became of one file of folder `number`.
    fn fate(&mut self, number: u32, name: &str, fate: Fate) {
        let Some(open) = self.open.get_mut(&number) else { return };
        if open.again.is_some() {
            open.settled.push(name.to_owned());
        }
        let (line, tally) = (&mut open.line, &mut self.tally);
        match fate {
            Fate::Added(id) => {
                line.added += 1;
                line.last = line.last.max(id.0);
                tally.added += 1;
            }
            Fate::Here(changed) => {
                line.here += 1;
                tally.here += 1;
                tally.changed += u64::from(changed.is_some());
                line.changed.extend(changed);
            }
            Fate::Copy(copy) => {
                line.here += 1;
                line.copies.push(copy);
                tally.here += 1;
                tally.copies += 1;
            }
            Fate::Refused(refused) => {
                line.refused.push(refused);
                tally.refused += 1;
            }
        }
        open.waiting = open.waiting.saturating_sub(1);
        if open.waiting == 0 {
            self.done.push(number);
        }
    }

    fn settle(&mut self, s: &mut Session, job: InHand, outcome: Outcome, admission: &mut SourceAdmissionScope) {
        let name = job.path.file_name().map(record_name).unwrap_or_default();
        // Reuse observations only for staged new records, independently
        // checked in commit. Immediate Here/Copy/refusal receipts keep
        // their own fresh query, including a Fresh path already added
        // by another importer.
        let checked = match &outcome {
            Outcome::Fresh(fresh) if !self.others.contains_key(&path_key(&fresh.path)) => {
                s.check_ambiguous_source_path_in_scope(&job.path, false, admission)
            }
            Outcome::Compared(_, None) => s.check_ambiguous_source_path_in_scope(&job.path, false, admission),
            _ => s.check_ambiguous_source_path(&job.path, false),
        };
        let checked = checked.and_then(|_| match &outcome {
            Outcome::Here { id, .. } if s.catalog.photo(*id).is_some() => s.check_physical_source_id(*id),
            Outcome::Compared(_, Some(path)) => s.check_ambiguous_source_path(Path::new(path), false),
            _ => Ok(()),
        });
        if let Err(detail) = checked {
            self.fate(job.folder, &name, Fate::Refused(Refused { name: name.clone(), why: Why::Unreadable, detail }));
            return;
        }
        match outcome {
            Outcome::Here { id, .. } if s.catalog.photo(id).is_some_and(|p| p.deleted) => {
                self.fate(job.folder, &name, Fate::Refused(Refused { name: name.clone(), why: Why::Deleted, detail: String::new() }));
            }
            Outcome::Here { id, local: true, .. } if s.catalog.photo(id).is_some_and(|p| p.local) => self.promote.push((job.folder, id)),
            Outcome::Here { id, ours: true, .. } => self.fate(job.folder, &name, Fate::Added(id)),
            Outcome::Here { changed, .. } => self.fate(job.folder, &name, Fate::Here(changed.then(|| name.clone()))),
            Outcome::Refused(r) => self.fate(job.folder, &name, Fate::Refused(Refused { name: name.clone(), why: r.why, detail: r.detail })),
            Outcome::Compared(_, Some(of)) => self.fate(job.folder, &name, Fate::Copy(CopyOf { name: name.clone(), of })),
            Outcome::Compared(fresh, None) => self.add(s, job.folder, *fresh),
            Outcome::Fresh(fresh) => self.meet(s, job, name, fresh),
        }
    }

    /// A photo the library had nowhere when the import began: new, or a copy of another.
    fn meet(&mut self, s: &mut Session, job: InHand, name: String, fresh: Box<Fresh>) {
        if self.others.contains_key(&path_key(&fresh.path)) {
            return self.fate(job.folder, &name, Fate::Here(None));
        }
        let info = &fresh.probed.info;
        let quick = self.twins.quick.get(&quick_key(&fresh.probed.quick_hash)).copied();
        let twin = quick.or_else(|| self.twins.named.get(&name_key(&name, info.file_size)).copied());
        if let Some(id) = twin.filter(|id| s.catalog.photo(*id).is_some())
            && let Err(detail) = s.check_physical_source_id(id)
        {
            self.fate(job.folder, &name, Fate::Refused(Refused { name: name.clone(), why: Why::Unreadable, detail }));
            return;
        }
        let Some((of, whole)) = twin.and_then(|id| {
            let batched = || self.batch.iter().map(|(_, p)| &**p).find(|p| p.id == id);
            let p = s.catalog.photo(id).map(|p| &**p).or_else(batched)?;
            let Source::File { path } = &p.source else { return None };
            (!p.deleted && *path != fresh.path).then(|| (path.clone(), p.content_hash.clone()))
        }) else {
            return self.add(s, job.folder, *fresh);
        };
        if let (Some(a), Some(b)) = (&info.content_hash, &whole)
            && a != b
        {
            // A differing whole checksum rules out identity. An equal stored checksum
            // may be stale if the old path was replaced, so still confirm its bytes.
            return self.add(s, job.folder, *fresh);
        }
        let Some(lane) = self.crew.shared(job.lane) else { return self.add(s, job.folder, *fresh) };
        self.comparing.insert((job.lane, job.seq));
        lane.push_first(Job { seq: job.seq, folder: job.folder, path: job.path, task: Task::Compare { fresh, with: of } });
    }

    /// Test-only staging seam: deliver one authored fresh reader outcome to
    /// the real owner-side settle path, without a wall-clock race against the
    /// periodic commit. The subsequent ordinary commit is not mocked.
    #[cfg(all(test, unix))]
    pub(super) fn stage_custody_fixture(&mut self, s: &mut Session, path: &Path) -> std::result::Result<usize, &'static str> {
        let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).ok_or("custody fixture target needs a parent directory")?;
        let folder = parent.to_str().ok_or("custody fixture parent path must be valid UTF-8")?.to_owned();
        let text = path.to_str().ok_or("custody fixture target path must be valid UTF-8")?.to_owned();
        self.folder(0, FolderLine { folder, files: 1, ..Default::default() }, None);
        let info = crate::media::ProbeInfo {
            width: 60,
            height: 40,
            format: "JPEG".into(),
            kind: lightcraft_catalog::MediaKind::Image,
            file_size: 1000,
            ..Default::default()
        };
        let probed = Probed { info, quick_hash: text.clone(), read: 1000 };
        self.settle(
            s,
            InHand { lane: 0, seq: 0, folder: 0, path: path.to_path_buf() },
            Outcome::Fresh(Box::new(Fresh { path: text, probed, sidecar: None, modified: Some(5) })),
            &mut SourceAdmissionScope::default(),
        );
        Ok(self.batch.len())
    }

    fn add(&mut self, s: &mut Session, folder: u32, fresh: Fresh) {
        let id = s.catalog.alloc_photo_id();
        let quick = fresh.probed.quick_hash;
        let mut photo =
            crate::import::photo_in_place(s, id, fresh.path, fresh.probed.info, fresh.sidecar, &self.options, &self.ledger.account.asked.stamp);
        s.pin_import_denoisers(&mut photo, &mut self.denoiser);
        self.twins.quick.entry(quick_key(&quick)).or_insert(id);
        photo.quick_hash = Some(quick);
        photo.modified = fresh.modified;
        photo.ingest = Some(self.id);
        self.batch.push((folder, Box::new(photo)));
    }

    /// Look after the readers: what hangs is not waited for, and what hung for too long is refused, unless the whole drive
    /// is silent (then its files are left for when it answers again).
    fn look_after(&mut self, turns: &mut VecDeque<(InHand, Outcome)>) {
        for (checked, answers) in self.crew.each_lane(|l| (l.check(), l.answers())) {
            for job in checked.stalled {
                self.turns_of(job.lane).hangs(job.seq, turns);
            }
            for job in checked.gave_up.into_iter().filter(|_| answers) {
                if self.comparing.remove(&(job.lane, job.seq)) || self.turns_of(job.lane).give_up(job.seq) {
                    turns.push_back((job, Outcome::Refused(Refusal::new(Why::NoAnswer, ""))));
                }
            }
        }
    }

    /// Whether there is nothing left to wait for. `walked`: every folder had been listed before the messages were taken in.
    fn over(&mut self, walked: bool) -> Option<Ended> {
        let in_hand = (self.batch.len() + self.promote.len()) as u64;
        if walked && self.tally.waiting() == in_hand {
            let gone = self.crew.each_lane(|l| l.shared.gone.load(Ordering::Relaxed)).into_iter().any(|gone| gone);
            if gone || !self.unavailable_roots.is_empty() {
                return Some(Ended {
                    status: Status::Interrupted,
                    why: format!("A drive went away or stopped answering: {}", self.unavailable_roots.join(", ")),
                });
            }
            return Some(Ended { status: Status::Finished, why: String::new() });
        }
        let walks = self.crew.walks();
        let idle = !self.paused && walks.given_up && self.crew.each_lane(|l| l.idle()).into_iter().all(|idle| idle);
        if !idle {
            self.quiet = None;
            return None;
        }
        // (what a reader read last may still be on its way here)
        let since = *self.quiet.get_or_insert_with(Instant::now);
        (since.elapsed() >= QUIET).then(|| {
            let mut drives = self.crew.each_lane(|l| l.shared.gone.load(Ordering::Relaxed).then(|| l.shared.volume.name.clone()));
            drives.extend(walks.silent.into_iter().map(Some));
            drives.extend(self.unavailable_roots.iter().cloned().map(Some));
            let mut drives: Vec<String> = drives.into_iter().flatten().collect();
            drives.sort();
            drives.dedup();
            Ended { status: Status::Interrupted, why: format!("A drive went away or stopped answering: {}", drives.join(", ")) }
        })
    }

    /// Add what was read to the library, then write down the folders that are complete with it. `last`: nothing follows.
    pub fn commit(&mut self, s: &mut Session, last: bool) -> Result<()> {
        #[cfg(test)]
        let _source_scope = crate::originals::mark_source_admission_scope();
        let mut admission = SourceAdmissionScope::default();
        self.committed = Instant::now();
        let before = s.catalog.revision;
        let mut batch = std::mem::take(&mut self.batch);
        let mut promote = std::mem::take(&mut self.promote);
        promote.retain(|(folder, id)| {
            let Some(photo) = s.catalog.photo(*id) else { return true };
            if let Err(detail) = s.check_physical_source_id(*id) {
                let name = photo.file_name.clone();
                self.fate(*folder, &name, Fate::Refused(Refused { name: name.clone(), why: Why::Unreadable, detail }));
                false
            } else {
                true
            }
        });
        let mut destinations = HashSet::new();
        batch.retain(|(folder, photo)| {
            let Source::File { path } = &photo.source else { return true };
            let checked = s.check_in_place_new_path_in_scope(Path::new(path), None, &mut admission).and_then(|_| {
                if destinations.insert(crate::originals::source_path_key(Path::new(path))) {
                    Ok(())
                } else {
                    Err("another new photo would claim this path".into())
                }
            });
            if let Err(detail) = checked {
                let name = photo.file_name.clone();
                self.fate(*folder, &name, Fate::Refused(Refused { name: name.clone(), why: Why::Unreadable, detail }));
                false
            } else {
                true
            }
        });
        #[cfg(unix)]
        drop(admission);
        let retrying = |folder: u32| self.open.get(&folder).is_some_and(|open| open.again.is_some());
        let added: Vec<(u32, PhotoId, Option<String>)> = promote
            .iter()
            .map(|(folder, id)| (*folder, *id, if retrying(*folder) { s.catalog.photo(*id).map(|p| p.file_name.clone()) } else { None }))
            .chain(batch.iter().map(|(folder, p)| (*folder, p.id, retrying(*folder).then(|| p.file_name.clone()))))
            .collect();
        if !added.is_empty() {
            let taken = promote.iter().map(|(_, id)| Op::SetLocal { id: *id, local: false });
            let ops = taken.chain(batch.into_iter().map(|(_, photo)| Op::AddPhoto { photo })).collect();
            s.apply_system(Op::Batch { ops })?;
            super::undo::note_promoted(s, self.id, promote.iter().map(|(_, id)| *id));
        }
        if self.ledger.account.asked.album.is_some() {
            self.for_album.extend(added.iter().map(|(_, id, _)| *id));
            self.fill_album(s, last);
        }
        if s.catalog.revision != before {
            // (these photos say what their files say: there is nothing to write back)
            s.skip_auto_write |= s.depth > 0;
            s.ingest.arrivals.note(before, s.catalog.revision);
            s.persist_if_dirty();
        }
        for (folder, id, name) in added {
            self.fate(folder, name.as_deref().unwrap_or_default(), Fate::Added(id));
        }
        self.write_down()
    }

    /// Put new photos in the album that was asked for. In ever larger lots: an album's photos are stored as one list, and
    /// writing it for every commit would take longer and longer.
    fn fill_album(&mut self, s: &mut Session, last: bool) {
        let Some(id) = self.ledger.account.asked.album.map(lightcraft_catalog::AlbumId) else { return };
        // (deleted meanwhile, or turned into a smart one: the person's doing)
        let Some(album) = s.catalog.album(id).filter(|a| !a.is_smart()) else { return self.for_album.clear() };
        if self.for_album.is_empty() || (!last && self.for_album.len() < COMMIT_EVERY.max(album.photos.len() / 2)) {
            return;
        }
        let has: HashSet<PhotoId> = album.photos.iter().copied().collect();
        let mut photos = album.photos.clone();
        photos.extend(std::mem::take(&mut self.for_album).into_iter().filter(|p| !has.contains(p)));
        if let Err(e) = s.apply_system(Op::SetAlbumPhotos { id, photos }) {
            log::warn!("added photos could not be put in their album: {e}");
        }
    }

    fn write_down(&mut self) -> Result<()> {
        let done = std::mem::take(&mut self.done);
        let lines = done.into_iter().filter_map(|n| self.open.remove(&n)).map(|open| (open.line, open.again)).collect();
        self.ledger.folders(lines, std::mem::take(&mut self.unreadable)).map_err(record_error)
    }

    /// The import ended: write down how. What it added is on the disk before its record says it is finished.
    pub fn end(&mut self, s: &mut Session, ended: &Ended) {
        let mut status = ended.status;
        let mut why = ended.why.clone();
        if let Err(e) = self.commit(s, true) {
            (status, why) = (Status::Interrupted, e.to_string());
        }
        if status != Status::Finished {
            let lines = self
                .open
                .drain()
                .filter_map(|(_, mut open)| {
                    open.line.files = open.line.added + open.line.here + open.line.refused.len() as u64;
                    if open.again.is_some() {
                        if open.settled.is_empty() {
                            return None;
                        }
                        Some((open.line, Some(open.settled)))
                    } else {
                        open.line.incomplete = true;
                        Some((open.line, None))
                    }
                })
                .collect();
            if let Err(e) = self.ledger.folders(lines, Vec::new()) {
                (status, why) = (Status::Interrupted, e.to_string());
            }
        }
        if status == Status::Finished
            && let Err(e) = s.flush_log()
        {
            (status, why) = (Status::Interrupted, e.to_string());
        }
        if let Err(e) = self.ledger.status(status, &(s.clock)(), &why, false) {
            log::error!("the record of import {} can't be written: {e}", self.id);
        }
        s.ingest.arrivals.end();
    }

    /// What `ingest.state` says.
    pub fn state(&self) -> Value {
        let walks = self.crew.walks();
        let stuck = |s: &super::lanes::Stuck| json!({"path": s.path.to_string_lossy(), "seconds": s.seconds});
        let drives = self.crew.each_lane(|l| {
            json!({
                "name": l.shared.volume.name, "kind": l.shared.volume.kind, "width": l.width(), "waiting": l.shared.waiting(),
                "reading": l.reading(), "answers": l.answers() && !l.shared.gone.load(Ordering::Relaxed),
                "stuck": l.stuck().iter().map(stuck).collect::<Vec<_>>(),
            })
        });
        let rate = self.pace.per_second();
        let mut out = json!({
            "active": true, "id": self.id, "status": if self.paused { Status::Paused } else { Status::Running },
            "started": self.ledger.account.asked.stamp, "paths": self.ledger.account.asked.paths,
            "waiting": self.tally.waiting(), "walking": !walks.ended, "perSecond": rate, "drives": drives,
            "stuckFolders": walks.stuck.iter().map(stuck).collect::<Vec<_>>(),
        });
        if walks.ended && rate > 0.0 && !self.paused {
            out["secondsLeft"] = json!(self.tally.waiting() as f64 / rate);
        }
        merge(&mut out, json!(self.tally));
        out
    }

    pub fn tally(&self) -> Tally {
        self.tally
    }
}

/// What became of a file.
enum Fate {
    Added(PhotoId),
    /// In the library already; its name when the file is not what it was.
    Here(Option<String>),
    Copy(CopyOf),
    Refused(Refused),
}

fn record_error(e: std::io::Error) -> crate::EngineError {
    crate::EngineError::Other(format!("the record of the import can't be written: {e}"))
}

/// What to go through to try the refused files and the folders that could not be listed again.
fn again(account: &Account) -> Vec<Root> {
    let mut files: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for (folder, refused) in account.refused() {
        files.entry(folder).or_default().push(refused.name.clone());
    }
    let partial = account.folders.values().filter(|l| l.partial || l.incomplete).map(|l| &l.folder);
    let folders: Vec<String> = account.unreadable.keys().chain(partial).cloned().collect();
    // (the files of a folder that is gone through again are looked at with it)
    let files = files
        .into_iter()
        .filter(|(f, _)| !folders.iter().any(|g| g == f))
        .map(|(f, names)| Root::Again { dir: PathBuf::from(native_name(f)), names });
    Root::chosen(&folders).into_iter().chain(files).collect()
}
