//! Explicit, ignored, authored-fixture research only. This module must not
//! occur in ordinary desktop/CLI builds. The supervisor owns pinned source
//! acquisition and offline staging; a local path/env does not authenticate
//! model bytes. Nothing here constructs ApprovedInstalledSource or enables
//! an installed provider, host worker, or catalog-wide search.
use super::{ExplicitPreflight, ModelSpace, Refusal, RowJob, Session, provider};
use lightcraft_catalog::PhotoId;
use lightcraft_semantic::{DESCRIPTOR, DIM, PreparedImage, QualificationTokenizer, QualificationTower, Tower};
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

fn admission() -> Result<u64, String> {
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

pub(crate) struct ResearchSource {
    weights: File,
    tokenizer: Vec<u8>,
    output: File,
}

impl ResearchSource {
    pub(crate) fn open_from_supervised_stage() -> Result<Self, String> {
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
        let value = std::env::var_os("TESTSTRIP_SEMANTIC_AUTHORED_WORK").ok_or("supervised research path required")?;
        let path = Path::new(&value);
        let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).ok_or("research parent required")?;
        let name = path.file_name().ok_or("research root required")?;
        let parent = File::from(
            open(parent, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty()).map_err(|_| "research parent open refused")?,
        );
        let work = private_dir(File::from(openat(&parent, name, dir_flags(), Mode::empty()).map_err(|_| "research root open refused")?))?;
        let source = private_dir(File::from(openat(&work, "source", dir_flags(), Mode::empty()).map_err(|_| "research source directory refused")?))?;
        let output = private_dir(File::from(
            openat(&work, "authored-probe-pixels", dir_flags(), Mode::empty()).map_err(|_| "research output directory refused")?,
        ))?;
        let mut expected = FILES.map(str::to_owned).to_vec();
        expected.sort_unstable();
        if names(&source)? != expected || !names(&output)?.is_empty() {
            return Err("research staged inventory refused".into());
        }
        // Retain the owned read-only file across both sequential tower
        // loads. No reopening model path or writing source. Tokenizer read
        // is bounded and completed before the presence-limited request.
        let weights = opened_child(&source, "model.safetensors", MODEL_BYTES)?;
        let tokenizer_file = opened_child(&source, "tokenizer.json", TOKENIZER_BYTES)?;
        let mut tokenizer = Vec::new();
        tokenizer_file.take(TOKENIZER_BYTES + 1).read_to_end(&mut tokenizer).map_err(|_| "research tokenizer read refused")?;
        if tokenizer.len() as u64 != TOKENIZER_BYTES {
            return Err("research tokenizer length refused".into());
        }
        Ok(Self { weights, tokenizer, output })
    }

    fn write_private(&self, name: &str, bytes: &[u8]) -> Result<(), String> {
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

impl Session {
    pub(crate) fn semantic_test_real_authored_retrieval(&mut self, members: [PhotoId; 2], source: ResearchSource) -> Result<(), String> {
        let result = self.real_authored_retrieval(members, source);
        self.semantic_withdraw();
        result
    }

    fn real_authored_retrieval(&mut self, members: [PhotoId; 2], source: ResearchSource) -> Result<(), String> {
        self.visible();
        self.selection = crate::Selection::new(members.to_vec(), Some(members[0]));
        let start = Instant::now();
        let ready = ExplicitPreflight::prepare(self, true, QUERY, 2).map_err(refused)?;
        let deadline = ready.deadline;
        let initial_ms = ms(deadline.saturating_duration_since(start));
        self.semantic.begin_explicit(ModelSpace::new(DIM).ok_or("native model width refused")?, ready).map_err(refused)?;
        self.semantic_current_rows().map_err(refused)?;
        let budget = admission()?;
        self.semantic_current_rows().map_err(refused)?;
        let mut values = [[0.0f32; DIM]; 2];
        let mut sizes = [[0usize; 2]; 2];
        let mut image_ms = [0u64; 2];
        let image_load_start = Instant::now();
        let model = QualificationTower::load_from_opened_file(
            source.weights.try_clone().map_err(|_| "research retained model clone refused")?,
            DESCRIPTOR.revision,
            Tower::Image,
            budget,
        )
        .map_err(|_| "authored image model load refused")?;
        let image_load_ms = ms(image_load_start.elapsed());
        for (slot, member) in members.into_iter().enumerate() {
            let row = self.semantic_issue(member).map_err(refused)?;
            let connected = Instant::now();
            let (prepared, size) = exact_prepared(&row, &source, slot)?;
            self.semantic_current_rows().map_err(refused)?;
            let embedding = model.image_embedding(&prepared).map_err(|_| "authored image inference refused")?;
            sizes[slot] = size;
            values[slot] = *embedding.values();
            self.semantic_offer(row, embedding.values()).map_err(refused)?;
            image_ms[slot] = ms(connected.elapsed());
        }
        drop(model);
        self.semantic_current_rows().map_err(refused)?;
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
        let tokenizer =
            QualificationTokenizer::from_approved_json(&source.tokenizer, DESCRIPTOR.revision).map_err(|_| "authored tokenizer refused")?;
        let tokens = tokenizer.prepare(query).map_err(|_| "authored tokenization refused")?;
        drop(tokenizer);
        let tokenizer_ms = ms(tokenizer_start.elapsed());
        self.semantic_current_rows().map_err(refused)?;
        let text_load_start = Instant::now();
        let model = QualificationTower::load_from_opened_file(
            source.weights.try_clone().map_err(|_| "research retained model clone refused")?,
            DESCRIPTOR.revision,
            Tower::Text,
            budget,
        )
        .map_err(|_| "authored text model load refused")?;
        let text_load_ms = ms(text_load_start.elapsed());
        self.semantic_current_rows().map_err(refused)?;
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
        let elapsed_ms = ms(start.elapsed());
        let remaining_ms = ms(deadline.saturating_duration_since(Instant::now()));
        if remaining_ms == 0 || elapsed_ms >= initial_ms {
            return Err("authored owner missed original presence expiry".into());
        }
        // Bounded measured result only. No source paths, vectors or text.
        println!(
            "\nsemantic_authored_probe {}",
            serde_json::json!({
                "schema": 1, "eligible": 2, "covered": 2, "unsearchable": 0,
                "rank_slots": expected, "scores": scores, "initial_ms": initial_ms, "elapsed_ms": elapsed_ms,
                "remaining_ms": remaining_ms, "image_load_ms": image_load_ms, "image_ms": image_ms,
                "tokenizer_ms": tokenizer_ms, "text_load_ms": text_load_ms, "text_ms": text_ms
            })
        );
        Ok(())
    }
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
