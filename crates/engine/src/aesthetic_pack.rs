//! Optional local NIMA model pack. No network, no extraction, no photo access.
//! A local path is acquisition only: accepted model identity comes exclusively
//! from qualified compile-time metadata, never a user-supplied manifest.
//! Host calls these operations only on explicit install/enable, off the frame
//! thread. Nothing here activates the aesthetic worker or sets preferences.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use lightcraft_faces::aesthetic::{MODEL_BYTES, MODEL_ID, Nima, PREPROCESS_REV};
use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, RenameFlags, mkdirat, open, openat, renameat_with, statat, unlinkat};
use serde::{Deserialize, Serialize};

const PLACE: &str = MODEL_ID;
const PACK_VERSION: u32 = 1;
const MODEL_VERSION: &str = "canonical-v1";
const SOURCE_REPOSITORY: &str = "https://github.com/idealo/image-quality-assessment";
const SOURCE_REVISION: &str = "dceaf7c2d218bc6e80b21d6e147e3b56a21b7f31";
const SOURCE_PATH: &str = "models/MobileNet/weights_mobilenet_aesthetic_0.07.hdf5";
const CONVERTER: &str = "teststrip-nima-keras216-canonical-v1";
const LICENCE: &str = "Apache-2.0";
const RECEIPT_VERSION: u32 = 1;
const SELF_TEST_REVISION: u32 = 1;
const META_MAX: u64 = 8192;
const LICENCE_MAX: u64 = 32 << 10;
const NOTICE_MAX: u64 = 8192;
const PACK: [&str; 5] = ["model.onnx", "aesthetic-model.json", "LICENSE-APACHE", "NOTICE", "PROVENANCE.json"];
const RECEIPT: &str = "installed.json";

/// Compile-time trust. Do not populate from a local file, environment, command,
/// or model pack! A reviewed build must first supply the qualified model
/// digest and converter implementation's project commit. No such record yet.
const QUALIFIED: Option<TrustedModel> = None;

#[derive(Clone, Copy)]
struct TrustedModel {
    size_bytes: u64,
    sha256: &'static str,
    build_revision: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Manifest {
    pack_version: u32,
    model_id: String,
    model_version: String,
    preprocess_revision: u32,
    source_repository: String,
    source_revision: String,
    source_path: String,
    model_bytes: u64,
    sha256: String,
    licence: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Provenance {
    model_id: String,
    source_repository: String,
    source_revision: String,
    source_path: String,
    converter: String,
    build_revision: String,
    workflow_run: u64,
}

/// Local acceptance record, not an enabled setting. Its metadata alone never
/// authorizes model bytes; actual bytes are validated against built-in trust.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Receipt {
    receipt_version: u32,
    accepted_at: u64,
    model: Manifest,
    build_revision: String,
    workflow_run: u64,
    self_test_revision: u32,
}

#[derive(Debug, thiserror::Error)]
pub enum PackError {
    #[error("no qualified local aesthetic model pack is available in this build")]
    Unqualified,
    #[error("the model licence has not been explicitly accepted")]
    Consent,
    #[error("model pack operation cancelled")]
    Cancelled,
    #[error("unexpected or unsafe model pack: {0}")]
    Invalid(&'static str),
    #[error("model pack does not match the approved model integrity")]
    Integrity,
    #[error("the model is already installed; no previous installation was replaced")]
    AlreadyInstalled,
    #[error("model self-test failed: {0}")]
    Model(String),
    #[error("model pack published but directory durability was not confirmed; it has not been enabled: {0}")]
    PublishedNotDurable(std::io::Error),
    #[error("model pack file operation: {0}")]
    Io(#[from] std::io::Error),
    #[error("model pack file operation: {0}")]
    Fs(#[from] rustix::io::Errno),
    #[error("invalid model pack metadata: {0}")]
    Json(#[from] serde_json::Error),
}

pub type PackResult<T> = Result<T, PackError>;

fn lower_hex(s: &str, n: usize) -> bool {
    s.len() == n && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl TrustedModel {
    fn valid(self) -> bool {
        self.size_bytes > 0 && self.size_bytes <= MODEL_BYTES as u64 && lower_hex(self.sha256, 64) && lower_hex(self.build_revision, 40)
    }

    fn manifest(self) -> Manifest {
        Manifest {
            pack_version: PACK_VERSION,
            model_id: MODEL_ID.into(),
            model_version: MODEL_VERSION.into(),
            preprocess_revision: PREPROCESS_REV,
            source_repository: SOURCE_REPOSITORY.into(),
            source_revision: SOURCE_REVISION.into(),
            source_path: SOURCE_PATH.into(),
            model_bytes: self.size_bytes,
            sha256: self.sha256.into(),
            licence: LICENCE.into(),
        }
    }

    fn provenance(self, p: &Provenance) -> bool {
        p.model_id == MODEL_ID
            && p.source_repository == SOURCE_REPOSITORY
            && p.source_revision == SOURCE_REVISION
            && p.source_path == SOURCE_PATH
            && p.converter == CONVERTER
            && p.build_revision == self.build_revision
            && p.workflow_run > 0
    }
}

fn checked_trust(trust: Option<TrustedModel>) -> PackResult<TrustedModel> {
    trust.filter(|t| t.valid()).ok_or(PackError::Unqualified)
}

fn production_trust() -> PackResult<TrustedModel> {
    checked_trust(QUALIFIED.filter(|t| t.size_bytes == MODEL_BYTES as u64))
}

/// Honest availability; this does not inspect any local paths or load a model.
pub fn qualification_available() -> bool {
    production_trust().is_ok()
}

fn check_cancel(cancel: &AtomicBool) -> PackResult<()> {
    if cancel.load(Ordering::Relaxed) { Err(PackError::Cancelled) } else { Ok(()) }
}

fn dir_flags() -> OFlags {
    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC
}

fn open_dir(path: &Path) -> PackResult<File> {
    // Open the final single path component relative to its parent, so a
    // trailing separator on a symlink cannot turn it into an intermediate
    // path segment that NOFOLLOW would allow. Legitimate ancestor aliases
    // (e.g. macOS /var) are not model pack entries. All child access is anchored.
    let name = path.file_name().ok_or(PackError::Invalid("expected a named directory"))?;
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    let parent = File::from(open(parent, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty())?);
    Ok(File::from(openat(&parent, name, dir_flags(), Mode::empty())?))
}

fn child_dir(parent: &File, name: &str) -> PackResult<File> {
    Ok(File::from(openat(parent, name, dir_flags(), Mode::empty())?))
}

fn entries(dir: &File, installed: bool) -> PackResult<()> {
    let mut seen = BTreeSet::new();
    for entry in Dir::read_from(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_bytes();
        if name == b"." || name == b".." {
            continue;
        }
        let name = std::str::from_utf8(name).map_err(|_| PackError::Invalid("non-UTF-8 pack filename"))?;
        let expected = PACK.contains(&name) || (installed && name == RECEIPT);
        if !expected || !seen.insert(name.to_owned()) {
            return Err(PackError::Invalid("unexpected or duplicate pack entry"));
        }
    }
    if seen.len() != PACK.len() + usize::from(installed) {
        return Err(PackError::Invalid("pack entry is missing"));
    }
    Ok(())
}

fn read_child(dir: &File, name: &str, cap: u64) -> PackResult<Vec<u8>> {
    // Refuse special objects before opening them, then anchor the actual open
    // and check its handle. No extra content/picture verification.
    let before = statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
    if FileType::from_raw_mode(before.st_mode) != FileType::RegularFile || before.st_nlink != 1 {
        return Err(PackError::Invalid("pack member is not an unshared regular file"));
    }
    let f = File::from(openat(dir, name, OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC, Mode::empty())?);
    let metadata = f.metadata()?;
    if !metadata.is_file()
        || metadata.nlink() != 1
        || metadata.len() > cap
        || i128::from(before.st_dev) != i128::from(metadata.dev())
        || i128::from(before.st_ino) != i128::from(metadata.ino())
    {
        return Err(PackError::Invalid("unsafe or oversized pack member"));
    }
    Ok(lightcraft_catalog::safe_file::read_capped(f, cap)?)
}

fn legal_text(bytes: &[u8]) -> PackResult<&str> {
    let text = std::str::from_utf8(bytes).map_err(|_| PackError::Invalid("invalid notice text"))?;
    if text.trim().is_empty() || text.chars().any(|c| c.is_control() && !matches!(c, '\t' | '\r' | '\n')) {
        return Err(PackError::Invalid("empty or invalid notice text"));
    }
    Ok(text)
}

/// Only our fixed names, all values bounded. Pack text is retained for
/// licensing but cannot grant trust; show known model licence in product UI.
struct Pack {
    model: Vec<u8>,
    manifest: Vec<u8>,
    licence: Vec<u8>,
    notice: Vec<u8>,
    provenance: Vec<u8>,
    parsed: Provenance,
}

fn read_pack(dir: &File, trust: TrustedModel, installed: bool) -> PackResult<Pack> {
    entries(dir, installed)?;
    let manifest = read_child(dir, "aesthetic-model.json", META_MAX)?;
    let provenance = read_child(dir, "PROVENANCE.json", META_MAX)?;
    let stated: Manifest = serde_json::from_slice(&manifest)?;
    let parsed: Provenance = serde_json::from_slice(&provenance)?;
    if stated != trust.manifest() || !trust.provenance(&parsed) {
        return Err(PackError::Invalid("model, version, licence or source does not match the approved descriptor"));
    }
    let licence = read_child(dir, "LICENSE-APACHE", LICENCE_MAX)?;
    let notice = read_child(dir, "NOTICE", NOTICE_MAX)?;
    let licence_text = legal_text(&licence)?;
    let notice_text = legal_text(&notice)?;
    // Basic semantic presence only; the approved build is responsible for
    // shipping the complete legal text, not the pack for granting authority.
    if !licence_text.contains("Apache License")
        || !licence_text.contains("Version 2.0")
        || !licence_text.contains("Copyright 2018 idealo internet GmbH")
        || !notice_text.contains("idealo")
        || !notice_text.contains("AVA")
    {
        return Err(PackError::Invalid("required licence or attribution is absent"));
    }
    let model = read_child(dir, "model.onnx", trust.size_bytes)?;
    if model.len() as u64 != trust.size_bytes {
        return Err(PackError::Invalid("wrong model byte length"));
    }
    Ok(Pack { model, manifest, licence, notice, provenance, parsed })
}

fn verify_payload(bytes: &[u8], trust: TrustedModel) -> PackResult<()> {
    // The standard project's model-integrity routine. Not a photo hash, not
    // an identity derived from the pack's own (untrusted) metadata.
    if bytes.len() as u64 != trust.size_bytes || lightcraft_faces::hash::sha256_reader(bytes)? != trust.sha256 {
        return Err(PackError::Integrity);
    }
    Ok(())
}

fn write_child(dir: &File, name: &str, bytes: &[u8]) -> PackResult<()> {
    let mut f =
        File::from(openat(dir, name, OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::RUSR | Mode::WUSR)?);
    f.write_all(bytes)?;
    f.sync_all()?;
    Ok(())
}

struct Stage<'a> {
    root: &'a File,
    name: String,
    dir: File,
    published: bool,
}

impl<'a> Stage<'a> {
    fn create(root: &'a File) -> PackResult<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        for _ in 0..32 {
            let serial = NEXT.fetch_add(1, Ordering::Relaxed);
            let name = format!(".nima-install-{}-{serial}", std::process::id());
            match mkdirat(root, name.as_str(), Mode::RUSR | Mode::WUSR | Mode::XUSR) {
                Ok(()) => {
                    let dir = match child_dir(root, &name) {
                        Ok(d) => d,
                        Err(e) => {
                            let _ = unlinkat(root, name.as_str(), AtFlags::REMOVEDIR);
                            return Err(e);
                        }
                    };
                    return Ok(Self { root, name, dir, published: false });
                }
                Err(rustix::io::Errno::EXIST) => continue,
                Err(e) => return Err(e.into()),
            }
        }
        Err(PackError::Invalid("could not allocate a private staging directory"))
    }

    fn owns_stage_name(&self) -> bool {
        let Ok(named) = statat(self.root, self.name.as_str(), AtFlags::SYMLINK_NOFOLLOW) else { return false };
        let Ok(opened) = self.dir.metadata() else { return false };
        FileType::from_raw_mode(named.st_mode) == FileType::Directory
            && i128::from(named.st_dev) == i128::from(opened.dev())
            && i128::from(named.st_ino) == i128::from(opened.ino())
    }

    fn publish(mut self, receipt: &Receipt, cancel: &AtomicBool) -> PackResult<()> {
        write_child(&self.dir, RECEIPT, &serde_json::to_vec_pretty(receipt)?)?;
        self.dir.sync_all()?;
        check_cancel(cancel)?;
        if !self.owns_stage_name() {
            return Err(PackError::Invalid("staging directory name no longer names our opened directory"));
        }
        // Linux renameat2 / macOS renameatx_np: refuse replacing ANY prior
        // file or directory. Complete data+receipt appear in one atomic step.
        match renameat_with(self.root, self.name.as_str(), self.root, PLACE, RenameFlags::NOREPLACE) {
            Ok(()) => {
                self.published = true;
                self.root.sync_all().map_err(PackError::PublishedNotDurable)?;
                Ok(())
            }
            Err(rustix::io::Errno::EXIST) => Err(PackError::AlreadyInstalled),
            Err(e) => Err(e.into()),
        }
    }
}

impl Drop for Stage<'_> {
    fn drop(&mut self) {
        if self.published {
            return;
        }
        // Only fixed files in our private opened staging directory; never
        // recursively walk or delete anything from the selected source pack.
        for name in PACK.into_iter().chain(std::iter::once(RECEIPT)) {
            let _ = unlinkat(&self.dir, name, AtFlags::empty());
        }
        if self.owns_stage_name() {
            let _ = unlinkat(self.root, self.name.as_str(), AtFlags::REMOVEDIR);
        }
    }
}

fn stage_pack(stage: &Stage<'_>, pack: &Pack, cancel: &AtomicBool) -> PackResult<()> {
    for (name, bytes) in [
        ("model.onnx", &pack.model),
        ("aesthetic-model.json", &pack.manifest),
        ("LICENSE-APACHE", &pack.licence),
        ("NOTICE", &pack.notice),
        ("PROVENANCE.json", &pack.provenance),
    ] {
        check_cancel(cancel)?;
        write_child(&stage.dir, name, bytes)?;
    }
    Ok(())
}

fn install_inner(
    trust: Option<TrustedModel>,
    source_pack: &Path,
    model_dir: &Path,
    acknowledged: bool,
    accepted_at: u64,
    cancel: &AtomicBool,
    self_test: impl FnOnce(&[u8]) -> PackResult<()>,
) -> PackResult<Receipt> {
    let trust = checked_trust(trust)?;
    if !acknowledged || accepted_at == 0 {
        return Err(PackError::Consent);
    }
    check_cancel(cancel)?;
    let source = open_dir(source_pack)?;
    let pack = read_pack(&source, trust, false)?;
    // No destination touched until consent, qualification and structure pass.
    check_cancel(cancel)?;
    fs::create_dir_all(model_dir)?;
    let root = open_dir(model_dir)?;
    match statat(&root, PLACE, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(_) => return Err(PackError::AlreadyInstalled),
        Err(rustix::io::Errno::NOENT) => (),
        Err(e) => return Err(e.into()),
    }
    let stage = Stage::create(&root)?;
    stage_pack(&stage, &pack, cancel)?;
    let parsed = pack.parsed.clone();
    drop(pack);
    // Read exactly the staged payload once, run the established model check,
    // then give those same authenticated bytes to the native self-test.
    let bytes = read_child(&stage.dir, "model.onnx", trust.size_bytes)?;
    verify_payload(&bytes, trust)?;
    check_cancel(cancel)?;
    self_test(&bytes)?;
    check_cancel(cancel)?;
    let receipt = Receipt {
        receipt_version: RECEIPT_VERSION,
        accepted_at,
        model: trust.manifest(),
        build_revision: parsed.build_revision,
        workflow_run: parsed.workflow_run,
        self_test_revision: SELF_TEST_REVISION,
    };
    stage.publish(&receipt, cancel)?;
    Ok(receipt)
}

fn verified_installed(trust: TrustedModel, model_dir: &Path, cancel: &AtomicBool) -> PackResult<Vec<u8>> {
    check_cancel(cancel)?;
    let root = open_dir(model_dir)?;
    let installed = child_dir(&root, PLACE)?;
    // Reject absent or unaccepted receipts before the model payload is read.
    let receipt: Receipt = serde_json::from_slice(&read_child(&installed, RECEIPT, META_MAX)?)?;
    if receipt.receipt_version != RECEIPT_VERSION
        || receipt.accepted_at == 0
        || receipt.self_test_revision != SELF_TEST_REVISION
        || receipt.model != trust.manifest()
        || receipt.build_revision != trust.build_revision
        || receipt.workflow_run == 0
    {
        return Err(PackError::Invalid("missing or incompatible local acceptance receipt"));
    }
    let pack = read_pack(&installed, trust, true)?;
    if receipt.workflow_run != pack.parsed.workflow_run {
        return Err(PackError::Invalid("pack source publication differs from acceptance receipt"));
    }
    verify_payload(&pack.model, trust)?;
    check_cancel(cancel)?;
    Ok(pack.model)
}

fn self_test_model(bytes: &[u8], cancel: &AtomicBool) -> PackResult<Nima> {
    let model = Nima::from_accepted_model_bytes(bytes).map_err(|e| PackError::Model(e.to_string()))?;
    // Two independent frozen authored tiny constant-image logits from the
    // canonical NIMA numeric proof; no photo data or runtime fixture file.
    let cases = [
        ([0_u8; 105], [3.780371, 1.632398, 1.769218, 2.381255, 2.517516, 1.906067, 1.103235, 0.535630, -0.841239, -2.786659]),
        ([255_u8; 105], [3.776057, 1.661365, 1.725209, 2.244163, 2.316754, 1.685259, 0.920795, 0.413454, -0.880824, -3.096899]),
    ];
    for (pixels, expected) in cases {
        check_cancel(cancel)?;
        let actual = model.logits(5, 7, 3, &pixels).map_err(|e| PackError::Model(e.to_string()))?;
        if actual.into_iter().zip(expected).any(|(a, e)| !a.is_finite() || (a - e).abs() > 2e-4) {
            return Err(PackError::Model("authored reference logits did not pass".into()));
        }
    }
    Ok(model)
}

fn guarded<T>(cancel: &AtomicBool, f: impl FnOnce() -> PackResult<T>) -> PackResult<T> {
    crate::guard::catch("aesthetic model pack", || {
        crate::memory::in_background(|| {
            let _permit = crate::memory::work_gate().acquire_unless(192 << 20, cancel).ok_or(PackError::Cancelled)?;
            f()
        })
    })
    .map_err(PackError::Model)?
}

/// Install a separately downloaded project-produced pack on explicit licence
/// acknowledgement. The destination is the host's own aesthetic-models config
/// folder, never a pack-specified path. Call off the frame thread. No model
/// is returned or activated, and no preferences are written.
///
/// Currently unavailable: no approved canonical model digest in this build.
pub fn install_local_pack(source_pack: &Path, model_dir: &Path, acknowledged: bool, accepted_at: u64, cancel: &AtomicBool) -> PackResult<Receipt> {
    let trust = production_trust()?;
    if !acknowledged || accepted_at == 0 {
        return Err(PackError::Consent);
    }
    guarded(cancel, || {
        install_inner(Some(trust), source_pack, model_dir, acknowledged, accepted_at, cancel, |bytes| self_test_model(bytes, cancel).map(drop))
    })
}

/// The future host's separate explicit enable action. Off means no path
/// access or worker work. Returns a checked native model only after a real
/// acceptance receipt, trusted model integrity and self-test. Caller owns
/// activation generation/retirement; this function changes no settings.
/// Call off frame thread, do not attach returned model to a stale request.
pub fn load_for_explicit_enable(model_dir: &Path, enabled: bool, cancel: &AtomicBool) -> PackResult<Option<Nima>> {
    if !enabled {
        return Ok(None);
    }
    let trust = production_trust()?;
    guarded(cancel, || {
        let bytes = verified_installed(trust, model_dir, cancel)?;
        let model = self_test_model(&bytes, cancel)?;
        check_cancel(cancel)?;
        Ok(Some(model))
    })
}

#[cfg(test)]
#[path = "aesthetic_pack_tests.rs"]
mod tests;
