//! Native, optional, memory-only bridge from already-running fixed Cull survey
//! work to one bounded inference worker. No source files, model installer,
//! disk cache, GUI ratings or decision writes are owned by this module.
use crate::activity::Activity;
use crate::aesthetic_work::{
    ActiveScope, CacheKey, CanonicalEvidence, CanonicalRender, Disposition, ModelIdentity, Offer, Receipt, SurveyRecipe, WorkQueue,
};
use crate::survey::Quality;
use activation::Activation;
pub use activation::AestheticStatus;
use lightcraft_catalog::{Catalog, PhotoId};
use lightcraft_faces::aesthetic::{PreparedInput, Reading};
use lightcraft_preview::{Hash128, Lru};
use lightcraft_raster::Rgba8;
use lightcraft_reads::Source;
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};

const KNOWN_LIMIT: usize = 512;
const SCORE_LIMIT: usize = 512;
const WORK_BYTES: usize = 128 << 20;
type Runner = Arc<dyn Fn(PreparedInput) -> Result<Reading, String> + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Target {
    exposure: PhotoId,
    recipe: SurveyRecipe,
}

impl Target {
    fn of(catalog: &Catalog, member: PhotoId) -> Option<Self> {
        let photo = catalog.photo(member)?;
        if photo.is_video() || !photo.in_library() {
            return None;
        }
        let exposure = catalog.shown_for(member);
        catalog.photo(exposure).filter(|p| p.in_library())?;
        Some(Self { exposure, recipe: SurveyRecipe::for_photo(photo)? })
    }
    fn matches(self, key: CacheKey) -> bool {
        self.exposure == key.exposure() && self.recipe == key.render().recipe()
    }
}

#[derive(Clone)]
pub(super) struct Interest {
    scope: ActiveScope,
    target: Target,
    model: ModelIdentity,
    retired: Arc<AtomicBool>,
    review_only: bool,
}

pub(super) struct Attempt {
    interest: Interest,
    prepared: Option<(CacheKey, PreparedInput)>,
}

impl Interest {
    pub(super) fn canonical_key(&self, source: Source, quality: Quality, dimensions: [usize; 2]) -> Option<CacheKey> {
        let render = CanonicalRender::from_survey_cull(self.target.recipe, source, quality, dimensions, Some(CanonicalEvidence::KeptPack))?;
        Some(CacheKey::new(self.target.exposure, render, self.model))
    }

    pub(super) fn unavailable(self) -> Attempt {
        Attempt { interest: self, prepared: None }
    }

    /// Called only inside the normal survey worker, while the actual fixed
    /// whole-frame Cull JPEG pixels exist. No full viewport image is accepted.
    pub(super) fn prepare(self, image: &Rgba8, source: Source, quality: Quality, evidence: Option<CanonicalEvidence>) -> Attempt {
        let prepared = if self.retired.load(Ordering::Acquire) {
            None
        } else {
            CanonicalRender::from_survey_cull(self.target.recipe, source, quality, [image.width, image.height], evidence).and_then(|render| {
                lightcraft_faces::aesthetic::prepare(image.width, image.height, 4, image.data.as_flattened())
                    .ok()
                    .map(|input| (CacheKey::new(self.target.exposure, render, self.model), input))
            })
        };
        Attempt { interest: self, prepared }
    }
}

#[cfg(test)]
impl Attempt {
    pub(crate) fn prepared_for_test(&self) -> Option<&PreparedInput> {
        self.prepared.as_ref().map(|(_, input)| input)
    }
}

struct Work {
    receipt: Receipt,
    input: PreparedInput,
    runner: Runner,
    retired: Arc<AtomicBool>,
    activity: Activity,
}

struct Finished {
    receipt: Receipt,
    result: Result<Reading, String>,
}

struct Worker {
    tx: mpsc::SyncSender<Work>,
    rx: mpsc::Receiver<Finished>,
    flight: Option<Receipt>,
}

impl Worker {
    fn start() -> std::io::Result<Self> {
        let (tx, requests) = mpsc::sync_channel::<Work>(1);
        let (results, rx) = mpsc::channel();
        let _thread = std::thread::Builder::new().name("aesthetic-local".into()).spawn(move || {
            while let Ok(work) = requests.recv() {
                let Work { receipt, input, runner, retired, activity } = work;
                let result = crate::guard::catch("local aesthetic reading", || {
                    crate::memory::in_background(|| {
                        let gate = crate::memory::work_gate();
                        let _permit = gate.acquire_unless(WORK_BYTES, &retired).ok_or("aesthetic request retired")?;
                        runner(input)
                    })
                })
                .and_then(|result| result);
                if results.send(Finished { receipt, result }).is_err() {
                    break;
                }
                activity.wake();
            }
        })?;
        Ok(Self { tx, rx, flight: None })
    }
}

pub(super) struct Service {
    // Only the explicitly consented, self-tested embedded model can supply the
    // production runner. Tests inject their private fake runner.
    model: Option<(ModelIdentity, Runner)>,
    activation: Activation,
    scope: Option<ActiveScope>,
    retired: Arc<AtomicBool>,
    target: Option<Target>,
    review_only: bool,
    known: Lru<PhotoId, CacheKey>,
    cached: Lru<CacheKey, Option<Reading>>,
    pending: HashMap<CacheKey, PreparedInput>,
    review_pending: HashSet<CacheKey>,
    work: WorkQueue,
    worker: Option<Worker>,
    // One pack-only prepare across generations. Keep retired slot until drain.
    pack_flight: Option<mpsc::Receiver<Result<Attempt, String>>>,
    pack_attempted: Option<CacheKey>,
}

impl Default for Service {
    fn default() -> Self {
        Self {
            model: None,
            activation: Activation::default(),
            scope: None,
            retired: Arc::new(AtomicBool::new(true)),
            target: None,
            review_only: false,
            known: Lru::new(KNOWN_LIMIT),
            cached: Lru::new(SCORE_LIMIT),
            pending: HashMap::new(),
            review_pending: HashSet::new(),
            work: WorkQueue::default(),
            worker: None,
            pack_flight: None,
            pack_attempted: None,
        }
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        self.retired.store(true, Ordering::Release);
    }
}

impl Service {
    pub(super) fn retire_library(&mut self) {
        self.retired.store(true, Ordering::Release);
        self.scope = None;
        self.target = None;
        self.review_only = false;
        self.known.clear();
        self.cached.clear();
        self.pending.clear();
        self.review_pending.clear();
        self.pack_attempted = None;
        self.work.retire_pending(None);
        // Keep the single worker and occupied running slot until that exact
        // job finishes, even if another library or model becomes active.
    }

    pub(super) fn sync_library(&mut self, library: &Arc<()>) {
        if self.scope.as_ref().is_some_and(|scope| scope.same_library(library)) {
            return;
        }
        if self.scope.is_some() {
            self.retire_library();
        }
        if let Some((model, _)) = &self.model {
            self.scope = Some(ActiveScope::new(library.clone(), *model));
            self.retired = Arc::new(AtomicBool::new(false));
        }
    }

    pub(super) fn request(&mut self, catalog: &Catalog, library: &Arc<()>, member: Option<PhotoId>) {
        self.request_with_policy(catalog, library, member, false);
    }

    fn request_with_policy(&mut self, catalog: &Catalog, library: &Arc<()>, member: Option<PhotoId>, review_only: bool) {
        self.sync_library(library);
        let target = if self.scope.is_some() { member.and_then(|id| Target::of(catalog, id)) } else { None };
        if target != self.target {
            self.pack_attempted = None;
        }
        // Review responds only to the currently staged member. Drop the
        // prepared tensor AND its metadata receipt before another dispatch.
        // A Library request for the same exact target adopts an existing
        // pending tensor; it is no longer Review-only.
        self.review_pending.retain(|key| {
            if target.is_some_and(|target| target.matches(*key)) {
                return review_only;
            }
            self.pending.remove(key);
            self.work.cancel_pending(*key);
            false
        });
        self.target = target;
        self.review_only = review_only;
    }

    pub(super) fn pack_target(&self) -> Option<(PhotoId, Hash128)> {
        let target = self.target?;
        Some((target.recipe.member(), target.recipe.key()))
    }

    /// Launch only with a provider receipt derived from the exact kept pack.
    /// No queue of source paths or speculative decode, one live prepare.
    pub(super) fn offer_pack(&mut self, key: CacheKey, activity: &Activity, prepare: impl FnOnce() -> Attempt + Send + 'static) -> bool {
        let Some(target) = self.target else { return false };
        let Some(scope) = self.scope.as_ref() else { return false };
        if !target.matches(key) || self.model.as_ref().is_none_or(|(id, _)| *id != key.model()) {
            return false;
        }
        let member = target.recipe.member();
        if let Some(old) = self.known.peek(&member).copied()
            && old != key
        {
            // New canonical source/dimensions may not show old score while loading.
            self.known.remove(&member);
            self.cached.remove(&old);
        }
        if self.pack_flight.is_some() || self.pack_attempted == Some(key) || self.cached.peek(&key).is_some() || self.work.contains(scope, key) {
            return false;
        }
        self.pack_attempted = Some(key);
        let retired = self.retired.clone();
        let activity = activity.clone();
        let (tx, rx) = mpsc::channel();
        let thread = std::thread::Builder::new().name("aesthetic-pack".into()).spawn(move || {
            let result = crate::guard::catch("canonical aesthetics pack", || {
                crate::memory::in_background(|| {
                    let _permit = crate::memory::work_gate().acquire_unless(WORK_BYTES, &retired).ok_or("pack request retired")?;
                    Ok(prepare())
                })
            })
            .and_then(|result| result);
            let _ = tx.send(result);
            activity.wake();
        });
        if thread.is_err() {
            return false;
        }
        self.pack_flight = Some(rx);
        true
    }

    fn collect_pack(&mut self, catalog: &Catalog) {
        let Some(rx) = self.pack_flight.as_ref() else { return };
        match rx.try_recv() {
            Ok(result) => {
                self.pack_flight = None;
                if let Ok(attempt) = result {
                    self.receive(catalog, attempt);
                }
            }
            Err(mpsc::TryRecvError::Disconnected) => self.pack_flight = None,
            Err(mpsc::TryRecvError::Empty) => {}
        }
    }

    pub(super) fn interest(&self, member: PhotoId, key: Hash128) -> Option<Interest> {
        let target = self.target?;
        if target.recipe.member() != member || target.recipe.key() != key {
            return None;
        }
        let scope = self.scope.as_ref()?.clone();
        let model = self.model.as_ref()?.0;
        Some(Interest { scope, target, model, retired: self.retired.clone(), review_only: self.review_only })
    }

    fn authoritative(&self, catalog: &Catalog, key: CacheKey) -> Option<CacheKey> {
        let member = key.render().recipe().member();
        let target = Target::of(catalog, member)?;
        (target.matches(key) && self.known.peek(&member) == Some(&key)).then_some(key)
    }

    fn visible(&self, catalog: &Catalog) -> Option<CacheKey> {
        let target = self.target?;
        let key = *self.known.peek(&target.recipe.member())?;
        target.matches(key).then_some(())?;
        self.authoritative(catalog, key)
    }

    fn reading_from_source(&self, catalog: &Catalog, library: &Arc<()>, member: PhotoId, source: Source) -> Option<Reading> {
        if self.visible(catalog)?.render().source() != source {
            return None;
        }
        self.reading(catalog, library, member)
    }

    // Use the same accepted visible key and source gate as the score. These
    // are its canonical survey dimensions, not the currently displayed image
    // or evidence that a historical rendered pack came from the original.
    fn display_reading_from_source(&self, catalog: &Catalog, library: &Arc<()>, member: PhotoId, source: Source) -> Option<(f32, Source, [u16; 2])> {
        let render = self.visible(catalog)?.render();
        let reading = self.reading_from_source(catalog, library, member, source)?;
        Some((reading.mean, render.source(), render.dimensions()))
    }

    pub(super) fn reading(&self, catalog: &Catalog, library: &Arc<()>, member: PhotoId) -> Option<Reading> {
        self.scope.as_ref().filter(|scope| scope.same_library(library))?;
        let visible = self.visible(catalog)?;
        if visible.render().recipe().member() != member {
            return None;
        }
        self.cached.peek(&visible)?.clone()
    }

    pub(super) fn receive(&mut self, catalog: &Catalog, attempt: Attempt) {
        let Interest { scope, target, retired, review_only, .. } = attempt.interest;
        if retired.load(Ordering::Acquire)
            || !self.scope.as_ref().is_some_and(|current| current.same(&scope))
            || self.target != Some(target)
            || Target::of(catalog, target.recipe.member()) != Some(target)
        {
            return;
        }
        let member = target.recipe.member();
        let Some((key, input)) = attempt.prepared else {
            if let Some(old) = self.known.remove(&member) {
                self.cached.remove(&old);
            }
            return;
        };
        if let Some(old) = self.known.peek(&member).copied()
            && old != key
        {
            self.cached.remove(&old);
        }
        self.known.insert(member, key, 1);
        if self.cached.get(&key).is_some() {
            return;
        }
        let offer = self.work.enqueue(self.scope.as_ref(), key, true);
        if let Offer::Evicted(old) = offer {
            self.pending.remove(&old);
            self.review_pending.remove(&old);
        }
        if matches!(offer, Offer::Queued | Offer::Evicted(_)) {
            self.pending.insert(key, input);
            if review_only && self.review_only {
                self.review_pending.insert(key);
            }
        } else if !review_only || !self.review_only {
            // A duplicate non-Review request preserves the queued work.
            self.review_pending.remove(&key);
        }
    }

    fn finish(&mut self, catalog: &Catalog, done: Finished) {
        if !self.work.complete(&done.receipt) {
            return;
        }
        let key = done.receipt.cache_key();
        let disposition = done.receipt.disposition(self.scope.as_ref(), self.authoritative(catalog, key), self.visible(catalog));
        if disposition != Disposition::Discard {
            // A failure is an unavailable reading, not a fabricated zero. Keep
            // it as a bounded negative result to avoid spinning every frame.
            self.cached.insert(key, done.result.ok().filter(valid_reading), 1);
        }
    }

    fn collect(&mut self, catalog: &Catalog) {
        let Some(worker) = &mut self.worker else { return };
        match worker.rx.try_recv() {
            Ok(done) => {
                worker.flight = None;
                self.finish(catalog, done);
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                if let Some(receipt) = worker.flight.take() {
                    self.finish(catalog, Finished { receipt, result: Err("local inference worker stopped".into()) });
                }
                self.worker = None;
            }
            Err(mpsc::TryRecvError::Empty) => {}
        }
    }

    fn dispatch(&mut self, catalog: &Catalog, activity: &Activity) {
        // At most one live worker job, and at most MAX_PENDING owned tensors.
        while let Some(receipt) = self.work.take_next() {
            let key = receipt.cache_key();
            let review_only = self.review_pending.remove(&key);
            let Some(input) = self.pending.remove(&key) else {
                self.work.complete(&receipt);
                continue;
            };
            let disposition = receipt.disposition(self.scope.as_ref(), self.authoritative(catalog, key), self.visible(catalog));
            if disposition == Disposition::Discard || (review_only && disposition != Disposition::Display) {
                self.work.complete(&receipt);
                continue;
            }
            let Some((_, runner)) = &self.model else {
                self.work.complete(&receipt);
                continue;
            };
            let work = Work { receipt: receipt.clone(), input, runner: runner.clone(), retired: self.retired.clone(), activity: activity.clone() };
            if self.worker.is_none() {
                self.worker = Worker::start().ok();
            }
            if let Some(worker) = &mut self.worker
                && worker.tx.try_send(work).is_ok()
            {
                worker.flight = Some(receipt);
                break;
            }
            self.finish(catalog, Finished { receipt, result: Err("could not start local inference".into()) });
        }
    }

    pub(super) fn pump(&mut self, catalog: &Catalog, activity: &Activity) -> bool {
        let activated = if let Some(model) = self.activation.pump(activity) {
            self.retire_library();
            self.model = Some(model);
            true
        } else {
            false
        };
        self.collect_pack(catalog);
        self.collect(catalog);
        self.dispatch(catalog, activity);
        activated || self.activation.busy() || self.pack_flight.is_some() || self.work.in_flight() || self.work.pending_len() > 0
    }

    // The exact current key of a completed, accepted worker score. Test-only
    // receipt witness; no production API, model or provider behavior changes.
    #[cfg(all(
        test,
        feature = "embedded-aesthetics-v1",
        any(all(target_os = "linux", target_arch = "x86_64"), all(target_os = "macos", target_arch = "aarch64"))
    ))]
    pub(crate) fn completed_visible_key_for_test(&self, catalog: &Catalog) -> Option<CacheKey> {
        self.visible(catalog).filter(|key| self.cached.peek(key).is_some_and(Option::is_some))
    }

    #[cfg(test)]
    pub(crate) fn set_test_model(&mut self, id: ModelIdentity, runner: Runner) {
        self.retire_library();
        self.model = Some((id, runner));
    }

    #[cfg(test)]
    fn disable_for_test(&mut self) {
        self.retire_library();
        self.model = None;
    }
}

fn valid_reading(reading: &Reading) -> bool {
    let bins = &reading.distribution;
    if !reading.mean.is_finite()
        || !(1.0..=10.0).contains(&reading.mean)
        || !reading.rating_dispersion.is_finite()
        || !(0.0..=4.5).contains(&reading.rating_dispersion)
        || bins.iter().any(|p| !p.is_finite() || !(0.0..=1.0).contains(p))
        || (bins.iter().sum::<f32>() - 1.0).abs() > 2e-5
    {
        return false;
    }
    let mean = bins.iter().enumerate().map(|(i, p)| (i + 1) as f32 * p).sum::<f32>();
    let variance = bins.iter().enumerate().map(|(i, p)| ((i + 1) as f32 - mean).powi(2) * p).sum::<f32>();
    (reading.mean - mean).abs() <= 2e-5 && (reading.rating_dispersion - variance.sqrt()).abs() <= 2e-5
}

/// Static build capability only. Does not touch a model, settings, or photo.
pub fn embedded_aesthetic_available() -> bool {
    lightcraft_faces::aesthetic::embedded_model_available()
}

/// Exact binary self-test for the native packaging gate. A no-feature build
/// explicitly reports unavailable; no model path or runtime import accepted.
/// Only authored reference pixels; no Session or catalog is opened.
pub fn embedded_aesthetic_self_test() -> Result<serde_json::Value, String> {
    #[cfg(all(
        feature = "embedded-aesthetics-v1",
        any(all(target_os = "linux", target_arch = "x86_64"), all(target_os = "macos", target_arch = "aarch64"))
    ))]
    {
        let (_, proof) = lightcraft_faces::aesthetic::load_embedded_model(|| false)?;
        serde_json::to_value(proof).map_err(|e| e.to_string())
    }
    #[cfg(not(all(
        feature = "embedded-aesthetics-v1",
        any(all(target_os = "linux", target_arch = "x86_64"), all(target_os = "macos", target_arch = "aarch64"))
    )))]
    Err("No qualified embedded local model in this build".into())
}

impl crate::Session {
    /// Disable directly; the legacy one-argument call cannot authorize enable.
    pub fn set_aesthetic_enabled(&mut self, enabled: bool) {
        self.set_aesthetic_enabled_with_consent(enabled, false);
    }

    /// Explicit user action only. The immutable embedded model still requires
    /// licence acknowledgement; opening Settings or the app is not consent.
    pub fn set_aesthetic_enabled_with_consent(&mut self, enabled: bool, acknowledged: bool) {
        if enabled && !acknowledged {
            return;
        }
        self.ai_models_nima_accepted = enabled && embedded_aesthetic_available();
        self.aesthetic_observe_library_context(None, false);
        self.aesthetics.retire_library();
        self.aesthetics.model = None;
        if enabled {
            self.aesthetics.activation.request(activation::qualified_loader(acknowledged));
        } else {
            self.aesthetics.activation.disable();
        }
    }

    pub fn aesthetic_status(&self) -> AestheticStatus {
        self.aesthetics.activation.status()
    }

    /// Explicit current physical member interest. This never starts a survey
    /// scan or source decode: only ordinary compatible survey work or an
    /// exact already-kept canonical pack may supply it. Disabled or unsuitable
    /// input has no reading.
    pub fn aesthetic_request(&mut self, member: Option<PhotoId>) {
        self.aesthetic_observe_library_context(None, false);
        self.aesthetics.request(&self.catalog, &self.library_identity, member);
    }

    /// Only the Library owner may establish fresh-source click context.
    /// Like the generic request, merely observing it must never read an original.
    pub fn aesthetic_request_library(&mut self, member: Option<PhotoId>, detail: bool) {
        self.aesthetics.request(&self.catalog, &self.library_identity, member);
        self.aesthetic_observe_library_context(member, detail);
    }

    /// Review wants only the exact staged member; unstarted Review-only
    /// work retires when another request replaces it. Running inference is
    /// allowed to finish and cache only if its canonical receipt is valid.
    pub fn aesthetic_request_review(&mut self, member: Option<PhotoId>) {
        self.aesthetic_observe_library_context(None, false);
        self.aesthetics.request_with_policy(&self.catalog, &self.library_identity, member, true);
    }

    pub fn aesthetic_reading(&self, member: PhotoId) -> Option<Reading> {
        let source = self.aesthetic_canonical_source(member)?;
        self.aesthetics.reading_from_source(&self.catalog, &self.library_identity, member, source)
    }

    /// Advisory score with its accepted canonical survey source and dimensions.
    /// This does not certify the current viewport or recover unrecorded
    /// original-vs-proxy provenance from an older stored Render entry.
    pub fn aesthetic_display_reading(&self, member: PhotoId) -> Option<(f32, Source, [u16; 2])> {
        let source = self.aesthetic_canonical_source(member)?;
        self.aesthetics.display_reading_from_source(&self.catalog, &self.library_identity, member, source)
    }

    /// Non-blocking host tick; normal survey pump also calls it. No IO here.
    pub fn aesthetic_pump(&mut self) -> bool {
        self.aesthetics.sync_library(&self.library_identity);
        let fresh = self.aesthetic_collect_fresh();
        let busy = self.aesthetics.pump(&self.catalog, &self.activity);
        busy | fresh | self.aesthetic_supply_pack()
    }
}

mod activation;

#[cfg(test)]
mod tests;
