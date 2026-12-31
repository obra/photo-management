//! Downloading a face model the user asked for (Settings ▸ Faces ▸ Download).
//!
//! The transfer is [`lightcraft_fetch`] (pure-Rust HTTPS with resume, size and SHA-256 checks), on a background thread,
//! so the UI never waits for the network. Only a model listed in [`lightcraft_faces::known::download`] can be fetched:
//! the address is a pinned constant, never something typed or passed in, and no token is ever sent with it. What arrives
//! matches the model's recorded size and SHA-256 or it is thrown away; it then waits in a staging folder until the model
//! is installed (`faces.models.install`, or by itself once the user has accepted the model's terms in the download).
//!
//! Failure is a message, never a panic: no network, a stalled or truncated transfer, a full disk, a file that is not the
//! one expected, and a panic inside the thread itself all end as [`State::Failed`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use crate::activity::{Activity, Cancel, TaskHandle, Unit};

use lightcraft_faces::known::Download;
use lightcraft_faces::{
    known,
    manifest::{ModelManifest, Role},
};

#[derive(Clone, PartialEq)]
pub(crate) struct ApprovedInstallOnly {
    spec: Download,
    manifest: ModelManifest,
    catalog: bool,
}
impl ApprovedInstallOnly {
    pub(crate) fn builtin(id: &str) -> Option<Self> {
        if !matches!(id, "sface-2021dec" | "auraface-v1") {
            return None;
        }
        let spec = known::download(id)?;
        let manifest = known::all().into_iter().find(|m| m.id == id && m.role == Role::Embedder)?;
        (manifest.size_bytes == Some(spec.size_bytes) && manifest.sha256.as_deref() == Some(spec.sha256.as_str())).then_some(Self {
            spec,
            manifest,
            catalog: false,
        })
    }
    pub(crate) fn from_catalog(entry: &lightcraft_faces::catalog::Entry) -> Option<Self> {
        #[cfg(target_arch = "wasm32")]
        {
            let _ = entry;
            return None;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let spec = entry.download()?;
            let manifest = entry.manifest.clone();
            let authority = spec.url.strip_prefix("https://")?.split('/').next()?;
            if authority.contains('@') {
                return None;
            }
            let url = lightcraft_fetch::http::Url::parse(&spec.url).ok()?;
            if !url.tls || url.host.is_empty() || manifest.role != Role::Embedder || known::all().iter().any(|m| m.id == manifest.id) {
                return None;
            }
            Some(Self { spec, manifest, catalog: true })
        }
    }
    pub(crate) fn safe_host(&self) -> Option<String> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let u = lightcraft_fetch::http::Url::parse(&self.spec.url).ok()?;
            Some(if u.port == 443 { u.host } else { format!("{}:{}", u.host, u.port) })
        }
        #[cfg(target_arch = "wasm32")]
        None
    }
    pub(crate) fn public_link(&self, url: Option<&str>) -> Option<String> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let link = url?;
            if link.contains(['?', '#', '@']) {
                return None;
            }
            let u = lightcraft_fetch::http::Url::parse(link).ok()?;
            let source = lightcraft_fetch::http::Url::parse(&self.spec.url).ok()?;
            if !u.tls || (u.host == source.host && u.port == source.port && u.path.split('?').next() == source.path.split('?').next()) {
                return None;
            }
            Some(link.to_owned())
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = url;
            None
        }
    }
    pub(crate) fn safe_licence(&self) -> serde_json::Value {
        let l = &self.manifest.licence;
        serde_json::json!({"name":l.name,"commercial":l.commercial,"notice":l.notice,"url":self.public_link(l.url.as_deref())})
    }
    pub(crate) fn is_catalog(&self) -> bool {
        self.catalog
    }
    pub(crate) fn spec(&self) -> &Download {
        &self.spec
    }
    pub(crate) fn manifest(&self) -> &ModelManifest {
        &self.manifest
    }

    #[cfg(test)]
    pub(crate) fn test_fixture(spec: Download, manifest: ModelManifest) -> Self {
        Self { spec, manifest, catalog: false }
    }
}

/// A reviewed user-configured catalogue entry; complete source URLs and descriptor remain private.
pub struct FaceCatalogApproval {
    pub(crate) approved: ApprovedInstallOnly,
    pub(crate) root: PathBuf,
}
impl FaceCatalogApproval {
    pub fn safe_summary(&self) -> serde_json::Value {
        let m = self.approved.manifest();
        #[cfg(not(target_arch = "wasm32"))]
        let origin = lightcraft_fetch::http::Url::parse(&self.approved.spec().url).ok().map(|u| format!("https://{}:{}", u.host, u.port));
        #[cfg(target_arch = "wasm32")]
        let origin: Option<String> = None;
        serde_json::json!({"id":m.id,"name":m.name,"version":m.version,"sizeBytes":m.size_bytes,"licence":self.approved.safe_licence(),"provenance":m.provenance,"origin":origin})
    }
}
#[derive(Clone, Default)]
pub(crate) enum InstallIntent {
    #[default]
    LegacyActivate,
    LegacyCatalogActivate,
    ApprovedInstallOnly(Box<ApprovedInstallOnly>),
}

/// The folder inside the models folder where a downloaded file waits to be installed. Its name starts with a dot, so it
/// can never be a model's own folder (ids start with a letter or digit).
pub const STAGING: &str = ".downloads";

/// Where a download stands.
#[derive(Clone, Debug, PartialEq)]
pub enum State {
    /// Fetching (`bytes` of `total` so far); the file is checked as the last step.
    Running {
        bytes: u64,
        total: u64,
    },
    /// Fetched and verified (its SHA-256 is `sha256`), waiting in the staging folder at `path` to be installed.
    Done {
        path: PathBuf,
        sha256: String,
    },
    /// Installed and in use: nothing more to do but tell the user.
    Installed,
    Failed(String),
    Cancelled,
}

/// Delete a staged file that is no longer wanted. `None` when it is gone (also when it was never there), else what to tell
/// the user: the job must not be recorded as cancelled while its file is still in the staging folder.
fn delete_staged(path: &Path) -> Option<String> {
    match std::fs::remove_file(path) {
        Ok(()) => None,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => Some(format!("the download was cancelled, but its file could not be deleted ({e}): remove {} yourself", path.display())),
    }
}

struct Shared {
    state: Mutex<State>,
    cancel: Arc<AtomicBool>,
    /// The download's row in the activity stack.
    task: Option<TaskHandle>,
    /// The name of the staged file (empty for a job made without a transfer).
    file: String,
    intent: InstallIntent,
}

impl Shared {
    fn new(total: u64) -> Self {
        Shared {
            state: Mutex::new(State::Running { bytes: 0, total }),
            cancel: Arc::new(AtomicBool::new(false)),
            task: None,
            file: String::new(),
            intent: InstallIntent::LegacyActivate,
        }
    }

    fn set(&self, s: State) {
        if let (State::Running { bytes, total }, Some(task)) = (&s, &self.task) {
            task.progress(*bytes, *total);
        }
        *self.state.lock().unwrap_or_else(PoisonError::into_inner) = s;
    }

    fn get(&self) -> State {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Ask the thread to stop; the state it was in. Under the state's lock, so a download either is
    /// [`State::Done`] here or sees the request in [`Shared::finish`].
    fn stop(&self) -> State {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        self.cancel.store(true, Ordering::Relaxed);
        state.clone()
    }

    /// The file `staged` has arrived and been checked: `done`, unless it was cancelled during the
    /// check, when the transfer no longer looks at the request.
    fn finish(&self, staged: &Path, done: State) {
        // the row's ✕ sets the request without the lock: one accepted before this is seen below, a later one is refused
        if let Some(task) = &self.task {
            task.set_cancellable(false);
        }
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        *state = if self.cancel.load(Ordering::Relaxed) { delete_staged(staged).map_or(State::Cancelled, State::Failed) } else { done };
    }
}

/// The downloads of one session, by model id.
#[derive(Default)]
pub struct Downloads {
    jobs: HashMap<String, Arc<Shared>>,
}

impl Downloads {
    /// Start fetching `spec` into `<models dir>/.downloads/`. Different models can download side by side; the same
    /// one is started once. Two whose staged files have the same name take turns: the second is refused while the
    /// first is downloading or waits to be installed.
    /// The activity stack shows it (as `name`) until the thread ends; its ✕ stops it like [`Downloads::discard`].
    pub fn start(&mut self, spec: Download, models_dir: &Path, activity: &Activity, name: &str) -> Result<(), String> {
        self.start_with_intent(spec, models_dir, activity, name, InstallIntent::LegacyActivate)
    }
    pub(crate) fn start_legacy_catalog(&mut self, approved: ApprovedInstallOnly, models_dir: &Path, activity: &Activity) -> Result<(), String> {
        let spec = approved.spec().clone();
        let name = approved.manifest().name.clone();
        self.start_with_intent(spec, models_dir, activity, &name, InstallIntent::LegacyCatalogActivate)
    }
    pub(crate) fn start_approved(&mut self, approved: ApprovedInstallOnly, models_dir: &Path, activity: &Activity) -> Result<(), String> {
        let spec = approved.spec().clone();
        if self.status(&spec.id).is_some_and(|st| matches!(st, State::Running { .. } | State::Done { .. })) {
            return Err("that model already has a live download".into());
        }
        let name = approved.manifest().name.clone();
        self.start_with_intent(spec, models_dir, activity, &name, InstallIntent::ApprovedInstallOnly(Box::new(approved)))
    }
    fn start_with_intent(&mut self, spec: Download, models_dir: &Path, activity: &Activity, name: &str, intent: InstallIntent) -> Result<(), String> {
        if self.jobs.get(spec.id.as_str()).is_some_and(|j| matches!(j.get(), State::Running { .. })) {
            return Err("that model is already downloading".into());
        }
        // the catalog takes the file's name from the address, so two ids can share it; a job writes and deletes by path
        // (case is ignored: such names are one file on Windows and macOS)
        if self.jobs.iter().any(|(id, j)| {
            *id != spec.id && j.file.eq_ignore_ascii_case(&spec.file_name) && matches!(j.get(), State::Running { .. } | State::Done { .. })
        }) {
            return Err("another model's download is using a file of the same name: try again when it has ended".into());
        }
        let staging = models_dir.join(STAGING);
        std::fs::create_dir_all(&staging).map_err(|e| format!("could not create the download folder: {e}"))?;
        let cancel = Arc::new(AtomicBool::new(false));
        let task = activity.start("download", "Downloading model", Cancel::Flag(cancel.clone()));
        task.set_unit(Unit::Bytes);
        task.detail(name);
        task.progress(0, spec.size_bytes);
        let total = spec.size_bytes;
        let file = spec.file_name.clone();
        let shared = Arc::new(Shared { state: Mutex::new(State::Running { bytes: 0, total }), cancel, task: Some(task.handle()), file, intent });
        let worker = shared.clone();
        let id = spec.id.clone();
        std::thread::Builder::new()
            .name("face-model-download".into())
            .spawn(move || {
                // the row goes when the thread ends, however it ends
                let _task = task;
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&spec, spec.base(), &staging, &worker)));
                if outcome.is_err() {
                    worker.set(State::Failed("the download stopped unexpectedly".into()));
                }
            })
            .map_err(|e| format!("could not start the download: {e}"))?;
        self.jobs.insert(id, shared);
        Ok(())
    }

    /// A download that has arrived and been checked, as if the transfer had just ended (tests of installing).
    #[cfg(test)]
    pub(crate) fn arrived(&mut self, id: &str, path: PathBuf, sha256: &str) {
        let j = Shared::new(0);
        j.set(State::Done { path, sha256: sha256.to_string() });
        self.jobs.insert(id.to_string(), Arc::new(j));
    }

    #[cfg(test)]
    pub(crate) fn arrived_approved_for_test(&mut self, approved: ApprovedInstallOnly, path: PathBuf, sha256: &str) {
        let id = approved.spec().id.clone();
        let mut j = Shared::new(0);
        j.intent = InstallIntent::ApprovedInstallOnly(Box::new(approved));
        j.set(State::Done { path, sha256: sha256.to_string() });
        self.jobs.insert(id, Arc::new(j));
    }

    /// Every download this session has started and not discarded, by model id.
    /// Read a particular job, including a Cancelled terminal state.
    pub(crate) fn status(&self, id: &str) -> Option<State> {
        self.jobs.get(id).map(|job| job.get())
    }

    pub fn snapshot(&self) -> Vec<(String, State)> {
        let mut all: Vec<_> = self.jobs.iter().map(|(id, j)| (id.clone(), j.get())).filter(|(_, s)| *s != State::Cancelled).collect();
        all.sort_by(|a, b| a.0.cmp(&b.0));
        all
    }

    pub fn running(&self) -> bool {
        self.jobs.values().any(|j| matches!(j.get(), State::Running { .. }))
    }

    /// Stop a running download, or discard a finished one (its staged file is deleted; if that fails the job stays, as
    /// [`State::Failed`] with the reason). `true` if there was one.
    pub fn discard(&mut self, id: &str) -> bool {
        let Some(job) = self.jobs.get(id) else { return false };
        match job.stop() {
            // the thread notices, deletes the partial file and marks itself cancelled
            State::Running { .. } => {}
            State::Done { path, .. } => match delete_staged(&path) {
                None => {
                    self.jobs.remove(id);
                }
                // the file is still there: say so instead of forgetting it
                Some(failed) => job.set(State::Failed(failed)),
            },
            State::Installed | State::Failed(_) | State::Cancelled => {
                self.jobs.remove(id);
            }
        }
        true
    }

    /// The staged file at `path` has been installed (its copy is the model now) or is no longer wanted.
    pub fn staged_file_used(&mut self, path: &Path) {
        self.jobs.retain(|_, j| !matches!(j.get(), State::Done { path: p, .. } if p == path));
    }

    /// Downloads that have arrived and been checked, ready to install: (model id, staged file, its SHA-256).
    pub fn finished(&self) -> Vec<(String, PathBuf, String)> {
        let mut out: Vec<_> = self
            .jobs
            .iter()
            .filter_map(|(id, j)| match j.get() {
                State::Done { path, sha256 } => Some((id.clone(), path, sha256)),
                _ => None,
            })
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    pub(crate) fn finished_with_intent(&self) -> Vec<(String, PathBuf, String, InstallIntent)> {
        let mut out: Vec<_> = self
            .jobs
            .iter()
            .filter_map(|(id, j)| match j.get() {
                State::Done { path, sha256 } => Some((id.clone(), path, sha256, j.intent.clone())),
                _ => None,
            })
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// Record how installing a finished download went (`Installed` or `Failed`).
    pub fn set_outcome(&mut self, id: &str, state: State) {
        match self.jobs.get(id) {
            Some(j) => j.set(state),
            None => {
                let j = Shared::new(0);
                j.set(state);
                self.jobs.insert(id.to_string(), Arc::new(j));
            }
        }
    }
}

impl Drop for Downloads {
    /// Quitting while a download runs stops it instead of leaving it behind.
    fn drop(&mut self) {
        for job in self.jobs.values() {
            job.cancel.store(true, Ordering::Relaxed);
        }
        // Give a running download a moment to notice. Not on the web: there are no download
        // threads, and `Instant::now` / `thread::sleep` panic on wasm32 ("time not implemented"),
        // which killed the page when a `Session` was replaced after its library failed to open
        // (issue #1507).
        #[cfg(not(target_arch = "wasm32"))]
        {
            let started = std::time::Instant::now();
            while self.running() && started.elapsed() < Duration::from_secs(1) {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }
}

/// What went wrong, in words the user can act on.
#[cfg(not(target_arch = "wasm32"))]
fn explain(e: &lightcraft_fetch::DownloadError) -> String {
    use lightcraft_fetch::DownloadError;
    match e {
        DownloadError::AllMirrorsFailed { errors, .. } => {
            let detail: String = errors.join("; ").chars().take(300).collect();
            format!("could not download the model ({detail}): check the internet connection, or get the file from its page and add it yourself")
        }
        other => other.to_string(),
    }
}

/// Fetch `spec` from `mirror` (the address without the file name) into `staging`, check it and leave it there.
#[cfg(not(target_arch = "wasm32"))]
fn fetch(spec: &Download, mirror: &str, staging: &Path, shared: &Shared) -> Result<(), lightcraft_fetch::DownloadError> {
    let file = lightcraft_fetch::FileSpec { name: &spec.file_name, size: Some(spec.size_bytes), sha256: Some(&spec.sha256), max: spec.size_bytes };
    let mut progress = |p: &lightcraft_fetch::Progress| shared.set(State::Running { bytes: p.done.min(spec.size_bytes), total: spec.size_bytes });
    if matches!(&shared.intent, InstallIntent::LegacyCatalogActivate) || matches!(&shared.intent,InstallIntent::ApprovedInstallOnly(a) if a.catalog) {
        let opts = lightcraft_fetch::Options { private_source: true, ..Default::default() };
        lightcraft_fetch::download_url(&file, &spec.url, staging, &opts, &shared.cancel, &mut progress)
    } else {
        lightcraft_fetch::download(&[file], &[mirror.to_string()], staging, &lightcraft_fetch::Options::default(), &shared.cancel, &mut progress)
    }
}

#[cfg(target_arch = "wasm32")]
fn fetch(_: &Download, _: &str, _: &Path, _: &Shared) -> Result<(), String> {
    Err("the web build downloads no models".into())
}

/// The whole job: reuse a verified earlier copy, else fetch, check and stage. Always ends in a final [`State`].
fn run(spec: &Download, mirror: &str, staging: &Path, shared: &Shared) {
    let target = staging.join(&spec.file_name);
    let part = staging.join(format!("{}.part", spec.file_name));
    if matches!(&shared.intent, InstallIntent::LegacyCatalogActivate) || matches!(&shared.intent,InstallIntent::ApprovedInstallOnly(a) if a.catalog) {
        if shared.cancel.load(Ordering::Relaxed) {
            shared.set(State::Cancelled);
            return;
        }
        if !crate::disk_space::read(staging).is_some_and(|space| space.available >= spec.size_bytes.saturating_add(256 << 20)) {
            shared.set(State::Failed("Could not confirm sufficient free space for the configured model.".into()));
            return;
        }
    }
    match fetch(spec, mirror, staging, shared) {
        Ok(()) => shared.finish(&target, State::Done { path: target.clone(), sha256: spec.sha256.to_string() }),
        #[cfg(not(target_arch = "wasm32"))]
        Err(lightcraft_fetch::DownloadError::Cancelled) => {
            let _ = std::fs::remove_file(&part);
            shared.set(State::Cancelled);
        }
        #[cfg(not(target_arch = "wasm32"))]
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            let error = if matches!(&shared.intent, InstallIntent::LegacyCatalogActivate)
                || matches!(&shared.intent,InstallIntent::ApprovedInstallOnly(a) if a.catalog)
            {
                "Configured model download did not complete. Review the source and local model storage.".into()
            } else {
                explain(&e)
            };
            shared.set(State::Failed(error));
        }
        #[cfg(target_arch = "wasm32")]
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            shared.set(State::Failed(e));
        }
    }
}

// Two stacked cfgs (not `all(test, …)`): clippy only recognises a plain `cfg(test)`
// module as test code, so the `allow-*-in-tests` settings in clippy.toml apply to its helpers.
#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests {
    use super::*;
    use lightcraft_faces::hash::sha256_hex;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lc-face-dl-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn spec_for(bytes: &[u8]) -> Download {
        Download {
            id: "test-model".into(),
            url: "https://example.invalid/m/test-model.onnx".into(),
            file_name: "test-model.onnx".into(),
            size_bytes: bytes.len() as u64,
            sha256: sha256_hex(bytes),
        }
    }

    /// A local server that answers every request with `status` and `body` (the whole file, no ranges).
    fn serve(status: &'static str, body: Vec<u8>) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/m", l.local_addr().unwrap());
        std::thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                let mut r = BufReader::new(s.try_clone().unwrap());
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                        break;
                    }
                }
                let _ = s.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes());
                let _ = s.write_all(&body);
            }
        });
        base
    }

    /// A local server that sends `body` a few kilobytes at a time: a download that keeps running for a while.
    fn serve_slowly(body: Vec<u8>) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/m", l.local_addr().unwrap());
        std::thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                let mut r = BufReader::new(s.try_clone().unwrap());
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                        break;
                    }
                }
                let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes());
                for chunk in body.chunks(4096) {
                    if s.write_all(chunk).is_err() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        });
        base
    }

    /// Poll until `done` holds (or fail after 10 s).
    fn wait(what: &str, done: impl Fn() -> bool) {
        let t = std::time::Instant::now();
        while !done() {
            assert!(t.elapsed() < Duration::from_secs(10), "{what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Dropping a `Downloads` with nothing running (every session has one) returns at once: the
    /// wait for running threads is the only part that takes time, and the web has no threads.
    #[test]
    fn dropping_idle_downloads_returns_at_once() {
        let t = std::time::Instant::now();
        drop(Downloads::default());
        let mut d = Downloads::default();
        d.set_outcome("m", State::Failed("x".into()));
        drop(d);
        assert!(t.elapsed() < Duration::from_millis(500), "{:?}", t.elapsed());
    }

    #[test]
    fn a_running_download_shows_in_activity_and_cancels() {
        use crate::activity::{Activity, Unit};
        let dir = scratch("activity");
        let bytes: Vec<u8> = (0..400_000u32).map(|i| (i % 251) as u8).collect();
        let mut spec = spec_for(&bytes);
        spec.url = format!("{}/{}", serve_slowly(bytes), spec.file_name);
        let activity = Activity::default();
        let mut d = Downloads::default();
        d.start(spec, &dir, &activity, "Test Model").unwrap();
        let rows = activity.list();
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].kind, rows[0].label.as_str(), rows[0].detail.as_str()), ("download", "Downloading model", "Test Model"));
        assert_eq!((rows[0].unit, rows[0].total), (Unit::Bytes, 400_000));
        assert!(rows[0].cancellable);
        activity.cancel(rows[0].id).unwrap();
        wait("the download never stopped", || !d.running());
        assert_eq!(d.jobs["test-model"].get(), State::Cancelled);
        wait("the row stayed", || activity.list().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fetches_checks_and_stages_a_file() {
        let dir = scratch("ok");
        let bytes: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let (staging, spec) = (dir.join(STAGING), spec_for(&bytes));
        std::fs::create_dir_all(&staging).unwrap();
        let mirror = serve("200 OK", bytes.clone());
        let shared = Shared::new(spec.size_bytes);
        run(&spec, &mirror, &staging, &shared);
        let State::Done { path, sha256 } = shared.get() else { panic!("{:?}", shared.get()) };
        assert_eq!((std::fs::read(&path).unwrap(), sha256), (bytes, spec.sha256.to_string()));
        assert!(!staging.join("test-model.onnx.part").exists());
        // asked again with the copy still staged: no fetch needed (nothing listens there)
        let again = Shared::new(spec.size_bytes);
        run(&spec, "http://127.0.0.1:1/m", &staging, &again);
        assert!(matches!(again.get(), State::Done { .. }), "{:?}", again.get());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_that_does_not_match_is_thrown_away() {
        let dir = scratch("bad");
        let staging = dir.join(STAGING);
        std::fs::create_dir_all(&staging).unwrap();
        // the right size and the wrong content
        let spec = spec_for(&[7u8; 5000]);
        let shared = Shared::new(spec.size_bytes);
        run(&spec, &serve("200 OK", vec![8u8; 5000]), &staging, &shared);
        assert!(matches!(shared.get(), State::Failed(_)), "{:?}", shared.get());
        // nothing is left behind: not the file, not a partial one
        assert_eq!(std::fs::read_dir(&staging).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unreachable_or_refusing_server_is_a_message() {
        let dir = scratch("down");
        let staging = dir.join(STAGING);
        std::fs::create_dir_all(&staging).unwrap();
        let spec = spec_for(b"abc");
        for mirror in ["http://127.0.0.1:1/m".to_string(), serve("404 Not Found", b"not found".to_vec())] {
            let shared = Shared::new(3);
            run(&spec, &mirror, &staging, &shared);
            let State::Failed(why) = shared.get() else { panic!("{:?}", shared.get()) };
            assert!(why.contains("internet connection"), "{why}");
        }
        assert_eq!(std::fs::read_dir(&staging).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_cancelled_download_leaves_nothing() {
        let dir = scratch("cancel");
        let staging = dir.join(STAGING);
        std::fs::create_dir_all(&staging).unwrap();
        let spec = spec_for(b"abc");
        let shared = Shared::new(3);
        shared.cancel.store(true, Ordering::Relaxed);
        run(&spec, &serve("200 OK", b"abc".to_vec()), &staging, &shared);
        assert_eq!(shared.get(), State::Cancelled);
        assert_eq!(std::fs::read_dir(&staging).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Cancelled after the last byte, while the file is checked: nothing is left to install.
    #[test]
    fn a_download_cancelled_during_its_check_is_not_done() {
        let dir = scratch("cancel-late");
        let spec = spec_for(b"abc");
        // already whole in the staging folder: the fetch only checks it and never looks at the request
        std::fs::write(dir.join(&spec.file_name), b"abc").unwrap();
        let shared = Shared::new(3);
        shared.stop();
        run(&spec, "http://127.0.0.1:1/m", &dir, &shared);
        assert_eq!(shared.get(), State::Cancelled);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A cancelled download whose file cannot be deleted is not recorded as cancelled (and so hidden): the user is told.
    #[test]
    fn a_staged_file_that_cannot_be_deleted_is_reported() {
        let dir = scratch("undeletable");
        // a folder in the file's place: removing it as a file fails
        let staged = dir.join("staged.onnx");
        std::fs::create_dir_all(&staged).unwrap();
        let shared = Shared::new(3);
        shared.stop();
        shared.finish(&staged, State::Installed);
        let State::Failed(why) = shared.get() else { panic!("{:?}", shared.get()) };
        assert!(why.contains("could not be deleted"), "{why}");

        let mut d = Downloads::default();
        let done = Arc::new(Shared::new(3));
        done.set(State::Done { path: staged, sha256: String::new() });
        d.jobs.insert("m".into(), done);
        assert!(d.discard("m"));
        assert!(matches!(d.snapshot().as_slice(), [(_, State::Failed(_))]), "the job stays, with the reason");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Two catalog ids can name the same staged file: while one job can still use it, the other does not start.
    #[test]
    fn models_sharing_a_file_name_take_turns() {
        let dir = scratch("same-name");
        let staging = dir.join(STAGING);
        std::fs::create_dir_all(&staging).unwrap();
        let mut first = spec_for(b"abc");
        first.url = "http://127.0.0.1:1/m/test-model.onnx".into();
        let second = Download { id: "other-model".into(), file_name: "Test-Model.onnx".into(), ..first.clone() };
        // already whole in the staging folder: the first job only checks it
        std::fs::write(staging.join(&first.file_name), b"abc").unwrap();
        let activity = Activity::default();
        let mut d = Downloads::default();
        d.start(first, &dir, &activity, "First").unwrap();
        wait("the download never ended", || !d.running());
        assert!(d.start(second.clone(), &dir, &activity, "Second").is_err(), "the first waits to be installed");
        // cancelled, its thread still checking
        d.jobs["test-model"].set(State::Running { bytes: 3, total: 3 });
        assert!(d.discard("test-model"));
        assert!(d.start(second.clone(), &dir, &activity, "Second").is_err(), "the first can still delete the file");
        d.jobs["test-model"].set(State::Cancelled);
        d.start(second, &dir, &activity, "Second").unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dropping_the_session_stops_a_running_download() {
        let shared = Arc::new(Shared::new(10));
        // a stand-in for the download thread: notices the cancel flag the way the downloader does
        let worker = shared.clone();
        let handle = std::thread::spawn(move || {
            while !worker.cancel.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(5));
            }
            worker.set(State::Cancelled);
        });
        let mut d = Downloads::default();
        d.jobs.insert("m".into(), shared.clone());
        assert!(d.running());
        let started = std::time::Instant::now();
        drop(d);
        assert!(started.elapsed() < Duration::from_millis(900), "quitting must not wait for a transfer to finish");
        assert_eq!(shared.get(), State::Cancelled);
        handle.join().unwrap();
    }

    #[test]
    fn discarding_a_finished_download_deletes_its_file() {
        let dir = scratch("discard");
        let file = dir.join("staged.onnx");
        std::fs::write(&file, b"x").unwrap();
        let mut d = Downloads::default();
        let shared = Arc::new(Shared::new(1));
        shared.set(State::Done { path: file.clone(), sha256: String::new() });
        d.jobs.insert("m".into(), shared);
        assert_eq!(d.snapshot().len(), 1);
        assert!(!d.running());
        assert!(d.discard("m"));
        assert!(!file.exists());
        assert!(d.snapshot().is_empty());
        assert!(!d.discard("m"), "nothing left to discard");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
