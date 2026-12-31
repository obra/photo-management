//! Face model commands (`faces.*`): which models exist, inspecting a file the user dropped in, installing
//! it once its licence is accepted, removing it, and the faces on/off setting.
//!
//! Models live in the folder the host provides (`Session::face_models_dir`): one subfolder per model with
//! `model.onnx`, `face-model.json` (its manifest) and `installed.json` (what the user accepted), plus
//! `settings.json` beside them. Model files and manifests are hostile input: sizes are capped, ids are
//! validated before they become folder names, and nothing outside a model's own folder is ever touched.

use std::io::Read;
use std::path::{Path, PathBuf};

use lightcraft_faces::catalog::{self, Catalog};
use lightcraft_faces::hash::sha256_file;
use lightcraft_faces::manifest::{self, MAX_MANIFEST_BYTES, MAX_MODEL_BYTES, ModelManifest, Role};
use lightcraft_faces::suggest::{Suggestion, suggest_with};
use lightcraft_faces::{known, onnx};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{CommandSpec, always, bad, cmd, str_param};
use crate::face_download::{self, ApprovedInstallOnly, FaceCatalogApproval, InstallIntent, State};
use crate::{EngineError, Result, Session};

#[derive(Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct FaceSettings {
    pub(super) enabled: bool,
    /// The installed recogniser in use.
    pub(super) embedder: Option<String>,
    /// Keep every face model on the CPU, even when the GPU would be faster.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) cpu_only: bool,
}

fn fail(what: &str, e: impl std::fmt::Display) -> EngineError {
    EngineError::Other(format!("{what}: {e}"))
}

fn models_dir(s: &Session, cmd: &str) -> Result<PathBuf> {
    s.face_models_dir.clone().ok_or_else(|| bad(cmd, "this build has nowhere to keep face models (the desktop app does)"))
}

/// Read at most `max` bytes of a small file.
fn read_capped(path: &Path, max: usize) -> Option<Vec<u8>> {
    let mut buf = Vec::new();
    std::fs::File::open(path).ok()?.take(max as u64 + 1).read_to_end(&mut buf).ok()?;
    (buf.len() <= max).then_some(buf)
}

pub(super) fn read_settings(dir: &Path) -> FaceSettings {
    read_capped(&dir.join("settings.json"), 4096).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let part = path.with_extension("part");
    std::fs::write(&part, bytes).map_err(|e| fail(&format!("could not write {}", path.display()), e))?;
    std::fs::rename(&part, path).map_err(|e| {
        let _ = std::fs::remove_file(&part);
        fail(&format!("could not write {}", path.display()), e)
    })
}

/// Keep the face models on the CPU (or let them use the GPU again).
pub(super) fn set_cpu_only(dir: &Path, on: bool) -> Result<()> {
    let mut st = read_settings(dir);
    st.cpu_only = on;
    write_settings(dir, &st)
}

fn write_settings(dir: &Path, st: &FaceSettings) -> Result<()> {
    std::fs::create_dir_all(dir).map_err(|e| fail("could not create the face models folder", e))?;
    write_atomic(&dir.join("settings.json"), &serde_json::to_vec_pretty(st).map_err(|e| fail("settings", e))?)
}

pub(super) struct Installed {
    pub(super) manifest: ModelManifest,
    pub(super) accepted: Value,
}

/// The models in the folder. A folder that is not a valid model (wrong name, no model file, a manifest that
/// does not validate or does not match its folder) is ignored, never trusted.
pub(super) fn installed_models(dir: &Path) -> Vec<Installed> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out = Vec::new();
    for e in entries.flatten() {
        let p = e.path();
        let Some(name) = p.file_name().and_then(|n| n.to_str()).map(str::to_string) else { continue };
        if !manifest::valid_id(&name) || !p.is_dir() || !p.join("model.onnx").is_file() {
            continue;
        }
        let Some(m) = read_capped(&p.join("face-model.json"), MAX_MANIFEST_BYTES).and_then(|b| manifest::parse(&b).ok()) else { continue };
        if m.id != name {
            continue;
        }
        let accepted = read_capped(&p.join("installed.json"), 4096).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null);
        out.push(Installed { manifest: m, accepted });
    }
    out.sort_by(|a, b| a.manifest.id.cmp(&b.manifest.id));
    out
}

/// Read the user's catalog (`catalog.json` in the models folder) anew: a few kilobytes, so it is always current.
fn refresh_catalog(s: &mut Session) {
    let Some(dir) = s.face_models_dir.clone() else { return };
    let file = dir.join("catalog.json");
    s.face_catalog = match read_capped(&file, catalog::MAX_CATALOG_BYTES) {
        Some(bytes) => catalog::parse(&bytes),
        None if file.is_file() => catalog::parse(&vec![b' '; catalog::MAX_CATALOG_BYTES + 1]),
        None => Catalog::default(),
    };
}

/// The manifests of the catalog's models (what a file's hash is matched against, besides the built-in ones).
fn catalog_manifests(s: &Session) -> Vec<ModelManifest> {
    s.face_catalog.entries.iter().map(|e| e.manifest.clone()).collect()
}

/// How to fetch a model: the built-in address, or the one in the user's catalog.
fn download_spec(s: &Session, id: &str) -> Option<known::Download> {
    known::download(id).or_else(|| s.face_catalog.entries.iter().find(|e| e.manifest.id == id).and_then(catalog::Entry::download))
}

fn approved_catalog(s: &Session, id: &str) -> Option<ApprovedInstallOnly> {
    s.face_catalog.entries.iter().find(|e| e.manifest.id == id).and_then(ApprovedInstallOnly::from_catalog)
}
fn download_host(s: &Session, id: &str) -> Option<String> {
    known::download(id).map(|d| d.host().to_owned()).or_else(|| approved_catalog(s, id).and_then(|a| a.safe_host()))
}
fn row(s: &Session, m: &ModelManifest, installed: bool, selected: bool, accepted: &Value) -> Value {
    let from_catalog = s.face_catalog.entries.iter().any(|e| e.manifest.id == m.id);
    let approved = if from_catalog { approved_catalog(s, &m.id) } else { None };
    let licence = if let Some(a) = &approved {
        a.safe_licence()
    } else if from_catalog {
        json!({"name":m.licence.name,"commercial":m.licence.commercial,"notice":m.licence.notice,"url":null})
    } else {
        json!(m.licence)
    };
    let source = if from_catalog { approved.as_ref().and_then(|a| a.public_link(m.source.as_deref())) } else { m.source.clone() };
    json!({
        "id": m.id,
        "name": m.name,
        "version": m.version,
        "role": m.role,
        "licence": licence,
        "provenance": m.provenance,
        "source": source,
        "sizeBytes": m.size_bytes,
        "sha256": m.sha256,
        // how fast it is as a multiple of a ResNet-100 model (computers differ, ratios between models hardly do), and
        // that in words; null when nobody has measured it
        "speed": m.speed,
        "speedText": m.speed.map(manifest::describe_speed).filter(|t| !t.is_empty()),
        "known": from_catalog || known::all().iter().any(|k| k.id == m.id),
        // from the user's own catalog file
        "fromCatalog": from_catalog,
        // a pinned address LightCraft can fetch it from (the user presses Download), and which site that is
        "downloadHost": download_host(s,&m.id),
        "installed": installed,
        "selected": selected,
        "accepted": accepted,
    })
}

struct Inspection {
    sha256: String,
    size: u64,
    file_name: String,
    suggestion: Suggestion,
}

/// Look at a model file. `known_sha` is its SHA-256 when something already checked it (a finished download), so a
/// file of hundreds of megabytes is not read again just to be hashed.
fn inspect_file(path: &str, cmd: &str, known_sha: Option<&str>, extra: &[ModelManifest]) -> Result<Inspection> {
    let p = Path::new(path);
    let meta = std::fs::metadata(p).map_err(|e| bad(cmd, format!("cannot read `{path}`: {e}")))?;
    if !meta.is_file() {
        return Err(bad(cmd, format!("`{path}` is not a file")));
    }
    if meta.len() == 0 || meta.len() > MAX_MODEL_BYTES {
        return Err(bad(cmd, "a model file must be between 1 byte and 512 MiB"));
    }
    let sha256 = match known_sha {
        Some(h) => h.to_string(),
        None => sha256_file(p).map_err(|e| fail(&format!("could not read {path}"), e))?,
    };
    let file_name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let suggestion = match onnx::probe_path(p) {
        Ok(info) => suggest_with(&info, &sha256, meta.len(), &file_name, extra),
        Err(e) => Suggestion::Unsupported(e.to_string()),
    };
    Ok(Inspection { sha256, size: meta.len(), file_name, suggestion })
}

fn list(s: &mut Session, _: &Value) -> Result<Value> {
    refresh_catalog(s);
    let dir = s.face_models_dir.clone();
    let (settings, installed) = match &dir {
        Some(d) => (read_settings(d), installed_models(d)),
        None => (FaceSettings::default(), Vec::new()),
    };
    let on_disk = |id: &str| installed.iter().find(|i| i.manifest.id == id);
    let mut models: Vec<Value> = Vec::new();
    for k in known::all() {
        let found = on_disk(&k.id);
        models.push(row(s, &k, found.is_some(), settings.embedder.as_deref() == Some(k.id.as_str()), found.map_or(&Value::Null, |f| &f.accepted)));
    }
    // the user's own catalog
    for e in &s.face_catalog.entries {
        let found = on_disk(&e.manifest.id);
        let chosen = settings.embedder.as_deref() == Some(e.manifest.id.as_str());
        models.push(row(s, &e.manifest, found.is_some(), chosen, found.map_or(&Value::Null, |f| &f.accepted)));
    }
    for i in &installed {
        let listed = known::all().iter().any(|k| k.id == i.manifest.id) || s.face_catalog.entries.iter().any(|e| e.manifest.id == i.manifest.id);
        if !listed {
            models.push(row(s, &i.manifest, true, settings.embedder.as_deref() == Some(i.manifest.id.as_str()), &i.accepted));
        }
    }
    Ok(json!({
        "dir": dir.as_ref().map(|d| d.display().to_string()),
        "enabled": settings.enabled,
        "embedder": settings.embedder,
        // where the models run: {cpuOnly, detection, recognition} as `faces.gpu` gives it
        "gpu": super::face_detect::gpu_json(s),
        // Native builds always have the pure-Rust runner; model files/background scanning remain native-only.
        "runtime": cfg!(not(target_arch = "wasm32")),
        "models": models,
        // the user's own list of models to download: where it goes, how many it holds, and what was wrong with the rest
        "catalog": {
            "path": dir.as_ref().map(|d| d.join("catalog.json").display().to_string()),
            "models": s.face_catalog.entries.len(),
            "errors": s.face_catalog.errors,
        },
    }))
}

fn approval_terms(ins: &Inspection) -> Option<Value> {
    let (kind, m, assumptions) = match &ins.suggestion {
        Suggestion::Known(m) => ("known", m, Vec::<String>::new()),
        Suggestion::Draft { manifest, assumptions } => ("draft", manifest, assumptions.clone()),
        Suggestion::Unsupported(_) => return None,
    };
    Some(
        json!({"kind":kind,"id":m.id,"name":m.name,"version":m.version,"role":m.role,"licence":m.licence,"provenance":m.provenance,"source":m.source,"sizeBytes":ins.size,"assumptions":assumptions}),
    )
}
fn inspect(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "faces.models.inspect";
    let path = str_param(p, "path").ok_or_else(|| bad(C, "missing `path`"))?;
    refresh_catalog(s);
    let ins = inspect_file(path, C, None, &catalog_manifests(s))?;
    let installed = s.face_models_dir.as_deref().map(installed_models).unwrap_or_default();
    let (kind, model, assumptions, reason) = match &ins.suggestion {
        Suggestion::Known(m) => ("known", Some(m), Vec::new(), None),
        Suggestion::Draft { manifest, assumptions } => ("draft", Some(manifest), assumptions.clone(), None),
        Suggestion::Unsupported(why) => ("unsupported", None, Vec::new(), Some(why.clone())),
    };
    let already = model.is_some_and(|m| installed.iter().any(|i| i.manifest.sha256 == m.sha256 && i.manifest.id == m.id));
    Ok(json!({
        "path": path,
        "fileName": ins.file_name,
        "sizeBytes": ins.size,
        "sha256": ins.sha256,
        "kind": kind,
        "model": model.map(|m| row(s, m, already, false, &Value::Null)),
        "assumptions": assumptions,
        "reason": reason,
        "alreadyInstalled": already,
        "approvalTerms": approval_terms(&ins),
    }))
}

fn install(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "faces.models.install";
    let path = str_param(p, "path").ok_or_else(|| bad(C, "missing `path`"))?;
    let acknowledged = p.get("acknowledged").and_then(Value::as_bool).unwrap_or(false);
    let activate = p.get("activate").and_then(Value::as_bool).unwrap_or(true);
    refresh_catalog(s);
    let ins = inspect_file(path, C, None, &catalog_manifests(s))?;
    if let Some(terms) = p.get("acceptedTerms") {
        if !terms.is_object() || approval_terms(&ins).as_ref() != Some(terms) {
            return Err(bad(C, "Model terms differ. Choose the file again to review them."));
        }
        if activate {
            return Err(bad(C, "Local approval installs the model without enabling recognition."));
        }
        if let Some(id) = terms["id"].as_str() {
            let dir = models_dir(s, C)?;
            approved_recognition_settings(&dir, id, C)?;
            let dst = dir.join(id);
            match std::fs::symlink_metadata(&dst) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Ok(m)
                    if m.is_dir()
                        && !m.file_type().is_symlink()
                        && std::fs::symlink_metadata(dst.join("model.onnx")).is_ok_and(|f| f.is_file() && !f.file_type().is_symlink())
                        && installed_models(&dir).iter().any(|r| r.manifest.id == id) => {}
                Ok(_) => return Err(bad(C, "An incomplete or linked model folder needs review before replacement.")),
                Err(e) => return Err(fail("could not inspect the model destination", e)),
            }
        }
    }
    install_file(s, C, Path::new(path), ins, acknowledged, activate, false)
}

/// Install the inspected model file `src`. A recognition model that passes its self-test becomes the one in use and
/// recognition is switched on (`activate`, the default): installing a model is how someone says they want it.
/// `verified` is for a download that was already checked against its recorded hash: it is moved into place instead
/// of being copied and read again.
fn install_file(s: &mut Session, c: &str, src: &Path, ins: Inspection, acknowledged: bool, activate: bool, verified: bool) -> Result<Value> {
    let dir = models_dir(s, c)?;
    let m = match ins.suggestion {
        Suggestion::Known(m) | Suggestion::Draft { manifest: m, .. } => m,
        Suggestion::Unsupported(why) => return Err(bad(c, format!("this model cannot be used yet: {why}"))),
    };
    if !verified && s.ai_models_holds(&m.id) {
        return Err(bad(c, "This model is reserved by AI Models setup."));
    }
    if !matches!(m.role, Role::Embedder | Role::Detector) {
        return Err(bad(c, "only face detection and recognition models can be installed"));
    }
    manifest::validate(&m).map_err(|e| bad(c, e.to_string()))?;
    if !acknowledged {
        return Err(bad(c, "the licence has not been accepted: show the user its terms and pass `acknowledged: true` once they agree"));
    }
    let home = dir.join(&m.id);
    std::fs::create_dir_all(&home).map_err(|e| fail("could not create the model's folder", e))?;
    let (part, final_path) = (home.join("model.onnx.part"), home.join("model.onnx"));
    let moved = verified && std::fs::rename(src, &part).is_ok();
    let placed = if moved {
        Ok(())
    } else {
        std::fs::copy(src, &part).map_err(|e| fail("could not copy the model (is the disk full?)", e)).and_then(|_| match sha256_file(&part) {
            Ok(h) if h == ins.sha256 => Ok(()),
            Ok(_) => Err(EngineError::Other("the copy does not match the original (the file changed while copying?)".into())),
            Err(e) => Err(fail("could not check the copy", e)),
        })
    };
    if let Err(e) = placed {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    // Validate the candidate before replacing a working installation.
    let test = match self_test(&part, &m) {
        Ok(t) => t,
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            let _ = std::fs::remove_dir(&home);
            return Err(bad(c, e));
        }
    };
    if let Err(e) = std::fs::rename(&part, &final_path) {
        let _ = std::fs::remove_file(&part);
        return Err(fail("could not finish the copy", e));
    }
    write_atomic(&home.join("face-model.json"), &serde_json::to_vec_pretty(&m).map_err(|e| fail("manifest", e))?)?;
    let accepted = json!({"acceptedAt": (s.clock)(), "licence": m.licence.name, "commercial": m.licence.commercial, "fileName": ins.file_name, "selfTest": test});
    write_atomic(&home.join("installed.json"), &serde_json::to_vec_pretty(&accepted).map_err(|e| fail("record", e))?)?;
    // a file that was downloaded and waited in the staging folder has served: the installed copy is the model now
    if src.parent() == Some(dir.join(face_download::STAGING).as_path()) {
        let _ = std::fs::remove_file(src);
        s.face_downloads.staged_file_used(src);
    }
    // the newest model is the one in use (the earlier one stays installed, and `faces.models.select` switches back)
    if activate && m.role == Role::Embedder {
        let mut st = read_settings(&dir);
        st.embedder = Some(m.id.clone());
        st.enabled = true;
        write_settings(&dir, &st)?;
    }
    let now = read_settings(&dir);
    let selected = now.embedder.as_deref() == Some(m.id.as_str());
    #[cfg(not(target_arch = "wasm32"))]
    if selected {
        s.faces.model_changed();
    }
    #[cfg(not(target_arch = "wasm32"))]
    if m.role == Role::Detector && m.id == known::YUNET_ID {
        s.survey_detector_installed();
    }
    Ok(json!({"installed": row(s, &m, true, selected, &accepted), "active": {"embedder": now.embedder, "enabled": now.enabled}}))
}

/// What an error says, without the command it came from (for a line shown to the user).
fn plain(e: &EngineError) -> String {
    match e {
        EngineError::BadParams { msg, .. } => msg.clone(),
        other => other.to_string(),
    }
}

// A dangling selected enabled ID must not become a working recognizer merely
// because install-only supplied its missing weights. No settings are changed.
pub(super) fn approved_destination(dir: &Path, id: &str, c: &str) -> Result<()> {
    match std::fs::symlink_metadata(dir.join(id)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Ok(_) => return Err(bad(c, "that model destination already exists")),
        Err(e) => return Err(fail("could not inspect the model destination", e)),
    }
    approved_recognition_settings(dir, id, c)
}
fn approved_recognition_settings(dir: &Path, id: &str, c: &str) -> Result<()> {
    let settings_path = dir.join("settings.json");
    let settings = match std::fs::symlink_metadata(&settings_path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => FaceSettings::default(),
        Ok(m) if m.is_file() && !m.file_type().is_symlink() => read_capped(&settings_path, 4096)
            .and_then(|b| serde_json::from_slice::<FaceSettings>(&b).ok())
            .ok_or_else(|| bad(c, "Could not read existing face settings; review them before installing."))?,
        Ok(_) => return Err(bad(c, "Could not read existing face settings; review them before installing.")),
        Err(e) => return Err(fail("could not inspect existing face settings", e)),
    };
    if settings.enabled && settings.embedder.as_deref() == Some(id) {
        return Err(bad(c, "this model is selected for enabled recognition; disable recognition first"));
    }
    Ok(())
}

// Called only by the manager after exact approved static descriptor and
// disk checks. No new public command, arbitrary URL, catalog, or activation.
pub(super) fn start_approved_install_only(s: &mut Session, id: &str) -> Result<Value> {
    const C: &str = "ai.models.setup";
    let approved = ApprovedInstallOnly::builtin(id).ok_or_else(|| bad(C, "not an approved built-in recognition model"))?;
    if cfg!(target_arch = "wasm32") {
        return Err(bad(C, "the web build downloads no models"));
    }
    let dir = models_dir(s, C)?;
    approved_destination(&dir, id, C)?;
    let host = approved.spec().host().to_string();
    s.face_downloads.start_approved(approved, &dir, &s.activity).map_err(|e| bad(C, e))?;
    Ok(json!({"started": id, "from":host}))
}

pub(super) fn prepare_catalog_approval(s: &mut Session, id: &str) -> Result<FaceCatalogApproval> {
    const C: &str = "ai.models.prepareCatalog";
    if cfg!(target_arch = "wasm32") {
        return Err(bad(C, "Model downloads are unavailable in this build."));
    }
    refresh_catalog(s);
    let approved = s
        .face_catalog
        .entries
        .iter()
        .find(|e| e.manifest.id == id)
        .and_then(ApprovedInstallOnly::from_catalog)
        .ok_or_else(|| bad(C, "No admitted configured model with that ID."))?;
    let root = models_dir(s, C)?;
    approved_destination(&root, id, C)?;
    Ok(FaceCatalogApproval { approved, root })
}
pub(super) fn start_catalog_approval(s: &mut Session, offer: FaceCatalogApproval) -> Result<Value> {
    const C: &str = "ai.models.acceptCatalog";
    let id = offer.approved.spec().id.clone();
    let current = prepare_catalog_approval(s, &id)?;
    if current.root != offer.root || current.approved != offer.approved {
        return Err(bad(C, "The configured model terms or source changed. Review them again."));
    }
    let safe = offer.safe_summary();
    s.face_downloads.start_approved(offer.approved, &offer.root, &s.activity).map_err(|_| bad(C, "Could not start configured model download."))?;
    Ok(json!({"started":true,"id":id,"name":safe["name"],"sizeBytes":safe["sizeBytes"]}))
}
fn approved_staging_path(s: &Session, approved: &ApprovedInstallOnly) -> Option<PathBuf> {
    s.face_models_dir.as_ref().map(|d| d.join(face_download::STAGING).join(&approved.spec().file_name))
}

fn finish_approved(s: &mut Session, c: &str, id: &str, path: &Path, sha: &str, approved: &ApprovedInstallOnly) -> Result<Value> {
    let spec = approved.spec();
    if id != spec.id || sha != spec.sha256 || approved_staging_path(s, approved).as_deref() != Some(path) {
        return Err(bad(c, "the completed download is not the approved model"));
    }
    let dir = models_dir(s, c)?;
    approved_destination(&dir, id, c)?;
    // Existing verified transfer receipt is reused; inspect_file does not
    // hash the file again when given known_sha. Check exact current size and
    // model manifest against immutable approval, never mutable catalog.
    let ins = inspect_file(&path.to_string_lossy(), c, Some(sha), std::slice::from_ref(approved.manifest()))?;
    if ins.size != spec.size_bytes || ins.file_name != spec.file_name || !matches!(&ins.suggestion,Suggestion::Known(m) if m == approved.manifest()) {
        return Err(bad(c, "the completed model does not match its approved descriptor"));
    }
    install_file(s, c, path, ins, true, false, true)
}
/// Install every arrived download. Legacy direct downloads retain their
/// existing activate-on-success behavior; manager-owned approved recognition
/// models are install-only, even when completion is pumped outside the manager.
pub(super) fn finish_downloads(s: &mut Session) {
    const C: &str = "faces.models.download";
    let extra = catalog_manifests(s);
    for (id, path, sha, intent) in s.face_downloads.finished_with_intent() {
        let (outcome, cleanup) = match &intent {
            InstallIntent::LegacyActivate | InstallIntent::LegacyCatalogActivate => {
                (inspect_file(&path.to_string_lossy(), C, Some(&sha), &extra).and_then(|ins| install_file(s, C, &path, ins, true, true, true)), true)
            }
            InstallIntent::ApprovedInstallOnly(approved) => {
                let cleanup = approved_staging_path(s, approved).as_deref() == Some(path.as_path());
                (finish_approved(s, C, &id, &path, &sha, approved), cleanup)
            }
        };
        match outcome {
            Ok(_) => s.face_downloads.set_outcome(&id, State::Installed),
            Err(e) => {
                if cleanup {
                    let _ = std::fs::remove_file(&path);
                }
                let private = matches!(&intent, InstallIntent::LegacyCatalogActivate)
                    || matches!(&intent,InstallIntent::ApprovedInstallOnly(a) if a.is_catalog());
                s.face_downloads.set_outcome(
                    &id,
                    State::Failed(if private {
                        "Configured model could not be installed; review its source and local model settings.".into()
                    } else {
                        plain(&e)
                    }),
                );
            }
        }
    }
}

/// `faces.models.download {id, acknowledged: true}`: fetch a model LightCraft knows an address for, in the background;
/// when it has arrived and checked out it is installed.
pub(super) fn start_recommended_detector(s: &mut Session) -> Result<Value> {
    download(s, &json!({"id": known::YUNET_ID, "acknowledged": true}))
}

fn download(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "faces.models.download";
    let id = str_param(p, "id").ok_or_else(|| bad(C, "missing `id`"))?;
    if s.ai_models_holds(id) {
        return Err(bad(C, "This model is reserved by AI Models setup."));
    }
    let dir = models_dir(s, C)?;
    refresh_catalog(s);
    let spec = download_spec(s, id)
        .ok_or_else(|| bad(C, concat!(crate::product::name!(), " has no download for that model: get the file from its page, then add it")))?;
    if cfg!(target_arch = "wasm32") {
        return Err(bad(C, "the web build downloads no models"));
    }
    if p.get("acknowledged").and_then(Value::as_bool) != Some(true) {
        return Err(bad(
            C,
            "the licence has not been accepted: show the user the model's terms (see `faces.models.list`) and pass `acknowledged: true` once they agree",
        ));
    }
    if installed_models(&dir).iter().any(|i| i.manifest.id == spec.id) {
        return Err(bad(C, "that model is already installed"));
    }
    let host = download_host(s, id).ok_or_else(|| bad(C, "No admitted configured model source."))?;
    let name = known::all()
        .into_iter()
        .find(|m| m.id == spec.id)
        .map(|m| m.name)
        .or_else(|| s.face_catalog.entries.iter().find(|e| e.manifest.id == spec.id).map(|e| e.manifest.name.clone()))
        .unwrap_or_else(|| spec.id.clone());
    if let Some(approved) = approved_catalog(s, id) {
        s.face_downloads.start_legacy_catalog(approved, &dir, &s.activity).map_err(|_| bad(C, "Could not start configured model download."))?;
    } else {
        s.face_downloads.start(spec, &dir, &s.activity, &name).map_err(|e| bad(C, e))?;
    }
    Ok(json!({"started": id, "from": host}))
}

fn download_row(s: &Session, id: &str, state: &State) -> Value {
    let from = download_host(s, id);
    let custom = s.face_catalog.entries.iter().any(|e| e.manifest.id == id) || s.ai_models_catalog_pending(id);
    match state {
        State::Running { bytes, total } => json!({"id": id, "state": "running", "bytes": bytes, "total": total, "from": from}),
        State::Done { path, .. } => json!({"id": id, "state": "done", "path": if custom{None}else{Some(path.display().to_string())}, "from": from}),
        State::Installed => json!({"id": id, "state": "installed", "from": from}),
        State::Failed(why) => json!({"id":id,"state":"failed","error":if custom{"Configured model setup did not complete."}else{why},"from":from}),
        State::Cancelled => json!({"id": id, "state": "cancelled", "from": from}),
    }
}

/// `faces.models.downloads`: where each download stands (a finished one is installed first).
fn downloads(s: &mut Session, _: &Value) -> Result<Value> {
    finish_downloads(s);
    Ok(s.face_models_download_snapshot())
}

/// `faces.models.downloadCancel {id}`: stop a download, or clear a finished one (a staged file is deleted).
impl Session {
    /// Read current model job status without advancing a download/installation.
    pub fn face_models_download_snapshot(&self) -> Value {
        let all: Vec<Value> = self.face_downloads.snapshot().iter().map(|(id, st)| download_row(self, id, st)).collect();
        json!({"running":self.face_downloads.running(),"downloads":all})
    }
}

fn download_cancel(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "faces.models.downloadCancel";
    let id = str_param(p, "id").ok_or_else(|| bad(C, "missing `id`"))?;
    if s.ai_models_holds(id) {
        return Err(bad(C, "This model is reserved by AI Models setup."));
    }
    Ok(json!({"discarded": s.face_downloads.discard(id)}))
}

/// Load the model and run its self-test: `Ok(null)` in a build without the recognition runtime (nothing can
/// be checked), `Ok(result)` when it passes, `Err(reason)` when it does not load or fails a check.
#[cfg(not(target_arch = "wasm32"))]
fn self_test(path: &Path, m: &ModelManifest) -> std::result::Result<Value, String> {
    if m.role == Role::Detector {
        let bytes = read_capped(path, 8 << 20).ok_or("the detector cannot be read within its 8 MiB limit")?;
        let detector = lightcraft_faces::yunet::Detector::new(&bytes).map_err(|e| e.to_string())?;
        if Some(detector.input_side()) != usize::try_from(m.input.width).ok()
            || m.input.width != m.input.height
            || !matches!(&m.output, manifest::OutputSpec::Detector { decoder } if decoder == "yunet-v2")
        {
            return Err("unsupported detector input or output decoder".into());
        }
        detector.detect(&[0u8; 12], 2, 2, &lightcraft_faces::yunet::Options::default()).map_err(|e| e.to_string())?;
        return Ok(json!({"ok": true}));
    }
    let embedder = lightcraft_faces::runtime::Embedder::load(path, m).map_err(|e| e.to_string())?;
    let t = embedder.self_test();
    if !t.ok {
        let failed: Vec<&str> = t.checks.iter().filter(|(_, ok)| !*ok).map(|(c, _)| c.as_str()).collect();
        return Err(format!("the model failed its self-test: it does not {}", failed.join(", and does not ")));
    }
    serde_json::to_value(&t).map_err(|e| e.to_string())
}

#[cfg(target_arch = "wasm32")]
fn self_test(_: &Path, _: &ModelManifest) -> std::result::Result<Value, String> {
    Ok(Value::Null)
}

/// `faces.models.test {id}`: run an installed model's self-test again.
fn test(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "faces.models.test";
    let id = str_param(p, "id").ok_or_else(|| bad(C, "missing `id`"))?;
    let dir = models_dir(s, C)?;
    if !cfg!(not(target_arch = "wasm32")) {
        return Err(bad(C, "this build cannot run face recognition models"));
    }
    let found = installed_models(&dir).into_iter().find(|i| i.manifest.id == id).ok_or_else(|| bad(C, "that model is not installed"))?;
    if found.manifest.role != Role::Embedder {
        return Err(bad(C, "only recognition models have a self-test"));
    }
    let result = self_test(&dir.join(id).join("model.onnx"), &found.manifest);
    let (ok, detail) = match &result {
        Ok(v) => (true, v.clone()),
        Err(e) => (false, json!(e)),
    };
    // keep the latest outcome with the model's record
    let mut record = found.accepted;
    if let Some(o) = record.as_object_mut() {
        o.insert("selfTest".into(), if ok { detail.clone() } else { json!({"ok": false, "error": detail}) });
        write_atomic(&dir.join(id).join("installed.json"), &serde_json::to_vec_pretty(&record).map_err(|e| fail("record", e))?)?;
    }
    Ok(json!({"id": id, "ok": ok, "result": detail}))
}

fn remove(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "faces.models.remove";
    let id = str_param(p, "id").ok_or_else(|| bad(C, "missing `id`"))?;
    if s.ai_models_holds(id) {
        return Err(bad(C, "This model is reserved by AI Models setup."));
    }
    let dir = models_dir(s, C)?;
    if !manifest::valid_id(id) {
        return Err(bad(C, "not a model id"));
    }
    let home = dir.join(id);
    // only a folder that is a model (it has a manifest) is ever deleted
    if !home.join("face-model.json").is_file() {
        return Err(bad(C, "that model is not installed"));
    }
    std::fs::remove_dir_all(&home).map_err(|e| fail("could not remove the model", e))?;
    let mut st = read_settings(&dir);
    if st.embedder.as_deref() == Some(id) {
        #[cfg(not(target_arch = "wasm32"))]
        s.faces.model_changed();
        // another installed recogniser takes over, so recognition keeps working; with none left nothing is chosen
        st.embedder = installed_models(&dir).into_iter().find(|i| i.manifest.id != id && i.manifest.role == Role::Embedder).map(|i| i.manifest.id);
        // on with nothing to run is not a state (issue #678)
        st.enabled &= st.embedder.is_some();
        write_settings(&dir, &st)?;
    }
    Ok(json!({"removed": id, "embedder": st.embedder}))
}

fn select(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "faces.models.select";
    let dir = models_dir(s, C)?;
    let id = match p.get("id") {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.as_str().ok_or_else(|| bad(C, "`id` must be a model id or null"))?.to_string()),
    };
    if let Some(id) = &id
        && !installed_models(&dir).iter().any(|i| &i.manifest.id == id && i.manifest.role == Role::Embedder)
    {
        return Err(bad(C, "that recognition model is not installed"));
    }
    let mut st = read_settings(&dir);
    if st.embedder != id {
        st.embedder = id;
        write_settings(&dir, &st)?;
        #[cfg(not(target_arch = "wasm32"))]
        s.faces.model_changed();
    }
    Ok(json!({"embedder": st.embedder}))
}

fn enable(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "faces.enable";
    let dir = models_dir(s, C)?;
    let mut st = read_settings(&dir);
    let on = p.get("enabled").and_then(Value::as_bool).unwrap_or(!st.enabled);
    // on means something only with a model to run (issue #678): a toggle that is on with nothing
    // chosen would sit there doing nothing, with no word about why
    let usable =
        st.embedder.as_deref().is_some_and(|id| installed_models(&dir).iter().any(|i| i.manifest.id == id && i.manifest.role == Role::Embedder));
    if on && !usable {
        return Err(bad(C, "choose a recognition model first (Settings → Faces → Use)"));
    }
    st.enabled = on;
    write_settings(&dir, &st)?;
    // the background scan notices at once, not within the second it trusts its last look
    #[cfg(not(target_arch = "wasm32"))]
    {
        s.faces.enabled_seen = None;
        if !on {
            s.faces.reset_scan();
        }
    }
    Ok(json!({"enabled": st.enabled}))
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(query "faces.models.list", "Face Models", [], None, "{} → {dir, enabled, embedder, runtime, models: [{id, name, role, licence{name, commercial, url, notice}, provenance, source, sizeBytes, known, installed, selected}]}", always, list),
        cmd!(query "faces.models.inspect", "Inspect Face Model File", [], None, "{path} → what a .onnx file is: {kind: known | draft | unsupported, model, assumptions, reason, alreadyInstalled}; installs nothing", always, inspect),
        cmd!(query "faces.models.install", "Install Face Model", [], None, "{path, acknowledged: true, activate?: true} → {installed, active: {embedder, enabled}} — copy a .onnx face recognition model into the models folder. `acknowledged` must be true: the user has been shown its licence (see inspect) and accepted it. Unless `activate` is false the model becomes the one in use and recognition is switched on; an earlier model stays installed", always, install),
        cmd!(query "faces.models.download", "Download Face Model", [], None, concat!("{id, acknowledged: true} → {started, from} — fetch a recognition model ", crate::product::name!(), " has a pinned address for (see `downloadHost` in the list), in the background over pure-Rust https (lightcraft-fetch). `acknowledged` must be true: the user has been shown the model's terms and accepted them. It is checked against its size and SHA-256, then installed, chosen and switched on by itself; `faces.models.downloads` shows how far it is"), always, download),
        cmd!(query "faces.models.downloads", "Face Model Downloads", [], None, "{} → {running, downloads: [{id, state: running | done | installed | failed | cancelled, bytes, total, error, from}]} — also installs any download that has arrived; `installed` stays listed until `faces.models.downloadCancel` clears it", always, downloads),
        cmd!(query "faces.models.downloadCancel", "Cancel Face Model Download", [], None, "{id} → {discarded} — stop a download, or delete a finished one that was not installed", always, download_cancel),
        cmd!(query "faces.models.test", "Test Face Model", [], None, "{id} → {ok, result: {loadMs, embedMs, dimension, checks}} — load an installed recognition model and check it gives sensible faces; needs the recognition runtime", always, test),
        cmd!(query "faces.models.remove", "Remove Face Model", [], None, "{id} — delete an installed model", always, remove),
        cmd!(query "faces.models.select", "Choose Face Recognition Model", [], None, "{id: installed recogniser | null}", always, select),
        cmd!(query "faces.enable", "Face Recognition On/Off", [], None, "{enabled?: bool} (toggles when omitted)", always, enable),
    ]
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod approved_install_only_tests {
    use super::*;
    use crate::face_download::ApprovedInstallOnly;

    fn stage_test_embedder(s: &mut Session, name: &str, dim: u64, fake_receipt: &str) -> String {
        let dir = s.face_models_dir.as_ref().unwrap().join(face_download::STAGING);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, lightcraft_faces::synthetic::tiny_embedder_model(dim)).unwrap();
        // This is a test-only injection of the worker's completion receipt.
        // The real download worker still verifies its pinned descriptor.
        let ins = inspect_file(&path.to_string_lossy(), "test", Some(fake_receipt), &[]).unwrap();
        let Suggestion::Draft { manifest, .. } = ins.suggestion else { panic!("expected synthetic draft") };
        let id = manifest.id.clone();
        let spec = known::Download {
            id: id.clone(),
            url: format!("https://example.invalid/test/{name}"),
            file_name: name.into(),
            size_bytes: ins.size,
            sha256: fake_receipt.into(),
        };
        let approved = ApprovedInstallOnly::test_fixture(spec, manifest);
        s.face_downloads.arrived_approved_for_test(approved, path, fake_receipt);
        id
    }

    #[test]
    fn accepted_install_only_completion_does_not_select_or_enable_recognition() {
        let d = crate::tests::TestDir::new("approved-face-install-only");
        let mut s = Session::new();
        let dir = d.join("models");
        s.face_models_dir = Some(dir.clone());
        let first = stage_test_embedder(&mut s, "first.onnx", 64, &"1".repeat(64));
        finish_downloads(&mut s);
        assert_eq!(s.face_downloads.status(&first), Some(State::Installed));
        assert!(dir.join(&first).join("model.onnx").is_file());
        let rec = installed_models(&dir).into_iter().find(|m| m.manifest.id == first).unwrap();
        assert_eq!(rec.accepted["selfTest"]["ok"], true);
        assert!(!dir.join("settings.json").exists(), "install-only did not create settings");
        assert!(!read_settings(&dir).enabled);
        assert!(read_settings(&dir).embedder.is_none());

        // The earlier model only becomes active after distinct explicit feature controls.
        s.execute("faces.models.select", &json!({"id":first})).unwrap();
        s.execute("faces.enable", &json!({"enabled":true})).unwrap();
        set_cpu_only(&dir, true).unwrap();
        let second = stage_test_embedder(&mut s, "second.onnx", 96, &"2".repeat(64));
        finish_downloads(&mut s);
        assert_eq!(s.face_downloads.status(&second), Some(State::Installed));
        let a = read_settings(&dir);
        assert_eq!(a.embedder.as_deref(), Some(first.as_str()));
        assert!(a.enabled && a.cpu_only);

        let third = stage_test_embedder(&mut s, "third.onnx", 128, &"3".repeat(64));
        // An intentional setting change while transfer was pending wins.
        s.execute("faces.enable", &json!({"enabled":false})).unwrap();
        finish_downloads(&mut s);
        assert_eq!(s.face_downloads.status(&third), Some(State::Installed));
        drop(s);
        let mut reopened = Session::new();
        reopened.face_models_dir = Some(dir.clone());
        let b = read_settings(&dir);
        assert_eq!(b.embedder.as_deref(), Some(first.as_str()));
        assert!(!b.enabled && b.cpu_only);
        let listed = reopened.execute("faces.models.list", &json!({})).unwrap();
        assert_eq!(listed["enabled"], false);
        assert_eq!(listed["embedder"], first);
        assert!(installed_models(&dir).iter().any(|m| m.manifest.id == second));
        assert!(installed_models(&dir).iter().any(|m| m.manifest.id == third));
    }

    #[test]
    fn approved_builtin_rejects_non_builtin_and_wrong_completion_size_without_enabling() {
        let d = crate::tests::TestDir::new("approved-face-descriptor");
        let mut s = Session::new();
        let dir = d.join("models");
        s.face_models_dir = Some(dir.clone());
        for id in ["yunet-2023mar", "custom-draft", "https://example.invalid/model"] {
            assert!(start_approved_install_only(&mut s, id).is_err());
        }
        assert!(!dir.exists(), "no storage or transfer after refused descriptor");
        let staging = dir.join(face_download::STAGING);
        std::fs::create_dir_all(&staging).unwrap();
        for id in ["sface-2021dec", "auraface-v1"] {
            let approved = ApprovedInstallOnly::builtin(id).unwrap();
            let path = staging.join(&approved.spec().file_name);
            let receipt = approved.spec().sha256.clone();
            std::fs::write(&path, b"wrong size, not a built-in model").unwrap();
            // Even a test-injected nominal descriptor must fail the current size gate.
            s.face_downloads.arrived_approved_for_test(approved, path, &receipt);
            finish_downloads(&mut s);
            assert!(matches!(s.face_downloads.status(id), Some(State::Failed(_))));
            assert!(!dir.join(id).exists());
        }
        assert!(!dir.join("settings.json").exists());
    }
    #[test]
    fn approved_model_refuses_unreadable_or_dangling_enabled_settings() {
        let d = crate::tests::TestDir::new("approved-face-settings");
        let mut s = Session::new();
        let dir = d.join("models");
        s.face_models_dir = Some(dir.clone());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("settings.json"), b"invalid settings").unwrap();
        assert!(start_approved_install_only(&mut s, "sface-2021dec").is_err());
        assert!(s.face_downloads.snapshot().is_empty());
        write_settings(&dir, &FaceSettings { enabled: true, embedder: Some("sface-2021dec".into()), ..Default::default() }).unwrap();
        assert!(start_approved_install_only(&mut s, "sface-2021dec").is_err());
        assert!(s.face_downloads.snapshot().is_empty());
        assert!(!dir.join(face_download::STAGING).exists());
        assert_eq!(read_settings(&dir).embedder.as_deref(), Some("sface-2021dec"));
    }
}
