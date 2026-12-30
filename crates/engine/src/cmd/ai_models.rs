//! One opt-in setup for local, admitted photo models. Domain installers retain responsibility
//! for downloading, staging and loading model files. This layer never chooses or runs a model.
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::mpsc;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{CommandSpec, always, bad, cmd, denoise, face_models};
use crate::{Result, Session};

const RAWNIND: &str = "rawnind-bayer-rawmakase";
const NIMA: &str = lightcraft_faces::aesthetic::MODEL_ID;
const C: &str = "ai.models.setup";
const ORDER: [Rec; 2] = [Rec::YuNet, Rec::RawNind];
const OPTIONAL: [Rec; 2] = [Rec::SFace, Rec::AuraFace];
const SELECTED_ORDER: [Rec; 4] = [Rec::YuNet, Rec::RawNind, Rec::SFace, Rec::AuraFace];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Rec {
    YuNet,
    RawNind,
    SFace,
    AuraFace,
}
impl Rec {
    fn id(self) -> &'static str {
        match self {
            Self::YuNet => lightcraft_faces::known::YUNET_ID,
            Self::RawNind => RAWNIND,
            Self::SFace => "sface-2021dec",
            Self::AuraFace => "auraface-v1",
        }
    }
    fn is_optional(self) -> bool {
        OPTIONAL.contains(&self)
    }
    fn face_manifest(self) -> Option<lightcraft_faces::manifest::ModelManifest> {
        match self {
            Self::YuNet => Some(lightcraft_faces::known::yunet()),
            Self::SFace => Some(lightcraft_faces::known::sface()),
            Self::AuraFace => Some(lightcraft_faces::known::auraface()),
            Self::RawNind => None,
        }
    }
    fn optional_admitted(self, s: &Session) -> bool {
        !self.is_optional()
            || (crate::face_download::ApprovedInstallOnly::builtin(self.id()).is_some()
                && self.root(s).is_some_and(|d| face_models::approved_destination(&d, self.id(), SELECTED).is_ok()))
    }
    fn offer(self) -> Option<Value> {
        match self {
            Self::YuNet | Self::SFace | Self::AuraFace => {
                let m = self.face_manifest()?;
                let d = lightcraft_faces::known::download(self.id())?;
                Some(json!({"id":m.id,"version":m.version,"sourceUrl":d.url,"sizeBytes":d.size_bytes,"licence":m.licence}))
            }
            Self::RawNind => {
                let k = lightcraft_denoise::known::find(self.id())?;
                let m = k.manifest;
                let d = k.download?;
                Some(json!({"id":m.id,"version":m.version,"sourceUrl":d.url,"sizeBytes":d.size_bytes,"licence":m.licence}))
            }
        }
    }
    fn bytes(self) -> u64 {
        self.offer().and_then(|o| o["sizeBytes"].as_u64()).unwrap_or(0)
    }
    fn root(self, s: &Session) -> Option<PathBuf> {
        match self {
            Self::YuNet | Self::SFace | Self::AuraFace => s.face_models_dir.clone(),
            Self::RawNind => s.denoise.models_dir.clone(),
        }
    }
    fn supported(self, s: &Session) -> bool {
        !cfg!(target_arch = "wasm32") && self.root(s).is_some() && self.offer().is_some() && (self != Self::RawNind || cfg!(feature = "denoise"))
    }
    fn installed(self, s: &Session) -> bool {
        self.root(s).is_some_and(|d| match self {
            Self::YuNet | Self::SFace | Self::AuraFace => face_models::installed_models(&d).iter().any(|m| m.manifest.id == self.id()),
            Self::RawNind => crate::denoise::installed_models(&d).iter().any(|m| m.manifest.id == self.id()),
        })
    }
    fn installed_exact(self, s: &Session) -> bool {
        self.root(s).is_some_and(|d| match self {
            Self::YuNet | Self::SFace | Self::AuraFace => {
                self.face_manifest().is_some_and(|expected| face_models::installed_models(&d).iter().any(|m| m.manifest == expected))
            }
            Self::RawNind => lightcraft_denoise::known::find(self.id())
                .is_some_and(|k| crate::denoise::installed_models(&d).iter().any(|m| m.manifest == k.manifest)),
        })
    }
    fn conflict(self, s: &Session) -> bool {
        !self.installed(s) && self.root(s).is_some_and(|d| d.join(self.id()).exists())
    }
    fn missing(self, s: &Session) -> bool {
        self.supported(s) && !self.installed(s) && !self.conflict(s) && self.optional_admitted(s)
    }
}
fn missing(s: &Session) -> Vec<Rec> {
    ORDER.iter().copied().filter(|r| r.missing(s)).collect()
}
fn plan_for(rows: &[Rec]) -> Value {
    let items: Vec<_> = rows.iter().filter_map(|r| r.offer()).collect();
    let total: u64 = items.iter().filter_map(|o| o["sizeBytes"].as_u64()).sum();
    json!({"schema":1,"items":items,"totalBytes":total})
}

const SELECTED: &str = "ai.models.approveSelected";
fn download_approval(r: Rec) -> Option<Value> {
    Some(json!({"offer":r.offer()?,"action":"installOnly"}))
}
const RECEIPT_CAP: u64 = 32 << 10;
fn rec_for_id(id: &str) -> Option<Rec> {
    SELECTED_ORDER.into_iter().find(|r| r.id() == id)
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Remembered {
    offer: Value,
    retry_required: bool,
    attempt: u64,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReceiptDoc {
    schema: u32,
    epoch: [u8; 16],
    next_attempt: u64,
    models: Vec<Remembered>,
}
impl Default for ReceiptDoc {
    fn default() -> Self {
        Self { schema: 1, epoch: [0; 16], next_attempt: 1, models: vec![] }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct ApprovalAttempt {
    epoch: [u8; 16],
    seq: u64,
}
impl ReceiptDoc {
    fn current(&self, r: Rec) -> Option<&Remembered> {
        let offer = r.offer()?;
        self.models.iter().find(|m| m.offer == offer)
    }
    fn current_mut(&mut self, r: Rec) -> Option<&mut Remembered> {
        let offer = r.offer()?;
        self.models.iter_mut().find(|m| m.offer == offer)
    }
    fn issue(&mut self) -> std::result::Result<ApprovalAttempt, String> {
        if self.epoch == [0; 16] {
            #[cfg(not(target_arch = "wasm32"))]
            getrandom::fill(&mut self.epoch).map_err(|_| "Could not create model approval receipt identity.")?;
            if self.epoch == [0; 16] {
                return Err("Could not create model approval receipt identity.".into());
            }
        }
        let n = self.next_attempt;
        self.next_attempt = n.checked_add(1).ok_or("Model approval attempt counter exhausted.")?;
        Ok(ApprovalAttempt { epoch: self.epoch, seq: n })
    }
    fn valid(&self) -> bool {
        if self.schema != 1 || self.epoch == [0; 16] || self.next_attempt == 0 || self.models.len() > SELECTED_ORDER.len() {
            return false;
        }
        let mut ids = Vec::new();
        for row in &self.models {
            let Some(id) = row.offer["id"].as_str() else { return false };
            if rec_for_id(id).is_none()
                || ids.contains(&id)
                || row.attempt == 0
                || row.attempt >= self.next_attempt
                || row.offer.as_object().is_none_or(|o| o.len() != 5)
                || row.offer["version"].as_str().is_none()
                || row.offer["sourceUrl"].as_str().is_none()
                || row.offer["sizeBytes"].as_u64().is_none()
                || row.offer["licence"].as_object().is_none()
            {
                return false;
            }
            ids.push(id);
        }
        true
    }
}
fn read_receipts(path: &Path) -> std::result::Result<ReceiptDoc, String> {
    match crate::read_file::read_regular(path, RECEIPT_CAP) {
        Ok(bytes) => {
            let d: ReceiptDoc = serde_json::from_slice(&bytes).map_err(|_| "Model approval records could not be read.")?;
            if !d.valid() {
                return Err("Model approval records are invalid. Review their settings before trying again.".into());
            }
            Ok(d)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(ReceiptDoc::default()),
        Err(_) => Err("Model approval records could not be read.".into()),
    }
}
#[derive(Default)]
pub(crate) struct ApprovalStore {
    path: Option<PathBuf>,
    doc: ReceiptDoc,
    blocked: bool,
}
enum AutoReceipt {
    NeedsApproval,
    RetryRequired,
    Started(ApprovalAttempt),
}
impl ApprovalStore {
    fn load(path: Option<PathBuf>) -> Self {
        if cfg!(target_arch = "wasm32") {
            return Self::default();
        }
        let Some(p) = path else {
            return Self::default();
        };
        match read_receipts(&p) {
            Ok(doc) => Self { path: Some(p), doc, blocked: false },
            Err(_) => Self { path: Some(p), doc: Default::default(), blocked: true },
        }
    }
    fn status(&self) -> &'static str {
        if self.path.is_none() {
            "unconfigured"
        } else if self.blocked {
            "unavailable"
        } else {
            "ready"
        }
    }
    fn snapshot(&self) -> Vec<Value> {
        SELECTED_ORDER
            .into_iter()
            .map(|r| {
                let current = (!self.blocked).then(|| self.doc.current(r)).flatten();
                json!({"id":r.id(),"recorded":!self.blocked&&self.doc.models.iter().any(|m|m.offer["id"].as_str()==Some(r.id())),"acceptedExact":current.is_some(),"retryRequired":current.is_some_and(|m|m.retry_required)})
            })
            .collect()
    }
    // Explicit receipt action, never paint/startup. Closure returns whether write needed.
    #[cfg(not(target_arch = "wasm32"))]
    fn edit<T>(&mut self, create: bool, f: impl FnOnce(&mut ReceiptDoc) -> std::result::Result<(T, bool), String>) -> std::result::Result<T, String> {
        let path = self.path.clone().ok_or("Remembered model approvals are not configured.")?;
        let result = (|| {
            let parent = path.parent().ok_or("Model approval storage is unavailable.")?;
            if create {
                std::fs::create_dir_all(parent).map_err(|_| "Could not create model approval storage.")?;
            }
            let lock = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(parent.join("ai-models-consent.lock"))
                .map_err(|_| "Could not open model approval lock.")?;
            lock.try_lock().map_err(|_| "Another model approval update is in progress.")?;
            let mut doc = read_receipts(&path)?;
            let (out, write) = f(&mut doc)?;
            if write {
                let bytes = serde_json::to_vec(&doc).map_err(|_| "Could not encode model approvals.")?;
                if bytes.len() as u64 > RECEIPT_CAP || !doc.valid() {
                    return Err("Model approval records exceed their bounded schema.".into());
                }
                lightcraft_catalog::safe_file::write_atomic_private(&path, &bytes).map_err(|_| "Could not save model approvals.")?;
            }
            self.doc = doc;
            Ok(out)
        })();
        self.blocked = result.is_err();
        result
    }
    #[cfg(target_arch = "wasm32")]
    fn edit<T>(
        &mut self,
        _create: bool,
        _f: impl FnOnce(&mut ReceiptDoc) -> std::result::Result<(T, bool), String>,
    ) -> std::result::Result<T, String> {
        Err("Remembered model approvals are unavailable in this build.".into())
    }
    fn record_present(&mut self) -> std::result::Result<bool, String> {
        let Some(path) = self.path.as_ref() else { return Ok(false) };
        match path.try_exists() {
            Ok(true) => Ok(true),
            Ok(false) => {
                self.doc = ReceiptDoc::default();
                self.blocked = false;
                Ok(false)
            }
            Err(_) => {
                self.blocked = true;
                Err("Could not check model approval storage.".into())
            }
        }
    }
    fn prepare(&mut self, rows: &[Rec], remember: &[Rec]) -> std::result::Result<Vec<(Rec, ApprovalAttempt)>, String> {
        if rows.is_empty() && remember.is_empty() {
            return Ok(vec![]);
        }
        if remember.is_empty() {
            if !self.record_present()? {
                return Ok(vec![]);
            }
        }
        self.edit(!remember.is_empty(), |doc| {
            let mut attempts = Vec::new();
            let mut changed = false;
            for r in SELECTED_ORDER {
                let queued = rows.contains(&r);
                if !remember.contains(&r) && (!queued || doc.current(r).is_none()) {
                    continue;
                }
                let offer = r.offer().ok_or("Model offer is no longer available.")?;
                let attempt = doc.issue()?;
                doc.models.retain(|m| m.offer["id"].as_str() != Some(r.id()));
                doc.models.push(Remembered { offer, retry_required: queued, attempt: attempt.seq });
                changed = true;
                if queued {
                    attempts.push((r, attempt));
                }
            }
            Ok((attempts, changed))
        })
    }
    fn auto_begin(&mut self, r: Rec) -> std::result::Result<AutoReceipt, String> {
        if !self.record_present()? {
            return Ok(AutoReceipt::NeedsApproval);
        }
        self.edit(false, |doc| {
            let Some(old) = doc.current(r) else {
                return Ok((AutoReceipt::NeedsApproval, false));
            };
            if old.retry_required {
                return Ok((AutoReceipt::RetryRequired, false));
            }
            let attempt = doc.issue()?;
            let row = doc.current_mut(r).ok_or("Model approval is unavailable.")?;
            row.retry_required = true;
            row.attempt = attempt.seq;
            Ok((AutoReceipt::Started(attempt), true))
        })
    }
    fn clear_attempt(&mut self, r: Rec, attempt: ApprovalAttempt) {
        if self.path.is_none() {
            return;
        }
        if let Err(e) = self.edit(false, |doc| {
            if doc.epoch != attempt.epoch {
                return Ok(((), false));
            }
            let Some(row) = doc.current_mut(r) else {
                return Ok(((), false));
            };
            if row.attempt != attempt.seq || !row.retry_required {
                return Ok(((), false));
            }
            row.retry_required = false;
            Ok(((), true))
        }) {
            log::warn!("Could not complete remembered model approval: {e}");
        }
    }
    fn forget(&mut self, r: Rec) -> std::result::Result<(), String> {
        if !self.record_present()? {
            return Ok(());
        }
        self.edit(false, |doc| {
            let n = doc.models.len();
            doc.models.retain(|m| m.offer["id"].as_str() != Some(r.id()));
            Ok(((), n != doc.models.len()))
        })
    }
}
fn nima_approval() -> Option<Value> {
    if !lightcraft_faces::aesthetic::embedded_model_available() {
        return None;
    }
    Some(json!({"action":"acceptThisSession","offer":{
        "id":NIMA,"version":"canonical-v1","transport":"embedded",
        "modelBytes":lightcraft_faces::aesthetic::MODEL_BYTES,"downloadBytes":0,
        "preprocessRevision":lightcraft_faces::aesthetic::PREPROCESS_REV,
        "sourceRepository":"https://github.com/idealo/image-quality-assessment",
        "sourceRevision":"dceaf7c2d218bc6e80b21d6e147e3b56a21b7f31",
        "sourcePath":"models/MobileNet/weights_mobilenet_aesthetic_0.07.hdf5",
        "converter":"teststrip-nima-keras216-canonical-v1",
        "licence":{"name":"Apache-2.0","commercial":"unknown","url":"https://github.com/idealo/image-quality-assessment/blob/dceaf7c2d218bc6e80b21d6e147e3b56a21b7f31/LICENSE","notice":"Copyright 2018 idealo internet GmbH; Apache-2.0 weights. Teststrip converts the published checkpoint for local advisory inference. AVA and ImageNet training-data rights are not verified by the weights' licence. No training corpus is shipped. Acceptance applies to this session only; enabling is a separate action."}
    }}))
}
fn aesthetics_status(s: &Session) -> Value {
    #[cfg(not(target_arch = "wasm32"))]
    let status = if !crate::embedded_aesthetic_available() {
        "unavailable"
    } else {
        match s.aesthetic_status() {
            crate::AestheticStatus::Off => "off",
            crate::AestheticStatus::Unavailable => "unavailable",
            crate::AestheticStatus::Loading => "loading",
            crate::AestheticStatus::Ready => "ready",
            crate::AestheticStatus::Failed => "failed",
        }
    };
    #[cfg(target_arch = "wasm32")]
    let status = "unavailable";
    json!({"sessionAccepted":s.ai_models_nima_accepted,"status":status})
}
fn validate_selected(s: &Session, p: &Value) -> std::result::Result<(Vec<Rec>, bool, Vec<Rec>), String> {
    let invalid = || "Model acceptance changed; review the selected model terms again.".to_owned();
    let envelope = p.as_object().ok_or_else(invalid)?;
    if !(envelope.len() == 3 || (envelope.len() == 4 && envelope.contains_key("remember")))
        || p["schema"].as_u64() != Some(1)
        || p["acknowledged"].as_bool() != Some(true)
    {
        return Err(invalid());
    }
    let items = p["items"].as_array().ok_or_else(invalid)?;
    if items.is_empty() || items.len() > SELECTED_ORDER.len() + 1 {
        return Err(invalid());
    }
    let mut last = None;
    let mut rows = Vec::new();
    let mut nima = false;
    for item in items {
        let id = item["offer"]["id"].as_str().ok_or_else(invalid)?;
        let pos = if id == NIMA { SELECTED_ORDER.len() } else { SELECTED_ORDER.iter().position(|r| r.id() == id).ok_or_else(invalid)? };
        if last.is_some_and(|p| p >= pos) {
            return Err(invalid());
        }
        last = Some(pos);
        if pos == SELECTED_ORDER.len() {
            if nima_approval().as_ref() != Some(item) {
                return Err(invalid());
            }
            nima = true;
        } else {
            let r = SELECTED_ORDER[pos];
            if !r.supported(s) || download_approval(r).as_ref() != Some(item) || r.conflict(s) {
                return Err(invalid());
            }
            if r.installed(s) {
                if !r.installed_exact(s) {
                    return Err(
                        "An existing model with different identity/terms is installed. Review its feature settings; setup won't replace it.".into()
                    );
                }
            } else {
                if !r.optional_admitted(s) {
                    return Err("The optional recognition model cannot be installed without changing an enabled recognition setting. Disable recognition first.".into());
                }
                rows.push(r);
            }
        }
    }
    let mut remember = Vec::new();
    if let Some(raw) = p.get("remember") {
        let list = raw.as_array().ok_or_else(invalid)?;
        if list.len() > SELECTED_ORDER.len() {
            return Err(invalid());
        }
        let mut previous = None;
        for id in list {
            let r = rec_for_id(id.as_str().ok_or_else(invalid)?).ok_or_else(invalid)?;
            let pos = SELECTED_ORDER.iter().position(|v| *v == r).ok_or_else(invalid)?;
            if previous.is_some_and(|v| v >= pos) || !items.iter().any(|item| download_approval(r).as_ref() == Some(item)) {
                return Err(invalid());
            }
            previous = Some(pos);
            remember.push(r);
        }
    }
    Ok((rows, nima, remember))
}

/// Validate the static offered metadata, never an address or an untrusted model from the caller.
fn validate_plan(raw: &Value, ack: bool, needed: &[Rec]) -> std::result::Result<Vec<Rec>, String> {
    let invalid = || "Model setup changed; review the current download plan.".to_owned();
    if !ack {
        return Err("Review and accept the model terms first.".into());
    }
    if raw.as_object().is_none_or(|o| o.len() != 3) || raw["schema"].as_u64() != Some(1) {
        return Err(invalid());
    }
    let items = raw["items"].as_array().ok_or_else(invalid)?;
    if items.len() > ORDER.len() {
        return Err(invalid());
    }
    let mut chosen = Vec::new();
    let mut total = 0u64;
    for row in items {
        let pos = ORDER.iter().position(|r| row["id"].as_str() == Some(r.id())).ok_or_else(invalid)?;
        let r = ORDER[pos];
        let offer = r.offer().ok_or_else(invalid)?;
        if row != &offer || chosen.last().is_some_and(|old| ORDER.iter().position(|p| p == old).is_some_and(|p| p >= pos)) {
            return Err(invalid());
        }
        total = total.checked_add(r.bytes()).ok_or_else(invalid)?;
        chosen.push(r);
    }
    if raw["totalBytes"].as_u64() != Some(total) || needed.iter().any(|r| !chosen.contains(r)) {
        return Err(invalid());
    }
    Ok(chosen.into_iter().filter(|r| needed.contains(r)).collect())
}

#[derive(Clone, Debug, PartialEq)]
enum Job {
    Transfer(u64),
    Staged,
    Installing,
    Installed,
    Failed(String),
    Cancelled,
    Absent,
}
fn job(s: &Session, r: Rec) -> Job {
    match r {
        Rec::YuNet | Rec::SFace | Rec::AuraFace => s
            .face_downloads
            .status(r.id())
            .map(|st| match st {
                crate::face_download::State::Running { bytes, .. } => Job::Transfer(bytes),
                crate::face_download::State::Done { .. } => Job::Staged,
                crate::face_download::State::Installed => Job::Installed,
                crate::face_download::State::Failed(e) => Job::Failed(e),
                crate::face_download::State::Cancelled => Job::Cancelled,
            })
            .unwrap_or(Job::Absent),
        Rec::RawNind => s
            .denoise
            .downloads
            .status(r.id())
            .map(|st| match st {
                crate::model_download::State::Running { bytes, .. } => Job::Transfer(bytes),
                crate::model_download::State::Done { .. } => Job::Staged,
                crate::model_download::State::Installing => Job::Installing,
                crate::model_download::State::Installed => Job::Installed,
                crate::model_download::State::Failed(e) => Job::Failed(e),
                crate::model_download::State::Cancelled => Job::Cancelled,
            })
            .unwrap_or(Job::Absent),
    }
}
fn other_jobs(s: &Session) -> bool {
    s.segmenter.download_status().running
        || s.face_downloads
            .snapshot()
            .iter()
            .any(|(_, st)| matches!(st, crate::face_download::State::Running { .. } | crate::face_download::State::Done { .. }))
        || s.denoise.downloads.snapshot().iter().any(|(_, st)| {
            matches!(
                st,
                crate::model_download::State::Running { .. } | crate::model_download::State::Done { .. } | crate::model_download::State::Installing
            )
        })
        || s.denoise.install.is_some()
}
fn stop_job(s: &mut Session, r: Rec) {
    match r {
        Rec::YuNet | Rec::SFace | Rec::AuraFace => {
            s.face_downloads.discard(r.id());
        }
        Rec::RawNind => {
            s.denoise.downloads.discard(r.id());
        }
    }
}
fn start_job(s: &mut Session, r: Rec) -> Result<Value> {
    match r {
        Rec::YuNet => face_models::start_recommended_detector(s),
        Rec::SFace | Rec::AuraFace => face_models::start_approved_install_only(s, r.id()),
        Rec::RawNind => denoise::start_recommended_rawnind(s),
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum State {
    #[default]
    Idle,
    Running,
    Finishing,
    Complete,
    Failed,
    Cancelled,
}
impl State {
    fn name(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Running => "running",
            Self::Finishing => "finishing",
            Self::Complete => "complete",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }
    fn busy(self) -> bool {
        matches!(self, Self::Running | Self::Finishing)
    }
}
#[derive(Default)]
pub(crate) struct Batch {
    queue: VecDeque<Rec>,
    active: Option<Rec>,
    approved: Option<Value>,
    approval_attempts: Vec<(Rec, ApprovalAttempt)>,
    state: State,
    stop: bool,
    total_bytes: u64,
    completed_bytes: u64,
    total: usize,
    completed: usize,
    error: Option<String>,
    disk: Option<(Rec, mpsc::Receiver<bool>)>,
}
impl Batch {
    pub(crate) fn holds(&self, id: &str) -> bool {
        self.state.busy()
            && (self.queue.iter().any(|r| r.id() == id)
                || self.active.is_some_and(|r| r.id() == id)
                || self.disk.as_ref().is_some_and(|(r, _)| r.id() == id))
    }
    pub(crate) fn active_rawnind(&self) -> bool {
        self.state.busy() && (self.active == Some(Rec::RawNind) || self.disk.as_ref().is_some_and(|(r, _)| *r == Rec::RawNind))
    }
    // Keep a stalled disk read owned by this batch even if the user cancels. Do not start another until it has returned.
    fn reap_disk(&mut self) -> bool {
        if let Some((_, rx)) = &self.disk {
            if matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                return false;
            }
        }
        self.disk = None;
        true
    }
    fn fail(&mut self, e: impl Into<String>) {
        self.error = Some(e.into());
        self.state = State::Failed;
        self.queue.clear();
        self.active = None;
        self.disk = None;
    }
    fn done(&mut self, r: Rec) {
        self.active = None;
        self.completed += 1;
        self.completed_bytes = self.completed_bytes.saturating_add(r.bytes());
        self.state = State::Running;
    }
    fn skip(&mut self, r: Rec) {
        self.total = self.total.saturating_sub(1);
        self.total_bytes = self.total_bytes.saturating_sub(r.bytes());
    }
    fn finish(&mut self) {
        self.state = if self.stop { State::Cancelled } else { State::Complete };
        self.disk = None;
    }
    fn snapshot(&self, s: &Session) -> Value {
        let bytes = self.active.map_or(0, |r| match job(s, r) {
            Job::Transfer(n) => n.min(r.bytes()),
            Job::Staged | Job::Installing | Job::Installed => r.bytes(),
            _ => 0,
        });
        let current = if self.state.busy() { self.active.or_else(|| self.disk.as_ref().map(|(r, _)| *r)) } else { None };
        json!({"state":self.state.name(),"currentId":current.map(Rec::id),"doneBytes":self.completed_bytes.saturating_add(bytes).min(self.total_bytes),"totalBytes":self.total_bytes,"completed":self.completed,"total":self.total,"error":self.error})
    }
    // Returns true only after an owned job has completed successfully.
    fn advance_active(&mut self, s: &mut Session, r: Rec) -> bool {
        match job(s, r) {
            Job::Transfer(_) => false,
            Job::Staged if self.stop => {
                stop_job(s, r);
                false
            }
            Job::Staged | Job::Installing => {
                self.state = State::Finishing;
                match r {
                    Rec::YuNet | Rec::SFace | Rec::AuraFace => face_models::finish_downloads(s),
                    Rec::RawNind => denoise::finish_downloads(s),
                };
                false
            }
            Job::Installed if r.installed_exact(s) => {
                if !self.stop {
                    if let Some((_, attempt)) = self.approval_attempts.iter().find(|(model, _)| *model == r) {
                        s.ai_model_approvals.clear_attempt(r, *attempt);
                    }
                }
                self.done(r);
                true
            }
            Job::Installed => {
                self.fail("The installer finished without the exact approved model.");
                false
            }
            Job::Failed(e) => {
                self.fail(e);
                false
            }
            Job::Cancelled => {
                self.stop = true;
                self.active = None;
                self.queue.clear();
                self.finish();
                false
            }
            Job::Absent if r.installed_exact(s) => {
                self.done(r);
                true
            }
            Job::Absent if self.stop => {
                self.active = None;
                self.finish();
                false
            }
            Job::Absent => {
                self.fail("The model download was stopped. Review the remaining models to try again.");
                false
            }
        }
    }
    fn poll_disk(&mut self, s: &mut Session, r: Rec, rx: mpsc::Receiver<bool>) {
        match rx.try_recv() {
            Ok(true) => {
                if r.installed(s) {
                    if r.installed_exact(s) {
                        self.skip(r);
                    } else {
                        self.fail("A different model version appeared after approval. Review the model in Settings.");
                    }
                    return;
                }
                if !r.missing(s) {
                    self.fail("Model destination changed. Review the model in Settings.");
                    return;
                }
                if other_jobs(s) {
                    self.fail("Another model download is already in progress.");
                    return;
                }
                match start_job(s, r) {
                    Ok(_) => {
                        self.active = Some(r);
                        self.state = State::Running;
                    }
                    Err(e) => self.fail(e.to_string()),
                }
            }
            Ok(false) | Err(mpsc::TryRecvError::Disconnected) => self.fail("Could not confirm enough free space for the selected model."),
            Err(mpsc::TryRecvError::Empty) => self.disk = Some((r, rx)),
        }
    }
    fn probe_next(&mut self, s: &Session, r: Rec) {
        if r.installed(s) {
            if r.installed_exact(s) {
                self.skip(r);
            } else {
                self.fail("A different model version appeared after approval. Review the model in Settings.");
            }
            return;
        }
        if !r.missing(s) {
            self.fail("Model destination changed. Review the model in Settings.");
            return;
        }
        if other_jobs(s) {
            self.fail("Another model download is already in progress.");
            return;
        }
        let Some(path) = r.root(s) else {
            self.fail("Model storage is unavailable.");
            return;
        };
        let need = r.bytes().saturating_mul(2).saturating_add(256 << 20);
        // Configured external volumes may be slow: do not statvfs in UI logic or paint.
        let (tx, rx) = mpsc::channel();
        match std::thread::Builder::new().name("ai-model-space".into()).spawn(move || {
            let existing = path.ancestors().find(|p| p.exists()).unwrap_or(Path::new("."));
            let _ = tx.send(crate::disk_space::read(existing).is_some_and(|space| space.available >= need));
        }) {
            Ok(_) => self.disk = Some((r, rx)),
            Err(e) => self.fail(format!("Could not check free space: {e}")),
        }
    }
    fn advance(&mut self, s: &mut Session) {
        if !self.state.busy() {
            return;
        }
        if let Some(r) = self.active
            && !self.advance_active(s, r)
        {
            return;
        }
        if self.stop {
            self.queue.clear();
            self.finish();
            return;
        }
        if let Some((r, rx)) = self.disk.take() {
            self.poll_disk(s, r, rx);
            return;
        }
        let Some(r) = self.queue.pop_front() else {
            self.finish();
            return;
        };
        self.probe_next(s, r);
    }
}

fn host(url: &Value) -> Value {
    json!(url.as_str().and_then(|u| u.strip_prefix("https://")).and_then(|r| r.split('/').next()))
}
fn rec_row(s: &Session, r: Rec, installed_version: Option<&str>) -> Value {
    let offer = r.offer().unwrap_or(Value::Null);
    let (name, provenance) = match r {
        Rec::YuNet | Rec::SFace | Rec::AuraFace => {
            let m = r.face_manifest().expect("face model");
            (m.name, m.provenance)
        }
        Rec::RawNind => {
            lightcraft_denoise::known::find(RAWNIND).map(|k| (k.manifest.name, k.manifest.provenance)).unwrap_or(("RawNIND".into(), String::new()))
        }
    };
    let is_installed = installed_version.is_some();
    let conflict = !is_installed && r.root(s).is_some_and(|d| d.join(r.id()).exists());
    let (state, detail) = if !r.supported(s) {
        ("unavailable", "Model download is not supported in this build.")
    } else if s.ai_models.state.busy() && (s.ai_models.queue.contains(&r) || s.ai_models.disk.as_ref().is_some_and(|(x, _)| *x == r)) {
        ("queued", "")
    } else {
        match job(s, r) {
            Job::Transfer(_) => ("downloading", ""),
            Job::Staged | Job::Installing => ("installing", ""),
            _ if is_installed => ("installed", "Installed. Enable the feature to use it."),
            _ if conflict => ("failed", "Review the existing incomplete model folder in its feature settings."),
            Job::Failed(_) => ("failed", "Review the download or try again."),
            Job::Cancelled => ("cancelled", "Download cancelled."),
            _ => ("missing", ""),
        }
    };
    let version_mismatch = installed_version.is_some_and(|v| offer["version"].as_str() != Some(v));
    let detail = if version_mismatch {
        "An existing version is installed. Setup will not replace it."
    } else if r.is_optional() && !is_installed && !r.optional_admitted(s) {
        "Recognition settings or an existing folder prevent install-only setup. Review People settings."
    } else {
        detail
    };
    json!({"id":r.id(),"name":name,"feature":if r==Rec::YuNet{"Face readings"}else if r.is_optional(){"People recognition"}else{"RAW denoise"},"sizeBytes":if version_mismatch{Value::Null}else{offer["sizeBytes"].clone()},"sourceHost":if version_mismatch{Value::Null}else{host(&offer["sourceUrl"])},"licence":if version_mismatch{Value::Null}else{offer["licence"].clone()},"provenance":if version_mismatch{Value::Null}else{json!(provenance)},"kind":if r.is_optional(){"optional"}else{"recommended"},"state":state,"detail":detail,"versionMismatch":version_mismatch})
}
fn other_row(id: &str, name: &str, feature: &str, bytes: Option<u64>, kind: &str, state: &str, detail: &str) -> Value {
    json!({"id":id,"name":name,"feature":feature,"sizeBytes":bytes,"sourceHost":null,"licence":null,"provenance":null,"kind":kind,"state":state,"detail":detail})
}
pub(crate) struct CustomInstall {
    id: String,
    name: String,
    bytes: u64,
    was_running: bool,
    terminal: Option<Value>,
}
impl CustomInstall {
    fn active(&self, s: &Session) -> bool {
        self.terminal.is_none()
            && matches!(
                s.face_downloads.status(&self.id),
                Some(crate::face_download::State::Running { .. } | crate::face_download::State::Done { .. })
            )
    }
    fn snapshot(&self, s: &Session) -> Value {
        if let Some(t) = &self.terminal {
            return t.clone();
        }
        let (state, done) = match s.face_downloads.status(&self.id) {
            Some(crate::face_download::State::Running { bytes, .. }) => ("downloading", bytes),
            Some(crate::face_download::State::Done { .. }) => ("installing", self.bytes),
            Some(crate::face_download::State::Installed) => ("installed", self.bytes),
            Some(crate::face_download::State::Failed(_)) => ("failed", 0),
            _ => ("cancelled", 0),
        };
        json!({"id":self.id,"name":self.name,"totalBytes":self.bytes,"doneBytes":done.min(self.bytes),"state":state,"running":self.active(s)})
    }
}
impl Session {
    pub(crate) fn ai_models_holds(&self, id: &str) -> bool {
        self.ai_models.holds(id) || self.ai_models_catalog_pending(id)
    }
    pub(crate) fn ai_models_catalog_pending(&self, id: &str) -> bool {
        self.ai_custom_model.as_ref().is_some_and(|job| job.id == id && job.terminal.is_none())
    }
    pub fn ai_models_prepare_catalog(&mut self, id: &str) -> Result<crate::face_download::FaceCatalogApproval> {
        const C: &str = "ai.models.prepareCatalog";
        if self.ai_models.state.busy() || self.ai_models.disk.is_some() || other_jobs(self) {
            return Err(bad(C, "Another model setup is in progress."));
        }
        face_models::prepare_catalog_approval(self, id)
    }
    pub fn ai_models_accept_catalog(&mut self, offer: crate::face_download::FaceCatalogApproval, acknowledged: bool) -> Result<Value> {
        const C: &str = "ai.models.acceptCatalog";
        if !acknowledged {
            return Err(bad(C, "Accept reviewed model terms first."));
        }
        if self.ai_models.state.busy() || !self.ai_models.reap_disk() || other_jobs(self) {
            return Err(bad(C, "Another model setup is in progress."));
        }
        let summary = offer.safe_summary();
        let id = summary["id"].as_str().ok_or_else(|| bad(C, "No reviewed catalogue model."))?.to_owned();
        let name = summary["name"].as_str().unwrap_or(&id).to_owned();
        let bytes = summary["sizeBytes"].as_u64().ok_or_else(|| bad(C, "Model length unavailable."))?;
        let result = face_models::start_catalog_approval(self, offer)?;
        self.ai_custom_model = Some(CustomInstall { id, name, bytes, was_running: true, terminal: None });
        Ok(result)
    }
    pub fn ai_models_cancel_catalog(&mut self) -> Value {
        let id = self.ai_custom_model.as_ref().filter(|j| j.active(self)).map(|j| j.id.clone());
        if let Some(id) = id {
            self.face_downloads.discard(&id);
        }
        self.ai_custom_model.as_ref().map(|j| j.snapshot(self)).unwrap_or(Value::Null)
    }

    pub fn ai_models_prepare_sam(&self) -> Result<crate::segment::ConfiguredSamOffer> {
        const C: &str = "ai.models.prepareSam";
        if self.ai_models.state.busy() || self.ai_models.disk.is_some() || other_jobs(self) {
            return Err(bad(C, "Another model setup is in progress."));
        }
        self.segmenter.prepare_configured_offer().map_err(|e| bad(C, e))
    }
    pub fn ai_models_accept_sam(&mut self, offer: crate::segment::ConfiguredSamOffer, acknowledged: bool) -> Result<Value> {
        const C: &str = "ai.models.acceptSam";
        if !acknowledged {
            return Err(bad(C, "Accept the reviewed model terms first."));
        }
        if self.ai_models.state.busy() || !self.ai_models.reap_disk() || other_jobs(self) {
            return Err(bad(C, "Another model setup is in progress."));
        }
        let started = self.segmenter.start_approved_configured(offer, &self.activity).map_err(|e| bad(C, e))?;
        Ok(json!({"started":started,"installed":self.segmenter.installed(),"downloading":self.segmenter.download_status().running}))
    }
    pub fn ai_models_can_restore_rawnind(&self, photo: lightcraft_catalog::PhotoId) -> bool {
        exact_saved_rawnind(self, &json!({"photo":photo.0}))
    }
    pub fn configure_ai_model_approvals(&mut self, path: Option<PathBuf>) {
        if !self.ai_models.state.busy() {
            self.ai_model_approvals = ApprovalStore::load(path);
        }
    }
    /// Read-only inventory. Never starts a transfer, selects a model, or pumps a job.
    pub fn ai_models_snapshot(&self) -> Value {
        let installed = self.face_models_dir.as_deref().map(face_models::installed_models).unwrap_or_default();
        let denoise_installed = self.denoise.models_dir.as_deref().map(crate::denoise::installed_models).unwrap_or_default();
        let versions = [
            installed.iter().find(|m| m.manifest.id == Rec::YuNet.id()).map(|m| m.manifest.version.as_str()),
            denoise_installed.iter().find(|m| m.manifest.id == RAWNIND).map(|m| m.manifest.version.as_str()),
        ];
        let mut rows: Vec<_> = ORDER.into_iter().zip(versions).map(|(r, v)| rec_row(self, r, v)).collect();
        let needed: Vec<_> = ORDER
            .into_iter()
            .zip(versions)
            .filter(|(r, v)| v.is_none() && r.supported(self) && !r.root(self).is_some_and(|d| d.join(r.id()).exists()))
            .map(|(r, _)| r)
            .collect();
        rows.push(other_row(
            "builtin",
            "Built-in denoiser",
            "RAW denoise",
            None,
            "embedded",
            if cfg!(not(target_arch = "wasm32")) { "embedded" } else { "unavailable" },
            "No separate model download.",
        ));
        #[cfg(not(target_arch = "wasm32"))]
        let embedded = crate::embedded_aesthetic_available();
        #[cfg(target_arch = "wasm32")]
        let embedded = false;
        rows.push(other_row(
            NIMA,
            "NIMA aesthetic model",
            "Aesthetics",
            Some(12_978_595),
            "embedded",
            if embedded { "embedded" } else { "unavailable" },
            if embedded { "Included. Review the model terms before enabling." } else { "Not included in this build." },
        ));
        let sam = crate::segment::Segmenter::AVAILABLE;
        let sam_download = self.segmenter.download_status();
        let sam_setup = json!({"available":sam,"localInstalled":self.segmenter.installed(),"folderAvailable":self.segmenter.dir.is_some(),"remoteConfigured":self.segmenter.remote_endpoint().is_some(),"configuredSourceCount":self.segmenter.mirrors().len(),"download":{"running":sam_download.running,"done":sam_download.done,"total":sam_download.total,"file":sam_download.file,"cancelled":sam_download.cancelled,"finished":sam_download.finished,"error":sam_download.error.as_ref().map(|_|"SAM 3 setup did not complete; review the configured source and retry.")}});
        rows.push(other_row(
            "sam3",
            "SAM3",
            "AI masks",
            Some(3_441_325_459),
            "gated",
            if sam && self.segmenter.installed() {
                "installed"
            } else if sam {
                "missing"
            } else {
                "unavailable"
            },
            "Requires authorized publisher access or a configured model source.",
        ));
        let df = crate::aidefringe::runtime_available();
        rows.push(other_row(
            "ai-defringe",
            "Defringe model",
            "AI defringe",
            None,
            "manual",
            if !df {
                "unavailable"
            } else {
                match self.aidefringe_inventory_present() {
                    Some(true) => "installed",
                    Some(false) => "missing",
                    None => "unavailable",
                }
            },
            "Choose or inspect a compatible local model in feature settings.",
        ));
        let mut optional_offers = Vec::new();
        for r in OPTIONAL {
            let version = installed.iter().find(|m| m.manifest.id == r.id()).map(|m| m.manifest.version.as_str());
            rows.push(rec_row(self, r, version));
            if version.is_none() && r.supported(self) && r.optional_admitted(self) {
                optional_offers.extend(download_approval(r));
            }
        }
        rows.push(other_row(
            "semantic-preview",
            "Visual search",
            "Photo search",
            None,
            "research",
            "unavailable",
            "Not yet qualified for this build.",
        ));
        let mut approval_offers: Vec<_> = needed.iter().copied().filter_map(download_approval).collect();
        approval_offers.extend(optional_offers);
        approval_offers.extend(nima_approval());
        json!({"schema":1,"models":rows,"recommendedPlan":plan_for(&needed),"approvalOffers":approval_offers,"aesthetics":aesthetics_status(self),"rememberedApprovals":self.ai_model_approvals.snapshot(),"approvalStorage":self.ai_model_approvals.status(),"samSetup":sam_setup,"customSetup":self.ai_custom_model.as_ref().map(|j|j.snapshot(self)),"batch":self.ai_models.snapshot(self)})
    }
    /// Called from host logic, not rendering or the read-only command.
    pub fn ai_models_pump(&mut self) -> bool {
        if let Some(id) = self.ai_custom_model.as_ref().filter(|j| j.terminal.is_none()).map(|j| j.id.clone()) {
            if matches!(self.face_downloads.status(&id), Some(crate::face_download::State::Done { .. })) {
                face_models::finish_downloads(self);
            }
            let active = self.ai_custom_model.as_ref().is_some_and(|j| j.active(self));
            let terminal = (!active).then(|| self.ai_custom_model.as_ref().map(|j| j.snapshot(self))).flatten();
            if let Some(j) = self.ai_custom_model.as_mut() {
                if terminal.is_some() {
                    j.terminal = terminal;
                }
                let was = j.was_running;
                j.was_running = active;
                if active || was {
                    return true;
                }
            }
        }
        if !self.ai_models.state.busy() {
            if self.ai_models.disk.is_some() {
                return self.ai_models.reap_disk();
            }
            return false;
        }
        let mut batch = std::mem::take(&mut self.ai_models);
        batch.advance(self);
        self.ai_models = batch;
        true
    }
}
fn setup(s: &mut Session, p: &Value) -> Result<Value> {
    let plan = &p["plan"];
    let ack = p["acknowledged"].as_bool() == Some(true);
    if s.ai_models.state.busy() {
        if ack && s.ai_models.approved.as_ref() == Some(plan) {
            return Ok(s.ai_models.snapshot(s));
        }
        return Err(bad(C, "Model setup is already in progress."));
    }
    if !s.ai_models.reap_disk() {
        return Err(bad(C, "The previous disk-space check is still stopping. Try again shortly."));
    }
    let rows = validate_plan(plan, ack, &missing(s)).map_err(|e| bad(C, e))?;
    if other_jobs(s) {
        return Err(bad(C, "Another model download is already in progress."));
    }
    let attempts = s.ai_model_approvals.prepare(&rows, &[]).map_err(|e| bad(C, e))?;
    let total_bytes = rows.iter().map(|r| r.bytes()).sum();
    let total = rows.len();
    s.ai_models = Batch {
        approval_attempts: attempts,
        queue: rows.into(),
        approved: Some(plan.clone()),
        state: if total == 0 { State::Complete } else { State::Running },
        total_bytes,
        total,
        ..Default::default()
    };
    Ok(s.ai_models.snapshot(s))
}
fn approve_selected(s: &mut Session, p: &Value) -> Result<Value> {
    if s.ai_models.state.busy() {
        // Exact replay of already-validated active selected request is inert, not a legacy plan.
        if p["acknowledged"].as_bool() == Some(true) && p["schema"].as_u64() == Some(1) && s.ai_models.approved.as_ref() == Some(p) {
            return Ok(s.ai_models.snapshot(s));
        }
        return Err(bad(SELECTED, "Model setup is already in progress."));
    }
    let (rows, nima, remember) = validate_selected(s, p).map_err(|e| bad(SELECTED, e))?;
    if !rows.is_empty() {
        if !s.ai_models.reap_disk() {
            return Err(bad(SELECTED, "The previous disk-space check is still stopping. Try again shortly."));
        }
        if other_jobs(s) {
            return Err(bad(SELECTED, "Another model download is already in progress."));
        }
    }
    let attempts = s.ai_model_approvals.prepare(&rows, &remember).map_err(|e| bad(SELECTED, e))?;
    if !rows.is_empty() {
        let total_bytes = rows.iter().map(|r| r.bytes()).sum();
        let total = rows.len();
        s.ai_models = Batch {
            approval_attempts: attempts,
            queue: rows.into(),
            approved: Some(p.clone()),
            state: State::Running,
            total_bytes,
            total,
            ..Default::default()
        };
    }
    // All selected rows and shared owner admitted first. Consent only, not activation.
    if nima {
        s.ai_models_nima_accepted = true;
    }
    Ok(s.ai_models.snapshot(s))
}
fn enable_aesthetics(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "ai.models.enableAesthetics";
    if p.as_object().is_none_or(|o| !o.is_empty()) {
        return Err(bad(C, "Unexpected activation parameters."));
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        if !s.ai_models_nima_accepted || !crate::embedded_aesthetic_available() {
            return Err(bad(C, "Review and accept the included model terms for this session first."));
        }
        if !matches!(s.aesthetic_status(), crate::AestheticStatus::Loading | crate::AestheticStatus::Ready) {
            s.set_aesthetic_enabled_with_consent(true, true);
        }
        Ok(aesthetics_status(s))
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = s;
        Err(bad(C, "No qualified model is available in this build."))
    }
}
fn disable_aesthetics(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "ai.models.disableAesthetics";
    if p.as_object().is_none_or(|o| !o.is_empty()) {
        return Err(bad(C, "Unexpected activation parameters."));
    }
    s.ai_models_nima_accepted = false;
    #[cfg(not(target_arch = "wasm32"))]
    s.set_aesthetic_enabled(false);
    Ok(aesthetics_status(s))
}
fn cancel(s: &mut Session, _: &Value) -> Result<Value> {
    if s.ai_models.state.busy() {
        s.ai_models.stop = true;
        s.ai_models.queue.clear();
        if let Some(r) = s.ai_models.active {
            if matches!(job(s, r), Job::Transfer(_) | Job::Staged) {
                stop_job(s, r);
            }
            // An install already under way is intentionally allowed to finish; don't start the next one.
        } else {
            s.ai_models.state = State::Cancelled;
        }
    }
    Ok(s.ai_models.snapshot(s))
}
fn list(s: &mut Session, _: &Value) -> Result<Value> {
    Ok(s.ai_models_snapshot())
}
fn ensure_reply(r: Rec, state: &str, detail: &str) -> Value {
    json!({"state":state,"offer":download_approval(r),"detail":detail})
}
fn exact_saved_rawnind(s: &Session, p: &Value) -> bool {
    let Some(id) = p["photo"].as_u64().map(lightcraft_catalog::PhotoId) else {
        return false;
    };
    if s.active() != Some(id) {
        return false;
    }
    let Some(photo) = s.catalog.photo(id).filter(|ph| crate::denoise::eligible(ph)) else {
        return false;
    };
    let Some(pin) = photo.develop.enhance.denoise_model.as_ref() else {
        return false;
    };
    let Some(known) = lightcraft_denoise::known::find(RAWNIND) else {
        return false;
    };
    pin.id == known.manifest.id && pin.version == known.manifest.version && pin.sha256.is_some() && pin.sha256 == known.manifest.sha256
}
fn ensure(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "ai.models.ensure";
    let id = p["id"].as_str().ok_or_else(|| bad(C, "Choose an available model."))?;
    let r = rec_for_id(id).ok_or_else(|| bad(C, "This model has no approved automatic acquisition route."))?;
    match r {
        Rec::YuNet if p.as_object().is_some_and(|o| o.len() == 1) => {}
        Rec::RawNind if p.as_object().is_some_and(|o| o.len() == 2) && exact_saved_rawnind(s, p) => {}
        Rec::RawNind => {
            return Ok(ensure_reply(r, "unavailable", "Choose a photo with the exact saved Bayer RawNIND model. Setup does not change that edit."));
        }
        _ => return Err(bad(C, "This model has no approved automatic acquisition route.")),
    }
    if !r.supported(s) {
        return Ok(ensure_reply(r, "unavailable", "The approved model isn't available in this build or storage."));
    }
    if r.installed(s) {
        return Ok(if r.installed_exact(s) {
            ensure_reply(r, "ready", "Model is present. Choose the feature again.")
        } else {
            ensure_reply(r, "unavailable", "Another version is installed. Setup will not replace it.")
        });
    }
    if r.conflict(s) {
        return Ok(ensure_reply(r, "unavailable", "Existing model folder requires explicit review or repair."));
    }
    if s.ai_models.holds(r.id()) {
        return Ok(ensure_reply(r, "queued", "Model setup is already in progress."));
    }
    if s.ai_models.state.busy() || other_jobs(s) || !s.ai_models.reap_disk() {
        return Ok(ensure_reply(r, "unavailable", "Another model setup is in progress."));
    }
    if matches!(job(s, r), Job::Cancelled | Job::Failed(_)) {
        return Ok(ensure_reply(r, "retryRequired", "Review this model and explicitly retry."));
    }
    let attempt = match s.ai_model_approvals.auto_begin(r) {
        Ok(AutoReceipt::NeedsApproval) => return Ok(ensure_reply(r, "needsApproval", "Review the exact model terms in AI Models.")),
        Ok(AutoReceipt::RetryRequired) => {
            return Ok(ensure_reply(r, "retryRequired", "The last transfer did not complete. Explicit retry is required."));
        }
        Ok(AutoReceipt::Started(n)) => n,
        Err(_) => return Ok(ensure_reply(r, "unavailable", "Could not safely save the model attempt. Nothing was downloaded.")),
    };
    s.ai_models = Batch {
        queue: VecDeque::from([r]),
        state: State::Running,
        total_bytes: r.bytes(),
        total: 1,
        approval_attempts: vec![(r, attempt)],
        ..Default::default()
    };
    Ok(ensure_reply(r, "queued", "Preparing the exact model. Choose the feature again when ready."))
}
fn forget_approval(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "ai.models.forgetApproval";
    if p.as_object().is_none_or(|o| o.len() != 1) {
        return Err(bad(C, "Choose one model approval."));
    }
    let r = p["id"].as_str().and_then(rec_for_id).ok_or_else(|| bad(C, "No such remembered model approval."))?;
    if s.ai_models.holds(r.id()) {
        return Err(bad(C, "Cancel or finish model setup before forgetting this approval."));
    }
    s.ai_model_approvals.forget(r).map_err(|e| bad(C, e))?;
    Ok(json!({"rememberedApprovals":s.ai_model_approvals.snapshot()}))
}
pub(super) fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(read "ai.models.list","AI Models",[],None,"{} — local photo model inventory and setup plan",always,list),
        cmd!(query "ai.models.setup","Download Recommended Models",[],None,"{plan,acknowledged:true} — exact reviewed model plan",always,setup),
        cmd!(query "ai.models.approveSelected","Approve Selected Models",[],None,"{schema:1,items:[exact offered approvals],acknowledged:true}",always,approve_selected),
        cmd!(query "ai.models.enableAesthetics","Enable Aesthetics This Session",[],None,"{} — requires selected session approval",always,enable_aesthetics),
        cmd!(query "ai.models.disableAesthetics","Disable Aesthetics",[],None,"{} — retires session approval",always,disable_aesthetics),
        cmd!(query "ai.models.ensure","Ensure Approved Model",[],None,"{id,photo?} — deliberate feature request with saved exact consent",always,ensure),
        cmd!(query "ai.models.forgetApproval","Forget Model Approval",[],None,"{id} — revoke saved consent only",always,forget_approval),
        cmd!(query "ai.models.cancel","Cancel Model Setup",[],None,"{} — stop current transfer and queued work",always,cancel),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consent_is_exact_and_cannot_authorize_an_unoffered_asset() {
        let offered: Vec<_> = ORDER.into_iter().filter(|r| r.offer().is_some()).collect();
        let plan = plan_for(&offered);
        assert_eq!(validate_plan(&plan, true, &offered).unwrap(), offered);
        assert!(validate_plan(&plan, false, &offered).is_err());
        let mut extra = plan.clone();
        extra["unexpected"] = json!(true);
        assert!(validate_plan(&extra, true, &offered).is_err());
        let mut wrong = plan.clone();
        wrong["totalBytes"] = json!(0);
        assert!(validate_plan(&wrong, true, &offered).is_err());
        let mut duplicate = plan.clone();
        let row = duplicate["items"][0].clone();
        duplicate["items"].as_array_mut().unwrap().push(row);
        assert!(validate_plan(&duplicate, true, &offered).is_err());
        let absent = plan_for(&[]);
        assert!(validate_plan(&absent, true, &offered).is_err());
        assert!(validate_plan(&plan, true, &[]).unwrap().is_empty(), "race-installed assets need no transfer");
        if offered.len() > 1 {
            let mut reversed = plan.clone();
            reversed["items"].as_array_mut().unwrap().reverse();
            assert!(validate_plan(&reversed, true, &offered).is_err());
        }
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn cancelled_space_probe_is_retained_and_cannot_spawn_another_setup() {
        let dir = crate::tests::TestDir::new("model-setup-probe");
        let mut s = Session::new();
        s.face_models_dir = Some(dir.join("faces"));
        let plan = plan_for(&[Rec::YuNet]);
        setup(&mut s, &json!({"plan":plan,"acknowledged":true})).unwrap();
        let (tx, rx) = mpsc::channel();
        s.ai_models.disk = Some((Rec::YuNet, rx));
        s.ai_models.queue.clear();
        cancel(&mut s, &json!({})).unwrap();
        assert_eq!(s.ai_models.state, State::Cancelled);
        assert!(s.ai_models.disk.is_some());
        assert!(setup(&mut s, &json!({"plan":plan,"acknowledged":true})).is_err());
        tx.send(true).unwrap();
        assert!(s.ai_models_pump());
        assert!(s.ai_models.disk.is_none());
        setup(&mut s, &json!({"plan":plan,"acknowledged":true})).unwrap();
        assert_eq!(s.ai_models.state, State::Running);
        cancel(&mut s, &json!({})).unwrap();
        assert!(s.face_downloads.snapshot().is_empty());
    }

    #[test]
    fn cancelled_worker_retires_the_batch_without_starting_the_next_model() {
        let mut s = Session::new();
        s.ai_models.active = Some(Rec::YuNet);
        s.ai_models.queue.push_back(Rec::RawNind);
        s.ai_models.state = State::Running;
        s.face_downloads.set_outcome(Rec::YuNet.id(), crate::face_download::State::Cancelled);
        assert!(s.ai_models_pump());
        assert_eq!(s.ai_models.state, State::Cancelled);
        assert!(s.ai_models.queue.is_empty());
        assert!(s.denoise.downloads.snapshot().is_empty());
        assert!(!s.ai_models_pump());
    }
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn durable_attempt_marker_precedes_queue_and_stale_completion_cannot_clear_new_attempt() {
        let home = crate::tests::TestDir::new("approval-attempts");
        let path = home.join("config/ai-models-consent.json");
        let mut s = Session::new();
        s.face_models_dir = Some(home.join("faces"));
        s.configure_ai_model_approvals(Some(path.clone()));
        // Metadata-only test fixture: exact remembered terms, no native install claim.
        s.ai_model_approvals.prepare(&[], &[Rec::YuNet]).unwrap();
        let p = json!({"id":"yunet-2023mar"});
        assert_eq!(ensure(&mut s, &p).unwrap()["state"], "queued");
        assert!(s.face_downloads.snapshot().is_empty());
        let first = s.ai_models.approval_attempts[0].1;
        assert!(read_receipts(&path).unwrap().current(Rec::YuNet).unwrap().retry_required);
        cancel(&mut s, &json!({})).unwrap();
        let second = s.ai_model_approvals.prepare(&[Rec::YuNet], &[]).unwrap()[0].1;
        assert_ne!(first, second);
        s.ai_model_approvals.clear_attempt(Rec::YuNet, first);
        assert!(read_receipts(&path).unwrap().current(Rec::YuNet).unwrap().retry_required);
        s.ai_model_approvals.clear_attempt(Rec::YuNet, second);
        assert!(!read_receipts(&path).unwrap().current(Rec::YuNet).unwrap().retry_required);
    }
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_recreated_approval_document_cannot_be_cleared_by_old_attempt() {
        let home = crate::tests::TestDir::new("approval-document-aba");
        let path = home.join("config/ai-models-consent.json");
        let mut store = ApprovalStore::load(Some(path.clone()));
        let old = store.prepare(&[Rec::YuNet], &[Rec::YuNet]).unwrap()[0].1;
        std::fs::remove_file(&path).unwrap();
        let new = store.prepare(&[Rec::YuNet], &[Rec::YuNet]).unwrap()[0].1;
        assert_eq!(old.seq, new.seq);
        assert_ne!(old.epoch, new.epoch);
        store.clear_attempt(Rec::YuNet, old);
        assert!(read_receipts(&path).unwrap().current(Rec::YuNet).unwrap().retry_required);
        store.clear_attempt(Rec::YuNet, new);
        assert!(!read_receipts(&path).unwrap().current(Rec::YuNet).unwrap().retry_required);
    }
}
