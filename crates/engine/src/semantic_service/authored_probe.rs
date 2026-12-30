//! Explicit, ignored, authored-fixture research only. This module must not
//! occur in ordinary desktop/CLI builds. The supervisor owns pinned source
//! acquisition and offline staging; a local path/env does not authenticate
//! model bytes. Nothing here constructs ApprovedInstalledSource or enables
//! an installed provider, host worker, or catalog-wide search.
use super::{ExplicitPreflight, ModelSpace, Refusal, RowJob, Session, provider};
use lightcraft_catalog::PhotoId;
#[cfg(all(feature = "local-semantic-anonymous-install-qualification", target_os = "linux", target_arch = "x86_64"))]
use lightcraft_semantic::{AnonymousQualificationTokenizer, AnonymousQualificationWeights};
use lightcraft_semantic::{DESCRIPTOR, DIM, PreparedImage, PreparedTokens, QualificationTokenizer, QualificationTower, Tower};
#[cfg(all(feature = "local-semantic-anonymous-install-qualification", target_os = "linux", target_arch = "x86_64"))]
#[path = "anonymous_stage_copy.rs"]
mod anonymous_stage_copy;
use rustix::fs::{Dir, Mode, OFlags, open, openat};
use std::{
    fs::File,
    io::{Read, Write},
    os::unix::fs::MetadataExt,
    path::Path,
    time::{Duration, Instant},
};

const QUERY: &str = "a picture of a red square";
const MODEL_BYTES: u64 = 1_500_800_904;
const TOKENIZER_BYTES: u64 = 34_363_039;
const FILES: [&str; 7] = [
    "model.safetensors",
    "config.json",
    "preprocessor_config.json",
    "tokenizer.json",
    "tokenizer.model",
    "tokenizer_config.json",
    "special_tokens_map.json",
];

pub(crate) fn authored_phase(name: &'static str) {
    println!("\nsemantic_authored_phase {name}");
}

pub(crate) fn retained_preview_research_headroom() -> Result<(), String> {
    admission().map(|_| ())
}

fn admission() -> Result<u64, String> {
    authored_phase("memory_admission");
    // Not an OS-enforced cap. The isolated supervisor additionally bounds
    // process-tree RSS and time; this test does not implement a work permit.
    provider::research_memory_admission().ok_or_else(|| "research memory admission refused".into())
}

fn dir_flags() -> OFlags {
    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC
}
fn private_dir(file: File) -> Result<File, String> {
    let m = file.metadata().map_err(|_| "research directory metadata refused")?;
    if !m.is_dir() || m.uid() != rustix::process::geteuid().as_raw() || m.mode() & 0o077 != 0 {
        return Err("research directory is not owner-private".into());
    }
    Ok(file)
}

fn opened_child(dir: &File, name: &str, size: u64) -> Result<File, String> {
    let f = File::from(
        openat(dir, name, OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC, Mode::empty())
            .map_err(|_| "research source open refused")?,
    );
    let m = f.metadata().map_err(|_| "research file metadata refused")?;
    // Exact observed lengths are mechanical bounds, not provenance.
    if !m.is_file() || m.uid() != rustix::process::geteuid().as_raw() || m.nlink() != 1 || m.mode() & 0o022 != 0 || m.len() != size {
        return Err("research file object or size refused".into());
    }
    Ok(f)
}

fn names(dir: &File) -> Result<Vec<String>, String> {
    let mut result = Vec::new();
    for entry in Dir::read_from(dir).map_err(|_| "research directory read refused")? {
        let entry = entry.map_err(|_| "research directory entry refused")?;
        let name = entry.file_name().to_str().map_err(|_| "research filename refused")?;
        if name != "." && name != ".." {
            if result.len() >= FILES.len() {
                return Err("research directory has excess entries".into());
            }
            result.push(name.to_owned());
        }
    }
    result.sort_unstable();
    Ok(result)
}

enum ResearchMath {
    Linked {
        weights: File,
        tokenizer: Vec<u8>,
    },
    #[cfg(all(feature = "local-semantic-anonymous-install-qualification", target_os = "linux", target_arch = "x86_64"))]
    AnonymousStageCopy {
        weights: File,
        tokenizer: File,
        copy_ms: u64,
    },
}

pub(crate) struct ResearchSource {
    math: ResearchMath,
    output: File,
}

struct StagedHandles {
    weights: File,
    tokenizer: File,
    output: File,
}

impl ResearchSource {
    fn open_staged_handles() -> Result<StagedHandles, String> {
        authored_phase("consent");
        // These test-only variables indicate an explicit supervised research
        // invocation, not installed or byte-origin approval. Never usable
        // in product. Actual origin is the same isolated runner's pinned
        // HTTPS acquisition, not any of these names or metadata.
        if std::env::var("TESTSTRIP_SEMANTIC_QUALIFICATION_ONLY").ok().as_deref() != Some(DESCRIPTOR.revision)
            || std::env::var("TESTSTRIP_SEMANTIC_AUTHORED_RESEARCH").ok().as_deref() != Some("1")
        {
            return Err("explicit authored research scope required".into());
        }
        admission()?;
        authored_phase("stage_root");
        let value = std::env::var_os("TESTSTRIP_SEMANTIC_AUTHORED_WORK").ok_or("supervised research path required")?;
        let path = Path::new(&value);
        let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).ok_or("research parent required")?;
        let name = path.file_name().ok_or("research root required")?;
        let parent = File::from(
            open(parent, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty()).map_err(|_| "research parent open refused")?,
        );
        let work = private_dir(File::from(openat(&parent, name, dir_flags(), Mode::empty()).map_err(|_| "research root open refused")?))?;
        authored_phase("stage_source_directory");
        let source = private_dir(File::from(openat(&work, "source", dir_flags(), Mode::empty()).map_err(|_| "research source directory refused")?))?;
        authored_phase("stage_output_directory");
        let output = private_dir(File::from(
            openat(&work, "authored-probe-pixels", dir_flags(), Mode::empty()).map_err(|_| "research output directory refused")?,
        ))?;
        authored_phase("stage_inventory");
        let mut expected = FILES.map(str::to_owned).to_vec();
        expected.sort_unstable();
        if names(&source)? != expected || !names(&output)?.is_empty() {
            return Err("research staged inventory refused".into());
        }
        // Retain the owned read-only file across both sequential tower
        // loads. No reopening model path or writing source. Tokenizer read
        // is bounded and completed before the presence-limited request.
        authored_phase("stage_weights");
        let weights = opened_child(&source, "model.safetensors", MODEL_BYTES)?;
        authored_phase("stage_tokenizer");
        let tokenizer = opened_child(&source, "tokenizer.json", TOKENIZER_BYTES)?;
        Ok(StagedHandles { weights, tokenizer, output })
    }

    pub(crate) fn open_from_supervised_stage() -> Result<Self, String> {
        if std::env::var_os("TESTSTRIP_SEMANTIC_ANONYMOUS_STAGE_COPY").is_some() {
            return Err("anonymous stage copy must use its exact research test".into());
        }
        let StagedHandles { weights, tokenizer: tokenizer_file, output } = Self::open_staged_handles()?;
        authored_phase("tokenizer_bytes");
        let mut tokenizer = Vec::new();
        tokenizer_file.take(TOKENIZER_BYTES + 1).read_to_end(&mut tokenizer).map_err(|_| "research tokenizer read refused")?;
        if tokenizer.len() as u64 != TOKENIZER_BYTES {
            return Err("research tokenizer length refused".into());
        }
        Ok(Self { math: ResearchMath::Linked { weights, tokenizer }, output })
    }

    /// Explicit native staged-copy qualification only. The source was fetched
    /// once by the same-run controlled runner; opened named stage handles are
    /// consumed, and the native math thereafter uses only anonymous inputs.
    #[cfg(all(feature = "local-semantic-anonymous-install-qualification", target_os = "linux", target_arch = "x86_64"))]
    pub(crate) fn open_anonymous_from_supervised_stage() -> Result<Self, String> {
        if std::env::var("TESTSTRIP_SEMANTIC_ANONYMOUS_STAGE_COPY").ok().as_deref() != Some("1") {
            return Err("explicit anonymous stage copy research required".into());
        }
        let StagedHandles { weights, tokenizer, output } = Self::open_staged_handles()?;
        anonymous_stage_copy::require_disk(&output, MODEL_BYTES + TOKENIZER_BYTES)?;
        let start = Instant::now();
        let deadline = start + anonymous_stage_copy::COPY_TIME;
        // The named stage descriptors are consumed in these two copies. No
        // second native model-path lookup and no fallback upon refusal.
        let weights = anonymous_stage_copy::copy_asset(&output, MODEL_BYTES, weights, deadline)?;
        let tokenizer = anonymous_stage_copy::copy_asset(&output, TOKENIZER_BYTES, tokenizer, deadline)?;
        // Confirm typed math admission before issuing any photo scope. The
        // same actual read-only object handles are retained by this source.
        AnonymousQualificationWeights::from_opened_fixture(weights.try_clone().map_err(|_| "anonymous weight clone refused")?, DESCRIPTOR.revision)
            .map_err(|_| "anonymous weight input refused")?;
        AnonymousQualificationTokenizer::from_opened_fixture(
            tokenizer.try_clone().map_err(|_| "anonymous tokenizer clone refused")?,
            DESCRIPTOR.revision,
        )
        .map_err(|_| "anonymous tokenizer input refused")?;
        let copy_ms = ms(start.elapsed());
        if copy_ms >= ms(anonymous_stage_copy::COPY_TIME) {
            return Err("anonymous stage copy time refused".into());
        }
        Ok(Self { math: ResearchMath::AnonymousStageCopy { weights, tokenizer, copy_ms }, output })
    }

    pub(super) fn load_tower(&self, tower: Tower, budget: u64) -> lightcraft_semantic::Result<QualificationTower> {
        match &self.math {
            ResearchMath::Linked { weights, .. } => {
                QualificationTower::load_from_opened_file(weights.try_clone()?, DESCRIPTOR.revision, tower, budget)
            }
            #[cfg(all(feature = "local-semantic-anonymous-install-qualification", target_os = "linux", target_arch = "x86_64"))]
            ResearchMath::AnonymousStageCopy { weights, .. } => QualificationTower::load_from_anonymous_fixture(
                AnonymousQualificationWeights::from_opened_fixture(weights.try_clone()?, DESCRIPTOR.revision)?,
                tower,
                budget,
            ),
        }
    }

    pub(super) fn prepare_query(&self, query: &str) -> lightcraft_semantic::Result<PreparedTokens> {
        let tokenizer = match &self.math {
            ResearchMath::Linked { tokenizer, .. } => QualificationTokenizer::from_approved_json(tokenizer, DESCRIPTOR.revision)?,
            #[cfg(all(feature = "local-semantic-anonymous-install-qualification", target_os = "linux", target_arch = "x86_64"))]
            ResearchMath::AnonymousStageCopy { tokenizer, .. } => QualificationTokenizer::from_anonymous_fixture(
                AnonymousQualificationTokenizer::from_opened_fixture(tokenizer.try_clone()?, DESCRIPTOR.revision)?,
            )?,
        };
        tokenizer.prepare(query)
    }

    fn emit_report(&self, row: serde_json::Value) {
        match &self.math {
            ResearchMath::Linked { .. } => println!("\nsemantic_authored_probe {row}"),
            #[cfg(all(feature = "local-semantic-anonymous-install-qualification", target_os = "linux", target_arch = "x86_64"))]
            ResearchMath::AnonymousStageCopy { copy_ms, .. } => {
                let mut row = row;
                row["stage_copy_ms"] = (*copy_ms).into();
                row["stage_copy_bytes"] = (MODEL_BYTES + TOKENIZER_BYTES).into();
                println!("\nsemantic_authored_anonymous_stage_copy {row}");
            }
        }
    }

    pub(super) fn write_private(&self, name: &str, bytes: &[u8]) -> Result<(), String> {
        let mut f = File::from(
            openat(&self.output, name, OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::RUSR | Mode::WUSR)
                .map_err(|_| "research fixture output refused")?,
        );
        // Only the authored canonical decoded pixels/metadata, not model
        // vectors, source paths, or any user's material. Output stays in
        // the owner's private supervised scratch for an independent oracle.
        f.write_all(bytes).map_err(|_| "research fixture output write refused".into())
    }
}

fn refused(reason: Refusal) -> String {
    format!("authored owner refused: {reason:?}")
}
fn ms(t: Duration) -> u64 {
    t.as_millis().min(u128::from(u64::MAX)) as u64
}

fn exact_prepared(row: &RowJob, output: &ResearchSource, slot: usize) -> Result<(PreparedImage, [usize; 2]), String> {
    let input = &row.witness.0;
    let kept = input.pack.read_exact_resident(&input.resident).ok_or("exact kept read refused")?;
    let (w, h) = (kept.width as usize, kept.height as usize);
    // Only our fixed 224-square authored solid-color files. If the normal
    // pipeline produces a different canonical size, this small probe fails
    // instead of exporting unbounded output or reading another image.
    if w != 224 || h != 224 || lightcraft_preview::jpeg_dims(kept.bytes()) != Some((w, h)) {
        return Err("authored canonical dimensions refused".into());
    }
    let decoded = lightcraft_preview::decode_jpeg(kept.bytes()).ok_or("authored kept decode refused")?;
    if decoded.width != w || decoded.height != h || decoded.data.len() != w * h || decoded.data.iter().any(|p| p[3] != 255) {
        return Err("authored canonical RGB shape refused".into());
    }
    let rgb: Vec<_> = decoded.data.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
    let filename = match slot {
        0 => "red.rgb",
        1 => "blue.rgb",
        _ => return Err("unexpected authored fixture slot".into()),
    };
    output.write_private(filename, &rgb)?;
    let prepared = PreparedImage::from_rgb(w, h, &rgb).map_err(|_| "native authored preparation refused")?;
    Ok((prepared, [w, h]))
}

fn cosine(a: &[f32; DIM], b: &[f32; DIM]) -> f64 {
    let (mut dot, mut aa, mut bb) = (0.0, 0.0, 0.0);
    for (&a, &b) in a.iter().zip(b) {
        let (a, b) = (f64::from(a), f64::from(b));
        dot += a * b;
        aa += a * a;
        bb += b * b;
    }
    dot / (aa.sqrt() * bb.sqrt())
}

/// Exact receipt identity from the actual worker, captured before its Product
/// moves into collection. A second cohort member can advance the global Reads
/// epoch, so this holds row allocation identity, not a prematurely captured
/// PresenceWitness/epoch. The final normal preflight captures those globally.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub(crate) struct RootedReceipt {
    pub(crate) member: PhotoId,
    pub(crate) recipe: lightcraft_preview::Hash128,
    pub(crate) pack: std::sync::Arc<lightcraft_preview::pack::PackStore>,
    pub(crate) store: std::sync::Arc<crate::reads::Store>,
    pub(crate) resident: lightcraft_preview::pack::ResidentWitness,
    pub(crate) entry: std::sync::Arc<crate::reads::Entry>,
}
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
impl RootedReceipt {
    fn matches(&self, s: &Session) -> bool {
        s.semantic_witness(self.member).is_some_and(|now| {
            now.0.member == self.member
                && now.0.recipe == self.recipe
                && std::sync::Arc::ptr_eq(&now.0.pack, &self.pack)
                && std::sync::Arc::ptr_eq(&now.0.store, &self.store)
                && self.resident.same(&now.0.resident)
                && std::sync::Arc::ptr_eq(&now.0.entry, &self.entry)
        })
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
struct RootedMember {
    receipt: RootedReceipt,
    host: super::mount_authority::rooted_jpeg::FixtureHost,
    source: super::mount_authority::rooted_jpeg::RootedJpeg,
}

/// Test-only owner of exactly two independent rooted readers. Both are
/// armed under one selection, one original deadline, and one cancellation
/// action. Neither can be reused after final publication or owner failure.
/// A real production host still needs a continuous survey epoch observing
/// the whole cohort; this synchronous authored fixture is not that host.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub(crate) struct RootedOwner {
    scope: super::Scope,
    start: Instant,
    deadline: Instant,
    sources: Vec<RootedMember>,
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
impl RootedOwner {
    pub(crate) fn new(s: &mut Session, members: [PhotoId; 2]) -> Result<Self, String> {
        s.visible();
        s.selection = crate::Selection::new(members.to_vec(), Some(members[0]));
        let scope = super::Scope::capture_explicit(s).map_err(refused)?;
        if scope.members.len() != 2 || !members.iter().all(|id| scope.members.contains(id)) {
            return Err("rooted authored selection refused".into());
        }
        let start = Instant::now();
        Ok(Self { scope, start, deadline: start + Duration::from_secs(15), sources: Vec::new() })
    }
    pub(crate) fn new_host(&self) -> Result<super::mount_authority::rooted_jpeg::FixtureHost, String> {
        super::mount_authority::rooted_jpeg::FixtureHost::with_deadline(self.start, self.deadline)
    }
    pub(crate) fn retain(
        &mut self,
        receipt: RootedReceipt,
        host: super::mount_authority::rooted_jpeg::FixtureHost,
        source: super::mount_authority::rooted_jpeg::RootedJpeg,
    ) -> Result<(), String> {
        if !self.scope.members.contains(&receipt.member)
            || self.sources.iter().any(|member| member.receipt.member == receipt.member)
            || !host.current()
        {
            return Err("rooted authored source admission refused".into());
        }
        self.sources.push(RootedMember { receipt, host, source });
        Ok(())
    }
    fn check(&mut self, s: &Session) -> Result<(), String> {
        if Instant::now() >= self.deadline || !self.scope.same(&super::Scope::capture_explicit(s).map_err(refused)?) {
            return Err("rooted authored owner expired or selection retired".into());
        }
        if self.sources.len() != 2 {
            return Err("rooted authored cohort incomplete".into());
        }
        for member in &mut self.sources {
            if !member.host.current() || !member.receipt.matches(s) {
                return Err("rooted authored source host or exact receipt retired".into());
            }
            member.source.check_after_worker()?;
        }
        Ok(())
    }
    fn finish(&mut self, s: &Session) -> Result<(), String> {
        self.check(s)?;
        for member in self.sources.drain(..) {
            member.source.consume(&member.host)?;
        }
        Ok(())
    }
    fn retire(&mut self) {
        for member in &mut self.sources {
            member.host.retire();
        }
    }
}

/// Real native math for historical preview-only test. The staged source is
/// the reviewed runner's same-run research input, not a product installation.
struct RetainedResearchMath<'a> {
    source: &'a ResearchSource,
    members: [PhotoId; 2],
    image: Option<QualificationTower>,
    sizes: [[usize; 2]; 2],
    image_load_ms: u64,
    image_ms: [u64; 2],
    tokenizer_ms: u64,
    text_load_ms: u64,
    text_ms: u64,
}

impl super::retained_preview_search::PreviewMath for RetainedResearchMath<'_> {
    fn image(&mut self, member: PhotoId, input: &super::retained_preview_search::PreviewInput) -> Result<[f32; DIM], Refusal> {
        let slot = self.members.iter().position(|&id| id == member).ok_or(Refusal::OutsideScope)?;
        if input.size != [224, 224] {
            return Err(Refusal::NoWitness);
        }
        if self.image.is_none() {
            let start = Instant::now();
            let budget = admission().map_err(|_| Refusal::Capacity)?;
            authored_phase("image_load");
            self.image = Some(self.source.load_tower(Tower::Image, budget).map_err(|_| Refusal::BadVector)?);
            self.image_load_ms = ms(start.elapsed());
        }
        let start = Instant::now();
        let native = self.image.as_ref().ok_or(Refusal::Inactive)?;
        self.source.write_private(if slot == 0 { "red.rgb" } else { "blue.rgb" }, &input.rgb).map_err(|_| Refusal::NoWitness)?;
        self.sizes[slot] = input.size;
        authored_phase("image_inference");
        let embedding = native.image_embedding(&input.image).map_err(|_| Refusal::BadVector)?;
        self.image_ms[slot] = ms(start.elapsed());
        Ok(*embedding.values())
    }

    fn text(&mut self, query: &str) -> Result<[f32; DIM], Refusal> {
        drop(self.image.take());
        let start = Instant::now();
        authored_phase("text_prepare");
        let tokens = self.source.prepare_query(query).map_err(|_| Refusal::BadQuery)?;
        self.tokenizer_ms = ms(start.elapsed());
        let start = Instant::now();
        let budget = admission().map_err(|_| Refusal::Capacity)?;
        authored_phase("text_load");
        let text = self.source.load_tower(Tower::Text, budget).map_err(|_| Refusal::BadVector)?;
        self.text_load_ms = ms(start.elapsed());
        let start = Instant::now();
        authored_phase("text_inference");
        let value = text.text_embedding(&tokens).map_err(|_| Refusal::BadVector)?;
        self.text_ms = ms(start.elapsed());
        Ok(*value.values())
    }
}

impl Session {
    /// Separate report marker. Never asserted to be original-source rank.
    pub(crate) fn semantic_test_retained_preview_retrieval(&self, members: [PhotoId; 2], source: ResearchSource) -> Result<(), String> {
        use super::retained_preview_search::{DISPLAY_SCOPE, rank_previews};
        let mut math = RetainedResearchMath {
            source: &source,
            members,
            image: None,
            sizes: [[0; 2]; 2],
            image_load_ms: 0,
            image_ms: [0; 2],
            tokenizer_ms: 0,
            text_load_ms: 0,
            text_ms: 0,
        };
        let cancelled = std::sync::atomic::AtomicBool::new(false);
        let start = Instant::now();
        authored_phase("retained_rank");
        let answer = rank_previews(self, true, QUERY, &cancelled, &mut math).map_err(refused)?;
        assert_eq!(answer.display_scope, DISPLAY_SCOPE);
        assert_eq!(answer.eligible, 2);
        assert_eq!(answer.hits.len(), 2);
        let mut scores = [0.; 2];
        let mut rank_slots = [0usize; 2];
        for (slot, (id, score)) in answer.hits.into_iter().enumerate() {
            let idx = members.iter().position(|&member| member == id).ok_or("preview result outside selection")?;
            rank_slots[slot] = idx;
            scores[idx] = score;
        }
        authored_phase("publish_scalar");
        source.write_private("sizes.json", &serde_json::to_vec(&math.sizes).map_err(|_| "preview sizes refused")?)?;
        let elapsed_ms = ms(start.elapsed());
        if elapsed_ms >= 15_000 {
            return Err("preview search deadline refused".into());
        }
        println!(
            "\nsemantic_retained_preview_probe {}",
            serde_json::json!({
                "schema": 1, "eligible": 2, "covered": 2, "unsearchable": 0,
                "rank_slots": rank_slots, "scores": scores, "initial_ms": 15_000,
                "elapsed_ms": elapsed_ms, "remaining_ms": 15_000 - elapsed_ms,
                "image_load_ms": math.image_load_ms, "image_ms": math.image_ms,
                "tokenizer_ms": math.tokenizer_ms, "text_load_ms": math.text_load_ms, "text_ms": math.text_ms,
                "preview_only": true, "original_availability_verified": false
            })
        );
        Ok(())
    }

    pub(crate) fn semantic_test_real_authored_retrieval(&mut self, members: [PhotoId; 2], source: ResearchSource) -> Result<(), String> {
        self.visible();
        self.selection = crate::Selection::new(members.to_vec(), Some(members[0]));
        let start = Instant::now();
        let result = self.real_authored_retrieval(members, source, start, start + Duration::from_secs(15), |_, _| Ok(()));
        self.semantic_withdraw();
        result
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    pub(crate) fn semantic_test_rooted_authored_retrieval(
        &mut self,
        members: [PhotoId; 2],
        source: ResearchSource,
        mut owner: RootedOwner,
    ) -> Result<(), String> {
        let result = self.real_authored_retrieval(members, source, owner.start, owner.deadline, |session, publish| {
            if publish { owner.finish(session) } else { owner.check(session) }
        });
        // Every failure/exit retires both hosts, and the unpublished rank.
        owner.retire();
        self.semantic_withdraw();
        result
    }

    /// Model-free regression of the same final publication guard. The real
    /// workers have supplied both exact joint receipts; dummy vectors are
    /// used only to reach the ordinary rank owner without model bytes.
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    pub(crate) fn semantic_test_rooted_owner_retirement(&mut self, members: [PhotoId; 2], mut owner: RootedOwner) -> Result<(), String> {
        owner.check(self)?;
        let mut ready = ExplicitPreflight::prepare(self, true, QUERY, 2).map_err(refused)?;
        ready.deadline = ready.deadline.min(owner.deadline);
        self.semantic.begin_explicit(ModelSpace::new(2).ok_or("demo model width")?, ready).map_err(refused)?;
        for (member, vector) in members.into_iter().zip([[1., 0.], [0., 1.]]) {
            let row = self.semantic_issue(member).map_err(refused)?;
            self.semantic_offer(row, &vector).map_err(refused)?;
        }
        let ticket = self.semantic_issue_query(2).map_err(refused)?;
        self.semantic_rank(ticket, &[1., 0.]).map_err(refused)?;
        assert_eq!(self.semantic_answer().map_err(refused)?.hits.len(), 2);
        // Retire after rank, before publishing; the existing dormant rank
        // alone remains readable until this wrapper explicitly withdraws it.
        owner.sources[0].host.retire();
        assert!(owner.sources[1].host.current());
        assert!(owner.finish(self).is_err(), "one retired rooted member published a rank");
        owner.retire();
        self.semantic_withdraw();
        assert_eq!(self.semantic_answer().err(), Some(Refusal::Inactive));
        Ok(())
    }

    fn real_authored_retrieval(
        &mut self,
        members: [PhotoId; 2],
        source: ResearchSource,
        start: Instant,
        original_deadline: Instant,
        mut rooted_gate: impl FnMut(&Session, bool) -> Result<(), String>,
    ) -> Result<(), String> {
        rooted_gate(self, false)?;
        let mut ready = ExplicitPreflight::prepare(self, true, QUERY, 2).map_err(refused)?;
        ready.deadline = ready.deadline.min(original_deadline);
        let deadline = ready.deadline;
        let initial_ms = ms(deadline.saturating_duration_since(start));
        self.semantic.begin_explicit(ModelSpace::new(DIM).ok_or("native model width refused")?, ready).map_err(refused)?;
        self.semantic_current_rows().map_err(refused)?;
        rooted_gate(self, false)?;
        let budget = admission()?;
        self.semantic_current_rows().map_err(refused)?;
        rooted_gate(self, false)?;
        let mut values = [[0.0f32; DIM]; 2];
        let mut sizes = [[0usize; 2]; 2];
        let mut image_ms = [0u64; 2];
        let image_load_start = Instant::now();
        let model = source.load_tower(Tower::Image, budget).map_err(|_| "authored image model load refused")?;
        let image_load_ms = ms(image_load_start.elapsed());
        for (slot, member) in members.into_iter().enumerate() {
            let row = self.semantic_issue(member).map_err(refused)?;
            let connected = Instant::now();
            let (prepared, size) = exact_prepared(&row, &source, slot)?;
            self.semantic_current_rows().map_err(refused)?;
            rooted_gate(self, false)?;
            let embedding = model.image_embedding(&prepared).map_err(|_| "authored image inference refused")?;
            sizes[slot] = size;
            values[slot] = *embedding.values();
            rooted_gate(self, false)?;
            self.semantic_offer(row, embedding.values()).map_err(refused)?;
            image_ms[slot] = ms(connected.elapsed());
        }
        drop(model);
        self.semantic_current_rows().map_err(refused)?;
        rooted_gate(self, false)?;
        let budget = admission()?;
        let ticket = self.semantic_issue_query(2).map_err(refused)?;
        // Text input originates only in this test's immutable preflight.
        let query = self
            .semantic
            .active
            .as_ref()
            .and_then(|active| active.explicit.as_ref())
            .map(|ready| ready.query.as_str())
            .ok_or("research query retired")?;
        let tokenizer_start = Instant::now();
        let tokens = source.prepare_query(query).map_err(|_| "authored tokenizer or tokenization refused")?;
        let tokenizer_ms = ms(tokenizer_start.elapsed());
        self.semantic_current_rows().map_err(refused)?;
        rooted_gate(self, false)?;
        let text_load_start = Instant::now();
        let model = source.load_tower(Tower::Text, budget).map_err(|_| "authored text model load refused")?;
        let text_load_ms = ms(text_load_start.elapsed());
        self.semantic_current_rows().map_err(refused)?;
        rooted_gate(self, false)?;
        let text_start = Instant::now();
        let embedding = model.text_embedding(&tokens).map_err(|_| "authored text inference refused")?;
        drop(model);
        let text_ms = ms(text_start.elapsed());
        // Owner independently normalizes and ranks the actual model rows.
        // This direct scalar cosine is an arithmetic cross-check; Python
        // independently evaluates the same authored canonical RGB bytes.
        let scores = values.map(|row| cosine(&row, embedding.values()));
        // The runner separately owns this small private canonical metadata;
        // write before the owner's final revalidation, not after publishing.
        let metadata = serde_json::to_vec(&sizes).map_err(|_| "authored metadata refused")?;
        source.write_private("sizes.json", &metadata)?;
        rooted_gate(self, false)?;
        self.semantic_rank(ticket, embedding.values()).map_err(refused)?;
        let answer = self.semantic_answer().map_err(refused)?;
        if (answer.eligible, answer.covered, answer.unsearchable, answer.hits.len()) != (2, 2, 0, 2) {
            return Err("authored cohort coverage refused".into());
        }
        let mut expected = [0usize, 1];
        expected.sort_by(|&a, &b| scores[b].total_cmp(&scores[a]).then_with(|| members[a].cmp(&members[b])));
        for (hit, index) in answer.hits.iter().zip(expected) {
            if hit.member != members[index] || (hit.score - scores[index]).abs() > 1e-9 {
                return Err("authored owner ranking mismatch".into());
            }
        }
        // Consume the still-live rooted sources only after the exact rank
        // and coverage are validated. No scalar report before this gate.
        rooted_gate(self, true)?;
        let elapsed_ms = ms(start.elapsed());
        let remaining_ms = ms(deadline.saturating_duration_since(Instant::now()));
        if remaining_ms == 0 || elapsed_ms >= initial_ms {
            return Err("authored owner missed original presence expiry".into());
        }
        // Bounded measured result only. No source paths, vectors or text.
        source.emit_report(serde_json::json!({
            "schema": 1, "eligible": 2, "covered": 2, "unsearchable": 0,
            "rank_slots": expected, "scores": scores, "initial_ms": initial_ms, "elapsed_ms": elapsed_ms,
            "remaining_ms": remaining_ms, "image_load_ms": image_load_ms, "image_ms": image_ms,
            "tokenizer_ms": tokenizer_ms, "text_load_ms": text_load_ms, "text_ms": text_ms
        }));
        Ok(())
    }
}

/// Exercise this exact copy/reader route on the supported runner's owned
/// scratch before acquiring any model, inside the existing rooted preflight.
#[cfg(all(feature = "local-semantic-anonymous-install-qualification", target_os = "linux", target_arch = "x86_64"))]
pub(crate) fn anonymous_stage_copy_preflight(dir: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).map_err(|_| "private anonymous fixture directory")?;
    let root = private_dir(File::from(open(dir, dir_flags(), Mode::empty()).map_err(|_| "private anonymous fixture open refused")?))?;
    anonymous_stage_copy::require_disk(&root, MODEL_BYTES + TOKENIZER_BYTES)?;
    let deadline = Instant::now() + anonymous_stage_copy::COPY_TIME;
    let asset = anonymous_stage_copy::copy_asset(&root, 9, &[0u8; 9][..], deadline)?;
    AnonymousQualificationWeights::from_opened_fixture(asset, DESCRIPTOR.revision).map_err(|_| "anonymous preflight typed input refused")?;
    assert!(anonymous_stage_copy::copy_asset(&root, 9, &[0u8; 8][..], deadline).is_err());
    assert!(anonymous_stage_copy::copy_asset(&root, 9, &[0u8; 10][..], deadline).is_err());
    assert!(names(&root)?.is_empty());
    Ok(())
}

/// Mechanical source tests are not installed/provider authentication. Tiny
/// dummy data only; no downloaded weights, consent env or model loading.
#[test]
fn authored_source_open_refuses_shared_link_symlink_and_wrong_size() -> Result<(), String> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, symlink};
    let dir = crate::tests_xmp::temp_dir("semantic-authored-source-refusals");
    let private = dir.join("owned");
    std::fs::DirBuilder::new().mode(0o700).create(&private).map_err(|_| "dummy private dir refused")?;
    let outcome = (|| {
        let root = private_dir(File::from(open(&private, dir_flags(), Mode::empty()).map_err(|_| "dummy directory open refused")?))?;
        let regular = private.join("data");
        // Model bytes are not used in this test: a three-byte synthetic file.
        std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&regular)
            .and_then(|mut f| f.write_all(b"abc"))
            .map_err(|_| "dummy file refused")?;
        assert!(opened_child(&root, "data", 3).is_ok());
        assert!(opened_child(&root, "data", 4).is_err());
        symlink(&regular, private.join("alias")).map_err(|_| "dummy symlink refused")?;
        assert!(opened_child(&root, "alias", 3).is_err());
        std::fs::hard_link(&regular, private.join("linked")).map_err(|_| "dummy hardlink refused")?;
        assert!(opened_child(&root, "data", 3).is_err());
        assert!(opened_child(&root, "linked", 3).is_err());
        Ok(())
    })();
    std::fs::remove_dir_all(dir).map_err(|_| "dummy cleanup refused")?;
    outcome
}
