use super::{
    CULL_EDGE, CullPicture, OfflineKeeperDisplay, Quality, THUMB_EDGE, key,
    worker::{Job, Product, SemanticPair},
};
use crate::{
    Session,
    reads::{Faces, Store},
};
use lightcraft_catalog::{Flag, MediaKind, PhotoId, Source as Origin};
use lightcraft_faces::yunet::Face;
use lightcraft_preview::{
    Hash128, Hasher128, Lru,
    pack::{Access, Class, Kind, Options, PackStore},
};
use lightcraft_reads::{Frame, Reading, Rect, Source, Verdict};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc::{self, Receiver, Sender},
};
use web_time::Instant;

const MAX_QUEUED: usize = 512;
const MAX_IN_FLIGHT: usize = 4;
const MAX_PER_VOLUME: usize = 2;
const CACHE_BYTES: usize = 256 << 20;
const FRAME_BYTES: usize = 48 << 20;
const THUMB_BYTES: usize = 32 << 20;
const CULL_BUDGET: u64 = 20 << 30;

pub(super) fn cache_key(key: Hash128, kind: Kind) -> Hash128 {
    Hasher128::new().u64(key.0 as u64).u64((key.0 >> 64) as u64).u64(kind as u64).finish()
}

struct Resources {
    pack: Option<Arc<PackStore>>,
    store: Arc<Store>,
    error: Option<String>,
}
impl Resources {
    fn open(dir: Option<PathBuf>, gate: Option<lightcraft_preview::WriteGate>) -> Self {
        let Some(dir) = dir else { return Self { pack: None, store: Arc::new(Store::default()), error: None } };
        if gate.as_ref().is_some_and(|g| !g()) {
            return Self {
                pack: None,
                store: Arc::new(Store::unavailable("library folder is unavailable".into())),
                error: Some("library folder is unavailable".into()),
            };
        }
        let budget = fs4::available_space(&dir).ok().map(|n| n / 10).unwrap_or(CULL_BUDGET).min(CULL_BUDGET);
        let mut options = Options::default();
        options.culls.budget = budget;
        let mut error = None;
        let pack = match PackStore::open(&dir.join("survey-packs"), &options) {
            Ok(p) => {
                if let Some(g) = gate.clone() {
                    p.set_gate(g);
                }
                // Surviving Run marks belong to a previous process/opening. This session pins its own run.
                let mut old = Vec::new();
                p.visit(Kind::Cull, |key, info| {
                    if info.class == Class::Run {
                        old.push(key)
                    }
                });
                p.set_class(Kind::Cull, &old, Class::Keep);
                Some(Arc::new(p))
            }
            Err(e) => {
                error = Some(e.to_string());
                None
            }
        };
        let write = pack.as_ref().is_some_and(|p| matches!(p.access(), Access::ReadWrite));
        let store = match Store::open(&dir.join("survey-reads"), write) {
            Ok(s) => {
                if let Some(g) = gate {
                    s.set_gate(g);
                }
                Arc::new(s)
            }
            Err(e) => {
                error = Some(e.to_string());
                Arc::new(Store::unavailable(e.to_string()))
            }
        };
        Self { pack, store, error }
    }
}
#[derive(Clone, Copy)]
struct Want {
    id: PhotoId,
    edge: usize,
    class: Class,
    priority: u8,
}
struct Finished {
    id: PhotoId,
    key: Hash128,
    class: Class,
    result: Result<Product, String>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct AnalyzeContext {
    member: PhotoId,
    selected: PhotoId,
    selection_generation: u64,
    recipe: Hash128,
    detail: bool,
}

struct AnalyzeFlight {
    context: AnalyzeContext,
    cancelled: Arc<AtomicBool>,
}

struct Flight {
    volume: String,
    since: Instant,
}
type Cached = (Hash128, CullPicture);
type CachedFrame = (Hash128, Arc<Frame>);
struct ReadIdentity {
    id: PhotoId,
    key: Hash128,
    stored: Option<Arc<crate::reads::Entry>>,
    full: Option<Arc<Frame>>,
}
impl PartialEq for ReadIdentity {
    fn eq(&self, other: &Self) -> bool {
        fn same<T>(a: &Option<Arc<T>>, b: &Option<Arc<T>>) -> bool {
            match (a, b) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            }
        }
        self.id == other.id && self.key == other.key && same(&self.stored, &other.stored) && same(&self.full, &other.full)
    }
}
type Signature = Vec<ReadIdentity>;
type Judged = (Signature, Verdict);

// One display-only request; a route change does not start another worker
// behind the retired one. No source path is handed to the worker.
type DisplayRequest = (PhotoId, [u64; 3]);
type DisplayAnswer = (Arc<DisplayReceipt>, Option<OfflineKeeperDisplay>);

#[derive(Default)]
struct KeeperDisplay {
    wanted: Option<DisplayRequest>,
    serial: u64,
    blocked: bool,
    cancel: Option<Arc<AtomicBool>>,
    flight: Option<Receiver<DisplayAnswer>>,
    answer: Option<DisplayAnswer>,
    // Block the actual admitted worker before its retained-pack read in a
    // deterministic lifecycle test; entirely absent from non-test builds.
    #[cfg(test)]
    before_read: Option<Arc<dyn Fn() + Send + Sync>>,
}

struct DisplayReceipt {
    request: DisplayRequest,
    serial: u64,
    recipe: Hash128,
    gone: AtomicU64,
    pack: Arc<PackStore>,
    store: Arc<Store>,
    resident: lightcraft_preview::pack::ResidentWitness,
    entry: Arc<crate::reads::Entry>,
}

fn display_photo(s: &Session, id: PhotoId) -> Option<&lightcraft_catalog::Photo> {
    if s.active() != Some(id) || s.selection.ids.as_slice() != [id] {
        return None;
    }
    let p = s.catalog.photo(id)?.as_ref();
    (p.in_library() && !p.is_video() && p.copy_of.is_none() && p.flag == Flag::Pick && s.media.availability.is_gone(p.library_file()?)).then_some(p)
}

impl DisplayReceipt {
    fn capture(s: &Session, request: DisplayRequest) -> Option<Self> {
        let (id, _) = request;
        let p = display_photo(s, id)?;
        let recipe = key(p);
        let gone = s.media.availability.display_gone_observation(p.library_file()?, None)?;
        let resources = s.survey.resources.as_ref()?;
        let pack = resources.pack.as_ref()?;
        let entry = resources.store.get(id, recipe)?;
        let packed = cache_key(recipe, Kind::Cull);
        let resident = pack.resident_witness(Kind::Cull, packed)?;
        let (w, h) = resident.dimensions();
        let (ew, eh) = entry.summary.size();
        if !matches!(entry.source, Source::File | Source::Render)
            || entry.source != entry.summary.source()
            || !entry.summary.is_current()
            || w == 0
            || h == 0
            || w.max(h) > CULL_EDGE as u32
            || (w, h) != (u32::from(ew), u32::from(eh))
            || resident.bytes() > 32 << 20
            || super::worker::picture_quality(w.max(h) as usize, p.width.max(p.height) as usize, entry.source) == Quality::StandIn
            || pack.info(Kind::Cull, packed)?.class != Class::Keep
            || s.survey.flight.contains_key(&id)
        {
            return None;
        }
        Some(Self {
            request,
            serial: s.survey.keeper_display.serial,
            recipe,
            gone: AtomicU64::new(gone),
            pack: pack.clone(),
            store: resources.store.clone(),
            resident,
            entry,
        })
    }

    // Owner identities and an existing in-memory index receipt, never a
    // comparison against original contents. Cold entries are historical only.
    fn current(&self, s: &Session) -> bool {
        let id = self.request.0;
        if s.survey.retired.load(Ordering::Acquire)
            || !s.survey.library.as_ref().is_some_and(|l| Arc::ptr_eq(l, &s.library_identity))
            || s.survey.keeper_display.wanted != Some(self.request)
            || s.survey.keeper_display.serial != self.serial
            || display_photo(s, id).is_none_or(|p| key(p) != self.recipe)
            || s.survey.flight.contains_key(&id)
        {
            return false;
        }
        let Some(path) = display_photo(s, id).and_then(|p| p.library_file()) else { return false };
        let Some(gone) = s.media.availability.display_gone_observation(path, Some(self.gone.load(Ordering::Relaxed))) else { return false };
        self.gone.store(gone, Ordering::Relaxed);
        let Some(resources) = s.survey.resources.as_ref() else { return false };
        resources.pack.as_ref().is_some_and(|p| Arc::ptr_eq(&self.pack, p))
            && Arc::ptr_eq(&self.store, &resources.store)
            && self.store.get(id, self.recipe).is_some_and(|e| Arc::ptr_eq(&self.entry, &e))
            && self.pack.info(Kind::Cull, cache_key(self.recipe, Kind::Cull)).is_some_and(|info| info.class == Class::Keep)
            && self.resident.is_current(&self.pack)
    }

    fn read(&self, retired: &AtomicBool, cancel: &AtomicBool, gate: &lightcraft_preview::WriteGate) -> Option<OfflineKeeperDisplay> {
        let (w, h) = self.resident.dimensions();
        let (w, h) = (w as usize, h as usize);
        let work = crate::memory::work_gate();
        let _memory = work.acquire(64usize.saturating_mul(1 << 20).saturating_add(self.resident.bytes() as usize * 2));
        if retired.load(Ordering::Acquire) || cancel.load(Ordering::Acquire) || !gate() {
            return None;
        }
        let picture = self.pack.read_exact_resident(&self.resident)?;
        if cancel.load(Ordering::Acquire) || retired.load(Ordering::Acquire) {
            return None;
        }
        if lightcraft_preview::jpeg_dims(picture.bytes()) != Some((w, h)) {
            return None;
        }
        let decoded = lightcraft_preview::decode_jpeg(picture.bytes())?;
        ((decoded.width, decoded.height) == (w, h)).then(|| OfflineKeeperDisplay(Arc::new(decoded)))
    }
}

// Bound the physical worker even through library close/reopen. Dropping a
// Session cannot cancel a positioned read already inside the OS.
static DISPLAY_BUSY: AtomicBool = AtomicBool::new(false);
struct DisplayPermit;
impl DisplayPermit {
    fn take() -> Option<Self> {
        DISPLAY_BUSY.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).ok().map(|_| Self)
    }
}
impl Drop for DisplayPermit {
    fn drop(&mut self) {
        DISPLAY_BUSY.store(false, Ordering::Release);
    }
}

// One selected Stage request, independent of survey Products and its LRU.
// Retiring a request does not free physically occupied worker capacity.
#[derive(Default)]
struct StageDisplay {
    wanted: Option<super::StageDisplayOwner>,
    flight: Option<StageFlight>,
    answer: Option<super::StageDisplayPicture>,
    seen: Option<u64>,
    blocked: bool,
    #[cfg(test)]
    before_publish: Option<Arc<dyn Fn(bool) + Send + Sync>>,
}
struct StageFlight {
    owner: super::StageDisplayOwner,
    cancelled: Arc<AtomicBool>,
    rx: Receiver<Option<super::StageDisplayPicture>>,
}
impl StageDisplay {
    fn retire(&mut self) {
        self.wanted = None;
        self.answer = None;
        self.seen = None;
        self.blocked = false;
        if let Some(flight) = &self.flight {
            flight.cancelled.store(true, Ordering::Release);
        }
    }
}

static STAGE_DISPLAY_BUSY: AtomicBool = AtomicBool::new(false);
static STAGE_DISPLAY_SERIAL: AtomicU64 = AtomicU64::new(1);
struct StagePermit;
impl StagePermit {
    fn take() -> Option<Self> {
        STAGE_DISPLAY_BUSY.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).ok().map(|_| Self)
    }
}
impl Drop for StagePermit {
    fn drop(&mut self) {
        STAGE_DISPLAY_BUSY.store(false, Ordering::Release);
    }
}

fn stage_eligible(s: &Session, id: PhotoId) -> bool {
    // This first bounded lane is for original import-look pixels; prepared
    // model corrections/edited recipes stay with the established render lane.
    // Never substitute a different look, Preview, Smart or online-only source.
    s.catalog.photo(id).is_some_and(|p| {
        p.in_library()
            && !p.is_video()
            && p.copy_of.is_none()
            && crate::import::has_import_look(p)
            && p.library_file().is_some_and(|path| !s.media.availability.is_gone(path))
    })
}

fn stage_owner_current(s: &Session, owner: &super::StageDisplayOwner) -> bool {
    s.stage_display_owner(owner.host.clone()).as_ref() == Some(owner)
}

fn collect_stage(s: &mut Session) {
    let Some(flight) = s.survey.stage_display.flight.take() else { return };
    match flight.rx.try_recv() {
        Ok(answer) => {
            if !flight.cancelled.load(Ordering::Acquire)
                && s.survey.stage_display.wanted.as_ref() == Some(&flight.owner)
                && stage_owner_current(s, &flight.owner)
            {
                s.survey.stage_display.blocked = answer.is_none();
                s.survey.stage_display.answer = answer;
            }
        }
        Err(mpsc::TryRecvError::Empty) => s.survey.stage_display.flight = Some(flight),
        Err(mpsc::TryRecvError::Disconnected) => {
            if s.survey.stage_display.wanted.as_ref() == Some(&flight.owner) {
                s.survey.stage_display.blocked = true;
            }
        }
    }
}

fn make_stage_job(s: &mut Session, owner: &super::StageDisplayOwner, cancelled: Arc<AtomicBool>) -> Option<super::worker::StageDisplayJob> {
    let p = s.catalog.photo(owner.member)?.clone();
    let Origin::File { path } = &p.source else { return None };
    let jpeg = p.kind == MediaKind::Image && matches!(p.format.to_ascii_lowercase().as_str(), "jpg" | "jpeg");
    let mut render = if jpeg { None } else { s.render_job(owner.member, CULL_EDGE, CULL_EDGE, false, true) };
    if let Some(j) = &mut render {
        j.cache = None;
        j.view_cache = None;
        j.stages = None;
        // No proxy read or new AI correction in this isolated display lane.
        use crate::media::SourceRef;
        match &mut j.source {
            SourceRef::File { fallback, denoise, camera_profile, .. } if denoise.is_none() && camera_profile.is_none() => *fallback = None,
            _ => return None,
        }
        if j.ai_defringe.is_some() {
            return None;
        }
    }
    if !jpeg && render.is_none() {
        return None;
    }
    Some(super::worker::StageDisplayJob {
        retired: s.survey.retired.clone(),
        cancelled,
        path: path.clone(),
        expected_size: p.file_size,
        modified: p.modified,
        original_edge: p.width.max(p.height) as usize,
        jpeg,
        render,
    })
}

pub struct Survey {
    retired: Arc<AtomicBool>,
    library: Option<Arc<()>>,
    opening: Option<Receiver<Resources>>,
    resources: Option<Resources>,
    keeper_display: KeeperDisplay,
    stage_display: StageDisplay,
    pending: VecDeque<Want>,
    queued: HashSet<PhotoId>,
    flight: HashMap<PhotoId, Flight>,
    // Host-only fresh exposure action; never part of the ordinary scan queue.
    analyze_context: Option<AnalyzeContext>,
    analyze_nonce: u64,
    analyze_cancelled_context: Option<AnalyzeContext>,
    analyze_flight: Option<AnalyzeFlight>,
    // Bounded fail-closed set: a failed fresh pair is not cold-pack authority
    // in this session. Further explicit clicks stop at capacity.
    analyze_failed: HashSet<(PhotoId, Hash128)>,
    tx: Sender<Finished>,
    rx: Receiver<Finished>,
    // Actual joint worker receipt, never rebuilt from cold cache.
    semantic_pairs: Lru<PhotoId, SemanticPair>,
    pictures: Lru<PhotoId, Cached>,
    thumbs: Lru<PhotoId, Cached>,
    frames: Lru<PhotoId, CachedFrame>,
    shared_faces: Lru<PhotoId, (Hash128, Vec<Face>)>,
    errors: HashMap<PhotoId, (Hash128, String, Instant)>,
    warm: Vec<PhotoId>,
    /// Snapshot of run keys pinned in the pack. Bounded to what callers request.
    pinned: HashSet<Hash128>,
    detector: Option<Arc<lightcraft_faces::yunet::Detector>>,
    detector_checked: bool,
    detector_error: Option<String>,
    retry_at: Option<Instant>,
    retry_secs: u64,
    scan_total: u64,
    scan_examined: u64,
    paused: bool,
    scan: Option<Scan>,
    auto_count: Option<usize>,
    import_watermark: Option<PhotoId>,
    completed: u64,
    decoded: u64,
    failed: u64,
    last_error: Option<String>,
    verdicts: Lru<PhotoId, Judged>,
    verdict_job: Option<Receiver<Judged>>,
    activity: Option<crate::activity::TaskGuard>,
}
struct Scan {
    ids: VecDeque<PhotoId>,
    cursor: Option<PhotoId>,
    all: bool,
    undecided: bool,
    started: Instant,
}

impl Default for Survey {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            retired: Arc::new(AtomicBool::new(false)),
            library: None,
            opening: None,
            resources: None,
            keeper_display: KeeperDisplay::default(),
            stage_display: StageDisplay::default(),
            pending: VecDeque::new(),
            queued: HashSet::new(),
            flight: HashMap::new(),
            analyze_context: None,
            analyze_nonce: 0,
            analyze_cancelled_context: None,
            analyze_flight: None,
            analyze_failed: HashSet::new(),
            tx,
            rx,
            semantic_pairs: Lru::new(512),
            pictures: Lru::new(CACHE_BYTES),
            thumbs: Lru::new(THUMB_BYTES),
            frames: Lru::new(FRAME_BYTES),
            shared_faces: Lru::new(8 << 20),
            errors: HashMap::new(),
            warm: Vec::new(),
            pinned: HashSet::new(),
            detector: None,
            detector_checked: false,
            detector_error: None,
            retry_at: None,
            retry_secs: 30,
            scan_total: 0,
            scan_examined: 0,
            paused: false,
            scan: None,
            auto_count: None,
            import_watermark: None,
            completed: 0,
            decoded: 0,
            failed: 0,
            last_error: None,
            verdicts: Lru::new(64 << 20),
            verdict_job: None,
            activity: None,
        }
    }
}

impl Drop for Survey {
    fn drop(&mut self) {
        self.retired.store(true, Ordering::Release);
        self.stage_display.retire();
        if let Some(flight) = &self.analyze_flight {
            flight.cancelled.store(true, Ordering::Release);
        }
    }
}
fn follow(s: &mut Session) {
    if !s.survey.library.as_ref().is_some_and(|l| Arc::ptr_eq(l, &s.library_identity)) {
        s.survey = Survey::default();
        s.survey.library = Some(s.library_identity.clone());
        let dir = s.library.as_ref().filter(|l| l.on_disk).map(|l| l.dir.clone());
        let gate = s.library.as_ref().and_then(|l| l.survey_gate());
        if dir.is_none() {
            s.survey.resources = Some(Resources::open(None, None));
            return;
        }
        let (tx, rx) = mpsc::channel();
        s.survey.opening = Some(rx);
        let activity = s.activity.clone();
        let retired = s.survey.retired.clone();
        if let Err(e) = std::thread::Builder::new().name("survey-open".into()).spawn(move || {
            if !retired.load(Ordering::Acquire) {
                let resources = Resources::open(dir, gate);
                if !retired.load(Ordering::Acquire) {
                    let _ = tx.send(resources);
                    activity.wake();
                }
            }
        }) {
            s.survey.last_error = Some(e.to_string());
            s.survey.opening = None;
        }
    }
    if let Some(rx) = &s.survey.opening {
        match rx.try_recv() {
            Ok(res) => {
                s.survey.last_error = res.error.clone();
                s.survey.resources = Some(res);
                s.survey.opening = None;
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                s.survey.opening = None;
                s.survey.last_error = Some("could not open the survey store".into());
            }
            Err(mpsc::TryRecvError::Empty) => {}
        }
    }
}

fn detector(s: &mut Session) {
    if !s.survey.detector_checked {
        match crate::cmd::face_detect::detector(s) {
            Ok(d) => {
                s.survey.detector = Some(d);
                s.survey.detector_error = None;
            }
            Err(e) => {
                s.survey.detector = None;
                s.survey.detector_error = Some(e.into_error("reads.scan").to_string());
            }
        }
        s.survey.detector_checked = true;
    }
}

fn volume(p: &Origin) -> String {
    let Origin::File { path } = p else { return "demo".into() };
    let p = Path::new(path);
    #[cfg(target_os = "linux")]
    if let Ok(table) = std::fs::read_to_string("/proc/self/mountinfo") {
        let best = table.lines().filter_map(|line| line.split_whitespace().nth(4)).filter(|at| p.starts_with(at)).max_by_key(|at| at.len());
        if let Some(at) = best {
            return at.to_owned();
        }
    }
    if let Ok(path) = p.strip_prefix("/Volumes")
        && let Some(part) = path.components().next()
    {
        return format!("/Volumes/{}", part.as_os_str().to_string_lossy());
    }
    #[cfg(windows)]
    if let Some(std::path::Component::Prefix(prefix)) = p.components().next() {
        return prefix.as_os_str().to_string_lossy().into_owned();
    }
    "/".into()
}

fn eligible(s: &Session, id: PhotoId) -> bool {
    s.catalog.photo(id).is_some_and(|p| p.in_library() && !p.is_video())
}
fn queue(s: &mut Session, mut w: Want, first: bool) {
    if !eligible(s, w.id) || s.survey.flight.contains_key(&w.id) {
        return;
    }
    let Some(p) = s.catalog.photo(w.id) else { return };
    let k = key(p);
    if w.edge <= THUMB_EDGE && s.survey.thumbs.peek(&w.id).is_some_and(|(pk, _)| *pk == k) {
        return;
    }
    // A warm picture/read created while the detector was missing is not a completed face read.
    // Once a detector is available, allow the same decision-sized work to upgrade those readings.
    let needs_faces = w.edge > THUMB_EDGE
        && s.survey.detector.is_some()
        && s.survey.resources.as_ref().and_then(|r| r.store.get(w.id, k)).is_some_and(|e| e.faces == Faces::NotAnalyzed);
    if let Some((pk, pic)) = s.survey.pictures.peek(&w.id)
        && !needs_faces
        && *pk == k
        && (pic.quality != Quality::StandIn
            && (pic.image.width.max(pic.image.height)
                >= w.edge.min(if p.width.max(p.height) == 0 { w.edge } else { p.width.max(p.height) as usize })
                || (w.edge <= CULL_EDGE && pic.source == Source::Preview)))
        && (w.class != Class::Run
            || s.survey.frames.peek(&w.id).is_some_and(|(k2, _)| *k2 == k)
            || s.survey.resources.as_ref().is_some_and(|r| r.store.forgotten(w.id)))
    {
        return;
    }
    if s.survey.errors.get(&w.id).is_some_and(|(old, _, at)| *old == k && at.elapsed().as_secs() < 30) {
        return;
    }
    if s.survey.queued.contains(&w.id) {
        if !first {
            return;
        }
        if let Some(q) = s.survey.pending.iter().find(|q| q.id == w.id) {
            if q.priority > w.priority {
                return;
            }
            w.edge = w.edge.max(q.edge);
            w.class = w.class.max(q.class);
        }
        s.survey.queued.remove(&w.id);
        s.survey.pending.retain(|q| q.id != w.id);
    }
    if s.survey.pending.len() >= MAX_QUEUED {
        if !first || s.survey.pending.back().is_some_and(|q| q.priority > w.priority) {
            return;
        }
        if let Some(old) = s.survey.pending.pop_back() {
            s.survey.queued.remove(&old.id);
        }
    }
    s.survey.queued.insert(w.id);
    let at = s
        .survey
        .pending
        .iter()
        .position(|q| if first { q.priority <= w.priority } else { q.priority < w.priority })
        .unwrap_or(s.survey.pending.len());
    s.survey.pending.insert(at, w);
}
fn already(s: &Session, id: PhotoId) -> bool {
    let Some(p) = s.catalog.photo(id) else { return true };
    let Some(res) = &s.survey.resources else { return false };
    let k = key(p);
    let Some(e) = res.store.get(id, k) else {
        return res.store.forgotten(id) && res.pack.as_ref().is_some_and(|pack| pack.contains(Kind::Thumb, cache_key(k, Kind::Thumb)));
    };
    if let Some(look) = e.summary.look() {
        s.catalog.add_look_hashes(&[(id, look)]);
    }
    if e.faces != Faces::Analyzed && s.survey.detector.is_some() {
        return false;
    }
    res.pack.as_ref().is_none_or(|pack| pack.contains(Kind::Thumb, cache_key(k, Kind::Thumb)))
}

fn fill(s: &mut Session) {
    for _ in 0..128 {
        if s.survey.pending.len() >= MAX_QUEUED {
            break;
        }
        let Some(scan) = s.survey.scan.as_mut() else { break };
        let id = if let Some(id) = scan.ids.pop_front() {
            id
        } else if !scan.all {
            s.survey.scan = None;
            break;
        } else if let Some(p) = s.catalog.photos_before(scan.cursor).next() {
            scan.cursor = Some(p.id);
            p.id
        } else if scan.undecided {
            scan.cursor = None;
            scan.undecided = false;
            continue;
        } else {
            s.survey.scan = None;
            break;
        };
        let keep = s.catalog.photo(id).is_some_and(|p| p.flag == Flag::None);
        if s.survey.scan.as_ref().is_some_and(|scan| scan.all && scan.undecided != keep) {
            continue;
        }
        s.survey.scan_examined += 1;
        if !eligible(s, id) || already(s, id) {
            continue;
        }
        // A targeted, explicit Reads request already decodes the member at
        // canonical size. Retain those pixels even for a decided photo, so
        // a later opt-in Library aesthetic request need not read the original
        // or enter Review. Automatic archive Rest work remains Thumb-only.
        let targeted = s.survey.scan.as_ref().is_some_and(|scan| !scan.all);
        let class = if keep || targeted { Class::Keep } else { Class::Rest };
        queue(s, Want { id, edge: CULL_EDGE, class, priority: u8::from(keep) }, false);
    }
}

fn shareable(p: &lightcraft_catalog::Photo) -> bool {
    crate::import::has_import_look(p)
        && (p.kind == MediaKind::Raw || (p.kind == MediaKind::Image && matches!(p.format.to_ascii_lowercase().as_str(), "jpeg" | "jpg")))
}

fn as_detection(e: &crate::reads::Entry) -> Option<Vec<Face>> {
    if e.faces != Faces::Analyzed || !matches!(e.source, Source::File | Source::Preview) {
        return None;
    }
    Some(
        e.boxes.iter().map(|f| Face { x0: f.rect[0], y0: f.rect[1], x1: f.rect[2], y1: f.rect[3], score: f.score, landmarks: f.landmarks }).collect(),
    )
}

fn make_job(s: &mut Session, w: Want) -> Option<Job> {
    let p = s.catalog.photo(w.id)?.clone();
    let k = key(&p);
    let res = s.survey.resources.as_ref()?;
    let pack = res.pack.clone();
    let store = res.store.clone();
    let detected = if shareable(&p) && s.survey.detector.is_some() {
        s.survey
            .shared_faces
            .peek(&w.id)
            .filter(|(pk, _)| *pk == k)
            .map(|(_, v)| v.clone())
            .or_else(|| store.get(w.id, k).as_deref().and_then(as_detection))
    } else {
        None
    };
    let edited = !crate::import::has_import_look(&p);
    let jpeg = !edited && p.kind == MediaKind::Image && matches!(p.format.to_ascii_lowercase().as_str(), "jpg" | "jpeg");
    let embedded = if !edited && !crate::media::uses_infrared(&p, &p.develop) { s.scan_preview_of(&p) } else { None };
    let target = w.edge.clamp(CULL_EDGE, 8192);
    let mut render = s.render_job(w.id, target, target, false, true);
    if let Some(j) = render.as_mut() {
        j.cache = None;
        j.view_cache = None;
        j.stages = None;
    }
    let mut old = Vec::new();
    if w.priority >= 3 {
        let (salted, original) = s.view_keys(&p, true);
        old.extend(original.into_iter().chain([salted]).map(|k| (s.media.rendered.clone(), k)));
        for edge in crate::media::THUMB_SIZES.into_iter().rev() {
            if let Some(thumb) = s.queued_thumb_job(w.id, edge) {
                old.extend(thumb.cache_reads().map(|(cache, k)| (cache.clone(), k)));
                if let Some((cache, k, _)) = s.quick_thumb_job(&thumb).and_then(|j| j.embedded_cache) {
                    old.push((cache, k));
                }
            }
        }
    }
    let focus =
        if edited { None } else { p.meta.focus.as_ref().map(|f| Rect::new(f.rect.x0 as f32, f.rect.y0 as f32, f.rect.x1 as f32, f.rect.y1 as f32)) };
    Some(Job {
        id: w.id,
        key: k,
        retired: s.survey.retired.clone(),
        target,
        thumb_only: w.edge <= THUMB_EDGE,
        fresh_aesthetic: false,
        original_edge: p.width.max(p.height) as usize,
        class: w.class,
        origin: p.source.clone(),
        expected_size: p.file_size,
        modified: p.modified,
        jpeg,
        embedded,
        render,
        old,
        detector: s.survey.detector.clone(),
        detected,
        focus,
        bias: p.meta.exposure_bias.filter(|b| b.is_finite()).map(|b| (b * 3.0).round() as i8),
        store,
        pack,
        keep_cull: w.class != Class::Rest,
        aesthetic: if w.edge > THUMB_EDGE && target == CULL_EDGE { s.aesthetics.interest(w.id, k) } else { None },
    })
}

fn dispatch(s: &mut Session) {
    // A just-unpaused or closed Stage worker must physically leave before
    // ordinary dispatch refills all four slots (including across openings).
    if STAGE_DISPLAY_BUSY.load(Ordering::Acquire) {
        return;
    }
    let mut inspected = 0;
    while s.survey.flight.len() < MAX_IN_FLIGHT && inspected < s.survey.pending.len() {
        let Some(w) = s.survey.pending.pop_front() else { break };
        s.survey.queued.remove(&w.id);
        let Some(p) = s.catalog.photo(w.id) else { continue };
        let vol = volume(&p.source);
        if (shareable(p) && s.faces.in_flight.contains(&w.id)) || s.survey.flight.values().filter(|f| f.volume == vol).count() >= MAX_PER_VOLUME {
            s.survey.pending.push_back(w);
            s.survey.queued.insert(w.id);
            inspected += 1;
            continue;
        }
        let prior = s.media.availability.for_prefetch();
        let visible = std::mem::replace(&mut s.media.availability, prior);
        let made = make_job(s, w);
        s.media.availability = visible;
        let Some(job) = made else { continue };
        let k = job.key;
        let tx = s.survey.tx.clone();
        let activity = s.activity.clone();
        s.survey.flight.insert(w.id, Flight { volume: vol, since: Instant::now() });
        if let Err(e) = std::thread::Builder::new().name("survey-photo".into()).spawn(move || {
            let result = crate::guard::catch("surveying a photo", || super::worker::run(job)).and_then(|x| x);
            let _ = tx.send(Finished { id: w.id, key: k, class: w.class, result });
            activity.wake();
        }) {
            s.survey.flight.remove(&w.id);
            s.survey.errors.insert(w.id, (k, e.to_string(), Instant::now()));
            s.survey.failed += 1;
        }
        inspected = 0;
    }
}

fn read_signature(s: &Session, frames: &[PhotoId]) -> Signature {
    frames
        .iter()
        .map(|&id| {
            let k = s.catalog.photo(id).map_or(Hash128(0), |p| key(p));
            let stored = s.survey.resources.as_ref().and_then(|r| r.store.get(id, k));
            let full = s.survey.frames.peek(&id).filter(|(pk, _)| *pk == k).map(|(_, f)| f.clone());
            ReadIdentity { id, key: k, stored, full }
        })
        .collect::<Signature>()
}

fn collect_verdict(s: &mut Session) {
    if let Some(rx) = &s.survey.verdict_job {
        match rx.try_recv() {
            Ok(v) => {
                if let Some(first) = v.0.first() {
                    let cost = v.0.len().saturating_mul(1024).saturating_add(v.0.iter().filter(|i| i.full.is_some()).count().saturating_mul(2 << 20));
                    s.survey.verdicts.insert(first.id, v, cost);
                }
                s.survey.verdict_job = None;
            }
            Err(mpsc::TryRecvError::Disconnected) => s.survey.verdict_job = None,
            Err(mpsc::TryRecvError::Empty) => {}
        }
    }
}

fn retry_offline(s: &mut Session, why: &str) {
    if (why.contains("original is unavailable") || why.contains("online only")) && s.survey.retry_at.is_none() {
        s.survey.retry_at = Some(Instant::now() + std::time::Duration::from_secs(s.survey.retry_secs));
    }
}
fn collect(s: &mut Session) {
    let mut looks = Vec::new();
    while let Ok(done) = s.survey.rx.try_recv() {
        s.survey.flight.remove(&done.id);
        if s.survey.analyze_flight.as_ref().is_some_and(|f| f.context.member == done.id) {
            let Some(flight) = s.survey.analyze_flight.take() else { continue };
            s.survey.analyze_nonce = next_analyze_nonce();
            let joint = done.result.as_ref().ok().and_then(|product| product.semantic_pair.as_ref()).is_some_and(|pair| {
                s.survey.resources.as_ref().and_then(|r| r.pack.as_ref().map(|pack| pair.current(done.id, done.key, pack, &r.store))).unwrap_or(false)
            });
            let partial = s.survey.resources.as_ref().is_some_and(|r| {
                r.store.get(done.id, done.key).is_some()
                    || r.pack.as_ref().is_some_and(|pack| pack.contains(Kind::Cull, cache_key(done.key, Kind::Cull)))
            });
            if !joint && partial {
                s.survey.analyze_failed.insert((done.id, done.key));
            }
            // Never deliver an expired owned source result to the aesthetic service.
            if flight.cancelled.load(Ordering::Acquire)
                || current_analyze_context(s, flight.context.member, flight.context.detail) != Some(flight.context)
                || s.survey.analyze_context != Some(flight.context)
            {
                continue;
            }
        }
        if s.catalog.photo(done.id).is_none_or(|p| key(p) != done.key) {
            continue;
        }
        match done.result {
            Ok(product) => {
                if let Some(pair) = product.semantic_pair
                    && let Some(resources) = &s.survey.resources
                    && let Some(pack) = &resources.pack
                    && !s.survey.retired.load(Ordering::Acquire)
                    && pair.current(done.id, done.key, pack, &resources.store)
                {
                    s.survey.analyze_failed.remove(&(done.id, done.key));
                    s.survey.semantic_pairs.insert(done.id, pair, 1);
                }
                if let Some(attempt) = product.aesthetic {
                    s.aesthetics.receive(&s.catalog, attempt);
                }
                let count = |img: &lightcraft_raster::Rgba8| img.data.len() * 4;
                let cost = count(&product.picture.image);
                let stand_in = product.picture.quality == Quality::StandIn;
                if !stand_in || s.survey.pictures.peek(&done.id).is_none_or(|(k, p)| *k != done.key || p.quality == Quality::StandIn) {
                    s.survey.pictures.insert(done.id, (done.key, product.picture), cost);
                }
                let thumb = super::CullPicture {
                    image: product.thumb,
                    quality: Quality::StandIn,
                    source: Source::Unknown,
                    stamp: super::presentation_stamp(done.key, Quality::StandIn),
                };
                let cost = count(&thumb.image);
                s.survey.thumbs.insert(done.id, (done.key, thumb), cost);
                if let Some(frame) = product.frame
                    && !s.survey.resources.as_ref().is_some_and(|r| r.store.forgotten(done.id))
                {
                    if let Some(look) = frame.summary().look() {
                        looks.push((done.id, look));
                    }
                    if done.class == Class::Run {
                        s.survey.frames.insert(done.id, (done.key, frame), 2 << 20);
                    }
                }
                // A failed persistence attempt can leave the old NotAnalyzed entry in the
                // store even with a valid, non-stand-in picture. Keep its bounded per-key
                // cooldown: otherwise warm priority would repeat face detection every tick.
                let incomplete_faces = product.error.is_some()
                    && s.survey.detector.is_some()
                    && s.survey.resources.as_ref().and_then(|r| r.store.get(done.id, done.key)).is_some_and(|e| e.faces == Faces::NotAnalyzed);
                if let Some(error) = product.error {
                    if stand_in {
                        retry_offline(s, &error);
                        s.survey.failed += 1;
                    }
                    if stand_in || incomplete_faces {
                        s.survey.errors.insert(done.id, (done.key, error.clone(), Instant::now()));
                    }
                    s.survey.last_error = Some(error);
                }
                s.survey.completed += 1;
                s.survey.decoded += u64::from(product.decoded);
                if !stand_in && !incomplete_faces {
                    s.survey.errors.remove(&done.id);
                }
                if done.class == Class::Run {
                    let pack_key = cache_key(done.key, Kind::Cull);
                    if !s.survey.pinned.contains(&pack_key)
                        && let Some(pack) = s.survey.resources.as_ref().and_then(|r| r.pack.as_ref())
                    {
                        pack.set_class(Kind::Cull, &[pack_key], Class::Keep);
                    }
                }
            }
            Err(e) => {
                retry_offline(s, &e);
                s.survey.errors.insert(done.id, (done.key, e, Instant::now()));
                s.survey.failed += 1;
            }
        }
    }
    if s.survey.errors.len() > 2048 {
        s.survey.errors.clear();
    }
    if !looks.is_empty() {
        s.catalog.add_look_hashes(&looks);
    }
}

// The token is UI-local authority, not a cache key or persisted identifier.
// Never reuse a retired native button for a different exposure/consent/action.
fn next_analyze_nonce() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn current_analyze_context(s: &Session, member: PhotoId, detail: bool) -> Option<AnalyzeContext> {
    if s.view_updating() {
        return None;
    }
    if !s.survey.library.as_ref().is_some_and(|lib| Arc::ptr_eq(lib, &s.library_identity)) || s.survey.retired.load(Ordering::Acquire) {
        return None;
    }
    let [selected] = s.selection.ids.as_slice() else { return None };
    if s.selection.active != Some(*selected) || member != if detail { *selected } else { s.catalog.shown_for(*selected) } {
        return None;
    }
    let photo = s.catalog.photo(member).filter(|p| p.in_library() && !p.is_video())?;
    let path = photo.library_file()?;
    if s.media.availability.is_gone(path) {
        return None;
    }
    let recipe = key(photo);
    // Interest proves the qualified (or private test) runner still owns this exact member.
    s.aesthetics.interest(member, recipe)?;
    Some(AnalyzeContext { member, selected: *selected, selection_generation: s.selection.ids.generation(), recipe, detail })
}

impl Session {
    /// Trusted UI host observation. Not a serializable command and never a source read.
    pub(crate) fn aesthetic_observe_library_context(&mut self, member: Option<PhotoId>, detail: bool) {
        if member.is_some() {
            follow(self);
        }
        let context = member.and_then(|id| current_analyze_context(self, id, detail));
        if context != self.survey.analyze_context {
            self.aesthetic_cancel_fresh();
            self.survey.analyze_cancelled_context = None;
            self.survey.analyze_nonce = next_analyze_nonce();
        }
        self.survey.analyze_context = context;
    }

    /// Fresh pair only: legacy Reads without Cull or partial writes require paired
    /// transactional repair. Do not guess that any dash is safe to remeasure.
    pub fn aesthetic_analyze_available(&self, member: PhotoId) -> bool {
        let Some(context) = self.survey.analyze_context.filter(|c| c.member == member) else { return false };
        if current_analyze_context(self, member, context.detail) != Some(context)
            || self.survey.analyze_flight.is_some()
            || STAGE_DISPLAY_BUSY.load(Ordering::Acquire)
            || self.survey.analyze_failed.len() >= 512
            || self.survey.analyze_failed.contains(&(member, context.recipe))
            || !self.semantic_survey_idle()
            || self.faces.in_flight.contains(&member)
            || self.survey.errors.get(&member).is_some_and(|(k, _, at)| *k == context.recipe && at.elapsed().as_secs() < 30)
        {
            return false;
        }
        let Some(resources) = &self.survey.resources else { return false };
        let Some(pack) = &resources.pack else { return false };
        matches!(pack.access(), Access::ReadWrite)
            && resources.store.writable()
            && !resources.store.forgotten(member)
            && resources.store.get(member, context.recipe).is_none()
            && !pack.contains(Kind::Cull, cache_key(context.recipe, Kind::Cull))
    }

    /// Stable only while the exact observed Library selection and action
    /// lifetime are owned. Bind native widget IDs to this value.
    pub fn aesthetic_analyze_nonce(&self, member: PhotoId) -> Option<u64> {
        let context = self.survey.analyze_context.filter(|c| c.member == member)?;
        (current_analyze_context(self, member, context.detail) == Some(context)).then_some(self.survey.analyze_nonce)
    }

    pub fn aesthetic_analyze_busy(&self, member: PhotoId) -> bool {
        self.survey.analyze_flight.as_ref().is_some_and(|f| f.context.member == member && !f.cancelled.load(Ordering::Acquire))
    }

    pub fn aesthetic_cancel_fresh(&mut self) {
        if let Some(flight) = &self.survey.analyze_flight
            && !flight.cancelled.swap(true, Ordering::AcqRel)
        {
            self.survey.analyze_cancelled_context = Some(flight.context);
            self.survey.analyze_nonce = next_analyze_nonce();
        }
    }

    /// A single synchronous owner admission, but never a blocking decode or
    /// ordinary queue/scan. The existing single worker flight slot is shared
    /// with normal work until this worker actually drains.
    pub fn aesthetic_analyze_fresh(&mut self, member: PhotoId) -> bool {
        if !self.aesthetic_analyze_available(member) {
            return false;
        }
        let Some(context) = self.survey.analyze_context else { return false };
        let Some(p) = self.catalog.photo(member) else { return false };
        let vol = volume(&p.source);
        let prior = self.media.availability.for_prefetch();
        let visible = std::mem::replace(&mut self.media.availability, prior);
        let made = make_job(self, Want { id: member, edge: CULL_EDGE, class: Class::Keep, priority: 1 });
        self.media.availability = visible;
        let Some(mut job) = made else { return false };
        if job.key != context.recipe {
            return false;
        }
        let cancelled = Arc::new(AtomicBool::new(false));
        // Survey drop also retires this per-click flag. No unrelated worker is retired.
        job.retired = cancelled.clone();
        // Do not offer an in-flight speculative tensor. Only the normal exact
        // persisted pair may subsequently feed the existing pack-only provider.
        job.aesthetic = None;
        job.fresh_aesthetic = true;
        // This consent is for aesthetics, not additional face inference.
        job.detector = None;
        job.detected = None;
        let tx = self.survey.tx.clone();
        let activity = self.activity.clone();
        let recipe = context.recipe;
        self.survey.flight.insert(member, Flight { volume: vol, since: Instant::now() });
        self.survey.analyze_cancelled_context = None;
        self.survey.analyze_nonce = next_analyze_nonce();
        self.survey.analyze_flight = Some(AnalyzeFlight { context, cancelled });
        if let Err(e) = std::thread::Builder::new().name("survey-photo".into()).spawn(move || {
            let result = crate::guard::catch("analyzing a photo", || super::worker::run(job)).and_then(|x| x);
            let _ = tx.send(Finished { id: member, key: recipe, class: Class::Keep, result });
            activity.wake();
        }) {
            self.survey.flight.remove(&member);
            self.survey.analyze_flight = None;
            self.survey.errors.insert(member, (recipe, e.to_string(), Instant::now()));
            return false;
        }
        true
    }

    pub(crate) fn aesthetic_collect_fresh(&mut self) -> bool {
        if let Some(flight) = &self.survey.analyze_flight {
            if self.survey.analyze_context != Some(flight.context)
                || current_analyze_context(self, flight.context.member, flight.context.detail) != Some(flight.context)
            {
                self.aesthetic_cancel_fresh();
            }
            collect(self); // drains completions, never fills or dispatches a normal scan.
        }
        self.survey.analyze_flight.is_some()
    }

    /// No pumping or resource opening. First supervised semantic preflight
    /// may only use a settled survey with no queued, in-flight or scan work.
    /// This is not an admission permit; the future host must prevent new
    /// background dispatch during an admitted request, and yield to Review.
    pub(crate) fn semantic_survey_idle(&self) -> bool {
        self.survey.resources.is_some()
            && self.survey.opening.is_none()
            && self.survey.pending.is_empty()
            && self.survey.queued.is_empty()
            && self.survey.flight.is_empty()
            && self.survey.scan.is_none()
            && self.survey.verdict_job.is_none()
            && !STAGE_DISPLAY_BUSY.load(Ordering::Acquire)
    }

    /// Owner-side no-I/O observation. Only the current exposed physical lead's
    /// actual newly committed pair can witness a semantic row.
    pub(crate) fn semantic_witness(&self, member: PhotoId) -> Option<crate::semantic_service::Witness> {
        if self.survey.retired.load(Ordering::Acquire)
            || !self.survey.library.as_ref().is_some_and(|l| Arc::ptr_eq(l, &self.library_identity))
            || self.catalog.shown_for(member) != member
        {
            return None;
        }
        let photo = self.catalog.photo(member).filter(|p| p.in_library() && !p.is_video())?;
        let presence = self.media.availability.semantic_presence(photo.library_file()?)?;
        let recipe = key(photo);
        let resources = self.survey.resources.as_ref()?;
        let pack = resources.pack.as_ref()?;
        let entry = resources.store.get(member, recipe)?;
        let resident = pack.resident_witness(Kind::Cull, cache_key(recipe, Kind::Cull))?;
        let pair = self.survey.semantic_pairs.peek(&member)?;
        if !pair.current(member, recipe, pack, &resources.store)
            || !pair.matches(&resident, &entry)
            || resident.bytes() > 32 << 20
            || entry.source == Source::Unknown
            || entry.source != entry.summary.source()
        {
            return None;
        }
        let (w, h) = resident.dimensions();
        let (ew, eh) = entry.summary.size();
        if w == 0 || h == 0 || w.max(h) > CULL_EDGE as u32 || (w, h) != (u32::from(ew), u32::from(eh)) {
            return None;
        }
        let reads_epoch = resources.store.semantic_epoch()?;
        Some(crate::semantic_service::Witness::new(crate::semantic_service::WitnessInputs {
            member,
            recipe,
            pack: pack.clone(),
            store: resources.store.clone(),
            resident,
            entry,
            reads_epoch,
            presence,
        }))
    }

    /// The existing People worker owns region/embedding persistence; survey only lends
    /// successful detections and upright pixels. A missing/failed detector is never empty detections.
    pub(crate) fn survey_faces_for_people(&mut self, id: PhotoId) -> Option<(Vec<Face>, Option<Arc<lightcraft_raster::Rgba8>>)> {
        follow(self);
        let p = self.catalog.photo(id)?;
        if !shareable(p) {
            return None;
        }
        let k = key(p);
        let res = self.survey.resources.as_ref()?;
        if res.store.forgotten(id) {
            return None;
        }
        let faces = res
            .store
            .get(id, k)
            .as_deref()
            .and_then(as_detection)
            .or_else(|| self.survey.shared_faces.peek(&id).filter(|(pk, _)| *pk == k).map(|(_, v)| v.clone()))?;
        let kept = self
            .survey
            .pictures
            .peek(&id)
            .filter(|(pk, pic)| {
                *pk == k
                    && pic.quality != Quality::StandIn
                    && matches!(pic.source, Source::File | Source::Preview)
                    && pic.image.width.max(pic.image.height) <= CULL_EDGE
            })
            .map(|(_, pic)| pic.image.clone());
        Some((faces, kept))
    }

    pub(crate) fn survey_people_should_wait(&self, id: PhotoId) -> bool {
        (self.survey.flight.contains_key(&id) && self.catalog.photo(id).is_some_and(|p| shareable(p)))
            || self.survey.stage_display.flight.as_ref().is_some_and(|f| f.owner.member == id)
    }

    pub(crate) fn survey_share_people_faces(&mut self, id: PhotoId, faces: Vec<Face>) {
        follow(self);
        let Some(p) = self.catalog.photo(id).filter(|p| shareable(p)) else { return };
        if self.survey.resources.as_ref().is_some_and(|r| r.store.forgotten(id)) {
            return;
        }
        let cost = faces.len() * std::mem::size_of::<Face>() + 64;
        self.survey.shared_faces.insert(id, (key(p), faces), cost);
    }

    /// The user has installed the detector. Recheck it on the next paced survey/cull
    /// tick instead of retaining a cached "not installed" for the rest of the session.
    pub(crate) fn survey_detector_installed(&mut self) {
        self.survey.detector_checked = false;
        self.survey.detector_error = None;
    }

    pub fn survey_prioritize(&mut self, warm: &[PhotoId], visible: &[PhotoId]) {
        follow(self);
        if self.survey.resources.is_none() {
            return;
        }
        if !warm.is_empty() && !self.survey.paused {
            detector(self);
        }
        self.survey.warm = warm.iter().copied().take(MAX_QUEUED).collect();
        let new: HashSet<Hash128> = self.survey.warm.iter().filter_map(|id| self.catalog.photo(*id)).map(|p| cache_key(key(p), Kind::Cull)).collect();
        if let Some(pack) = self.survey.resources.as_ref().and_then(|r| r.pack.as_ref()) {
            let old: Vec<_> = self.survey.pinned.difference(&new).copied().collect();
            let add: Vec<_> = new.difference(&self.survey.pinned).copied().collect();
            if !old.is_empty() {
                pack.set_class(Kind::Cull, &old, Class::Keep);
            }
            if !add.is_empty() {
                pack.set_class(Kind::Cull, &add, Class::Run);
            }
        }
        self.survey.pinned = new;
        for &id in visible.iter().take(128).rev() {
            queue(self, Want { id, edge: THUMB_EDGE, class: Class::Keep, priority: 3 }, true);
        }
        for &id in warm.iter().take(24).rev() {
            queue(self, Want { id, edge: CULL_EDGE, class: Class::Run, priority: 4 }, true);
        }
    }

    pub fn survey_pump(&mut self, pause: bool) -> bool {
        follow(self);
        collect(self);
        collect_verdict(self);
        collect_stage(self);
        if !self.survey.paused {
            self.survey.stage_display.retire();
        }
        let aesthetic = self.aesthetic_pump();
        if self.survey.resources.is_none() {
            return self.survey.opening.is_some() || aesthetic;
        }
        if self.survey.activity.as_ref().is_some_and(|a| a.is_cancelled()) {
            self.survey.scan = None;
            self.survey.pending.clear();
            self.survey.queued.clear();
            self.survey.retry_at = None;
            self.survey.paused = true;
        }
        if !pause && !self.survey.paused {
            let retry = self.survey.retry_at.is_some_and(|at| at <= Instant::now());
            if self.survey.scan.is_none()
                && self.survey.pending.is_empty()
                && self.survey.flight.is_empty()
                && (self.survey.auto_count != Some(self.catalog.len()) || retry)
                && self.library.as_ref().is_some_and(|l| l.on_disk)
            {
                if retry {
                    self.survey.retry_at = None;
                    self.survey.retry_secs = (self.survey.retry_secs * 2).min(300);
                }
                self.survey.auto_count = Some(self.catalog.len());
                self.survey.scan_total = self.catalog.len() as u64;
                self.survey.scan_examined = 0;
                self.survey.scan = Some(Scan { ids: VecDeque::new(), cursor: None, all: true, undecided: true, started: Instant::now() });
                self.survey.activity = Some(self.activity.start("survey", "Surveying Photos", crate::activity::Cancel::Yes));
            }
            if !self.survey.pending.is_empty() || self.survey.scan.is_some() {
                detector(self);
            }
            // New imports cut ahead of the archive scan, but not ahead of a staged or visible photo.
            if let Some(watermark) = self.survey.import_watermark {
                let ids = self.catalog.photos_after(Some(watermark)).take(128).map(|p| p.id).collect::<Vec<_>>();
                for id in ids.iter().copied().rev() {
                    if !already(self, id) {
                        queue(self, Want { id, edge: CULL_EDGE, class: Class::Recent, priority: 2 }, true);
                    }
                }
                if let Some(last) = ids.last() {
                    self.survey.import_watermark = Some(*last);
                }
            } else {
                self.survey.import_watermark = self.catalog.photos_before(None).next().map(|p| p.id).or(Some(PhotoId(0)));
            }
            fill(self);
            dispatch(self);
        }
        let active =
            self.survey.scan.is_some() || !self.survey.pending.is_empty() || !self.survey.flight.is_empty() || self.survey.verdict_job.is_some();
        if let Some(a) = &self.survey.activity {
            let remaining = (self.survey.pending.len() + self.survey.flight.len()) as u64;
            a.progress(self.survey.scan_examined.saturating_sub(remaining).min(self.survey.scan_total), self.survey.scan_total);
        }
        if !active {
            self.survey.activity = None;
        }
        active || aesthetic
    }

    /// The store's current exact technical source is the canonical provider's
    /// source, not a viewport Full/StandIn picture or an old unrelated entry.
    pub(crate) fn aesthetic_canonical_source(&self, member: PhotoId) -> Option<Source> {
        let photo = self.catalog.photo(member).filter(|p| p.in_library())?;
        let entry = self.survey.resources.as_ref()?.store.get(member, key(photo))?;
        (entry.source != Source::Unknown).then_some(entry.source)
    }

    /// Explicit current pack-only work. Never calls queue, cull_picture, make_job,
    /// dispatch, source decoding or automatic survey work merely for aesthetics.
    pub(crate) fn aesthetic_supply_pack(&mut self) -> bool {
        let Some((member, recipe)) = self.aesthetics.pack_target() else { return false };
        follow(self);
        if self.survey.analyze_failed.contains(&(member, recipe)) {
            return false;
        }
        if self.survey.analyze_cancelled_context.is_some_and(|c| c.member == member && c.recipe == recipe && self.survey.analyze_context == Some(c)) {
            return false;
        }
        let Some(resources) = self.survey.resources.as_ref() else { return self.survey.opening.is_some() };
        if self.survey.flight.contains_key(&member) {
            return false;
        }
        let Some(pack) = resources.pack.as_ref() else { return false };
        let Some(entry) = resources.store.get(member, recipe) else { return false };
        let Some(photo) = self.catalog.photo(member) else { return false };
        let original_edge = photo.width.max(photo.height) as usize;
        let packed = cache_key(recipe, Kind::Cull);
        let Some(info) = pack.info(Kind::Cull, packed) else { return false };
        let dimensions = [info.width as usize, info.height as usize];
        if info.bytes > 32 << 20 {
            return false;
        }
        let source = entry.source;
        let quality = super::worker::picture_quality(dimensions[0].max(dimensions[1]), original_edge, source);
        let Some(interest) = self.aesthetics.interest(member, recipe) else { return false };
        let Some(key) = interest.canonical_key(source, quality, dimensions) else { return false };
        let pack = pack.clone();
        self.aesthetics
            .offer_pack(key, &self.activity, move || super::worker::prepare_pack_only(interest, &pack, packed, source, original_edge, dimensions))
    }

    pub fn offline_keeper_waiting(&self) -> bool {
        self.survey.opening.is_some() || self.survey.keeper_display.flight.is_some() || DISPLAY_BUSY.load(Ordering::Acquire)
    }

    /// Selected physical Pick only. A separately observed missing original is
    /// required; this path never asks the availability worker for a probe.
    /// The UI passes its observed route/selection owner epochs and None when
    /// leaving the route. No original load or survey queue is issued here.
    pub fn offline_keeper_picture(&mut self, requested: Option<(PhotoId, [u64; 3])>) -> Option<OfflineKeeperDisplay> {
        let requested = requested.filter(|(id, _)| display_photo(self, *id).is_some());
        if requested.is_some() {
            follow(self); // open the existing derived store, not a source scan
        }
        if self.survey.keeper_display.wanted != requested {
            let display = &mut self.survey.keeper_display;
            display.serial = display.serial.saturating_add(1);
            display.wanted = requested;
            display.blocked = false;
            display.answer = None;
            if let Some(cancel) = &display.cancel {
                cancel.store(true, Ordering::Release);
            }
        }
        if let Some(rx) = &self.survey.keeper_display.flight {
            match rx.try_recv() {
                Ok(answer) => {
                    self.survey.keeper_display.flight = None;
                    self.survey.keeper_display.cancel = None;
                    if answer.0.current(self) {
                        self.survey.keeper_display.answer = Some(answer);
                    } else if answer.0.serial == self.survey.keeper_display.serial {
                        self.survey.keeper_display.blocked = true;
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.survey.keeper_display.flight = None;
                    self.survey.keeper_display.cancel = None;
                    self.survey.keeper_display.blocked = true;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        let request = requested?;
        if self.survey.keeper_display.serial == u64::MAX || self.survey.keeper_display.blocked {
            return None;
        }
        if let Some((receipt, picture)) = &self.survey.keeper_display.answer {
            if receipt.current(self) {
                return picture.as_ref().map(|p| OfflineKeeperDisplay(p.0.clone()));
            }
            self.survey.keeper_display.answer = None;
            self.survey.keeper_display.blocked = true;
            return None;
        }
        if self.survey.keeper_display.flight.is_some() {
            return None;
        }
        let receipt = Arc::new(DisplayReceipt::capture(self, request)?);
        let permit = DisplayPermit::take()?;
        let retired = self.survey.retired.clone();
        let activity = self.activity.clone();
        let gate = self.library.as_ref()?.survey_gate()?;
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        #[cfg(test)]
        let before_read = self.survey.keeper_display.before_read.clone();
        let (tx, rx) = mpsc::channel();
        if std::thread::Builder::new()
            .name("keeper-display".into())
            .spawn(move || {
                #[cfg(test)]
                if let Some(hook) = before_read {
                    hook();
                }
                let picture = receipt.read(&retired, &worker_cancel, &gate);
                let picture = picture.filter(|_| !retired.load(Ordering::Acquire) && !worker_cancel.load(Ordering::Acquire) && gate());
                if !retired.load(Ordering::Acquire) {
                    let _ = tx.send((receipt, picture));
                }
                drop(permit);
                activity.wake();
            })
            .is_ok()
        {
            self.survey.keeper_display.flight = Some(rx);
            self.survey.keeper_display.cancel = Some(cancel);
        }
        None
    }

    /// Capture the exact current engine target without starting a decode.
    /// The opaque host Arc is replaced on each route retirement.
    pub fn stage_display_owner(&self, host: Arc<()>) -> Option<super::StageDisplayOwner> {
        if !self.survey.paused
            || self.survey.retired.load(Ordering::Acquire)
            || !self.survey.library.as_ref().is_some_and(|l| Arc::ptr_eq(l, &self.library_identity))
        {
            return None;
        }
        let run = self.cull_run.as_ref()?;
        let member = PhotoId(run.staged()?);
        if !run.run().shows(member.0) || !run.pair_scope_matches(&self.catalog) || !stage_eligible(self, member) {
            return None;
        }
        Some(super::StageDisplayOwner {
            host,
            generation: self.library_generation(),
            run: run.serial,
            navigation: run.run().navigation_witness()?,
            member,
            recipe: key(self.catalog.photo(member)?),
            revision: self.catalog.revision,
        })
    }

    /// Only completed visible Stage host presentation grants an intent.
    /// None retires it, even if an old decoder cannot yet stop.
    pub fn stage_display_request(&mut self, requested: Option<super::StageDisplayOwner>) {
        let requested = requested.filter(|owner| stage_owner_current(self, owner));
        if self.survey.stage_display.wanted != requested {
            self.survey.stage_display.retire();
            self.survey.stage_display.wanted = requested.clone();
        }
        collect_stage(self);
        let Some(owner) = requested else { return };
        if self.survey.stage_display.blocked
            || self.survey.stage_display.answer.is_some()
            || self.survey.stage_display.flight.is_some()
            || self.survey.flight.len() >= MAX_IN_FLIGHT
            || self.survey.flight.contains_key(&owner.member)
            || self.faces.in_flight.contains(&owner.member)
        {
            return;
        }
        let Some(photo) = self.catalog.photo(owner.member) else { return };
        let vol = volume(&photo.source);
        if self.survey.flight.values().filter(|f| f.volume == vol).count() >= MAX_PER_VOLUME {
            return;
        }
        let Some(permit) = StagePermit::take() else { return };
        let cancelled = Arc::new(AtomicBool::new(false));
        let prior = self.media.availability.for_prefetch();
        let visible = std::mem::replace(&mut self.media.availability, prior);
        let made = make_stage_job(self, &owner, cancelled.clone());
        self.media.availability = visible;
        let Some(job) = made else {
            self.survey.stage_display.blocked = true;
            return;
        };
        let Ok(serial) = STAGE_DISPLAY_SERIAL.try_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_add(1)) else {
            self.survey.stage_display.blocked = true;
            return;
        };
        let worker_cancel = cancelled.clone();
        let retired = self.survey.retired.clone();
        let activity = self.activity.clone();
        #[cfg(test)]
        let before_publish = self.survey.stage_display.before_publish.clone();
        let (tx, rx) = mpsc::channel();
        if std::thread::Builder::new()
            .name("stage-display".into())
            .spawn(move || {
                let picture = crate::guard::catch("rendering selected Stage picture", || super::worker::stage_display(job)).ok().flatten();
                #[cfg(test)]
                if let Some(hook) = before_publish {
                    hook(picture.is_some());
                }
                let answer = picture.filter(|_| !retired.load(Ordering::Acquire) && !worker_cancel.load(Ordering::Acquire)).map(|mut picture| {
                    // Not an ordinary survey recipe receipt; only the opaque Stage owner plus serial can acknowledge this image.
                    picture.stamp = Hash128(u128::from(serial));
                    super::StageDisplayPicture { picture, serial }
                });
                let _ = tx.send(answer);
                drop(permit);
                activity.wake();
            })
            .is_ok()
        {
            self.survey.stage_display.flight = Some(StageFlight { owner, cancelled, rx });
        } else {
            self.survey.stage_display.blocked = true;
        }
    }

    /// Poll/read only. A speculative drawing pass can never admit a job.
    pub fn stage_display_picture(&mut self, owner: &super::StageDisplayOwner) -> Option<super::StageDisplayPicture> {
        collect_stage(self);
        if self.survey.stage_display.wanted.as_ref() != Some(owner) || !stage_owner_current(self, owner) {
            return None;
        }
        self.survey.stage_display.answer.clone()
    }

    pub fn stage_display_waiting(&self) -> bool {
        self.survey.stage_display.wanted.as_ref().is_some_and(|owner| stage_owner_current(self, owner))
            && !self.survey.stage_display.blocked
            && self.survey.stage_display.answer.is_none()
    }

    pub(crate) fn stage_display_accept(&mut self, owner: &super::StageDisplayOwner, serial: u64) -> Option<PhotoId> {
        let picture = self.stage_display_picture(owner)?;
        if picture.serial != serial || picture.picture.quality == Quality::StandIn {
            return None;
        }
        self.survey.stage_display.seen = Some(serial);
        Some(owner.member)
    }

    pub(crate) fn stage_display_seen(&self, id: PhotoId) -> bool {
        self.survey.stage_display.wanted.as_ref().is_some_and(|owner| {
            owner.member == id
                && stage_owner_current(self, owner)
                && self
                    .survey
                    .stage_display
                    .answer
                    .as_ref()
                    .is_some_and(|answer| answer.picture.quality != Quality::StandIn && self.survey.stage_display.seen == Some(answer.serial))
        })
    }

    pub fn cull_picture(&mut self, id: PhotoId, target: usize) -> Option<CullPicture> {
        follow(self);
        let p = self.catalog.photo(id)?;
        let k = key(p);
        let target = target.min(8192);
        let edge = target.min(if p.width.max(p.height) == 0 { target } else { p.width.max(p.height) as usize }).max(1);
        if target <= THUMB_EDGE
            && let Some((pk, picture)) = self.survey.thumbs.get(&id)
            && *pk == k
        {
            return Some(picture.clone());
        }
        let picture = self.survey.pictures.get(&id).filter(|(pk, _)| *pk == k).map(|(_, pic)| pic.clone());
        if target > THUMB_EDGE {
            let pack_key = cache_key(k, Kind::Cull);
            if self.survey.pinned.len() < MAX_QUEUED
                && self.survey.pinned.insert(pack_key)
                && let Some(pack) = self.survey.resources.as_ref().and_then(|r| r.pack.as_ref())
            {
                pack.set_class(Kind::Cull, &[pack_key], Class::Run);
            }
        }
        if picture.as_ref().is_none_or(|p| p.image.width.max(p.image.height) < edge && (target > CULL_EDGE || p.source != Source::Preview)) {
            queue(self, Want { id, edge: target, class: Class::Run, priority: 5 }, true);
        }
        picture.or_else(|| self.survey.thumbs.get(&id).filter(|(pk, _)| *pk == k).map(|(_, p)| p.clone()))
    }

    pub(crate) fn survey_stamp(&self, id: PhotoId) -> Option<Hash128> {
        self.catalog.photo(id).filter(|p| p.in_library()).map(|p| super::presentation_stamp(key(p), Quality::Decision))
    }
    pub(crate) fn survey_decision_stamp(&self, id: PhotoId) -> Option<Hash128> {
        let stamp = self.survey_stamp(id)?;
        self.survey.pictures.peek(&id).filter(|(_, pic)| pic.stamp == stamp && pic.quality != Quality::StandIn).map(|_| stamp)
    }

    pub fn cull_traits(&self, id: PhotoId) -> Option<lightcraft_cull::taste::Traits> {
        use lightcraft_cull::taste::{Trait, Traits};
        let p = self.catalog.photo(id)?;
        let e = self.survey.resources.as_ref()?.store.get(id, key(p))?;
        if !e.summary.is_current() {
            return None;
        }
        let mut t = Traits::default();
        for (kind, v) in [
            (Trait::FrameFocus, e.summary.detail()),
            (Trait::SubjectFocus, e.summary.subject_detail()),
            (Trait::Brightness, e.summary.brightness()),
            (Trait::Highlights, e.summary.retained_highlights()),
        ] {
            if let Some(v) = v {
                t = t.with(kind, v);
            }
        }
        if let Some(f) = e
            .summary
            .faces()
            .iter()
            .map(|f| {
                let r = f.rect();
                r.width() * r.height()
            })
            .reduce(f32::max)
        {
            t = t.with(Trait::FaceSize, f);
        }
        Some(t)
    }

    pub fn survey_verdict(&mut self, frames: &[PhotoId]) -> Verdict {
        follow(self);
        collect_verdict(self);
        // Retain the input Arcs in the verdict identity, so an allocator cannot reuse a
        // retired entry's address and make an old verdict appear current.
        let signature = read_signature(self, frames);
        if signature.iter().all(|i| i.stored.is_none() && i.full.is_none()) {
            return lightcraft_reads::judge(&vec![Reading::Missing; frames.len()]);
        }
        if let Some((have, v)) = frames.first().and_then(|id| self.survey.verdicts.get(id))
            && *have == signature
        {
            return v.clone();
        }
        if self.survey.verdict_job.is_none() {
            let (sig_tx, sig_rx) = mpsc::channel();
            let work = signature;
            let activity = self.activity.clone();
            let spawn = std::thread::Builder::new().name("survey-verdict".into()).spawn(move || {
                let reading = work
                    .iter()
                    .map(|i| {
                        if let Some(f) = &i.full {
                            Reading::Full(f)
                        } else if let Some(e) = &i.stored {
                            Reading::Stored(&e.summary)
                        } else {
                            Reading::Missing
                        }
                    })
                    .collect::<Vec<_>>();
                if let Ok(verdict) = crate::guard::catch("comparing a stack", || lightcraft_reads::judge(&reading)) {
                    let _ = sig_tx.send((work, verdict));
                }
                activity.wake();
            });
            if spawn.is_ok() {
                self.survey.verdict_job = Some(sig_rx);
            }
        }
        lightcraft_reads::judge(&vec![Reading::Missing; frames.len()])
    }

    pub(crate) fn survey_cached_verdict(&self, frames: &[PhotoId]) -> Option<Verdict> {
        let (have, v) = self.survey.verdicts.peek(frames.first()?)?;
        (*have == read_signature(self, frames)).then(|| v.clone())
    }
    pub fn survey_comparing(&self) -> bool {
        self.survey.verdict_job.is_some()
    }

    pub(crate) fn survey_of(&mut self, id: PhotoId) -> Value {
        follow(self);
        let Some(p) = self.catalog.photo(id) else { return Value::Null };
        let k = key(p);
        if let Some(res) = &self.survey.resources {
            if res.store.forgotten(id) {
                return json!({"id":id,"status":"forgotten"});
            }
            if let Some(e) = res.store.get(id, k) {
                let noise_proxy =
                    e.summary.noise_proxy().map(|value| json!({"value":value,"unit":"fractionOfRenderedLumaWhite","estimate":"quietTenthResponse"}));
                return json!({"id":id,"status":"measured","faces":e.faces,"boxes":e.boxes,"source":e.source,"look":e.summary.look(),"summary":e.summary,"noiseProxy":noise_proxy,"storeWritable":res.store.writable()});
            }
        }
        if let Some((old, why, _)) = self.survey.errors.get(&id).filter(|(old, _, at)| *old == k && at.elapsed().as_secs() < 30) {
            let _ = old;
            return json!({"id":id,"status":"unavailable","why":why});
        }
        json!({"id":id,"status":"notAnalyzed"})
    }

    pub(crate) fn survey_state(&mut self) -> Value {
        follow(self);
        collect_verdict(self);
        let comparing = self.survey_comparing();
        let face_model = if self.survey.detector.is_some() {
            "available"
        } else if self.survey.detector_checked {
            "unavailable"
        } else {
            "notChecked"
        };
        let known = self.survey.resources.as_ref().map_or(0, |r| r.store.len());
        let active = self.survey.scan.is_some() || !self.survey.pending.is_empty() || !self.survey.flight.is_empty() || self.survey.opening.is_some();
        let elapsed = self.survey.scan.as_ref().map(|s| s.started.elapsed().as_secs_f64());
        json!({"active":active,"comparing":comparing,"faceModel":face_model,"paused":self.survey.paused,"known":known,"queued":self.survey.pending.len(),"running":self.survey.flight.len(),
        "done":self.survey.completed,"decoded":self.survey.decoded,"unavailable":self.survey.failed,"rememberedUnavailable":self.survey.errors.len(),"elapsed":elapsed,"cacheBytes":self.survey.pictures.cost(),
        "lastError":self.survey.last_error,"faceModelError":self.survey.detector_error,"examined":self.survey.scan_examined,"total":self.survey.scan_total,"retrySeconds":self.survey.retry_at.map(|at|at.saturating_duration_since(Instant::now()).as_secs()),"storeError":self.survey.resources.as_ref().and_then(|r|r.store.error()),
        "stuck":self.survey.flight.iter().filter(|(_,f)|f.since.elapsed().as_secs()>30).map(|(id,f)|json!({"id":id,"seconds":f.since.elapsed().as_secs()})).collect::<Vec<_>>()})
    }

    pub(crate) fn survey_scan(&mut self, ids: Option<Vec<PhotoId>>, wait: bool) -> crate::Result<Value> {
        follow(self);
        self.survey.paused = false;
        self.survey.detector_checked = false;
        self.survey.errors.clear();
        self.survey.failed = 0;
        self.survey.completed = 0;
        self.survey.decoded = 0;
        let mut ids = ids;
        if let Some(ids) = ids.as_mut() {
            let mut seen = HashSet::new();
            ids.retain(|id| seen.insert(*id));
        }
        let all = ids.is_none();
        self.survey.scan_total = ids.as_ref().map_or(self.catalog.len() as u64, |v| v.len() as u64);
        self.survey.scan_examined = 0;
        self.survey.retry_at = None;
        self.survey.retry_secs = 30;
        self.survey.auto_count = Some(self.catalog.len());
        self.survey.scan = Some(Scan { ids: ids.unwrap_or_default().into(), cursor: None, all, undecided: all, started: Instant::now() });
        self.survey.activity = Some(self.activity.start("survey", "Reading Photos", crate::activity::Cancel::Yes));
        if wait {
            let started = Instant::now();
            while self.survey_pump(false) {
                if started.elapsed().as_secs() > 120 || self.survey.flight.values().any(|f| f.since.elapsed().as_secs() > 30) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        }
        Ok(self.survey_state())
    }

    /// The current library's effective pause, without following a new identity or dispatching work.
    pub(crate) fn survey_paused_for_current_library(&self) -> bool {
        self.survey.paused && self.survey.library.as_ref().is_some_and(|library| Arc::ptr_eq(library, &self.library_identity))
    }

    pub(crate) fn survey_pause(&mut self, on: bool) {
        follow(self);
        self.survey.paused = on;
        if !on {
            self.survey.stage_display.retire();
        }
    }
    pub(crate) fn survey_forget(&mut self, id: PhotoId) -> crate::Result<()> {
        follow(self);
        if self.catalog.photo(id).is_none() {
            return Err(crate::EngineError::Other("unknown photo".into()));
        }
        if self.survey.stage_display.wanted.as_ref().is_some_and(|owner| owner.member == id) {
            self.survey.stage_display.retire();
        }
        self.semantic_withdraw();
        if self.survey.analyze_flight.as_ref().is_some_and(|f| f.context.member == id) {
            self.aesthetic_cancel_fresh();
        }
        self.survey.semantic_pairs.remove(&id);
        let Some(res) = &self.survey.resources else {
            return Err(crate::EngineError::Other("survey store is not ready".into()));
        };
        res.store.forget(id).map_err(|e| crate::EngineError::Other(e.to_string()))?;
        self.catalog.remove_look_hash(id);
        self.survey.frames.remove(&id);
        self.survey.shared_faces.remove(&id);
        self.survey.verdicts.clear();
        self.survey.verdict_job = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    static KEEPER_TESTS: std::sync::Mutex<()> = std::sync::Mutex::new(());
    // The worker tests exercise the real stand-in renderer and its exact
    // error. This tests the owner's existing cooldown with that completion,
    // without dispatching a decoder or scheduler-wide survey.
    #[test]
    fn canonical_standin_error_cools_only_the_ordinary_requested_member() -> Result<(), String> {
        let mut s = Session::with_demo();
        let id = s.active().ok_or("fixture active")?;
        let photo = s.catalog.photo(id).ok_or("fixture photo")?;
        let recipe = key(photo);
        let marks = (photo.flag, photo.rating);
        assert!(s.survey.pending.is_empty() && s.survey.queued.is_empty());
        let retry_before = s.survey.retry_at;
        let image = Arc::new(lightcraft_raster::Rgba8::new(64, 64));
        let error = "canonical render unavailable; displaying stand-in";
        s.survey
            .tx
            .send(Finished {
                id,
                key: recipe,
                class: Class::Run,
                result: Ok(Product {
                    picture: CullPicture {
                        image: image.clone(),
                        quality: Quality::StandIn,
                        source: Source::Unknown,
                        stamp: super::super::presentation_stamp(recipe, Quality::StandIn),
                    },
                    thumb: image,
                    frame: None,
                    error: Some(error.to_owned()),
                    decoded: true,
                    aesthetic: None,
                    semantic_pair: None,
                }),
            })
            .map_err(|_| "fixture completion")?;
        collect(&mut s);
        assert_eq!(s.survey.retry_at, retry_before, "not a new archive-wide offline retry");
        let (_, picture) = s.survey.pictures.peek(&id).ok_or("displayable stand-in")?;
        assert_eq!(picture.quality, Quality::StandIn);
        assert!(s.survey.frames.peek(&id).is_none());
        assert_eq!(s.survey.errors.get(&id).ok_or("cooldown")?.1, error);
        let wanted = Want { id, edge: CULL_EDGE, class: Class::Run, priority: 5 };
        queue(&mut s, wanted, true);
        assert!(s.survey.pending.is_empty(), "immediate requeue is refused");
        s.survey.errors.get_mut(&id).ok_or("cooldown")?.2 = Instant::now() - std::time::Duration::from_secs(31);
        queue(&mut s, wanted, true);
        assert_eq!(s.survey.pending.len(), 1);
        assert_eq!(s.survey.pending.front().ok_or("queued member")?.id, id);
        assert!(s.survey.scan.is_none() && s.survey.flight.is_empty(), "no dispatch or scan");
        let photo = s.catalog.photo(id).ok_or("fixture photo")?;
        assert_eq!((photo.flag, photo.rating), marks);
        Ok(())
    }

    fn fixture(path: &Path, shift: usize) {
        fixture_size(path, shift, (1728, 1152));
    }
    fn fixture_size(path: &Path, shift: usize, (width, height): (usize, usize)) {
        let data = (0..width * height)
            .map(|i| {
                let x = (i % width + shift) % width;
                let y = i / width;
                let v = ((x * 19 + y * 17 + (x * y) % 97) % 223) as u8;
                [v, (v as u16 * 3 / 4) as u8, v, 255]
            })
            .collect();
        let image = lightcraft_raster::Rgba8 { width, height, data };
        std::fs::write(path, lightcraft_preview::encode_jpeg(&image).unwrap()).unwrap();
    }
    static PAUSED_STAGE_RACE_TESTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

    // The current destination's Reads pause is session authority, not backup data.
    // A fresh session must not inherit the source's or restored target's pause.
    struct RestorePauseFixture {
        dir: std::path::PathBuf,
        source_photo: std::path::PathBuf,
        target_photo: std::path::PathBuf,
        backup: std::path::PathBuf,
        point: String,
    }

    impl RestorePauseFixture {
        fn new(tag: &str) -> Self {
            let dir = crate::tests_xmp::temp_dir(tag);
            let source_photo = dir.join("source.jpg");
            let target_photo = dir.join("target.jpg");
            fixture_size(&source_photo, 7, (320, 240));
            fixture_size(&target_photo, 31, (240, 360));
            let source_photo = std::fs::canonicalize(source_photo).unwrap();
            let target_photo = std::fs::canonicalize(target_photo).unwrap();
            let backup = dir.join("backup");
            let mut source = Session::new().with_fs();
            source.open_library(dir.join("source-library"), false).unwrap();
            seed_restore_photo(&mut source, &source_photo, "pick", 4);
            // A source-session pause must not become a persisted preference or authority.
            source.execute("reads.pause", &json!({"on":true})).unwrap();
            let receipt = source.execute("library.backupNow", &json!({"directory":backup})).unwrap();
            assert_eq!(receipt["catalogOnly"], true);
            assert_eq!(receipt["backup"]["photos"], 1);
            let point = receipt["backup"]["point"].as_str().unwrap().to_owned();
            source.close_library().unwrap();
            Self { dir, source_photo, target_photo, backup, point }
        }

        fn target(&self) -> Session {
            let mut s = Session::new().with_fs();
            s.open_library(self.dir.join("target-library"), false).unwrap();
            seed_restore_photo(&mut s, &self.target_photo, "reject", 1);
            s
        }

        fn restore_external(&self, s: &mut Session) {
            let receipt = s.execute("library.restoreBackup", &json!({"directory":self.backup,"point":self.point,"confirm":true})).unwrap();
            assert_eq!(receipt["catalogOnly"], true);
            assert_eq!(receipt["point"], self.point.as_str());
            assert_eq!(receipt["photos"], 1);
            assert_eq!(receipt["retiredPendingXmpFromPoint"], 0);
            assert!(s.has_open(&self.dir.join("target-library")));
            assert_restore_photo(s, &self.source_photo, Flag::Pick, 4);
        }
    }

    impl Drop for RestorePauseFixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn seed_restore_photo(s: &mut Session, path: &Path, flag: &str, rating: u8) {
        s.execute("library.xmpPreferences", &json!({"autoWrite":false})).unwrap();
        let imported = s.execute("library.import", &json!({"paths":[path],"mode":"add"})).unwrap();
        assert_eq!(imported["imported"], json!([1]));
        assert_eq!(s.catalog.len(), 1);
        s.execute("photo.flag", &json!({"ids":[1],"flag":flag})).unwrap();
        s.execute("photo.rate", &json!({"ids":[1],"rating":rating})).unwrap();
    }

    fn assert_restore_photo(s: &Session, path: &Path, flag: Flag, rating: u8) {
        assert_eq!(s.catalog.len(), 1);
        let p = s.catalog.photo(PhotoId(1)).unwrap();
        assert_eq!(p.library_file(), path.to_str());
        assert_eq!((p.flag, p.rating, p.label, p.deleted), (flag, rating, None, false));
    }

    fn assert_survey_still_paused(s: &mut Session) {
        let state = s.execute("reads.state", &json!({})).unwrap();
        assert_eq!(state["paused"], true, "same-session restore lost an effective pause: {state}");
        for field in ["total", "examined", "done", "decoded", "running"] {
            assert_eq!(state[field], 0, "unexpected ordinary survey progress: {field}: {state}");
        }
        assert!(s.survey.scan.is_none());
        assert!(s.survey.flight.is_empty());
        assert!(!s.activity.list().iter().any(|task| task.kind == "survey"));
    }

    fn assert_paused_after_restore_pump(s: &mut Session) {
        // The first assertion is before any normal pump. Follow can open resources,
        // and active may be true while opening; never require active=false or a
        // particular pending queue length.
        assert_survey_still_paused(s);
        let started = Instant::now();
        loop {
            s.execute("reads.pump", &json!({"pace":"normal"})).unwrap();
            assert_survey_still_paused(s);
            if s.survey.resources.is_some() {
                break;
            }
            assert!(started.elapsed().as_secs() < 30, "restored survey resources did not open");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        // Two normal owner turns after opening prove the ordinary path got a
        // dispatch opportunity. No faux time, worker result or queue injection.
        for _ in 0..2 {
            s.execute("reads.pump", &json!({"pace":"normal"})).unwrap();
            assert_survey_still_paused(s);
        }
        let reading = s.execute("reads.of", &json!({"id":1})).unwrap();
        assert_eq!(reading["status"], "notAnalyzed", "{reading}");
    }

    fn explicitly_resume_restore_survey(s: &mut Session) {
        let resumed = s.execute("reads.pause", &json!({"on":false})).unwrap();
        assert_eq!(resumed["paused"], false);
        let started = Instant::now();
        loop {
            s.execute("reads.pump", &json!({"pace":"normal"})).unwrap();
            let state = s.execute("reads.state", &json!({})).unwrap();
            let reading = s.execute("reads.of", &json!({"id":1})).unwrap();
            if state["examined"].as_u64().unwrap_or(0) > 0
                && state["decoded"].as_u64().unwrap_or(0) > 0
                && state["done"].as_u64().unwrap_or(0) > 0
                && reading["status"] == "measured"
            {
                break;
            }
            assert!(started.elapsed().as_secs() < 30, "explicit Resume did not read the fixture: {state}, {reading}");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    #[test]
    fn external_catalog_restore_keeps_the_target_effective_survey_pause() {
        let _guard = PAUSED_STAGE_RACE_TESTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let fixture = RestorePauseFixture::new("restore-external-survey-pause");
        let mut s = fixture.target();
        let paused = s.execute("reads.pause", &json!({"on":true})).unwrap();
        assert_eq!(paused["paused"], true);
        let generation = s.library_generation();
        let old = Arc::clone(&s.survey.retired);
        // An unconfirmed external restore refuses without adopting or resuming.
        assert!(s.execute("library.restoreBackup", &json!({"directory":fixture.backup,"point":fixture.point})).is_err());
        assert_eq!(s.library_generation(), generation);
        assert_restore_photo(&s, &fixture.target_photo, Flag::Reject, 1);
        assert_survey_still_paused(&mut s);
        fixture.restore_external(&mut s);
        assert_ne!(s.library_generation(), generation);
        assert!(old.load(Ordering::Acquire));
        // Deliberately no second reads.pause call here.
        assert_paused_after_restore_pump(&mut s);
        explicitly_resume_restore_survey(&mut s);
        assert_restore_photo(&s, &fixture.source_photo, Flag::Pick, 4);
    }

    #[test]
    fn local_catalog_point_restore_keeps_the_target_effective_survey_pause() {
        let _guard = PAUSED_STAGE_RACE_TESTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let fixture = RestorePauseFixture::new("restore-local-survey-pause");
        let mut s = fixture.target();
        // The external restore keeps the target's preceding local point.
        // Do this setup unpaused, without a pump that could measure either record.
        fixture.restore_external(&mut s);
        let points = s.execute("library.backupPoints", &json!({})).unwrap();
        let kept = points.as_array().unwrap().iter().find(|p| p["kept"] == true).unwrap()["name"].as_str().unwrap().to_owned();
        assert_eq!(s.execute("reads.pause", &json!({"on":true})).unwrap()["paused"], true);
        let generation = s.library_generation();
        let old = Arc::clone(&s.survey.retired);
        assert!(s.execute("library.restorePoint", &json!({"point":kept})).is_err());
        assert_eq!(s.library_generation(), generation);
        assert_restore_photo(&s, &fixture.source_photo, Flag::Pick, 4);
        assert_survey_still_paused(&mut s);
        let receipt = s.execute("library.restorePoint", &json!({"point":kept,"confirm":true})).unwrap();
        assert_eq!(receipt["photos"], 1);
        assert_ne!(s.library_generation(), generation);
        assert!(old.load(Ordering::Acquire));
        assert!(s.has_open(&fixture.dir.join("target-library")));
        assert_restore_photo(&s, &fixture.target_photo, Flag::Reject, 1);
        assert_paused_after_restore_pump(&mut s);
        explicitly_resume_restore_survey(&mut s);
        assert_restore_photo(&s, &fixture.target_photo, Flag::Reject, 1);
    }

    #[test]
    fn catalog_restore_does_not_import_source_pause_or_persist_session_pause() {
        let _guard = PAUSED_STAGE_RACE_TESTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let fixture = RestorePauseFixture::new("restore-survey-pause-scope-controls");
        let mut s = fixture.target();
        assert_eq!(s.execute("reads.state", &json!({})).unwrap()["paused"], false);
        // Backup source was paused; current target wasn't. Don't adopt source pause.
        fixture.restore_external(&mut s);
        assert_eq!(s.execute("reads.state", &json!({})).unwrap()["paused"], false);
        assert_eq!(s.execute("reads.pause", &json!({"on":true})).unwrap()["paused"], true);
        s.close_library().unwrap();
        drop(s);
        let mut cold = Session::new().with_fs();
        cold.open_library(fixture.dir.join("target-library"), false).unwrap();
        // A new process/session remains outside the scoped restore behavior.
        assert_eq!(cold.execute("reads.state", &json!({})).unwrap()["paused"], false);
        assert_restore_photo(&cold, &fixture.source_photo, Flag::Pick, 4);
    }

    fn assert_isolated_stage(s: &mut Session, ids: &[PhotoId]) -> Result<(), String> {
        let state = s.execute("reads.state", &json!({})).map_err(|e| e.to_string())?;
        assert_eq!(state["paused"], true, "{state}");
        for field in ["known", "done", "decoded", "examined", "running", "unavailable", "rememberedUnavailable", "cacheBytes"] {
            assert_eq!(state[field], 0, "{field}: {state}");
        }
        assert_eq!(state["faceModel"], "notChecked", "{state}");
        for &id in ids {
            let reading = s.execute("reads.of", &json!({"id":id.0})).map_err(|e| e.to_string())?;
            assert_eq!(reading["status"], "notAnalyzed", "{reading}");
            assert!(s.cull_picture(id, CULL_EDGE).is_none());
            assert!(s.survey_decision_stamp(id).is_none());
            assert!(!s.cull_seen_decision(id));
            let photo = s.catalog.photo(id).ok_or("authored fixture member")?;
            assert_eq!((photo.flag, photo.rating, photo.label, photo.deleted), (Flag::None, 0, None, false));
        }
        Ok(())
    }

    fn wait_stage_gate(s: &mut Session, owner: &crate::survey::StageDisplayOwner, entered_rx: &mpsc::Receiver<bool>) -> Result<(), String> {
        let start = Instant::now();
        loop {
            s.survey_pump(false);
            s.stage_display_request(Some(owner.clone()));
            assert!(s.stage_display_picture(owner).is_none(), "no picture before this real worker releases");
            match entered_rx.try_recv() {
                Ok(qualified) => {
                    assert!(qualified, "real decoder must produce a qualified picture");
                    return Ok(());
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(e) => return Err(e.to_string()),
            }
            assert!(start.elapsed().as_secs() < 10, "actual Stage render did not enter its publish gate");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }
    fn wait_stage_picture(s: &mut Session, owner: &crate::survey::StageDisplayOwner) -> Result<crate::survey::StageDisplayPicture, String> {
        let start = Instant::now();
        loop {
            if let Some(picture) = s.stage_display_picture(owner) {
                return Ok(picture);
            }
            assert!(start.elapsed().as_secs() < 10, "current Stage picture did not arrive");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    fn assert_stage_recipe_retires(
        s: &mut Session,
        owner: &crate::survey::StageDisplayOwner,
        serial: u64,
        a: PhotoId,
        ids: &[PhotoId],
    ) -> Result<(), String> {
        // A real Develop edit changes the source recipe, not just its host.
        assert!(crate::import::has_import_look(s.catalog.photo(a).ok_or("authored Stage member")?));
        s.execute("develop.set", &json!({"ids":[a.0],"control":"light.exposure","value":0.4})).map_err(|e| e.to_string())?;
        assert!(!crate::import::has_import_look(s.catalog.photo(a).ok_or("edited Stage member")?));
        assert!(s.stage_display_picture(owner).is_none());
        assert!(!s.stage_display_presented(owner, serial));
        assert_isolated_stage(s, ids)?;
        Ok(())
    }

    #[test]
    fn paused_stage_worker_retires_real_decoded_aba_and_route_results() -> Result<(), String> {
        let _guard = PAUSED_STAGE_RACE_TESTS.lock().map_err(|e| e.to_string())?;
        let dir = crate::tests_xmp::temp_dir("paused-stage-real-aba");
        let a_path = dir.join("landscape.jpg");
        let b_path = dir.join("portrait.jpg");
        fixture_size(&a_path, 7, (1728, 1152));
        fixture_size(&b_path, 31, (1152, 1728));
        let mut s = Session::new().with_fs();
        s.open_library(dir.join("library"), false).map_err(|e| e.to_string())?;
        s.survey_pause(true);
        s.execute("library.import", &json!({"paths":[a_path,b_path],"mode":"add"})).map_err(|e| e.to_string())?;
        let a = s.catalog.photos().find(|p| p.width > p.height).ok_or("landscape fixture")?.id;
        let b = s.catalog.photos().find(|p| p.height > p.width).ok_or("portrait fixture")?.id;
        let ids = [a, b];
        assert_eq!(s.catalog.len(), 2);
        let start = s.execute("cull.start", &json!({"ids":ids.map(|id|id.0),"observedOnly":true})).map_err(|e| e.to_string())?;
        s.execute("cull.go", &json!({"photo":a.0})).map_err(|e| e.to_string())?;
        let (entered, entered_rx) = mpsc::sync_channel(1);
        let (release, release_rx) = mpsc::sync_channel(1);
        let release_rx = std::sync::Mutex::new(release_rx);
        s.survey.stage_display.before_publish = Some(Arc::new(move |qualified| {
            let _ = entered.send(qualified);
            // All gates hold real completed renders, bounded even on failure.
            let _ = release_rx.lock().unwrap().recv_timeout(std::time::Duration::from_secs(30));
        }));
        let host = Arc::new(());
        let old = s.stage_display_owner(host.clone()).ok_or("first Stage owner")?;
        wait_stage_gate(&mut s, &old, &entered_rx)?;
        let old_cancel = s.survey.stage_display.flight.as_ref().ok_or("real held first worker")?.cancelled.clone();
        assert!(STAGE_DISPLAY_BUSY.load(Ordering::Acquire));
        assert!(!old_cancel.load(Ordering::Acquire));
        assert_isolated_stage(&mut s, &ids)?;
        // Same host route, real navigation A -> B -> A. B is the intermediate
        // latest intent but cannot admit a second physical worker.
        s.execute("cull.go", &json!({"photo":b.0})).map_err(|e| e.to_string())?;
        let middle = s.stage_display_owner(host.clone()).ok_or("middle Stage owner")?;
        s.stage_display_request(Some(middle.clone()));
        assert!(s.stage_display_picture(&middle).is_none());
        s.execute("cull.go", &json!({"photo":a.0})).map_err(|e| e.to_string())?;
        let current = s.stage_display_owner(host).ok_or("second A owner")?;
        assert!(old != current && middle != current, "same host/physical key has a new navigation owner");
        s.stage_display_request(Some(current.clone()));
        assert!(s.stage_display_picture(&old).is_none());
        assert!(s.stage_display_picture(&middle).is_none());
        assert!(s.stage_display_picture(&current).is_none());
        let held = s.survey.stage_display.flight.as_ref().ok_or("retired physical worker still holds the lane")?;
        assert!(held.owner == old && Arc::ptr_eq(&held.cancelled, &old_cancel));
        assert!(old_cancel.load(Ordering::Acquire));
        assert!(STAGE_DISPLAY_BUSY.load(Ordering::Acquire));
        assert!(matches!(entered_rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
        release.send(()).map_err(|e| e.to_string())?;
        // The next real decoded A must still be separately held. A1's
        // successful decode was retired and cannot create an accepted picture.
        wait_stage_gate(&mut s, &current, &entered_rx)?;
        assert_isolated_stage(&mut s, &ids)?;
        release.send(()).map_err(|e| e.to_string())?;
        let accepted = wait_stage_picture(&mut s, &current)?;
        assert_eq!((accepted.picture.image.width, accepted.picture.image.height), (1728, 1152));
        assert_ne!(accepted.picture.quality, Quality::StandIn);
        assert!(!s.stage_display_presented(&old, accepted.serial), "real same-key serial cannot reauthorize old NavigationWitness");
        assert!(!s.stage_display_presented(&middle, accepted.serial));
        assert!(s.cull_presented(start["run"].as_u64().unwrap(), s.library_generation(), a, accepted.picture.stamp).is_err());
        assert_isolated_stage(&mut s, &ids)?;
        assert!(
            s.execute(
                "cull.commit",
                &json!({"photo":a.0,"run":start["run"],"libraryGeneration":start["libraryGeneration"],
            "requireDecisionQuality":true})
            )
            .is_err()
        );
        assert_isolated_stage(&mut s, &ids)?;

        // Leaving Stage retires even an accepted unpainted product. A new
        // host route with the same numeric member and render recipe needs its own work.
        s.stage_display_request(None);
        assert!(s.stage_display_picture(&current).is_none());
        assert!(!s.stage_display_presented(&current, accepted.serial));
        let reentered = s.stage_display_owner(Arc::new(())).ok_or("new same-member Stage route")?;
        wait_stage_gate(&mut s, &reentered, &entered_rx)?;
        assert_isolated_stage(&mut s, &ids)?;
        release.send(()).map_err(|e| e.to_string())?;
        let reentered_picture = wait_stage_picture(&mut s, &reentered)?;
        assert_ne!(reentered_picture.serial, accepted.serial);
        assert_eq!((reentered_picture.picture.image.width, reentered_picture.picture.image.height), (1728, 1152));
        assert!(!s.stage_display_presented(&current, reentered_picture.serial));
        assert_isolated_stage(&mut s, &ids)?;
        assert_stage_recipe_retires(&mut s, &reentered, reentered_picture.serial, a, &ids)?;
        // No fake successful paint: the separate UI regression exercises
        // actual texture painting/acknowledgment and the explicit Pick gesture.
        s.stage_display_request(None);
        s.close_library().map_err(|e| e.to_string())?;
        drop(s);
        std::fs::remove_dir_all(dir).map_err(|e| e.to_string())?;
        Ok(())
    }
    #[test]
    fn paused_stage_worker_close_holds_real_permit_across_colliding_members() -> Result<(), String> {
        let _guard = PAUSED_STAGE_RACE_TESTS.lock().map_err(|e| e.to_string())?;
        let dir = crate::tests_xmp::temp_dir("paused-stage-close-real");
        let first = dir.join("landscape.jpg");
        let second = dir.join("portrait.jpg");
        fixture_size(&first, 7, (1728, 1152));
        fixture_size(&second, 31, (1152, 1728));

        let (entered, entered_rx) = mpsc::sync_channel(1);
        let (release, release_rx) = mpsc::sync_channel(1);
        let release_rx = std::sync::Mutex::new(release_rx);
        let gate: Arc<dyn Fn(bool) + Send + Sync> = Arc::new(move |qualified| {
            let _ = entered.send(qualified);
            let _ = release_rx.lock().unwrap().recv_timeout(std::time::Duration::from_secs(30));
        });
        let mut s = Session::new().with_fs();
        s.open_library(dir.join("first"), false).map_err(|e| e.to_string())?;
        s.survey_pause(true);
        s.execute("library.import", &json!({"paths":[first],"mode":"add"})).map_err(|e| e.to_string())?;
        let a = s.catalog.photos().next().ok_or("first real member")?.id;
        s.execute("cull.start", &json!({"ids":[a.0],"observedOnly":true})).map_err(|e| e.to_string())?;
        s.survey.stage_display.before_publish = Some(gate.clone());
        let host = Arc::new(());
        let old = s.stage_display_owner(host.clone()).ok_or("first library owner")?;
        wait_stage_gate(&mut s, &old, &entered_rx)?;
        let old_cancel = s.survey.stage_display.flight.as_ref().ok_or("real held closing worker")?.cancelled.clone();
        let old_retired = s.survey.retired.clone();
        assert!(STAGE_DISPLAY_BUSY.load(Ordering::Acquire));
        assert_isolated_stage(&mut s, &[a])?;

        // Close does not return the physical permit while a retired decoder
        // still holds it. Real library identity, not ID or host alone, decides.
        s.close_library().map_err(|e| e.to_string())?;
        assert!(old_retired.load(Ordering::Acquire) && old_cancel.load(Ordering::Acquire));
        assert!(STAGE_DISPLAY_BUSY.load(Ordering::Acquire));
        s.open_library(dir.join("second"), false).map_err(|e| e.to_string())?;
        s.survey_pause(true);
        s.execute("library.import", &json!({"paths":[second],"mode":"add"})).map_err(|e| e.to_string())?;
        let b = s.catalog.photos().next().ok_or("second real member")?.id;
        assert_eq!(a, b, "independent catalogs reuse their numeric member IDs");
        s.execute("cull.start", &json!({"ids":[b.0],"observedOnly":true})).map_err(|e| e.to_string())?;
        s.survey.stage_display.before_publish = Some(gate);
        let current = s.stage_display_owner(host).ok_or("second library owner")?;
        s.stage_display_request(Some(current.clone()));
        assert!(s.stage_display_picture(&current).is_none());
        assert!(s.survey.stage_display.flight.is_none(), "old physical worker still owns the global admission permit");
        assert!(STAGE_DISPLAY_BUSY.load(Ordering::Acquire));
        assert!(matches!(entered_rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
        release.send(()).map_err(|e| e.to_string())?;
        wait_stage_gate(&mut s, &current, &entered_rx)?;
        assert_isolated_stage(&mut s, &[b])?;
        release.send(()).map_err(|e| e.to_string())?;
        let actual = wait_stage_picture(&mut s, &current)?;
        assert_eq!((actual.picture.image.width, actual.picture.image.height), (1152, 1728));
        assert_ne!(actual.picture.quality, Quality::StandIn);
        assert!(!s.stage_display_presented(&old, actual.serial));
        assert_isolated_stage(&mut s, &[b])?;
        s.stage_display_request(None);
        s.close_library().map_err(|e| e.to_string())?;
        drop(s);
        std::fs::remove_dir_all(dir).map_err(|e| e.to_string())?;
        Ok(())
    }

    #[test]
    fn paused_stage_does_not_discard_already_enrolled_ordinary_worker_receipt() -> Result<(), String> {
        let _guard = PAUSED_STAGE_RACE_TESTS.lock().map_err(|e| e.to_string())?;
        let dir = crate::tests_xmp::temp_dir("paused-stage-ordinary-flight");
        let a_path = dir.join("stage.jpg");
        let c_path = dir.join("ordinary.jpg");
        fixture_size(&a_path, 7, (1728, 1152));
        fixture_size(&c_path, 31, (1152, 1728));
        let mut s = Session::new().with_fs();
        s.open_library(dir.join("library"), false).map_err(|e| e.to_string())?;
        s.survey_pause(true);
        s.execute("library.import", &json!({"paths":[a_path,c_path],"mode":"add"})).map_err(|e| e.to_string())?;
        let a = s.catalog.photos().find(|p| p.width > p.height).ok_or("Stage fixture")?.id;
        let c = s.catalog.photos().find(|p| p.height > p.width).ok_or("ordinary fixture")?.id;
        let start = Instant::now();
        while s.survey.resources.is_none() {
            s.survey_pump(false);
            assert!(start.elapsed().as_secs() < 10, "actual survey resources did not open");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        // Real ordinary dispatch while unpaused; no collect has occurred
        // before pausing, even if the decoder has already finished.
        let start = Instant::now();
        while STAGE_DISPLAY_BUSY.load(Ordering::Acquire) {
            assert!(start.elapsed().as_secs() < 10, "earlier Stage worker did not physically exit");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        s.survey_pause(false);
        queue(&mut s, Want { id: c, edge: CULL_EDGE, class: Class::Run, priority: 5 }, true);
        dispatch(&mut s);
        assert_eq!(s.survey.flight.len(), 1);
        assert!(s.survey.flight.contains_key(&c));
        s.survey_pause(true);
        s.execute("cull.start", &json!({"ids":[a.0],"observedOnly":true})).map_err(|e| e.to_string())?;
        let (entered, entered_rx) = mpsc::sync_channel(1);
        let (release, release_rx) = mpsc::sync_channel(1);
        let release_rx = std::sync::Mutex::new(release_rx);
        s.survey.stage_display.before_publish = Some(Arc::new(move |qualified| {
            let _ = entered.send(qualified);
            let _ = release_rx.lock().unwrap().recv_timeout(std::time::Duration::from_secs(30));
        }));
        let owner = s.stage_display_owner(Arc::new(())).ok_or("selected Stage owner")?;
        let start = Instant::now();
        loop {
            // Deliberately no ordinary pump: its real enrolled receipt has
            // not been applied yet. Only the isolated Stage polls here.
            s.stage_display_request(Some(owner.clone()));
            assert!(s.stage_display_picture(&owner).is_none());
            match entered_rx.try_recv() {
                Ok(qualified) => {
                    assert!(qualified);
                    break;
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(e) => return Err(e.to_string()),
            }
            assert!(start.elapsed().as_secs() < 10, "real Stage worker did not reach gate");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(s.survey.flight.contains_key(&c));
        let start = Instant::now();
        while s.survey.flight.contains_key(&c) {
            s.survey_pump(false);
            assert!(start.elapsed().as_secs() < 10, "already enrolled ordinary worker not collected while paused");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let state = s.execute("reads.state", &json!({})).map_err(|e| e.to_string())?;
        assert_eq!(state["paused"], true);
        assert_eq!(state["known"], 1, "{state}");
        assert_eq!(state["done"], 1, "{state}");
        assert_eq!(state["decoded"], 1, "{state}");
        assert_eq!(state["running"], 0, "{state}");
        assert_eq!(s.execute("reads.of", &json!({"id":c.0})).map_err(|e| e.to_string())?["status"], "measured");
        assert_eq!(s.execute("reads.of", &json!({"id":a.0})).map_err(|e| e.to_string())?["status"], "notAnalyzed");
        assert!(s.cull_picture(c, CULL_EDGE).is_some_and(|p| p.quality != Quality::StandIn));
        assert!(s.cull_picture(a, CULL_EDGE).is_none());
        assert!(s.survey_decision_stamp(a).is_none());
        assert!(!s.cull_seen_decision(a));
        for id in [a, c] {
            let p = s.catalog.photo(id).ok_or("authored fixture member")?;
            assert_eq!((p.flag, p.rating, p.label, p.deleted), (Flag::None, 0, None, false));
        }
        // The foreground's actual decoded result is still held. Retire it
        // without giving it any ordinary or presentation authority.
        s.stage_display_request(None);
        release.send(()).map_err(|e| e.to_string())?;
        s.close_library().map_err(|e| e.to_string())?;
        drop(s);
        std::fs::remove_dir_all(dir).map_err(|e| e.to_string())?;
        Ok(())
    }

    fn finish(s: &mut Session) {
        let start = Instant::now();
        while s.survey_pump(false) {
            assert!(start.elapsed().as_secs() < 60, "survey did not finish");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    fn await_keeper(s: &mut Session, id: PhotoId, owner: [u64; 3]) -> Result<super::super::OfflineKeeperDisplay, String> {
        let start = Instant::now();
        loop {
            if let Some(preview) = s.offline_keeper_picture(Some((id, owner))) {
                return Ok(preview);
            }
            if start.elapsed().as_secs() >= 10 {
                return Err("offline keeper picture did not arrive".into());
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    fn warm_offline_fixture(dir: &Path, size: (usize, usize)) -> Result<(PathBuf, PathBuf, PhotoId), String> {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let original = dir.join("original.jpg");
        fixture_size(&original, 7, size);
        let library = dir.join("library");
        let mut warm = Session::new().with_fs();
        warm.open_library(&library, false).map_err(|e| e.to_string())?;
        warm.execute("library.import", &json!({"paths":[original],"mode":"add"})).map_err(|e| e.to_string())?;
        let id = warm.catalog.photos().next().ok_or("fixture member")?.id;
        warm.execute("photo.flag", &json!({"ids":[id],"flag":"pick"})).map_err(|e| e.to_string())?;
        warm.survey_scan(Some(vec![id]), false).map_err(|e| e.to_string())?;
        finish(&mut warm);
        let resources = warm.survey.resources.as_ref().ok_or("fixture resources")?;
        let pack = resources.pack.as_ref().ok_or("fixture pack")?;
        let recipe = key(warm.catalog.photo(id).ok_or("fixture row")?);
        assert_eq!(pack.info(Kind::Cull, cache_key(recipe, Kind::Cull)).ok_or("retained Cull")?.class, Class::Keep);
        warm.close_library().map_err(|e| e.to_string())?;
        drop(warm);
        std::fs::rename(&original, dir.join("disconnected.jpg")).map_err(|e| e.to_string())?;
        Ok((library, original, id))
    }

    fn open_offline_fixture(s: &mut Session, library: &Path, original: &Path, id: PhotoId) -> Result<(), String> {
        s.open_library(library, false).map_err(|e| e.to_string())?;
        s.execute("library.select", &json!({"ids":[id],"active":id})).map_err(|e| e.to_string())?;
        s.media.availability.set_probe(Arc::new(|_| false));
        s.media.availability.run_in_background(Arc::new(|| {}));
        let path = original.to_str().ok_or("fixture path")?;
        let _ = s.media.availability.exists(path);
        let start = Instant::now();
        // Open actual cold retained resources without asking for a display
        // (and without giving any source job paths to the display worker).
        loop {
            follow(s);
            if s.media.availability.is_gone(path) && s.survey.resources.is_some() {
                return Ok(());
            }
            if start.elapsed().as_secs() >= 10 {
                return Err("cold retained resources/availability did not arrive".into());
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    #[test]
    fn offline_keeper_worker_retirement_holds_global_permit_across_colliding_library_ids() -> Result<(), String> {
        let _guard = KEEPER_TESTS.lock().map_err(|e| e.to_string())?;
        let dir = crate::tests_xmp::temp_dir("offline-keeper-retired-worker");
        let (a, pa, id) = warm_offline_fixture(&dir.join("first"), (1728, 1152))?;
        let (b, pb, second_id) = warm_offline_fixture(&dir.join("second"), (1152, 1728))?;
        assert_eq!(id, second_id, "two independent real catalogs allocate the same numeric ID");
        let mut cold = Session::new().with_fs();
        open_offline_fixture(&mut cold, &a, &pa, id)?;

        let (entered, entered_rx) = mpsc::sync_channel(1);
        let (release, release_rx) = mpsc::sync_channel(1);
        let release_rx = std::sync::Mutex::new(release_rx);
        cold.survey.keeper_display.before_read = Some(Arc::new(move || {
            let _ = entered.send(());
            // Bounded even if the test fails before it releases the held worker.
            let _ = release_rx.lock().unwrap().recv_timeout(std::time::Duration::from_secs(30));
        }));
        let owner = [1, 1, 1];
        let start = Instant::now();
        while cold.survey.keeper_display.flight.is_none() {
            assert!(cold.offline_keeper_picture(Some((id, owner))).is_none());
            assert!(start.elapsed().as_secs() < 10, "actual worker not admitted");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        entered_rx.recv_timeout(std::time::Duration::from_secs(10)).map_err(|e| e.to_string())?;
        let cancel = cold.survey.keeper_display.cancel.as_ref().ok_or("admitted cancel")?.clone();
        let retired = cold.survey.retired.clone();
        assert!(DISPLAY_BUSY.load(Ordering::Acquire));
        assert!(cold.offline_keeper_picture(None).is_none());
        assert!(cancel.load(Ordering::Acquire), "route exit actually signals the blocked worker");
        assert!(cold.offline_keeper_picture(Some((id, [2, 1, 1]))).is_none());
        assert!(Arc::ptr_eq(cold.survey.keeper_display.cancel.as_ref().ok_or("old worker still held")?, &cancel));

        // Close and open a different real catalog while the old worker remains
        // inside the gate. Numeric member and UI epochs intentionally collide.
        cold.close_library().map_err(|e| e.to_string())?;
        assert!(retired.load(Ordering::Acquire), "closed library retired the old survey");
        open_offline_fixture(&mut cold, &b, &pb, second_id)?;
        assert!(cold.offline_keeper_picture(Some((second_id, owner))).is_none());
        assert!(cold.survey.keeper_display.flight.is_none(), "global permit still belongs to old physical worker");
        assert!(DISPLAY_BUSY.load(Ordering::Acquire));
        release.send(()).map_err(|e| e.to_string())?;

        let second = await_keeper(&mut cold, second_id, owner)?;
        assert_eq!(
            (second.image().width, second.image().height),
            (1152, 1728),
            "only this catalog's historical portrait may arrive; old catalog was landscape"
        );
        assert_eq!(cold.survey.decoded, 0);
        assert_eq!(cold.survey.completed, 0);
        assert!(cold.survey_decision_stamp(second_id).is_none());
        assert!(cold.semantic_witness(second_id).is_none());
        drop(cold);
        std::fs::remove_dir_all(dir).map_err(|e| e.to_string())?;
        Ok(())
    }

    fn warm_keeper_and_rest_fixture(paths: &[PathBuf; 2], lib: &Path) -> Result<[PhotoId; 2], String> {
        let mut warm = Session::new().with_fs();
        warm.open_library(lib, false).map_err(|e| e.to_string())?;
        warm.execute("library.import", &json!({"paths":paths,"mode":"add"})).map_err(|e| e.to_string())?;
        let ids = warm.catalog.photos().map(|p| p.id).collect::<Vec<_>>();
        let [keeper, rest]: [PhotoId; 2] = ids.try_into().map_err(|_| "two exact members")?;
        for id in [keeper, rest] {
            warm.execute("photo.flag", &json!({"ids":[id],"flag":"pick"})).map_err(|e| e.to_string())?;
        }
        warm.survey_scan(Some(vec![keeper]), false).map_err(|e| e.to_string())?;
        finish(&mut warm);
        warm.survey.auto_count = None;
        finish(&mut warm);
        let resources = warm.survey.resources.as_ref().ok_or("fixture resources")?;
        let pack = resources.pack.as_ref().ok_or("fixture pack")?;
        let recipe = |id| warm.catalog.photo(id).map(|photo| key(photo)).ok_or("fixture recipe");
        assert_eq!(pack.info(Kind::Cull, cache_key(recipe(keeper)?, Kind::Cull)).ok_or("kept cull")?.class, Class::Keep);
        assert_eq!(pack.info(Kind::Thumb, cache_key(recipe(rest)?, Kind::Thumb)).ok_or("rest thumb")?.class, Class::Rest);
        assert!(!pack.contains(Kind::Cull, cache_key(recipe(rest)?, Kind::Cull)));
        warm.close_library().map_err(|e| e.to_string())?;
        drop(warm);
        Ok([keeper, rest])
    }

    fn assert_keeper_availability_aba(cold: &mut Session, keeper: PhotoId, paths: &[PathBuf; 2], owner: [u64; 3]) -> Result<(), String> {
        // An unrelated original going back and gone while we display this exact
        // Pick cannot invalidate its receipt. The original target's own ABA does.
        let rest_path = paths[1].to_str().ok_or("rest fixture path")?;
        let keeper_path = paths[0].to_str().ok_or("keeper fixture path")?;
        cold.media.availability.found(rest_path);
        assert!(cold.offline_keeper_picture(Some((keeper, owner))).is_some(), "unrelated original found back");
        cold.media.availability.invalidate(rest_path);
        let _ = cold.media.availability.exists(rest_path);
        let start = Instant::now();
        while !cold.media.availability.is_gone(rest_path) {
            assert!(start.elapsed().as_secs() < 5);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(cold.offline_keeper_picture(Some((keeper, owner))).is_some(), "unrelated original found gone");

        // No frame or picture call between found-back and found-gone: tests
        // the exact original ABA rather than a visible route interruption.
        cold.media.availability.found(keeper_path);
        cold.media.availability.invalidate(keeper_path);
        let _ = cold.media.availability.exists(keeper_path);
        let start = Instant::now();
        while !cold.media.availability.is_gone(keeper_path) {
            assert!(start.elapsed().as_secs() < 5);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(cold.offline_keeper_picture(Some((keeper, owner))).is_none(), "same exact original ABA retires historical receipt");
        assert!(cold.offline_keeper_picture(Some((keeper, owner))).is_none(), "retired request cannot silently follow ABA");
        Ok(())
    }

    fn assert_keeper_receipt_replacements(cold: &mut Session, keeper: PhotoId) -> Result<(), String> {
        // A different display owner retires a prior display even if the target is the same.
        assert!(cold.offline_keeper_picture(Some((keeper, [2, 1, 1]))).is_none());
        let _ = await_keeper(cold, keeper, [2, 1, 1])?;
        let resources = cold.survey.resources.as_ref().ok_or("cold resources")?;
        let recipe = key(cold.catalog.photo(keeper).ok_or("keeper")?);
        let entry = resources.store.get(keeper, recipe).ok_or("actual Reads row")?;
        resources.store.put(keeper, (*entry).clone()).map_err(|e| e.to_string())?;
        assert!(cold.offline_keeper_picture(Some((keeper, [2, 1, 1]))).is_none(), "replacement row retires prior display receipt");
        assert!(cold.offline_keeper_picture(Some((keeper, [2, 1, 1]))).is_none(), "the retired request never follows a replacement");
        let _ = await_keeper(cold, keeper, [3, 1, 1])?;
        let pack = cold.survey.resources.as_ref().and_then(|r| r.pack.as_ref()).ok_or("cold pack")?;
        let packed = cache_key(recipe, Kind::Cull);
        let resident = pack.resident_witness(Kind::Cull, packed).ok_or("current resident")?;
        let prior = pack.read_exact_resident(&resident).ok_or("derived record")?;
        // A new pack record at the same key is not the old accepted receipt.
        // This is only an authored derived-cache mutation, no original read.
        pack.put(Kind::Cull, packed, (prior.width, prior.height), prior.bytes(), Class::Keep).map_err(|e| e.to_string())?;
        assert!(cold.offline_keeper_picture(Some((keeper, [3, 1, 1]))).is_none(), "replacement pack retires prior display receipt");
        assert!(cold.offline_keeper_picture(Some((keeper, [3, 1, 1]))).is_none(), "no relookup on the stale request");
        let store = &cold.survey.resources.as_ref().ok_or("cold resources")?.store;
        let mut unknown = (*entry).clone();
        unknown.source = Source::Unknown;
        store.put(keeper, unknown).map_err(|e| e.to_string())?;
        assert!(cold.offline_keeper_picture(Some((keeper, [4, 1, 1]))).is_none(), "unknown source cannot authorize historical display");
        assert!(cold.survey.keeper_display.flight.is_none(), "no worker for unknown source");
        cold.survey.resources.as_ref().ok_or("cold resources")?.store.put(keeper, (*entry).clone()).map_err(|e| e.to_string())?;
        Ok(())
    }

    fn assert_keeper_selection_and_recipe(cold: &mut Session, keeper: PhotoId, rest: PhotoId) -> Result<(), String> {
        cold.execute("library.select", &json!({"ids":[rest],"active":rest})).map_err(|e| e.to_string())?;
        assert!(cold.offline_keeper_picture(Some((keeper, [2, 2, 1]))).is_none(), "wrong selected physical member");
        assert!(cold.offline_keeper_picture(Some((rest, [2, 2, 1]))).is_none(), "Rest Thumb cannot substitute");
        cold.execute("library.select", &json!({"ids":[keeper],"active":keeper})).map_err(|e| e.to_string())?;
        let _ = await_keeper(cold, keeper, [2, 3, 1])?;
        assert!(cold.offline_keeper_picture(None).is_none(), "leaving the route retires the display");
        assert!(cold.offline_keeper_picture(Some((keeper, [2, 3, 1]))).is_none());
        let _ = await_keeper(cold, keeper, [2, 3, 1])?;
        cold.execute("develop.set", &json!({"ids":[keeper],"control":"light.exposure","value":0.4})).map_err(|e| e.to_string())?;
        assert!(cold.offline_keeper_picture(Some((keeper, [2, 3, 1]))).is_none(), "different rendition cannot use the prior kept recipe");
        Ok(())
    }

    #[test]
    fn offline_keeper_cold_display_only_retained_pick_and_refuses_rest_recipe_selection_and_receipt() -> Result<(), String> {
        let _guard = KEEPER_TESTS.lock().map_err(|e| e.to_string())?;
        let dir = crate::tests_xmp::temp_dir("offline-keeper-display");
        let paths = [dir.join("keeper.jpg"), dir.join("rest.jpg")];
        fixture(&paths[0], 7);
        fixture(&paths[1], 23);
        let lib = dir.join("library");
        let [keeper, rest] = warm_keeper_and_rest_fixture(&paths, &lib)?;
        for (i, path) in paths.iter().enumerate() {
            std::fs::rename(path, dir.join(format!("offline-{i}.jpg"))).map_err(|e| e.to_string())?;
        }

        let mut cold = Session::new().with_fs();
        cold.open_library(&lib, false).map_err(|e| e.to_string())?;
        cold.execute("library.select", &json!({"ids":[keeper],"active":keeper})).map_err(|e| e.to_string())?;
        let probes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = probes.clone();
        cold.media.availability.set_probe(Arc::new(move |_| {
            count.fetch_add(1, Ordering::SeqCst);
            false
        }));
        cold.media.availability.run_in_background(Arc::new(|| {}));
        assert!(cold.offline_keeper_picture(Some((keeper, [1, 1, 1]))).is_none(), "unknown is not evidence of offline");
        assert_eq!(probes.load(Ordering::SeqCst), 0, "display must not ask availability");
        for path in &paths {
            let path = path.to_str().ok_or("fixture path")?;
            let _ = cold.media.availability.exists(path); // separate ordinary availability observer
            let start = Instant::now();
            while !cold.media.availability.is_gone(path) {
                assert!(start.elapsed().as_secs() < 5);
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        }
        let mut probes_before = probes.load(Ordering::SeqCst);
        let owner = [1, 1, 1];
        let picture = await_keeper(&mut cold, keeper, owner)?;
        assert_eq!((picture.image().width, picture.image().height), (1728, 1152));
        assert_eq!(cold.survey.decoded, 0);
        assert_eq!(cold.survey.completed, 0);
        assert!(cold.survey.pending.is_empty() && cold.survey.flight.is_empty());
        assert!(cold.survey.pictures.peek(&keeper).is_none() && cold.survey.thumbs.peek(&keeper).is_none());
        assert!(cold.survey_decision_stamp(keeper).is_none());
        assert!(cold.semantic_witness(keeper).is_none());
        assert!(cold.aesthetic_reading(keeper).is_none());
        assert_eq!(probes.load(Ordering::SeqCst), probes_before);

        assert_keeper_availability_aba(&mut cold, keeper, &paths, owner)?;
        probes_before = probes.load(Ordering::SeqCst);

        assert_keeper_receipt_replacements(&mut cold, keeper)?;
        assert_keeper_selection_and_recipe(&mut cold, keeper, rest)?;
        assert_eq!(cold.survey.decoded, 0);
        assert_eq!(cold.survey.completed, 0);
        assert_eq!(probes.load(Ordering::SeqCst), probes_before);
        drop(cold);
        std::fs::remove_dir_all(dir).map_err(|e| e.to_string())?;
        Ok(())
    }

    #[test]
    fn measured_noise_proxy_is_typed_and_legacy_zero_is_unknown() -> Result<(), String> {
        let dir = crate::tests_xmp::temp_dir("survey-noise-proxy");
        let path = dir.join("checker.jpg");
        let (width, height) = (512, 256);
        let data = (0..width * height)
            .map(|i| {
                let v = if (i % width + i / width) % 2 == 0 { 120 } else { 136 };
                [v, v, v, 255]
            })
            .collect();
        let image = lightcraft_raster::Rgba8 { width, height, data };
        let jpeg = lightcraft_preview::encode_jpeg(&image).ok_or("authored checker JPEG")?;
        std::fs::write(&path, jpeg).map_err(|e| e.to_string())?;
        let mut s = Session::new().with_fs();
        s.execute("library.import", &json!({"paths":[path],"mode":"add"})).map_err(|e| e.to_string())?;
        let id = s.catalog.photos().next().ok_or("authored photo")?.id;
        s.survey_scan(Some(vec![id]), false).map_err(|e| e.to_string())?;
        s.survey_prioritize(&[id], &[]);
        finish(&mut s);
        let fresh = s.survey_of(id);
        assert_eq!(fresh["status"], "measured");
        assert_eq!(fresh["noiseProxy"]["estimate"], "quietTenthResponse");
        assert_eq!(fresh["noiseProxy"]["unit"], "fractionOfRenderedLumaWhite");
        assert!(fresh["noiseProxy"]["value"].as_f64().is_some_and(|v| (0.0..=0.25).contains(&v)));
        let recipe = key(s.catalog.photo(id).ok_or("authored recipe")?);
        {
            let store = &s.survey.resources.as_ref().ok_or("survey resources")?.store;
            let mut entry = (*store.get(id, recipe).ok_or("authored entry")?).clone();
            let mut legacy = serde_json::to_value(&entry.summary).map_err(|e| e.to_string())?;
            legacy["noise"] = json!(0);
            entry.summary = serde_json::from_value(legacy).map_err(|e| e.to_string())?;
            store.put(id, entry).map_err(|e| e.to_string())?;
        }
        let old = s.survey_of(id);
        assert_eq!(old["status"], "measured");
        assert!(old.get("noiseProxy").is_some_and(Value::is_null));
        // No newly requested work: this is an optional diagnostic on a known entry.
        assert_eq!(s.survey_of(PhotoId(u64::MAX)), Value::Null);
        s.survey_forget(id).map_err(|e| e.to_string())?;
        let forgotten = s.survey_of(id);
        assert_eq!(forgotten["status"], "forgotten");
        assert!(forgotten.get("noiseProxy").is_none());
        drop(s);
        std::fs::remove_dir_all(dir).map_err(|e| e.to_string())?;
        Ok(())
    }
    #[test]
    fn semantic_joint_receipt_collect_is_current_and_never_reconstructed_on_reopen() -> Result<(), String> {
        let dir = crate::tests_xmp::temp_dir("semantic-joint-owner");
        let path = dir.join("authored.jpg");
        fixture(&path, 17);
        let lib = dir.join("library");
        let mut s = Session::new().with_fs();
        s.open_library(&lib, false).map_err(|e| e.to_string())?;
        s.execute("library.import", &json!({"paths":[path],"mode":"add"})).map_err(|e| e.to_string())?;
        let id = s.catalog.photos().next().ok_or("authored photo")?.id;
        s.survey_scan(Some(vec![id]), false).map_err(|e| e.to_string())?;
        s.survey_prioritize(&[id], &[]);
        finish(&mut s);
        s.media.availability.run_in_background(Arc::new(|| {}));
        s.media.availability.found(path.to_str().ok_or("fixture path")?);
        assert!(s.semantic_witness(id).is_some(), "actual worker joined pair");
        assert_eq!(s.survey.decoded, 1, "no separate semantic decode");
        s.semantic_test_owner_round_trip(id);
        let fixture_path = path.to_str().ok_or("fixture path")?;
        s.semantic_test_rank_refuses_mutation(id, |s| s.media.availability.invalidate(fixture_path));
        s.media.availability.found(fixture_path);
        s.semantic_test_begin_rank(id);
        let witness = s.semantic_witness(id).ok_or("expected joint witness")?;
        let same = s.semantic_witness(id).ok_or("expected duplicate observation")?;
        s.media.availability.invalidate(path.to_str().ok_or("fixture path")?);
        assert!(s.semantic_witness(id).is_none());
        s.semantic_test_answer_stale();
        assert!(!witness.same(&same), "two prior witnesses cannot be current after invalidation");
        s.media.availability.found(path.to_str().ok_or("fixture path")?);
        assert!(!witness.same(&s.semantic_witness(id).ok_or("current witness")?));
        s.semantic_test_answer_inactive();

        let witness = s.semantic_witness(id).ok_or("fresh witness")?;
        let same = s.semantic_witness(id).ok_or("duplicate fresh observation")?;
        let resources = s.survey.resources.as_ref().ok_or("survey resources")?;
        let recipe = key(s.catalog.photo(id).ok_or("authored photo")?);
        let entry = resources.store.get(id, recipe).ok_or("reads entry")?;
        resources.store.put(id, (*entry).clone()).map_err(|e| e.to_string())?;
        assert!(!witness.same(&same), "a replacement Reads entry retires both held observations");
        assert!(s.semantic_witness(id).is_none());
        drop(s);

        let mut s = Session::new().with_fs();
        s.open_library(&lib, false).map_err(|e| e.to_string())?;
        s.survey_scan(Some(vec![id]), false).map_err(|e| e.to_string())?;
        s.survey_prioritize(&[id], &[]);
        finish(&mut s);
        s.media.availability.run_in_background(Arc::new(|| {}));
        s.media.availability.found(path.to_str().ok_or("fixture path")?);
        assert!(s.survey.resources.as_ref().and_then(|r| r.store.get(id, key(s.catalog.photo(id).unwrap()))).is_some());
        assert!(s.semantic_witness(id).is_none(), "old independently persisted cache is not a joint receipt");
        drop(s);
        std::fs::remove_dir_all(dir).map_err(|e| e.to_string())?;
        Ok(())
    }

    /// The real model is supplied only by the supervised, explicitly invoked
    /// research runner. Not an ordinary test, installer, or product API.
    #[cfg(all(
        feature = "local-semantic-pilot",
        any(all(target_os = "linux", target_arch = "x86_64"), all(target_os = "macos", target_arch = "aarch64"))
    ))]
    #[test]
    #[ignore = "explicit supervised pinned-model authored fixture only"]
    fn semantic_authored_two_jpeg_real_retrieval() -> Result<(), String> {
        use crate::semantic_service::authored_probe::ResearchSource;
        // Consent to this single authored research run and resource/source
        // scope must be checked before setup; it is not installed authority.
        let source = ResearchSource::open_from_supervised_stage()?;
        let dir = crate::tests_xmp::temp_dir("semantic-authored-two-jpeg-real");
        let a = dir.join("a.jpg");
        let b = dir.join("b.jpg");
        let result = (|| {
            // These are two of the independent numerical reference's
            // authored color patterns. JPEG/canonical pixels, not the
            // unencoded originals, are independently scored by the runner.
            for (path, p) in [(&a, [255, 0, 0, 255]), (&b, [0, 127, 255, 255])] {
                let image = lightcraft_raster::Rgba8 { width: 224, height: 224, data: vec![p; 224 * 224] };
                let jpeg = lightcraft_preview::encode_jpeg(&image).ok_or("authored encode refused")?;
                std::fs::write(path, jpeg).map_err(|_| "authored fixture write refused")?;
            }
            let mut s = Session::new().with_fs();
            s.open_library(dir.join("library"), false).map_err(|_| "fixture catalog refused")?;
            s.execute("library.import", &json!({"paths":[a,b],"mode":"add"})).map_err(|_| "fixture import refused")?;
            let a_path = a.to_str().ok_or("fixture path")?;
            let b_path = b.to_str().ok_or("fixture path")?;
            let a_id = s.catalog.photos().find(|p| p.library_file() == Some(a_path)).ok_or("first fixture exposure")?.id;
            let b_id = s.catalog.photos().find(|p| p.library_file() == Some(b_path)).ok_or("second fixture exposure")?.id;
            let members = [a_id, b_id];
            s.survey_scan(Some(members.to_vec()), false).map_err(|_| "fixture scan refused")?;
            s.survey_prioritize(&members, &[]);
            finish(&mut s);
            s.media.availability.run_in_background(Arc::new(|| {}));
            s.media.availability.found(a_path);
            s.media.availability.found(b_path);
            assert_eq!(s.survey.decoded, 2);
            assert!(members.iter().all(|id| s.semantic_witness(*id).is_some()));
            s.semantic_test_real_authored_retrieval(members, source)?;
            assert_eq!(s.survey.decoded, 2, "model rows do not decode originals");
            Ok(())
        })();
        // This directory consists solely of the authored scratch catalog and
        // JPEGs; cleanup is independent of the success of the model run.
        std::fs::remove_dir_all(dir).map_err(|_| "fixture cleanup refused")?;
        result
    }

    #[test]
    fn semantic_two_exposure_rank_requires_complete_current_joint_receipts() -> Result<(), String> {
        let dir = crate::tests_xmp::temp_dir("semantic-two-exposure-rank");
        let a = dir.join("a.jpg");
        let b = dir.join("b.jpg");
        fixture(&a, 1);
        fixture(&b, 53);
        let a_path = a.to_str().ok_or("first fixture path")?;
        let b_path = b.to_str().ok_or("second fixture path")?;
        let mut s = Session::new().with_fs();
        s.open_library(dir.join("library"), false).map_err(|e| e.to_string())?;
        s.execute("library.import", &json!({"paths":[a,b],"mode":"add"})).map_err(|e| e.to_string())?;
        let a_id = s.catalog.photos().find(|p| p.library_file() == Some(a_path)).ok_or("first authored exposure")?.id;
        let b_id = s.catalog.photos().find(|p| p.library_file() == Some(b_path)).ok_or("second authored exposure")?.id;
        let members = [a_id, b_id];
        s.survey_scan(Some(members.to_vec()), false).map_err(|e| e.to_string())?;
        s.survey_prioritize(&members, &[]);
        finish(&mut s);
        s.media.availability.run_in_background(Arc::new(|| {}));
        // Settle ALL real worker receipts and both presence observations
        // before admitting either row: a fresh global epoch retires old rows.
        s.media.availability.found(a_path);
        s.media.availability.found(b_path);
        assert!(members.iter().all(|id| s.semantic_witness(*id).is_some()));
        assert_eq!(s.survey.decoded, 2);
        s.semantic_test_explicit_preflight(members, |s| s.media.availability.invalidate(b_path));
        s.media.availability.found(b_path);
        assert_eq!(s.survey.decoded, 2, "explicit preflight never starts a decode");

        s.semantic_test_two_row_query_stale(members, |s| s.media.availability.invalidate(b_path));
        assert!(s.semantic_witness(b_id).is_none());
        assert!(s.semantic_witness(a_id).is_some(), "the other current receipt cannot support a partial old answer");
        s.media.availability.found(b_path);
        assert!(members.iter().all(|id| s.semantic_witness(*id).is_some()));
        s.semantic_test_answer_inactive();

        // Both rows may be admitted anew in the fresh settled epoch.
        s.semantic_test_two_rows(members);
        // The same-value command used by a new UI host must still retire
        // an already published owner. Its no-op value cannot grant a lease.
        let old_limit = crate::files::hot_pixel_limit();
        let before = (s.selection.clone(), s.filter.clone());
        let limit = s.execute("app.hotPixelLimit", &json!({"percent":old_limit * 100.0})).map_err(|e| e.to_string())?;
        assert_eq!(limit["percent"].as_f64(), Some(old_limit * 100.0));
        assert_eq!(crate::files::hot_pixel_limit(), old_limit);
        s.semantic_test_answer_inactive();
        assert!(members.iter().all(|id| s.semantic_witness(*id).is_some()));
        assert_eq!(s.survey.decoded, 2);
        assert_eq!((s.selection.clone(), s.filter.clone()), before);
        // An explicitly new owner over unchanged actual receipts works;
        // invalidating one after ranking must still retire the new answer.
        s.semantic_test_two_rows(members);
        s.media.availability.invalidate(a_path);
        assert!(s.semantic_witness(a_id).is_none());
        s.semantic_test_answer_stale();
        s.media.availability.found(a_path);
        s.semantic_test_answer_inactive();
        assert_eq!(s.survey.decoded, 2, "rank tests never add a source decode");
        drop(s);
        std::fs::remove_dir_all(dir).map_err(|e| e.to_string())?;
        Ok(())
    }

    // No survey_scan, survey_pump, cull_picture or ordinary archive scheduling.
    #[test]
    fn library_fresh_analyze_is_one_explicit_canonical_read() -> Result<(), String> {
        let dir = crate::tests_xmp::temp_dir("aesthetic-library-fresh-click");
        let paths = [dir.join("a.jpg"), dir.join("b.jpg")];
        fixture(&paths[0], 13);
        fixture(&paths[1], 37);
        let mut s = Session::new().with_fs();
        s.open_library(dir.join("library"), false).map_err(|e| e.to_string())?;
        s.execute("library.import", &json!({"paths":paths,"mode":"add"})).map_err(|e| e.to_string())?;
        let ids = s.catalog.photos().map(|p| p.id).collect::<Vec<_>>();
        assert_eq!(ids.len(), 2);
        let (a, b) = (ids[0], ids[1]);
        s.selection.ids = vec![a].into();
        s.selection.active = Some(a);
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = calls.clone();
        s.aesthetics.set_test_model(
            crate::aesthetic_work::ModelIdentity::new("fixture-model", 1).ok_or("fixture model")?,
            Arc::new(move |_| {
                count.fetch_add(1, Ordering::SeqCst);
                lightcraft_faces::aesthetic::read_logits([0.0; 10]).map_err(|e| e.to_string())
            }),
        );
        let started = Instant::now();
        while !s.aesthetic_analyze_available(a) {
            s.aesthetic_request_library(Some(a), false);
            s.aesthetic_pump();
            assert!(started.elapsed().as_secs() < 10, "fresh explicit action never became available");
            std::thread::sleep(std::time::Duration::from_millis(3));
        }
        let initial_nonce = s.aesthetic_analyze_nonce(a).ok_or("initial Analyze owner")?;
        // Selection/paint/poll alone is intentionally powerless.
        for _ in 0..20 {
            s.aesthetic_request_library(Some(a), false);
            s.aesthetic_pump();
        }
        assert_eq!(s.survey.decoded, 0);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(s.aesthetic_analyze_nonce(a), Some(initial_nonce));
        assert_eq!(s.survey_of(a)["status"], "notAnalyzed");
        s.selection.ids.push(b);
        s.aesthetic_request_library(Some(a), false);
        assert!(!s.aesthetic_analyze_available(a));
        assert_eq!(s.aesthetic_analyze_nonce(a), None);
        assert!(!s.aesthetic_analyze_fresh(a));
        s.selection.ids = vec![a].into();
        s.aesthetic_request_review(Some(a));
        assert!(!s.aesthetic_analyze_fresh(a), "Review cannot borrow a Library action");
        s.aesthetic_request_library(Some(a), false);
        let new_nonce = s.aesthetic_analyze_nonce(a).ok_or("renewed Analyze owner")?;
        assert_ne!(initial_nonce, new_nonce);
        assert!(!s.aesthetic_analyze_fresh(b));
        assert!(s.aesthetic_analyze_fresh(a));
        assert_ne!(s.aesthetic_analyze_nonce(a), Some(new_nonce));
        assert!(!s.aesthetic_analyze_fresh(a), "double click must not dispatch another source");
        let started = Instant::now();
        while s.aesthetic_reading(a).is_none() {
            s.aesthetic_request_library(Some(a), false);
            s.aesthetic_pump();
            assert!(started.elapsed().as_secs() < 20, "selected click never produced canonical score");
            std::thread::sleep(std::time::Duration::from_millis(3));
        }
        assert_eq!(s.survey.decoded, 1);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(s.survey_of(a)["source"], "File");
        assert_eq!(s.survey_of(b)["status"], "notAnalyzed");
        assert!(!s.aesthetic_analyze_available(a));
        assert!(s.survey.scan.is_none() && s.survey.pending.is_empty() && s.survey.queued.is_empty());
        for id in ids {
            let p = s.catalog.photo(id).ok_or("fixture photo")?;
            assert_eq!(p.flag, Flag::None);
            assert_eq!(p.rating, 0);
        }
        drop(s);
        std::fs::remove_dir_all(dir).map_err(|e| e.to_string())?;
        Ok(())
    }

    #[test]
    fn explicit_aesthetic_interest_reuses_ordinary_survey_decode_and_never_marks_photos() -> Result<(), String> {
        let dir = crate::tests_xmp::temp_dir("survey-aesthetic-interest");
        let a = dir.join("a.jpg");
        let b = dir.join("b.jpg");
        fixture(&a, 1);
        fixture(&b, 53);
        let mut s = Session::new().with_fs();
        s.execute("library.import", &json!({"paths":[a,b],"mode":"add"})).map_err(|e| e.to_string())?;
        let ids = s.catalog.photos().map(|p| p.id).collect::<Vec<_>>();
        let active = *ids.first().ok_or("active fixture")?;
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = calls.clone();
        s.aesthetics.set_test_model(
            crate::aesthetic_work::ModelIdentity::new("fixture-model", 1).ok_or("fixture model")?,
            Arc::new(move |_| {
                count.fetch_add(1, Ordering::SeqCst);
                lightcraft_faces::aesthetic::read_logits([0.0; 10]).map_err(|e| e.to_string())
            }),
        );
        s.aesthetic_request(Some(active));
        s.survey_scan(Some(ids.clone()), false).map_err(|e| e.to_string())?;
        s.survey_prioritize(&ids, &[]);
        finish(&mut s);
        assert_eq!(calls.load(Ordering::SeqCst), 1, "only the explicit requested member is scored");
        assert_eq!(s.survey.decoded, 2, "no separate aesthetic original decode");
        assert!(s.aesthetic_reading(active).is_some());
        for id in ids {
            let p = s.catalog.photo(id).ok_or("fixture photo")?;
            assert_eq!(p.rating, 0);
            assert_eq!(p.flag, Flag::None);
        }
        drop(s);
        std::fs::remove_dir_all(dir).map_err(|e| e.to_string())?;
        Ok(())
    }
    #[test]
    fn explicit_decided_reads_keep_canonical_for_cold_library_aesthetics_but_auto_rest_does_not() -> Result<(), String> {
        let dir = crate::tests_xmp::temp_dir("aesthetic-explicit-decided-retention");
        let paths = [dir.join("file.jpg"), dir.join("render.jpg"), dir.join("auto-rest.jpg")];
        for (i, path) in paths.iter().enumerate() {
            fixture(path, 13 + i * 17);
        }
        let lib = dir.join("library");
        let mut s = Session::new().with_fs();
        s.open_library(&lib, false).map_err(|e| e.to_string())?;
        s.execute("library.import", &json!({"paths":paths,"mode":"add"})).map_err(|e| e.to_string())?;
        let ids = s.catalog.photos().map(|p| p.id).collect::<Vec<_>>();
        assert_eq!(ids.len(), 3);
        let [file, render, auto_rest] = [ids[0], ids[1], ids[2]];
        s.execute("develop.set", &json!({"ids":[render],"control":"light.exposure","value":0.4})).map_err(|e| e.to_string())?;
        for (id, flag, rating) in [(file, "pick", 4), (render, "reject", 2), (auto_rest, "reject", 1)] {
            s.execute("photo.flag", &json!({"ids":[id],"flag":flag})).map_err(|e| e.to_string())?;
            s.execute("photo.rate", &json!({"ids":[id],"rating":rating})).map_err(|e| e.to_string())?;
        }
        // No Review warm/priority, model disabled, no implicit aesthetic request.
        s.survey_scan(Some(vec![file, render]), false).map_err(|e| e.to_string())?;
        finish(&mut s);
        assert_eq!(s.survey.decoded, 2);
        assert_eq!(s.survey_of(file)["source"], "File");
        assert_eq!(s.survey_of(render)["source"], "Render");
        let pack = s.survey.resources.as_ref().and_then(|r| r.pack.as_ref()).ok_or("fixture pack")?;
        for id in [file, render] {
            let recipe = key(s.catalog.photo(id).ok_or("fixture photo")?);
            assert!(pack.contains(Kind::Cull, cache_key(recipe, Kind::Cull)), "explicit decided read discarded its canonical pixels");
            assert!(s.aesthetic_reading(id).is_none(), "no model activation from ordinary reads");
        }
        assert_eq!(s.survey_of(auto_rest)["status"], "notAnalyzed");
        // Invoke the ordinary automatic scan using its normal owner-side condition,
        // after the explicit targeted work finished; the unrequested decided row stays Rest.
        s.survey.auto_count = None;
        finish(&mut s);
        assert_eq!(s.survey.decoded, 3);
        assert_eq!(s.survey_of(auto_rest)["status"], "measured");
        let pack = s.survey.resources.as_ref().and_then(|r| r.pack.as_ref()).ok_or("fixture pack")?;
        let recipe = key(s.catalog.photo(auto_rest).ok_or("auto fixture")?);
        assert!(pack.contains(Kind::Thumb, cache_key(recipe, Kind::Thumb)));
        assert!(!pack.contains(Kind::Cull, cache_key(recipe, Kind::Cull)), "automatic decided scans remain Thumb-only");
        s.close_library().map_err(|e| e.to_string())?;
        drop(s);
        for (i, path) in paths.iter().enumerate() {
            std::fs::rename(path, dir.join(format!("offline-{i}.jpg"))).map_err(|e| e.to_string())?;
        }
        assert_cold_targeted_aesthetics(&lib, [file, render, auto_rest])?;
        std::fs::remove_dir_all(dir).map_err(|e| e.to_string())?;
        Ok(())
    }

    fn assert_cold_targeted_aesthetics(lib: &std::path::Path, [file, render, auto_rest]: [PhotoId; 3]) -> Result<(), String> {
        // A cold session, without normal survey pump, Review or originals.
        let mut cold = Session::new().with_fs();
        cold.open_library(lib, false).map_err(|e| e.to_string())?;
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = calls.clone();
        cold.aesthetics.set_test_model(
            crate::aesthetic_work::ModelIdentity::new("fixture-model", 1).ok_or("fixture model")?,
            Arc::new(move |_| {
                let n = count.fetch_add(1, Ordering::SeqCst);
                let mut logits = [0.0; 10];
                logits[n.min(9)] = 8.0;
                lightcraft_faces::aesthetic::read_logits(logits).map_err(|e| e.to_string())
            }),
        );
        let mut readings = Vec::new();
        for id in [file, render] {
            cold.aesthetic_request(Some(id));
            assert!(cold.aesthetic_reading(if id == file { render } else { file }).is_none(), "old selection cannot display");
            let start = Instant::now();
            let score = loop {
                cold.aesthetic_pump();
                if let Some(score) = cold.aesthetic_reading(id) {
                    break score.mean;
                }
                if start.elapsed().as_secs() >= 20 {
                    return Err("cold Library canonical score missing".into());
                }
                std::thread::sleep(std::time::Duration::from_millis(3));
            };
            readings.push(score);
        }
        assert_ne!(readings[0], readings[1]);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        cold.aesthetic_request(Some(auto_rest));
        for _ in 0..10 {
            cold.aesthetic_pump();
        }
        assert!(cold.aesthetic_reading(render).is_none());
        assert!(cold.aesthetic_reading(auto_rest).is_none(), "missing Cull is not authority for an aesthetic decode");
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(cold.survey.decoded, 0);
        assert_eq!(cold.survey.completed, 0);
        assert!(cold.survey.pending.is_empty() && cold.survey.flight.is_empty());
        for (id, flag, rating) in [(file, Flag::Pick, 4), (render, Flag::Reject, 2), (auto_rest, Flag::Reject, 1)] {
            let photo = cold.catalog.photo(id).ok_or("fixture photo")?;
            assert_eq!(photo.flag, flag);
            assert_eq!(photo.rating, rating);
        }
        cold.aesthetic_request(Some(file));
        assert_eq!(cold.aesthetic_reading(file).map(|reading| reading.mean), Some(readings[0]));
        cold.set_aesthetic_enabled(false);
        assert!(cold.aesthetic_reading(file).is_none() && cold.aesthetic_reading(render).is_none());
        cold.close_library().map_err(|e| e.to_string())?;
        drop(cold);
        Ok(())
    }

    #[test]
    fn aesthetic_request_after_resident_read_reuses_pack_without_normal_survey_or_original() -> Result<(), String> {
        let dir = crate::tests_xmp::temp_dir("aesthetic-pack-session");
        let path = dir.join("authored.jpg");
        fixture(&path, 13);
        let lib = dir.join("library");
        let mut s = Session::new().with_fs();
        s.open_library(&lib, false).map_err(|e| e.to_string())?;
        s.execute("library.import", &json!({"paths":[path],"mode":"add"})).map_err(|e| e.to_string())?;
        let id = s.catalog.photos().next().ok_or("authored photo")?.id;
        s.survey_scan(Some(vec![id]), false).map_err(|e| e.to_string())?;
        s.survey_prioritize(&[id], &[]);
        finish(&mut s);
        let recipe = key(s.catalog.photo(id).ok_or("fixture recipe")?);
        assert!(s.survey.pictures.peek(&id).is_some());
        let pack = s.survey.resources.as_ref().and_then(|res| res.pack.as_ref()).ok_or("fixture pack")?;
        assert!(pack.contains(Kind::Cull, cache_key(recipe, Kind::Cull)));
        assert!(s.aesthetic_reading(id).is_none());
        std::fs::rename(&path, dir.join("offline.jpg")).map_err(|e| e.to_string())?;
        let decodes = s.survey.decoded;
        let completed = s.survey.completed;
        let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let calls = count.clone();
        s.aesthetics.set_test_model(
            crate::aesthetic_work::ModelIdentity::new("fixture-model", 1).ok_or("fixture model")?,
            Arc::new(move |_| {
                calls.fetch_add(1, Ordering::SeqCst);
                lightcraft_faces::aesthetic::read_logits([0.0; 10]).map_err(|e| e.to_string())
            }),
        );
        s.aesthetic_request(Some(id));
        let start = Instant::now();
        while s.aesthetic_reading(id).is_none() {
            s.aesthetic_pump(); // specifically no normal survey_pump or cull_picture
            if start.elapsed().as_secs() >= 20 {
                return Err("resident canonical pack did not produce reading".into());
            }
            std::thread::sleep(std::time::Duration::from_millis(3));
        }
        for _ in 0..20 {
            s.aesthetic_request(Some(id));
            s.aesthetic_pump();
        }
        assert_eq!(count.load(Ordering::SeqCst), 1);
        assert_eq!(s.survey.decoded, decodes);
        assert_eq!(s.survey.completed, completed);
        assert!(s.survey.pending.is_empty() && s.survey.flight.is_empty());
        assert_eq!(s.catalog.photo(id).ok_or("photo")?.rating, 0);
        assert_eq!(s.catalog.photo(id).ok_or("photo")?.flag, Flag::None);
        s.survey_forget(id).map_err(|e| e.to_string())?;
        assert!(s.aesthetic_reading(id).is_none(), "forgotten canonical source cannot expose an old score");
        s.close_library().map_err(|e| e.to_string())?;
        drop(s);
        std::fs::remove_dir_all(dir).map_err(|e| e.to_string())?;
        Ok(())
    }

    // Prove the actual consented embedded runner, not an injected test runner,
    // using two wholly authored originals and their ordinary kept Cull JPEGs.
    #[cfg(all(
        feature = "embedded-aesthetics-v1",
        any(all(target_os = "linux", target_arch = "x86_64"), all(target_os = "macos", target_arch = "aarch64"))
    ))]
    mod embedded_aesthetic_pipeline {
        use super::*;
        use crate::{AestheticStatus, aesthetic_work::CacheKey};
        use lightcraft_faces::aesthetic::{MODEL_ID, PREPROCESS_REV, Reading as Score};

        fn portrait_fixture(path: &Path) -> Result<(), String> {
            let (width, height) = (1152, 1728);
            let data = (0..width * height)
                .map(|i| {
                    let x = (i % width) as i32;
                    let y = (i / width) as i32;
                    if (x - 720).pow(2) + (y - 610).pow(2) < 260_i32.pow(2) {
                        [226, 177, 70, 255]
                    } else {
                        [(42 + x * 62 / width as i32) as u8, (65 + y * 80 / height as i32) as u8, 156, 255]
                    }
                })
                .collect();
            let image = lightcraft_raster::Rgba8 { width, height, data };
            let jpeg = lightcraft_preview::encode_jpeg(&image).ok_or("authored portrait JPEG")?;
            std::fs::write(path, jpeg).map_err(|e| e.to_string())
        }

        fn exact_photo(s: &Session, name: &str) -> Result<PhotoId, String> {
            s.catalog.photos().find(|p| p.file_name == name).map(|p| p.id).ok_or_else(|| format!("missing fixture {name}"))
        }

        fn prepare_fixture(s: &mut Session, dir: &Path) -> Result<([PathBuf; 2], [PhotoId; 2]), String> {
            let paths = [dir.join("texture.jpg"), dir.join("portrait.jpg")];
            fixture(&paths[0], 13);
            portrait_fixture(&paths[1])?;
            s.open_library(dir.join("library"), false).map_err(|e| e.to_string())?;
            s.execute("library.import", &json!({"paths":paths,"mode":"add"})).map_err(|e| e.to_string())?;
            let ids = [exact_photo(s, "texture.jpg")?, exact_photo(s, "portrait.jpg")?];
            assert_eq!(s.catalog.len(), 2);
            // Include a real developed recipe and nonempty history in the fixture.
            s.execute("library.select", &json!({"ids":[ids[1]],"active":ids[1]})).map_err(|e| e.to_string())?;
            s.execute("develop.set", &json!({"ids":[ids[1]],"control":"light.exposure","value":0.4})).map_err(|e| e.to_string())?;
            assert!(!s.catalog.photo(ids[1]).ok_or("developed fixture")?.history.is_empty());
            // Ordinary explicit survey while the originals are online and undecided.
            s.survey_scan(Some(ids.to_vec()), false).map_err(|e| e.to_string())?;
            s.survey_prioritize(&ids, &[]);
            finish(s);
            assert_eq!(s.survey.decoded, 2, "two ordinary initial source decodes");
            assert_eq!(s.survey.completed, 2, "both ordinary reads completed");
            for &id in &ids {
                assert_eq!(s.survey_of(id)["status"], "measured");
                assert!(s.aesthetic_reading(id).is_none());
            }
            // Existing user marks are intentionally nontrivial; scoring must
            // preserve both exact photos, not replace a pick/reject or rating.
            for (id, flag, rating, label) in [(ids[0], "pick", 4, "green"), (ids[1], "reject", 2, "red")] {
                s.execute("photo.flag", &json!({"ids":[id],"flag":flag})).map_err(|e| e.to_string())?;
                s.execute("photo.rate", &json!({"ids":[id],"rating":rating})).map_err(|e| e.to_string())?;
                s.execute("photo.label", &json!({"ids":[id],"label":label})).map_err(|e| e.to_string())?;
            }
            assert_eq!(s.catalog.photo(ids[0]).ok_or("picked fixture")?.flag, Flag::Pick);
            assert_eq!(s.catalog.photo(ids[1]).ok_or("rejected fixture")?.flag, Flag::Reject);
            Ok((paths, ids))
        }

        struct Expected {
            member: PhotoId,
            recipe: Hash128,
            source: Source,
            dimensions: [u16; 2],
            score: Score,
        }

        fn packed_reference(s: &Session, member: PhotoId, reference: &lightcraft_faces::aesthetic::Nima) -> Result<Expected, String> {
            let photo = s.catalog.photo(member).ok_or("fixture photo")?;
            let recipe = key(photo);
            let res = s.survey.resources.as_ref().ok_or("survey resources")?;
            let pack = res.pack.as_ref().ok_or("ordinary Cull pack")?;
            let entry = res.store.get(member, recipe).ok_or("exact store entry")?;
            let kept = pack.get(Kind::Cull, cache_key(recipe, Kind::Cull)).ok_or("exact kept Cull JPEG")?;
            // Independently decode the actually retained canonical JPEG and
            // run the compiled-in model directly as the plumbing's oracle.
            let image = lightcraft_preview::decode_jpeg(kept.bytes()).ok_or("kept JPEG decode")?;
            assert_eq!([image.width, image.height], [kept.width as usize, kept.height as usize]);
            assert!(image.width.max(image.height) <= CULL_EDGE);
            let quality = crate::survey::worker::picture_quality(image.width.max(image.height), photo.width.max(photo.height) as usize, entry.source);
            assert_ne!(quality, Quality::StandIn);
            assert_ne!(entry.source, Source::Unknown);
            let score = reference.score(image.width, image.height, 4, image.data.as_flattened()).map_err(|e| e.to_string())?;
            Ok(Expected { member, recipe, source: entry.source, dimensions: [kept.width as u16, kept.height as u16], score })
        }

        fn expected_scores(s: &Session, ids: [PhotoId; 2]) -> Result<[Expected; 2], String> {
            let (reference, proof) = lightcraft_faces::aesthetic::load_embedded_model(|| false)?;
            assert_eq!(proof.count, 4, "the direct oracle passed the four frozen authored numerical cases");
            assert_eq!(proof.model_id, MODEL_ID);
            assert_eq!(proof.preprocess_revision, PREPROCESS_REV);
            let results = [packed_reference(s, ids[0], &reference)?, packed_reference(s, ids[1], &reference)?];
            assert_eq!(results[0].source, Source::File);
            assert_eq!(results[1].source, Source::Render);
            assert_ne!(results[0].score.distribution, results[1].score.distribution, "two distinct inputs, no constant score oracle");
            Ok(results)
        }

        fn pump_until(s: &mut Session, why: &str, mut ready: impl FnMut(&Session) -> bool) -> Result<(), String> {
            let start = Instant::now();
            loop {
                s.aesthetic_pump(); // no normal survey_pump, cull_picture or original read
                if ready(s) {
                    return Ok(());
                }
                if s.aesthetic_status() == AestheticStatus::Failed || start.elapsed().as_secs() >= 30 {
                    return Err(format!("{why}; status={:?}", s.aesthetic_status()));
                }
                std::thread::sleep(std::time::Duration::from_millis(3));
            }
        }

        fn assert_score(reading: &Score, reference: &Score) {
            assert!(reading.mean.is_finite() && (1.0..=10.0).contains(&reading.mean));
            assert!(reading.rating_dispersion.is_finite() && (0.0..=4.5).contains(&reading.rating_dispersion));
            assert!(reading.distribution.iter().all(|p| p.is_finite() && (0.0..=1.0).contains(p)));
            assert!((reading.distribution.iter().sum::<f32>() - 1.0).abs() < 2e-5);
            // Real direct inference on the same retained pixels, no invented scores.
            assert!((reading.mean - reference.mean).abs() < 2e-4);
            assert!((reading.rating_dispersion - reference.rating_dispersion).abs() < 2e-4);
            assert!(reading.distribution.iter().zip(reference.distribution).all(|(a, b)| (*a - b).abs() < 2e-5));
        }

        fn assert_receipt(s: &Session, wanted: &Expected) -> Result<(), String> {
            let receipt: CacheKey = s.aesthetics.completed_visible_key_for_test(&s.catalog).ok_or("accepted worker receipt")?;
            assert_eq!(receipt.exposure(), s.catalog.shown_for(wanted.member));
            assert_eq!(receipt.render().recipe().member(), wanted.member);
            assert_eq!(receipt.render().recipe().key(), wanted.recipe);
            assert_eq!(receipt.render().source(), wanted.source);
            assert_eq!(receipt.render().dimensions(), wanted.dimensions);
            assert_eq!(receipt.model().id(), MODEL_ID);
            assert_eq!(receipt.model().preprocess_rev(), PREPROCESS_REV);
            Ok(())
        }

        fn request_score(s: &mut Session, expected: &Expected, other: PhotoId) -> Result<(), String> {
            s.aesthetic_request(Some(expected.member));
            assert!(s.aesthetic_reading(other).is_none(), "another member's old reading must never display");
            pump_until(s, "consented real runner did not score the offline kept pack", |s| s.aesthetic_reading(expected.member).is_some())?;
            let reading = s.aesthetic_reading(expected.member).ok_or("worker score")?;
            assert_score(&reading, &expected.score);
            assert_receipt(s, expected)?;
            assert_eq!(s.aesthetic_display_reading(expected.member), Some((reading.mean, expected.source, expected.dimensions)));
            assert!(s.aesthetic_display_reading(other).is_none());
            assert!(s.aesthetic_reading(other).is_none());
            eprintln!(
                "embedded offline pipeline member={:?} source={:?} dimensions={:?} score={:.6} reference={:.6} dispersion={:.6} distribution={:?}",
                expected.member,
                expected.source,
                expected.dimensions,
                reading.mean,
                expected.score.mean,
                reading.rating_dispersion,
                reading.distribution
            );
            Ok(())
        }

        #[test]
        fn consented_embedded_aesthetic_scores_two_offline_canonical_cull_packs_read_only() -> Result<(), String> {
            let dir = crate::tests_xmp::temp_dir("embedded-aesthetic-offline-pipeline");
            let mut s = Session::new().with_fs();
            let (paths, ids) = prepare_fixture(&mut s, &dir)?;
            for (i, path) in paths.iter().enumerate() {
                std::fs::rename(path, dir.join(format!("offline-{i}.jpg"))).map_err(|e| e.to_string())?;
                assert!(!path.exists(), "the original path is offline");
            }
            let expected = expected_scores(&s, ids)?;
            let before = s.catalog.photos().cloned().collect::<Vec<_>>();
            let revision = s.catalog.revision;
            let selection = s.selection.clone();
            let undo = (s.undo.len(), s.redo.len());
            let survey = (s.survey.decoded, s.survey.completed);
            assert_eq!(s.aesthetic_status(), AestheticStatus::Off);
            s.set_aesthetic_enabled_with_consent(true, false);
            assert_eq!(s.aesthetic_status(), AestheticStatus::Off, "no acknowledgement, no activation");
            s.set_aesthetic_enabled_with_consent(true, true);
            assert_eq!(s.aesthetic_status(), AestheticStatus::Loading);
            pump_until(&mut s, "consented compiled-in model did not activate", |s| s.aesthetic_status() == AestheticStatus::Ready)?;
            assert!(ids.into_iter().all(|id| s.aesthetic_reading(id).is_none()), "activation alone does not score photos");
            request_score(&mut s, &expected[0], ids[1])?;
            request_score(&mut s, &expected[1], ids[0])?;
            request_score(&mut s, &expected[0], ids[1])?; // revisit retained exact member
            s.survey_forget(ids[0]).map_err(|e| e.to_string())?;
            assert_eq!(s.survey_of(ids[0])["status"], "forgotten");
            assert!(s.aesthetic_reading(ids[0]).is_none(), "forgotten canonical source immediately invalidates display");
            for _ in 0..8 {
                s.aesthetic_request(Some(ids[0]));
                s.aesthetic_pump();
                assert!(s.aesthetic_reading(ids[0]).is_none(), "forgotten pack must not resurrect a score");
            }
            request_score(&mut s, &expected[1], ids[0])?;
            s.set_aesthetic_enabled(false);
            assert_eq!(s.aesthetic_status(), AestheticStatus::Off);
            assert!(s.aesthetics.completed_visible_key_for_test(&s.catalog).is_none());
            assert!(ids.into_iter().all(|id| s.aesthetic_reading(id).is_none()));
            assert_eq!((s.survey.decoded, s.survey.completed), survey, "aesthetics started no normal source decode or survey");
            assert!(s.survey.pending.is_empty() && s.survey.flight.is_empty() && s.survey.scan.is_none());
            assert_eq!(s.catalog.photos().cloned().collect::<Vec<_>>(), before, "all photo marks, recipes and full history are unchanged");
            assert_eq!(s.catalog.revision, revision);
            assert_eq!(s.selection, selection);
            assert_eq!((s.undo.len(), s.redo.len()), undo);
            s.close_library().map_err(|e| e.to_string())?;
            drop(s);
            std::fs::remove_dir_all(dir).map_err(|e| e.to_string())?;
            Ok(())
        }
    }

    #[test]
    fn cc0_proof_shoot_survey_timing() {
        let Some(root) = std::env::var_os("LC_SURVEY_PROOF_SHOOT") else {
            eprintln!("skipped optional CC0 proof shoot: LC_SURVEY_PROOF_SHOOT unset");
            return;
        };
        let root = PathBuf::from(root);
        let dir = crate::tests_xmp::temp_dir("survey-proof-shoot");
        let photos = dir.join("photos");
        std::fs::create_dir_all(&photos).unwrap();
        let mut paths = Vec::new();
        for file in std::fs::read_dir(root.join("DCIM/100TEST")).unwrap() {
            let file = file.unwrap();
            let to = photos.join(file.file_name());
            std::fs::copy(file.path(), &to).unwrap();
            paths.push(to);
        }
        paths.sort();
        let source_count = paths.len();
        let lib = dir.join("library");
        let mut s = Session::new().with_fs();
        s.open_library(&lib, false).unwrap();
        s.execute("library.import", &json!({"paths":paths,"mode":"add"})).unwrap();
        let ids = s.catalog.photos().map(|p| p.id).collect::<Vec<_>>();
        let revision = s.catalog.revision;
        let start = Instant::now();
        s.survey_scan(Some(ids.clone()), true).unwrap();
        let elapsed = start.elapsed().as_secs_f64();
        let known = s.survey.resources.as_ref().unwrap().store.len();
        eprintln!(
            "proof shoot: {source_count} input / {} imported / {known} read in {elapsed:.3}s = {:.2} read/s, {} source decodes",
            ids.len(),
            known as f64 / elapsed,
            s.survey.decoded
        );
        assert_eq!(known, ids.len(), "all imported fixture photos measured");
        assert_eq!(s.catalog.revision, revision);
        let by_name = s.catalog.photos().map(|p| (p.file_name.clone(), p.id)).collect::<HashMap<_, _>>();
        let truth = std::fs::read_to_string(root.join("truth.csv")).unwrap();
        let mut groups: std::collections::BTreeMap<u32, Vec<(usize, PhotoId, bool, String)>> = std::collections::BTreeMap::new();
        for line in truth.lines().skip(1) {
            let fields = line.split(',').collect::<Vec<_>>();
            if fields.len() < 10 {
                continue;
            }
            let Some(&id) = by_name.get(fields[0]) else { continue };
            groups.entry(fields[1].parse().unwrap()).or_default().push((fields[2].parse().unwrap(), id, fields[5] == "best", fields[4].into()));
        }
        let actual = s.catalog.stops();
        let mut matching = 0;
        let (mut correct, mut wrong, mut abstain, mut labeled) = (0, 0, 0, 0);
        let start_judge = Instant::now();
        for g in groups.values_mut() {
            g.sort_by_key(|r| r.0);
            let ids = g.iter().map(|r| r.1).collect::<Vec<_>>();
            if let Some(i) = actual.stop_of(ids[0].0)
                && actual.frames(i) == ids.iter().map(|id| id.0).collect::<Vec<_>>().as_slice()
            {
                matching += 1;
            }
            if let Some(winner) = g.iter().position(|r| r.2) {
                labeled += 1;
                let mut v = s.survey_verdict(&ids);
                let start = Instant::now();
                while s.survey_comparing() {
                    assert!(start.elapsed().as_secs() < 30);
                    std::thread::sleep(std::time::Duration::from_millis(2));
                    v = s.survey_verdict(&ids);
                }
                match v.best {
                    lightcraft_reads::Best::Clear(i) if i == winner => correct += 1,
                    lightcraft_reads::Best::Clear(_) => wrong += 1,
                    _ => abstain += 1,
                }
            }
        }
        eprintln!(
            "proof shoot synthetic groups: exact stop partition {matching}/{}, labeled sharp winner {correct} correct / {wrong} wrong / {abstain} abstain of {labeled}, verdicts {:.3}s",
            groups.len(),
            start_judge.elapsed().as_secs_f64()
        );
        s.close_library().unwrap();
        drop(s);
        std::fs::rename(&photos, dir.join("offline")).unwrap();
        let mut s = Session::new().with_fs();
        s.open_library(&lib, false).unwrap();
        let warm = ids.into_iter().take(20).collect::<Vec<_>>();
        let start = Instant::now();
        let mut first = None;
        loop {
            s.survey_prioritize(&warm, &[]);
            s.survey_pump(false);
            let count = warm.iter().filter(|id| s.cull_picture(**id, CULL_EDGE).is_some_and(|p| p.quality != Quality::StandIn)).count();
            if count > 0 && first.is_none() {
                first = Some(start.elapsed().as_secs_f64());
            }
            if count == warm.len() {
                break;
            }
            assert!(start.elapsed().as_secs() < 60, "warm pack did not fill");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        eprintln!(
            "proof shoot offline reopen: first decision {:.3}s, {} warm frames {:.3}s, source decodes {}",
            first.unwrap_or_default(),
            warm.len(),
            start.elapsed().as_secs_f64(),
            s.survey.decoded
        );
        assert_eq!(s.survey.decoded, 0);
        let mut worst = 0f64;
        for &id in &warm {
            let tick = Instant::now();
            assert!(s.cull_picture(id, CULL_EDGE).is_some_and(|pic| pic.quality != Quality::StandIn));
            worst = worst.max(tick.elapsed().as_secs_f64() * 1000.0);
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        eprintln!("proof shoot warm traversal: {} frames at 10Hz, zero decision misses, worst lookup {worst:.3}ms", warm.len());
        finish(&mut s);
        s.close_library().unwrap();
        drop(s);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn cc0_real_dng_survives_reopen_without_original() {
        let Some(path) = std::env::var_os("LC_SURVEY_REAL_DNG") else {
            eprintln!("skipped optional CC0 RAW fixture: LC_SURVEY_REAL_DNG unset");
            return;
        };
        let dir = crate::tests_xmp::temp_dir("survey-real-dng");
        let original = dir.join("camera.dng");
        std::fs::copy(path, &original).unwrap();
        let lib = dir.join("library");
        let mut s = Session::new().with_fs();
        s.open_library(&lib, false).unwrap();
        s.execute("library.import", &json!({"paths":[original],"mode":"add"})).unwrap();
        let id = s.catalog.photos().next().unwrap().id;
        let revision = s.catalog.revision;
        let start = Instant::now();
        s.survey_scan(Some(vec![id]), true).unwrap();
        assert_eq!(s.survey_of(id)["status"], "measured");
        let pic = s.cull_picture(id, CULL_EDGE).unwrap();
        assert_ne!(pic.quality, Quality::StandIn);
        assert_eq!(s.survey.decoded, 1);
        assert_eq!(s.catalog.revision, revision);
        eprintln!(
            "real RAW first survey {:.3}s, source {:?}, preview {}x{}",
            start.elapsed().as_secs_f64(),
            pic.source,
            pic.image.width,
            pic.image.height
        );
        s.close_library().unwrap();
        drop(s);
        std::fs::rename(&original, dir.join("offline.dng")).unwrap();
        let mut s = Session::new().with_fs();
        s.open_library(&lib, false).unwrap();
        let start = Instant::now();
        loop {
            s.survey_prioritize(&[id], &[]);
            s.survey_pump(false);
            if s.cull_picture(id, CULL_EDGE).is_some_and(|p| p.quality != Quality::StandIn) {
                break;
            }
            assert!(start.elapsed().as_secs() < 30, "kept cull did not appear");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(s.survey.decoded, 0, "the original was not decoded");
        eprintln!("real RAW warm reopen {:.3}s, no source decode", start.elapsed().as_secs_f64());
        s.survey_forget(id).unwrap();
        assert!(s.cull_traits(id).is_none());
        finish(&mut s);
        s.close_library().unwrap();
        drop(s);
        let mut s = Session::new().with_fs();
        s.open_library(&lib, false).unwrap();
        let start = Instant::now();
        while s.survey_of(id)["status"] != "forgotten" {
            assert!(start.elapsed().as_secs() < 10, "forget was not durable");
            s.survey_pump(false);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        s.close_library().unwrap();
        drop(s);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn a_returning_original_is_picked_up_by_the_retry_scan() {
        let dir = crate::tests_xmp::temp_dir("survey-offline-retry");
        let original = dir.join("original.jpg");
        fixture(&original, 7);
        let lib = dir.join("library");
        let mut s = Session::new().with_fs();
        s.open_library(&lib, false).unwrap();
        s.execute("library.import", &json!({"paths":[original],"mode":"add"})).unwrap();
        let id = s.catalog.photos().next().unwrap().id;
        std::fs::rename(&original, dir.join("offline.jpg")).unwrap();
        s.survey_scan(Some(vec![id]), true).unwrap();
        assert_eq!(s.survey_of(id)["status"], "unavailable");
        assert!(s.survey.retry_at.is_some());
        std::fs::rename(dir.join("offline.jpg"), &original).unwrap();
        // Advance the scheduled retry without sleeping for 30 seconds in a test.
        s.survey.retry_at = Some(Instant::now());
        if let Some((_, _, at)) = s.survey.errors.get_mut(&id) {
            *at = Instant::now() - std::time::Duration::from_secs(31);
        }
        finish(&mut s);
        assert_eq!(s.survey_of(id)["status"], "measured");
        assert_eq!(s.survey.decoded, 1);
        s.close_library().unwrap();
        drop(s);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_already_warm_whole_photo_read_gains_faces_after_a_detector_is_available() {
        let dir = crate::tests_xmp::temp_dir("survey-face-upgrade");
        let original = dir.join("original.jpg");
        fixture(&original, 7);
        let mut s = Session::new().with_fs();
        let model_dir = dir.join("models");
        s.face_models_dir = Some(model_dir.clone());
        s.execute("library.import", &json!({"paths":[original],"mode":"add"})).unwrap();
        let id = s.catalog.photos().next().unwrap().id;
        let revision = s.catalog.revision;
        s.survey_scan(Some(vec![id]), true).unwrap();
        s.survey_prioritize(&[id], &[]);
        finish(&mut s);
        assert!(s.survey.pictures.peek(&id).is_some());
        assert!(s.survey.frames.peek(&id).is_some());
        assert_eq!(s.survey_of(id)["faces"], "notAnalyzed");
        let home = model_dir.join(lightcraft_faces::known::YUNET_ID);
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("model.onnx"), lightcraft_faces::synthetic::tiny_detector_model()).unwrap();
        std::fs::write(home.join("face-model.json"), b"{}").unwrap();
        // The source stays available even if the derived store is temporarily offline.
        // Preserve the warm whole-photo reading and retry after the normal cooldown,
        // never burn a CPU core redoing detection on every render tick.
        let connected = Arc::new(AtomicBool::new(false));
        let gate = connected.clone();
        s.survey.resources.as_ref().unwrap().store.set_gate(Arc::new(move || gate.load(Ordering::Acquire)));
        s.survey_detector_installed();
        s.survey_prioritize(&[id], &[]);
        finish(&mut s);
        assert_eq!(s.survey_of(id)["faces"], "notAnalyzed");
        assert!(s.survey.errors.contains_key(&id));
        let done = s.survey.completed;
        for _ in 0..5 {
            s.survey_prioritize(&[id], &[]);
            assert!(s.survey.pending.is_empty());
            s.survey_pump(false);
        }
        assert_eq!(s.survey.completed, done);
        connected.store(true, Ordering::Release);
        s.survey.errors.get_mut(&id).unwrap().2 = Instant::now() - std::time::Duration::from_secs(31);
        s.survey_prioritize(&[id], &[]);
        finish(&mut s);
        assert_eq!(s.survey_of(id)["faces"], "analyzed");
        assert!(!s.survey.errors.contains_key(&id));
        assert_eq!(s.catalog.revision, revision);
        drop(s);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn survey_does_not_change_flags_ratings_or_history_and_pumps_after_resume() {
        let dir = crate::tests_xmp::temp_dir("survey-session");
        let paths: Vec<_> = (0..3)
            .map(|i| {
                let p = dir.join(format!("{i}.jpg"));
                fixture(&p, i * 3);
                p
            })
            .collect();
        let mut s = Session::new().with_fs();
        s.execute("library.import", &json!({"paths":paths,"mode":"add"})).unwrap();
        let ids = s.catalog.photos().map(|p| p.id).collect::<Vec<_>>();
        assert_eq!(ids.len(), 3);
        let revision = s.catalog.revision;
        let before = s.catalog.photos().map(|p| (p.flag, p.rating, p.history.len())).collect::<Vec<_>>();
        s.survey_scan(Some(ids.clone()), false).unwrap();
        s.survey_pause(true);
        assert!(s.survey_pump(false));
        assert_eq!(s.survey.flight.len(), 0);
        s.survey_pause(false);
        // Simulate a volume whose two reads have been blocked without returning. A distinct
        // volume must still get both remaining worker slots.
        let stuck = [PhotoId(u64::MAX - 1), PhotoId(u64::MAX)];
        for id in stuck {
            s.survey.flight.insert(id, Flight { volume: "/Volumes/stalled".into(), since: Instant::now() });
        }
        let started = Instant::now();
        loop {
            s.survey_pump(false);
            if ids.iter().all(|&id| s.survey_of(id)["status"] == "measured") {
                break;
            }
            assert!(started.elapsed().as_secs() < 60, "another volume was blocked behind a stalled reader");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        for id in stuck {
            assert!(s.survey.flight.remove(&id).is_some());
        }
        finish(&mut s);
        for &id in &ids {
            assert_eq!(s.survey_of(id)["status"], "measured");
            assert!(s.cull_traits(id).is_some());
        }
        // The existing People worker gave us one successful detection. A synthetic detector
        // reports no faces; the shared successful output must win rather than re-run it.
        assert_eq!(s.survey_state()["faceModel"], "unavailable");
        let face = Face {
            x0: 0.2,
            y0: 0.2,
            x1: 0.5,
            y1: 0.7,
            score: 0.91,
            landmarks: [(0.29, 0.35), (0.41, 0.35), (0.35, 0.45), (0.30, 0.58), (0.40, 0.58)],
        };
        s.survey_share_people_faces(ids[0], vec![face]);
        s.survey.detector = Some(Arc::new(lightcraft_faces::yunet::Detector::new(&lightcraft_faces::synthetic::tiny_detector_model()).unwrap()));
        s.survey.detector_checked = true;
        s.survey_prioritize(&ids, &[]);
        finish(&mut s);
        let (found, kept) = s.survey_faces_for_people(ids[0]).unwrap();
        assert_eq!(found, vec![face]);
        assert!(kept.is_some());
        assert_eq!(s.survey_of(ids[0])["faces"], "analyzed");
        assert_eq!(s.survey_of(ids[0])["boxes"].as_array().unwrap().len(), 1);

        for &id in &ids {
            assert_eq!(s.cull_picture(id, CULL_EDGE).unwrap().quality, Quality::Full);
        }
        let start = Instant::now();
        let mut v = s.survey_verdict(&ids);
        while s.survey_comparing() {
            assert!(start.elapsed().as_secs() < 20);
            std::thread::sleep(std::time::Duration::from_millis(2));
            v = s.survey_verdict(&ids);
        }
        assert_eq!(v.frames.len(), ids.len());
        s.survey_forget(ids[0]).unwrap();
        assert_eq!(s.survey_of(ids[0])["status"], "forgotten");
        assert!(s.cull_traits(ids[0]).is_none());
        assert_eq!(s.catalog.revision, revision);
        assert_eq!(s.catalog.photos().map(|p| (p.flag, p.rating, p.history.len())).collect::<Vec<_>>(), before);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
