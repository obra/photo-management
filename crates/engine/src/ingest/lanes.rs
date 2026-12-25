//! The readers of an import: every drive has its own queue and its own readers, so a slow or silent one holds up nothing
//! but itself. A read that shows no sign of life for [`Patience::stall`] is given up on as far as the others are
//! concerned: another reader takes the next file, and the file is named as stuck. (The thread itself can't be stopped: the
//! system call never returned. If it does return, what it read still counts.) After [`Patience::give_up`] the file is
//! refused, with a reason that says it is worth another try. A drive on which too many reads hang gets no new readers: it
//! has stopped answering, and what is left of it is for when it does again.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use super::plan::Context;
use super::run::{Job, Message, work};
use super::volume::Volume;

/// How long a silent drive is waited for.
#[derive(Clone, Copy, Debug)]
pub(super) struct Patience {
    /// Without a sign of life for this long, a read is stuck.
    pub stall: Duration,
    /// And after this long its file is refused.
    pub give_up: Duration,
}

impl Default for Patience {
    fn default() -> Self {
        Patience { stall: Duration::from_secs(10), give_up: Duration::from_secs(60) }
    }
}

/// Files waiting for a drive's readers. The walk is far ahead of them (so the total is known early), and stops here when
/// a drive is slow, so what waits stays small.
const MOST_WAITING: usize = 100_000;
/// Files of which most has to be held in memory, read at once from one drive.
const MOST_LARGE: usize = 4;
/// How long such a file waits for its turn before it goes ahead regardless (the others may be stuck).
const LARGE_WAIT: Duration = Duration::from_secs(10);

pub(super) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Milliseconds since the first import of this run of the app, plus one: 0 stands for "nothing in hand".
fn now() -> u64 {
    static BEGUN: OnceLock<Instant> = OnceLock::new();
    milliseconds(BEGUN.get_or_init(Instant::now).elapsed()).saturating_add(1)
}

fn milliseconds(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

/// A file or folder a reader has in hand.
#[derive(Clone, Debug)]
pub(super) struct InHand {
    pub lane: usize,
    pub seq: u64,
    pub folder: u32,
    pub path: PathBuf,
}

/// A reader at work, seen from outside: what it reads and when it last got somewhere.
#[derive(Default)]
pub struct Reading {
    /// The time ([`now`]) of its last sign of life; 0 while there is nothing to read.
    last: AtomicU64,
    /// When the job in hand began.
    since: AtomicU64,
    /// Nobody waits for this reader any more: it leaves when the read it hangs in returns.
    left: AtomicBool,
    gave_up: AtomicBool,
    job: Mutex<Option<InHand>>,
    lane: Option<Arc<Shared>>,
    large: AtomicBool,
}

impl Reading {
    fn new(lane: &Arc<Shared>) -> Reading {
        Reading { lane: Some(Arc::clone(lane)), ..Default::default() }
    }

    /// Something arrived from the drive.
    pub fn alive(&self) {
        if self.last.load(Ordering::Relaxed) > 0 {
            self.last.store(now(), Ordering::Relaxed);
        }
    }

    /// The file in hand has to be read mostly whole: wait for a turn, so that a few large files are in memory and not one
    /// for every reader.
    pub fn large(&self) {
        let Some(lane) = self.lane.as_ref().filter(|_| !self.large.load(Ordering::Relaxed)) else { return };
        let mut large = lock(&lane.large);
        let until = Instant::now() + LARGE_WAIT;
        while *large >= MOST_LARGE && !lane.stop.load(Ordering::Relaxed) {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            self.alive();
            large = lane.changed_large.wait_timeout(large, left.min(Duration::from_secs(1))).unwrap_or_else(PoisonError::into_inner).0;
        }
        *large += 1;
        self.large.store(true, Ordering::Relaxed);
        self.alive();
    }

    pub(super) fn begin(&self, job: InHand) {
        *lock(&self.job) = Some(job);
        self.since.store(now(), Ordering::Relaxed);
        self.last.store(now(), Ordering::Relaxed);
        self.gave_up.store(false, Ordering::Relaxed);
    }

    pub(super) fn end(&self) {
        self.last.store(0, Ordering::Relaxed);
        if self.large.swap(false, Ordering::Relaxed)
            && let Some(lane) = &self.lane
        {
            let mut large = lock(&lane.large);
            *large = large.saturating_sub(1);
            lane.changed_large.notify_all();
        }
    }

    /// How long the job in hand has shown no sign of life; `None` when there is no job.
    pub(super) fn silent_for(&self) -> Option<Duration> {
        let last = self.last.load(Ordering::Relaxed);
        (last > 0).then(|| Duration::from_millis(now().saturating_sub(last)))
    }

    /// What it hangs in, and for how long.
    pub(super) fn stuck(&self) -> Option<Stuck> {
        let job = lock(&self.job).clone().filter(|_| self.last.load(Ordering::Relaxed) > 0)?;
        Some(Stuck { path: job.path, seconds: now().saturating_sub(self.since.load(Ordering::Relaxed)) / 1000 })
    }
}

/// A file a reader hangs in.
#[derive(Clone, Debug)]
pub(super) struct Stuck {
    pub path: PathBuf,
    pub seconds: u64,
}

/// The files a drive's readers have before them.
#[derive(Default)]
struct Queue {
    jobs: VecDeque<Job>,
    /// How many were ever put in: each knows its place, so what is read is taken in in the order of the folders whichever
    /// read ends first.
    places: u64,
}

pub(super) struct Shared {
    pub index: usize,
    pub volume: Volume,
    context: Arc<Context>,
    queue: Mutex<Queue>,
    changed: Condvar,
    large: Mutex<usize>,
    changed_large: Condvar,
    /// The whole import stops.
    stop: Arc<AtomicBool>,
    pause: Arc<AtomicBool>,
    /// The drive was taken away, or stopped answering for good: its files are left for when it is back.
    pub gone: AtomicBool,
}

impl Shared {
    fn over(&self) -> bool {
        self.stop.load(Ordering::Relaxed) || self.gone.load(Ordering::Relaxed)
    }

    /// Hand a file to the readers, waiting while too many are waiting already. `false`: nobody will read it.
    pub fn push(&self, mut job: Job) -> bool {
        let mut queue = lock(&self.queue);
        while queue.jobs.len() >= MOST_WAITING && !self.over() {
            queue = self.changed.wait_timeout(queue, Duration::from_millis(200)).unwrap_or_else(PoisonError::into_inner).0;
        }
        if self.over() {
            return false;
        }
        job.seq = queue.places;
        queue.places += 1;
        queue.jobs.push_back(job);
        self.changed.notify_one();
        true
    }

    /// A file to look at once more, before those that wait; it keeps its place (never waits itself: the session's own
    /// thread calls it).
    pub fn push_first(&self, job: Job) {
        lock(&self.queue).jobs.push_front(job);
        self.changed.notify_one();
    }

    fn next(&self, reading: &Reading) -> Option<Job> {
        let mut queue = lock(&self.queue);
        loop {
            if self.over() || reading.left.load(Ordering::Relaxed) {
                return None;
            }
            if !self.pause.load(Ordering::Relaxed)
                && let Some(job) = queue.jobs.pop_front()
            {
                // (the walk waits for room, readers for files: whoever it is, look again)
                self.changed.notify_one();
                return Some(job);
            }
            queue = self.changed.wait_timeout(queue, Duration::from_millis(200)).unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    pub fn waiting(&self) -> usize {
        lock(&self.queue).jobs.len()
    }

    pub fn wake(&self) {
        self.changed.notify_all();
    }
}

/// A drive's readers.
pub(super) struct Lane {
    pub shared: Arc<Shared>,
    readers: Vec<Arc<Reading>>,
    tx: SyncSender<Message>,
    patience: Patience,
}

/// What [`Lane::check`] found.
#[derive(Default)]
pub(super) struct Checked {
    /// Files the others no longer wait for (their place in the queue).
    pub stalled: Vec<InHand>,
    /// Files given up.
    pub gave_up: Vec<InHand>,
}

impl Lane {
    pub fn start(
        index: usize,
        volume: Volume,
        tx: SyncSender<Message>,
        context: Arc<Context>,
        (stop, pause): (Arc<AtomicBool>, Arc<AtomicBool>),
        patience: Patience,
    ) -> Lane {
        let shared = Arc::new(Shared {
            index,
            volume,
            context,
            queue: Mutex::default(),
            changed: Condvar::new(),
            large: Mutex::new(0),
            changed_large: Condvar::new(),
            stop,
            pause,
            gone: AtomicBool::new(false),
        });
        let mut lane = Lane { shared, readers: Vec::new(), tx, patience };
        lane.staff();
        lane
    }

    pub fn width(&self) -> usize {
        self.shared.volume.kind.width()
    }

    /// Readers that hang and are still waited for by nobody but the system.
    fn stuck_readers(&self) -> usize {
        self.readers.iter().filter(|r| r.left.load(Ordering::Relaxed)).count()
    }

    /// Reads that may hang before the drive counts as silent.
    fn most_stuck(&self) -> usize {
        self.width() * 2 + 4
    }

    /// As many readers at work as the drive bears, unless too many hang already.
    fn staff(&mut self) {
        while self.readers.len() - self.stuck_readers() < self.width() && self.stuck_readers() < self.most_stuck() {
            let reading = Arc::new(Reading::new(&self.shared));
            let (mine, shared, tx) = (Arc::clone(&reading), Arc::clone(&self.shared), self.tx.clone());
            let spawned = std::thread::Builder::new().name("add-photos".into()).spawn(move || {
                while let Some(job) = shared.next(&mine) {
                    let message = work(job, &shared.context, &shared, &mine);
                    mine.end();
                    if tx.send(message).is_err() {
                        break;
                    }
                }
            });
            match spawned {
                Ok(_) => self.readers.push(reading),
                Err(e) => {
                    log::error!("adding photos: no reader could be started: {e}");
                    return;
                }
            }
        }
    }

    /// Look after the readers: find those that hang, replace them, and give up on files that hung for too long.
    pub fn check(&mut self) -> Checked {
        let mut out = Checked::default();
        for r in &self.readers {
            let Some(silent) = r.silent_for() else { continue };
            let job = lock(&r.job).clone();
            if silent >= self.patience.stall && !r.left.swap(true, Ordering::Relaxed) {
                out.stalled.extend(job.clone());
            }
            if silent >= self.patience.give_up && !r.gave_up.swap(true, Ordering::Relaxed) {
                out.gave_up.extend(job);
            }
        }
        // a reader nobody waits for that came back has gone home (one that hangs keeps its place in the count)
        self.readers.retain(|r| !r.left.load(Ordering::Relaxed) || r.last.load(Ordering::Relaxed) > 0);
        if !self.shared.over() {
            self.staff();
        }
        if !self.answers() && self.readers.iter().all(|r| r.gave_up.load(Ordering::Relaxed)) {
            // (who waits for room in the queue has nothing to wait for)
            self.shared.gone.store(true, Ordering::Relaxed);
            self.shared.wake();
        }
        out
    }

    pub fn stuck(&self) -> Vec<Stuck> {
        let hanging = self.readers.iter().filter(|r| r.left.load(Ordering::Relaxed));
        let mut out: Vec<Stuck> = hanging.filter_map(|r| r.stuck()).collect();
        out.sort_by(|a, b| a.path.cmp(&b.path));
        out
    }

    /// The files being read now.
    pub fn reading(&self) -> usize {
        self.readers.iter().filter(|r| !r.left.load(Ordering::Relaxed) && r.last.load(Ordering::Relaxed) > 0).count()
    }

    /// Whether the drive answers: some reader is left to take a file.
    pub fn answers(&self) -> bool {
        self.readers.iter().any(|r| !r.left.load(Ordering::Relaxed))
    }

    /// Whether nothing more will come from this drive for now: nothing waits and nothing is read, or it is gone.
    pub fn idle(&self) -> bool {
        self.reading() == 0 && (self.shared.gone.load(Ordering::Relaxed) || self.shared.waiting() == 0)
    }
}
