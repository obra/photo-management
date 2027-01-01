use super::{CULL_EDGE, CullPicture, Quality, THUMB_EDGE, cache_key};
use crate::aesthetic_service::{Attempt, Interest};
use crate::aesthetic_work::CanonicalEvidence;
use crate::media::{PreviewLoader, RenderJob, SourceRef, fit_for_display};
use crate::reads::{Entry, FaceBox, Faces, Store};
use lightcraft_catalog::{PhotoId, Source as Origin};
use lightcraft_faces::yunet::{Detector, Face, Options};
use lightcraft_preview::{
    Hash128, decode_jpeg, encode_jpeg,
    pack::{Class, Kind, PackStore, ResidentWitness},
};
use lightcraft_raster::Rgba8;
use lightcraft_reads::{FaceIn, Frame, Input, Rect, Source};
use std::io::Read;
use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub(super) struct Job {
    pub id: PhotoId,
    pub key: Hash128,
    pub retired: Arc<AtomicBool>,
    pub target: usize,
    pub thumb_only: bool,
    pub fresh_aesthetic: bool,
    pub original_edge: usize,
    pub class: Class,
    pub origin: Origin,
    pub expected_size: u64,
    pub modified: Option<i64>,
    pub jpeg: bool,
    pub embedded: Option<(String, PreviewLoader)>,
    pub render: Option<RenderJob>,
    pub old: Vec<(Arc<lightcraft_preview::PreviewCache>, Hash128)>,
    pub detector: Option<Arc<Detector>>,
    pub detected: Option<Vec<Face>>,
    pub focus: Option<Rect>,
    pub bias: Option<i8>,
    pub store: Arc<Store>,
    pub pack: Option<Arc<PackStore>>,
    pub keep_cull: bool,
    pub aesthetic: Option<Interest>,
}

pub(super) struct Product {
    pub picture: CullPicture,
    pub thumb: Arc<Rgba8>,
    pub frame: Option<Arc<Frame>>,
    pub error: Option<String>,
    pub decoded: bool,
    pub aesthetic: Option<Attempt>,
    pub(super) semantic_pair: Option<SemanticPair>,
}

/// Ephemeral joint worker receipt: exact successful write identities, not
/// inferred from matching dimensions or a reopened cache. Only this worker
/// creates production receipts.
pub(super) struct SemanticPair {
    member: PhotoId,
    recipe: Hash128,
    pack: Arc<PackStore>,
    store: Arc<Store>,
    resident: ResidentWitness,
    entry: Arc<Entry>,
}
impl SemanticPair {
    pub(super) fn current(&self, member: PhotoId, recipe: Hash128, pack: &Arc<PackStore>, store: &Arc<Store>) -> bool {
        self.member == member
            && self.recipe == recipe
            && Arc::ptr_eq(&self.pack, pack)
            && Arc::ptr_eq(&self.store, store)
            && pack.resident_witness(Kind::Cull, cache_key(recipe, Kind::Cull)).is_some_and(|r| self.resident.same(&r))
            && store.get(member, recipe).is_some_and(|entry| Arc::ptr_eq(&self.entry, &entry))
    }

    pub(super) fn matches(&self, resident: &ResidentWitness, entry: &Arc<Entry>) -> bool {
        self.resident.same(resident) && Arc::ptr_eq(&self.entry, entry)
    }
}

const MAX_JPEG_BYTES: u64 = 128 << 20;

fn file_stamp(path: &str) -> Option<(u64, Option<i64>)> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).and_then(|t| i64::try_from(t.as_millis()).ok());
    Some((meta.len(), modified))
}

fn decode_file(path: &str, edge: usize) -> Option<Rgba8> {
    let mut file = crate::read_file::open_regular(path).ok()?;
    let len = file.metadata().ok()?.len();
    if len > MAX_JPEG_BYTES {
        return None;
    }
    let gate = crate::memory::work_gate();
    let _permit = gate.acquire((len as usize).saturating_mul(3).saturating_add(64 << 20));
    let mut bytes = Vec::with_capacity(len as usize);
    file.by_ref().take(MAX_JPEG_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 != len {
        return None;
    }
    let edge = edge.min(u32::MAX as usize) as u32;
    if let Ok(Some((img, orientation))) = lightcraft_codecs::decode_jpeg_srgb8_fit(&bytes, edge, edge) {
        return Some(img.oriented(lightcraft_geom::Orientation::from_exif(orientation)));
    }
    let d = lightcraft_codecs::decode(&bytes, lightcraft_codecs::DecodeOptions::fit(edge, edge)).ok()?;
    Some(d.to_srgb8().oriented(lightcraft_geom::Orientation::from_exif(d.orientation)))
}

fn read_pack(pack: &PackStore, kind: Kind, key: Hash128) -> Option<Rgba8> {
    let picture = pack.get(kind, key)?;
    let img = decode_jpeg(picture.bytes())?;
    (img.width == picture.width as usize && img.height == picture.height as usize).then_some(img)
}

fn put_pack_bytes(pack: &PackStore, kind: Kind, key: Hash128, size: (u32, u32), bytes: &[u8], class: Class) -> Result<(), String> {
    // Insert below Run, then promote. PackStore permits eviction of equal classes on put;
    // no new run picture may make an already pinned run picture go away.
    let insert = if class == Class::Run { Class::Keep } else { class };
    pack.put(kind, key, size, bytes, insert).map_err(|e| e.to_string())?;
    if class == Class::Run {
        pack.set_class(kind, &[key], Class::Run);
    }
    Ok(())
}
fn write_pack(pack: &PackStore, kind: Kind, key: Hash128, image: &Rgba8, class: Class) -> Result<(), String> {
    let bytes = encode_jpeg(image).ok_or_else(|| "preview could not be encoded".to_owned())?;
    put_pack_bytes(pack, kind, key, (image.width as u32, image.height as u32), &bytes, class)
}

pub(super) fn picture_quality(edge: usize, native: usize, source: Source) -> Quality {
    if source == Source::Unknown {
        Quality::StandIn
    } else if native > 0 && edge >= native && source != Source::Preview {
        Quality::Full
    } else if (edge >= THUMB_EDGE && edge >= if native == 0 { 1600 } else { native.min(1600) }) || (native > 0 && edge >= native) {
        Quality::Decision
    } else {
        Quality::StandIn
    }
}

/// Prepare a kept canonical frame without a file path, render job, or fallback.
pub(super) fn prepare_pack_only(
    interest: Interest,
    pack: &PackStore,
    key: Hash128,
    source: Source,
    original_edge: usize,
    dimensions: [usize; 2],
) -> Attempt {
    let edge = dimensions[0].max(dimensions[1]);
    let quality = picture_quality(edge, original_edge, source);
    if quality == Quality::StandIn || dimensions.into_iter().any(|d| d == 0 || d > CULL_EDGE) {
        return interest.unavailable();
    }
    let Some(kept) = pack.get(Kind::Cull, key) else { return interest.unavailable() };
    // Refuse invalid or inconsistent cache dimensions before actual JPEG decode.
    // This is the already-existing derived pack, not a read of any original.
    if [kept.width as usize, kept.height as usize] != dimensions
        || kept.bytes().len() > 32 << 20
        || lightcraft_preview::jpeg_dims(kept.bytes()) != Some((dimensions[0], dimensions[1]))
    {
        return interest.unavailable();
    }
    let Some(image) = decode_jpeg(kept.bytes()) else { return interest.unavailable() };
    if [image.width, image.height] != dimensions {
        return interest.unavailable();
    }
    interest.prepare(&image, source, quality, Some(CanonicalEvidence::KeptPack))
}

// A successful generic media render can be a Smart Preview fallback. A
// live file stat is not evidence that its decoder supplied these pixels.
// Loaded sources do not appear in RenderResult.loaded, so retain that exact
// source's proxy flag before the job consumes it. Otherwise use the decoder
// witness returned by this render, never the proposed file path.
fn render_for_survey(job: RenderJob) -> Result<(Rgba8, Source), String> {
    let (loaded_original, known_proxy) = match &job.source {
        SourceRef::Loaded(source) => (!source.from_proxy, source.from_proxy),
        SourceRef::Fit { from, .. } => (false, from.from_proxy),
        SourceRef::Smart { .. } => (false, true),
        _ => (false, false),
    };
    let result = job.run();
    let canonical = !known_proxy && result.quick.is_none() && result.loaded.as_ref().map_or(loaded_original, |loaded| !loaded.from_proxy);
    let source = if canonical { Source::Render } else { Source::Unknown };
    result.rendered.map(|rendered| (rendered.image, source))
}

fn choose_image(job: &mut Job) -> Result<(Rgba8, Source, bool), String> {
    let target = job.target.max(CULL_EDGE);
    // The store's cull preview is keyed by the exact source/settings. No original read.
    if target <= CULL_EDGE
        && let (Some(pack), Some(entry)) = (&job.pack, job.store.get(job.id, job.key))
        && let Some(img) = read_pack(pack, Kind::Cull, cache_key(job.key, Kind::Cull))
    {
        return Ok((img, entry.source, false));
    }
    // Never download a cloud placeholder for an automatic scan.
    let path = if let Origin::File { path } = &job.origin { Some(path.as_str()) } else { None };
    let mut before = None;
    if let Some(path) = path {
        if crate::cloud_files::path_is_placeholder(Path::new(path)) {
            return Err("original is online only".into());
        }
        let stat = file_stamp(path).ok_or_else(|| "original is unavailable".to_owned())?;
        if job.expected_size > 0 && stat.0 != job.expected_size || job.modified.is_some() && stat.1 != job.modified {
            return Err("the original changed; reload it before reading".into());
        }
        before = Some(stat);
    }
    if job.retired.load(Ordering::Acquire) {
        return Err("survey request retired".into());
    }
    let mut embedded_fallback = None;
    let direct = if let (true, Some(path)) = (job.jpeg, path) { decode_file(path, target).map(|img| (img, Source::File)) } else { None };
    let direct = direct.or_else(|| {
        if job.retired.load(Ordering::Acquire) {
            return None;
        }
        let (path, loader) = job.embedded.as_ref()?;
        let img = loader(path, target)?;
        if img.width.max(img.height)
            >= target.min(if job.original_edge == 0 { target } else { job.original_edge }).min(if target > CULL_EDGE { target } else { 1600 })
        {
            Some((img, Source::Preview))
        } else {
            embedded_fallback = Some(img);
            None
        }
    });
    let (image, source) = if let Some(direct) = direct {
        direct
    } else if job.retired.load(Ordering::Acquire) {
        return Err("survey request retired".into());
    } else if let Some(job) = job.render.take() {
        match render_for_survey(job) {
            Ok(result) => result,
            Err(err) => match embedded_fallback {
                Some(img) => (img, Source::Preview),
                None => return Err(err),
            },
        }
    } else {
        (embedded_fallback.ok_or_else(|| "no picture is available".to_owned())?, Source::Preview)
    };
    if let (Some(path), Some(before)) = (path, before)
        && file_stamp(path) != Some(before)
    {
        return Err("the original changed while being read".into());
    }
    Ok((image, source, true))
}

fn measure_picture(job: &Job, img: &Rgba8, source: Source) -> (Arc<Frame>, Entry) {
    let rgb: Vec<u8> = img.data.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
    let detection = job
        .detected
        .clone()
        .map(Ok)
        .or_else(|| job.detector.as_ref().map(|d| d.detect(&rgb, img.width, img.height, &Options { score: 0.5, ..Options::default() })));
    let (status, boxes) = match detection {
        Some(result) => match result {
            Ok(f) => (
                Faces::Analyzed,
                f.into_iter().map(|f| FaceBox { rect: [f.x0, f.y0, f.x1, f.y1], landmarks: f.landmarks, score: f.score }).collect::<Vec<_>>(),
            ),
            Err(_) => (Faces::Failed, vec![]),
        },
        None => (Faces::NotAnalyzed, vec![]),
    };
    let faces = boxes
        .iter()
        .filter(|f| f.score >= crate::faces_worker::REGION_SCORE)
        .map(|f| FaceIn { rect: Rect::new(f.rect[0], f.rect[1], f.rect[2], f.rect[3]), landmarks: Some(f.landmarks), who: None })
        .collect::<Vec<_>>();
    let frame = Arc::new(lightcraft_reads::measure(&Input {
        rgb: &rgb,
        width: img.width,
        height: img.height,
        faces: &faces,
        focus_point: job.focus,
        source,
        bias_thirds: job.bias,
    }));
    let entry = Entry { key: job.key, source, faces: status, boxes, summary: frame.summary().clone() };
    (frame, entry)
}

/// Publish ordinary Reads as before; only the eligible new canonical pair
/// needs the writer's joint receipt. A withheld receipt is not a write failure.
fn commit_read(job: &Job, entry: Entry, written_cull: Option<ResidentWitness>, fresh: bool, error: &mut Option<String>) -> Option<SemanticPair> {
    let Some((pack, resident)) = job.pack.as_ref().zip(written_cull).filter(|_| fresh && error.is_none() && entry.source != Source::Unknown) else {
        if let Err(e) = job.store.put(job.id, entry) {
            *error = Some(e.to_string());
        }
        return None;
    };
    let entry = match job.store.put_with_receipt(job.id, entry) {
        Ok(Some(entry)) => entry,
        Ok(None) => return None,
        Err(e) => {
            *error = Some(e.to_string());
            return None;
        }
    };
    let pair = SemanticPair { member: job.id, recipe: job.key, pack: pack.clone(), store: job.store.clone(), resident, entry };
    (!job.retired.load(Ordering::Acquire) && pair.current(job.id, job.key, pack, &job.store)).then_some(pair)
}

fn prepare_aesthetic(job: &mut Job, cull: &Rgba8, source: Source, quality: Quality, evidence: Option<CanonicalEvidence>) -> Option<Attempt> {
    let interest = job.aesthetic.take()?;
    let canonical_quality = picture_quality(cull.width.max(cull.height), job.original_edge, source);
    let evidence = if job.target == CULL_EDGE && quality != Quality::StandIn { evidence } else { None };
    Some(interest.prepare(cull, source, canonical_quality, evidence))
}

/// Fresh original pixels for an accepted, paused Stage only. This type has
/// no Store, PackStore, detector, aesthetic interest, or publication path.
pub(super) struct StageDisplayJob {
    pub retired: Arc<AtomicBool>,
    pub cancelled: Arc<AtomicBool>,
    pub path: String,
    pub expected_size: u64,
    pub modified: Option<i64>,
    pub original_edge: usize,
    pub jpeg: bool,
    pub render: Option<RenderJob>,
}

pub(super) fn stage_display(job: StageDisplayJob) -> Option<CullPicture> {
    crate::memory::in_background(|| {
        let current = || !job.retired.load(Ordering::Acquire) && !job.cancelled.load(Ordering::Acquire);
        if !current() || crate::cloud_files::path_is_placeholder(Path::new(&job.path)) {
            return None;
        }
        let before = file_stamp(&job.path)?;
        if (job.expected_size > 0 && before.0 != job.expected_size) || (job.modified.is_some() && before.1 != job.modified) {
            return None;
        }
        let direct = job.jpeg.then(|| decode_file(&job.path, CULL_EDGE)).flatten().map(|image| (image, Source::File));
        let (image, source) = if let Some(direct) = direct {
            direct
        } else {
            if !current() {
                return None;
            }
            render_for_survey(job.render?).ok()?
        };
        if !current()
            || file_stamp(&job.path) != Some(before)
            || crate::cloud_files::path_is_placeholder(Path::new(&job.path))
            || !matches!(source, Source::File | Source::Render)
            || image.width == 0
            || image.height == 0
            || image.width.max(image.height) > CULL_EDGE
            || image.data.is_empty()
        {
            return None;
        }
        let quality = picture_quality(image.width.max(image.height), job.original_edge, source);
        if quality == Quality::StandIn {
            return None;
        }
        // Same in-memory canonical round trip as ordinary first Cull pixels,
        // but no derived store, cache or technical product is published.
        let work = crate::memory::work_gate();
        let _permit = work.acquire(image.data.len().saturating_mul(28).saturating_add(96 << 20));
        let bytes = encode_jpeg(&image)?;
        let canonical = decode_jpeg(&bytes)?;
        if (canonical.width, canonical.height) != (image.width, image.height) || !current() {
            return None;
        }
        Some(CullPicture { image: Arc::new(canonical), quality, source, stamp: Hash128(0) })
    })
}

pub(super) fn run(mut job: Job) -> Result<Product, String> {
    crate::memory::in_background(|| {
        if job.retired.load(Ordering::Acquire) {
            return Err("survey library closed".into());
        }
        if job.thumb_only {
            let thumb =
                job.pack.as_ref().and_then(|p| read_pack(p, Kind::Thumb, cache_key(job.key, Kind::Thumb))).or_else(|| {
                    job.old.iter().find_map(|(cache, k)| cache.get_read_only(*k)).map(|img| fit_for_display(&img, THUMB_EDGE, THUMB_EDGE))
                });
            if let Some(thumb) = thumb {
                let thumb = Arc::new(thumb);
                return Ok(Product {
                    picture: CullPicture {
                        image: thumb.clone(),
                        quality: Quality::StandIn,
                        source: Source::Unknown,
                        stamp: super::presentation_stamp(job.key, Quality::StandIn),
                    },
                    thumb,
                    frame: None,
                    error: None,
                    decoded: false,
                    aesthetic: None,
                    semantic_pair: None,
                });
            }
        }
        let mut unavailable = None;
        let (image, source, decoded) = match choose_image(&mut job) {
            Ok((image, Source::Unknown, decoded)) => {
                // Still provide the rendered stand-in. No canonical Reads,
                // Cull receipt or score; ordinary retry cooldown prevents a
                // repeatedly failing original decoder from spinning in Review.
                unavailable = Some("canonical render unavailable; displaying stand-in".to_owned());
                (image, Source::Unknown, decoded)
            }
            Ok(p) => p,
            Err(e) => {
                let kept = job.pack.as_ref().and_then(|pack| {
                    read_pack(pack, Kind::Cull, cache_key(job.key, Kind::Cull))
                        .or_else(|| read_pack(pack, Kind::Thumb, cache_key(job.key, Kind::Thumb)))
                });
                if let Some(thumb) = kept {
                    unavailable = Some(e);
                    (thumb, Source::Unknown, false)
                } else if let Some(old) = job.old.iter().find_map(|(cache, k)| cache.get_read_only(*k)) {
                    unavailable = Some(e);
                    (fit_for_display(&old, THUMB_EDGE, THUMB_EDGE), Source::Unknown, false)
                } else {
                    return Err(e);
                }
            }
        };
        if job.retired.load(Ordering::Acquire) {
            return Err("survey library closed".into());
        }
        if image.width == 0 || image.height == 0 || image.data.is_empty() {
            return Err("no picture pixels".into());
        }
        let gate = crate::memory::work_gate();
        let _permit = gate.acquire(image.data.len().saturating_mul(28).saturating_add(96 << 20));
        let quality = picture_quality(image.width.max(image.height), job.original_edge, source);
        let mut cull = if image.width.max(image.height) > CULL_EDGE { fit_for_display(&image, CULL_EDGE, CULL_EDGE) } else { image.clone() };
        let mut measured_source = source;
        let existing = job.store.get(job.id, job.key);
        // Use the same canonical JPEG pixels for reads before and after a restart, including
        // photos whose first read came from a source and others whose cull was already kept.
        let mut cull_bytes = None;
        let mut evidence = (!decoded && source != Source::Unknown).then_some(CanonicalEvidence::KeptPack);
        if quality != Quality::StandIn && decoded {
            let kept = job
                .pack
                .as_ref()
                .zip(existing.as_ref())
                .and_then(|(p, e)| read_pack(p, Kind::Cull, cache_key(job.key, Kind::Cull)).map(|c| (c, e.source)));
            if let Some((kept, src)) = kept {
                cull = kept;
                measured_source = src;
                evidence = Some(CanonicalEvidence::KeptPack);
            } else if let Some(bytes) = encode_jpeg(&cull)
                && let Some(canonical) = decode_jpeg(&bytes)
            {
                cull = canonical;
                cull_bytes = Some(bytes);
                evidence = Some(CanonicalEvidence::JpegRoundTrip);
            }
        }
        if job.fresh_aesthetic
            && (existing.is_some()
                || job.store.forgotten(job.id)
                || !decoded
                || cull_bytes.is_none()
                || quality == Quality::StandIn
                || job.pack.as_ref().is_none_or(|p| p.contains(Kind::Cull, cache_key(job.key, Kind::Cull))))
        {
            return Err("fresh aesthetics requires a new canonical pair".into());
        }
        let thumb = if let Some(pack) = &job.pack { read_pack(pack, Kind::Thumb, cache_key(job.key, Kind::Thumb)) } else { None }
            .unwrap_or_else(|| if cull.width.max(cull.height) > THUMB_EDGE { fit_for_display(&cull, THUMB_EDGE, THUMB_EDGE) } else { cull.clone() });
        let mut error = unavailable;
        let mut written_cull = None;
        if job.retired.load(Ordering::Acquire) {
            return Err("survey library closed".into());
        }
        if let Some(pack) = &job.pack {
            pack.resume();
            let thumb_key = cache_key(job.key, Kind::Thumb);
            if source != Source::Unknown && !pack.contains(Kind::Thumb, thumb_key) {
                error = write_pack(pack, Kind::Thumb, thumb_key, &thumb, job.class).err();
            }
            let cull_key = cache_key(job.key, Kind::Cull);
            if job.keep_cull && quality != Quality::StandIn && !pack.contains(Kind::Cull, cull_key) {
                error = if let Some(bytes) = &cull_bytes {
                    // This exact round-tripped JPEG is also the measured
                    // image below. Capture the write receipt under its writer.
                    let insert = if job.class == Class::Run { Class::Keep } else { job.class };
                    match pack.put_with_witness(Kind::Cull, cull_key, (cull.width as u32, cull.height as u32), bytes, insert) {
                        Ok(receipt) => {
                            written_cull = receipt;
                            if job.class == Class::Run {
                                pack.set_class(Kind::Cull, &[cull_key], Class::Run);
                            }
                            error
                        }
                        Err(e) => Some(e.to_string()),
                    }
                } else {
                    write_pack(pack, Kind::Cull, cull_key, &cull, job.class).err().or(error)
                };
            }
            let _ = pack.tidy(1 << 20);
        }
        if job.fresh_aesthetic && (written_cull.is_none() || error.is_some()) {
            return Err(error.unwrap_or_else(|| "fresh canonical picture was not retained".into()));
        }
        let need_measure = !job.store.forgotten(job.id) && quality != Quality::StandIn;
        let mut semantic_pair = None;
        let frame = if need_measure
            && (existing.is_none()
                || job.class == Class::Run
                || existing.as_ref().is_some_and(|e| e.faces != Faces::Analyzed && (job.detector.is_some() || job.detected.is_some())))
        {
            let (frame, entry) = measure_picture(&job, &cull, measured_source);
            if job.retired.load(Ordering::Acquire) {
                return Err("survey library closed".into());
            }
            if existing.is_none()
                || existing.as_ref().is_some_and(|e| e.faces != Faces::Analyzed && (job.detector.is_some() || job.detected.is_some()))
            {
                semantic_pair = commit_read(&job, entry, written_cull, existing.is_none(), &mut error);
            }
            Some(frame)
        } else {
            None
        };
        if job.fresh_aesthetic && semantic_pair.is_none() {
            return Err(error.unwrap_or_else(|| "fresh canonical reading was not retained".into()));
        }
        // Only fixed target jobs supply a candidate; a full viewport decode
        // and any unavailable/stand-in representation cannot change this score.
        let aesthetic = prepare_aesthetic(&mut job, &cull, measured_source, quality, evidence);
        let image = if image.width.max(image.height) <= CULL_EDGE && quality != Quality::StandIn { cull } else { image };
        Ok(Product {
            picture: CullPicture { image: Arc::new(image), quality, source, stamp: super::presentation_stamp(job.key, quality) },
            thumb: Arc::new(thumb),
            frame,
            error,
            decoded,
            aesthetic,
            semantic_pair,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use lightcraft_preview::pack::Options as PackOptions;
    fn img() -> Rgba8 {
        let (width, height) = (1728, 1152);
        let data = (0..width * height)
            .map(|i| {
                let x = i % width;
                let y = i / width;
                [(x % 255) as u8, (y % 255) as u8, ((x + y) % 255) as u8, 255]
            })
            .collect();
        Rgba8 { width, height, data }
    }
    fn job(path: &Path, pack: Arc<PackStore>, store: Arc<Store>, jpeg: bool) -> Job {
        let path = path.to_string_lossy().into_owned();
        let size = file_stamp(&path).map_or(0, |s| s.0);
        Job {
            id: PhotoId(1),
            key: Hash128(91),
            retired: Arc::new(AtomicBool::new(false)),
            target: CULL_EDGE,
            thumb_only: false,
            fresh_aesthetic: false,
            original_edge: 1728,
            class: Class::Run,
            origin: Origin::File { path: path.clone() },
            expected_size: size,
            modified: None,
            jpeg,
            embedded: (!jpeg).then(|| (path, crate::files::fs_preview_loader())),
            render: None,
            old: vec![],
            detector: None,
            detected: None,
            focus: None,
            bias: None,
            store,
            pack: Some(pack),
            keep_cull: true,
            aesthetic: None,
        }
    }
    // A real successful file stat is deliberately distinct from a successful
    // original decode. These cases all have a live fixture file and a valid
    // Smart Preview. Exercise the actual media renderer and survey worker.
    #[derive(Clone, Copy, Debug)]
    enum RenderRoute {
        File,
        FileFallback,
        Smart,
        LoadedProxy,
        FitProxy,
        LoadedOriginal,
        FitOriginal,
    }

    fn render_for_route(dir: &Path, path: &Path, route: RenderRoute) -> Result<RenderJob, String> {
        use crate::media::{DecodedSource, SourceRef};
        use lightcraft_raster::Rgb32f;

        let mut session = crate::Session::with_demo();
        let id = session.active().ok_or("fixture active")?;
        let smart = crate::smart::PreviewPath::new(dir, session.catalog.photo(id).ok_or("fixture demo")?);
        std::fs::create_dir_all(smart.write_path().parent().ok_or("proxy directory")?).map_err(|e| e.to_string())?;
        let pixels = Rgb32f::filled(64, 64, [0.1, 0.2, 0.3]);
        std::fs::write(smart.write_path(), crate::smart::encode(&pixels, None)?).map_err(|e| e.to_string())?;
        let path = path.to_string_lossy().into_owned();
        let mut render = session.render_job(id, 64, 64, false, true).ok_or("fixture render")?;
        render.cache = None;
        render.view_cache = None;
        render.stages = None;
        render.origin = Origin::File { path: path.clone() };
        render.source = match route {
            RenderRoute::File | RenderRoute::FileFallback => SourceRef::File {
                path,
                max_edge: 64,
                loader: matches!(route, RenderRoute::File).then(|| crate::files::fs_hooks().0),
                fallback: Some(smart),
                denoise: None,
                camera_profile: None,
                outliers: false,
                infrared: false,
                lens: None,
                reduced: None,
            },
            RenderRoute::Smart => SourceRef::Smart { path: smart, decoded: None },
            RenderRoute::LoadedProxy => SourceRef::Loaded(Box::new(smart.load()?)),
            RenderRoute::FitProxy => SourceRef::Fit { from: Box::new(smart.load()?), max_edge: 32 },
            RenderRoute::LoadedOriginal => SourceRef::Loaded(Box::new(DecodedSource::new(Arc::new(pixels), None))),
            // Exercise the actual nonproxy Fit loader with a larger source,
            // whose returned pixels are resized to the canonical 64 edge.
            RenderRoute::FitOriginal => {
                SourceRef::Fit { from: Box::new(DecodedSource::new(Arc::new(Rgb32f::filled(128, 128, [0.1, 0.2, 0.3])), None)), max_edge: 64 }
            }
        };
        Ok(render)
    }

    #[test]
    fn smart_renders_remain_standins_and_never_admit_canonical_aesthetics() -> Result<(), String> {
        use crate::{aesthetic_service::Service, aesthetic_work::ModelIdentity};
        use lightcraft_catalog::{Catalog, Op, Photo};

        let dir = crate::tests_xmp::temp_dir("survey-smart-standin-aesthetics");
        let path = dir.join("authored.jpg");
        let pixels = Rgba8 { width: 64, height: 64, data: vec![[120, 70, 180, 255]; 64 * 64] };
        std::fs::write(&path, encode_jpeg(&pixels).ok_or("authored JPEG")?).map_err(|e| e.to_string())?;
        let id = PhotoId(1);
        let photo = Photo::new(id, Origin::File { path: path.to_string_lossy().into_owned() }, "authored.jpg", "JPEG", 64, 64, "");
        let key = crate::survey::key(&photo);
        let mut catalog = Catalog::new();
        catalog.apply(Op::AddPhoto { photo: Box::new(photo) }).map_err(|e| e.to_string())?;
        let mut service = Service::default();
        let library = Arc::new(());
        service.set_test_model(
            ModelIdentity::new("fixture-model", 1).ok_or("fixture model")?,
            Arc::new(|_| lightcraft_faces::aesthetic::read_logits([0.0; 10]).map_err(|e| e.to_string())),
        );
        service.request(&catalog, &library, Some(id));
        for route in [RenderRoute::FileFallback, RenderRoute::Smart, RenderRoute::LoadedProxy, RenderRoute::FitProxy] {
            let pack = Arc::new(PackStore::open(&dir.join(format!("{route:?}-pack")), &PackOptions::default()).map_err(|e| e.to_string())?);
            let store = Arc::new(Store::open(&dir.join(format!("{route:?}-reads")), true).map_err(|e| e.to_string())?);
            let mut work = job(&path, pack.clone(), store.clone(), false);
            work.key = key;
            work.original_edge = 64;
            work.embedded = None;
            work.render = Some(render_for_route(&dir, &path, route)?);
            work.aesthetic = service.interest(id, key);
            let product = run(work)?;
            assert_eq!(product.picture.source, Source::Unknown, "{route:?}");
            assert_eq!(product.picture.quality, Quality::StandIn, "{route:?}");
            assert!(!product.picture.image.data.is_empty(), "a real stand-in is still displayable");
            assert_eq!(
                product.error.as_deref(),
                Some("canonical render unavailable; displaying stand-in"),
                "stand-in needs the normal retry cooldown"
            );
            assert!(product.frame.is_none() && product.semantic_pair.is_none());
            assert!(product.aesthetic.is_some_and(|a| a.prepared_for_test().is_none()));
            assert!(store.get(id, key).is_none());
            assert!(!pack.contains(Kind::Cull, cache_key(key, Kind::Cull)));

            let mut fresh = job(&path, pack.clone(), store.clone(), false);
            fresh.key = key;
            fresh.original_edge = 64;
            fresh.embedded = None;
            fresh.fresh_aesthetic = true;
            fresh.render = Some(render_for_route(&dir, &path, route)?);
            assert!(run(fresh).is_err(), "explicit Analyze cannot canonize {route:?}");
            assert!(store.get(id, key).is_none() && !pack.contains(Kind::Cull, cache_key(key, Kind::Cull)));
        }
        for route in [RenderRoute::File, RenderRoute::LoadedOriginal, RenderRoute::FitOriginal] {
            let pack = Arc::new(PackStore::open(&dir.join(format!("{route:?}-pack")), &PackOptions::default()).map_err(|e| e.to_string())?);
            let store = Arc::new(Store::open(&dir.join(format!("{route:?}-reads")), true).map_err(|e| e.to_string())?);
            let mut work = job(&path, pack.clone(), store.clone(), false);
            work.key = key;
            work.original_edge = 64;
            work.embedded = None;
            work.render = Some(render_for_route(&dir, &path, route)?);
            work.aesthetic = service.interest(id, key);
            let product = run(work)?;
            assert_eq!(product.picture.source, Source::Render, "{route:?}");
            assert_ne!(product.picture.quality, Quality::StandIn);
            assert!(product.frame.is_some() && product.semantic_pair.is_some());
            assert!(product.aesthetic.is_some_and(|a| a.prepared_for_test().is_some()));
            assert_eq!(store.get(id, key).ok_or("true render Reads")?.source, Source::Render);
            assert!(pack.contains(Kind::Cull, cache_key(key, Kind::Cull)));
        }
        assert_eq!(catalog.photo(id).ok_or("fixture photo")?.flag, lightcraft_catalog::Flag::None);
        assert_eq!(catalog.photo(id).ok_or("fixture photo")?.rating, 0);
        // Retained test fixtures are local and deliberately not deleted here.
        Ok(())
    }

    #[test]
    fn semantic_pair_is_only_issued_for_joint_new_canonical_writes() -> Result<(), String> {
        let dir = crate::tests_xmp::temp_dir("survey-semantic-joint");
        let path = dir.join("authored.jpg");
        let jpeg = encode_jpeg(&img()).ok_or("authored jpeg")?;
        std::fs::write(&path, &jpeg).map_err(|e| e.to_string())?;
        let pair_at = |name: &str| -> Result<(Arc<PackStore>, Arc<Store>), String> {
            Ok((
                Arc::new(PackStore::open(&dir.join(format!("{name}-packs")), &PackOptions::default()).map_err(|e| e.to_string())?),
                Arc::new(Store::open(&dir.join(format!("{name}-reads")), true).map_err(|e| e.to_string())?),
            ))
        };
        let (pack, store) = pair_at("fresh")?;
        let first = run(job(&path, pack.clone(), store.clone(), true))?;
        let receipt = first.semantic_pair.ok_or("joint receipt")?;
        assert!(receipt.current(PhotoId(1), Hash128(91), &pack, &store));
        assert!(run(job(&path, pack.clone(), store.clone(), true))?.semantic_pair.is_none(), "no cold/old pair authority inferred");
        let k = cache_key(Hash128(91), Kind::Cull);
        pack.put(Kind::Cull, k, (1728, 1152), &jpeg, Class::Keep).map_err(|e| e.to_string())?;
        assert!(!receipt.current(PhotoId(1), Hash128(91), &pack, &store));

        // Prior pack only, even identical dimensions and recipe: measuring
        // a new Reads entry must never certify those already-kept pixels.
        let (pack, store) = pair_at("pack-only")?;
        pack.put(Kind::Cull, k, (1728, 1152), &jpeg, Class::Keep).map_err(|e| e.to_string())?;
        assert!(run(job(&path, pack, store, true))?.semantic_pair.is_none());
        // A successful pack write with denied Reads publication, and the
        // symmetric failure, must not issue a receipt.
        let (pack, store) = pair_at("reads-fail")?;
        store.set_gate(Arc::new(|| false));
        assert!(run(job(&path, pack, store, true))?.semantic_pair.is_none());
        let (pack, store) = pair_at("pack-fail")?;
        pack.set_gate(Arc::new(|| false));
        assert!(run(job(&path, pack, store, true))?.semantic_pair.is_none());
        std::fs::remove_dir_all(dir).map_err(|e| e.to_string())?;
        Ok(())
    }

    #[test]
    fn aesthetic_input_is_fixed_canonical_and_reopens_without_original() -> Result<(), String> {
        use crate::{aesthetic_service::Service, aesthetic_work::ModelIdentity};
        use lightcraft_catalog::{Catalog, Op, Photo};
        let dir = crate::tests_xmp::temp_dir("survey-aesthetic-canonical");
        let path = dir.join("authored.jpg");
        std::fs::write(&path, encode_jpeg(&img()).ok_or("authored jpeg")?).map_err(|e| e.to_string())?;
        let p = Photo::new(
            PhotoId(1),
            Origin::File { path: path.to_string_lossy().into_owned() },
            "authored.jpg",
            "JPEG",
            1728,
            1152,
            "2026-01-01T00:00:00",
        );
        let k = crate::survey::key(&p);
        let mut catalog = Catalog::new();
        catalog.apply(Op::AddPhoto { photo: Box::new(p) }).map_err(|e| e.to_string())?;
        let lib = Arc::new(());
        let mut service = Service::default();
        let model = ModelIdentity::new("fixture-model", 1).ok_or("fixture model")?;
        service.set_test_model(model, Arc::new(|_| lightcraft_faces::aesthetic::read_logits([0.0; 10]).map_err(|e| e.to_string())));
        service.request(&catalog, &lib, Some(PhotoId(1)));
        let pack = Arc::new(PackStore::open(&dir.join("packs"), &PackOptions::default()).map_err(|e| e.to_string())?);
        let store = Arc::new(Store::open(&dir.join("reads"), true).map_err(|e| e.to_string())?);
        let mut first = job(&path, pack.clone(), store.clone(), true);
        first.key = k;
        // Without explicit interest, even a real ordinary source decode emits no prepared model input.
        let off = run(first)?;
        assert!(off.decoded && off.aesthetic.is_none());
        let mut warm = job(&path, pack.clone(), store.clone(), true);
        warm.key = k;
        warm.aesthetic = service.interest(PhotoId(1), k);
        let warm = run(warm)?;
        assert!(!warm.decoded);
        let warm_input = warm.aesthetic.as_ref().and_then(|a| a.prepared_for_test()).ok_or("warm canonical input")?.clone();
        let fresh_pack = Arc::new(PackStore::open(&dir.join("fresh-packs"), &PackOptions::default()).map_err(|e| e.to_string())?);
        let fresh_store = Arc::new(Store::open(&dir.join("fresh-reads"), true).map_err(|e| e.to_string())?);
        let mut fresh = job(&path, fresh_pack.clone(), fresh_store.clone(), true);
        fresh.key = k;
        fresh.aesthetic = service.interest(PhotoId(1), k);
        let fresh = run(fresh)?;
        assert!(fresh.decoded);
        assert_eq!(
            fresh.aesthetic.as_ref().and_then(|a| a.prepared_for_test()),
            Some(&warm_input),
            "fresh canonical JPEG and kept pack produce the same prepared input"
        );
        drop(fresh_pack);
        drop(fresh_store);
        drop(pack);
        drop(store);
        std::fs::remove_file(&path).map_err(|e| e.to_string())?;
        let pack = Arc::new(PackStore::open(&dir.join("packs"), &PackOptions::default()).map_err(|e| e.to_string())?);
        let store = Arc::new(Store::open(&dir.join("reads"), true).map_err(|e| e.to_string())?);
        let mut cold = job(&path, pack.clone(), store.clone(), true);
        cold.key = k;
        cold.aesthetic = service.interest(PhotoId(1), k);
        let cold = run(cold)?;
        assert!(!cold.decoded, "no original read or decode");
        assert_eq!(cold.aesthetic.as_ref().and_then(|a| a.prepared_for_test()), Some(&warm_input));
        let entry = store.get(PhotoId(1), k).ok_or("exact read entry")?;
        let info = pack.info(Kind::Cull, cache_key(k, Kind::Cull)).ok_or("exact pack")?;
        let dims = [info.width as usize, info.height as usize];
        let interest = service.interest(PhotoId(1), k).ok_or("explicit interest")?;
        let kept = prepare_pack_only(interest.clone(), &pack, cache_key(k, Kind::Cull), entry.source, 1728, dims);
        assert_eq!(kept.prepared_for_test(), Some(&warm_input));
        let unavailable = prepare_pack_only(interest.clone(), &pack, cache_key(k, Kind::Cull), Source::Unknown, 1728, dims);
        assert!(unavailable.prepared_for_test().is_none());
        let absent = prepare_pack_only(interest.clone(), &pack, cache_key(Hash128(93), Kind::Cull), entry.source, 1728, dims);
        assert!(absent.prepared_for_test().is_none());
        let wrong_dims = prepare_pack_only(interest, &pack, cache_key(k, Kind::Cull), entry.source, 1728, [2049, dims[1]]);
        assert!(wrong_dims.prepared_for_test().is_none());
        let mut full = job(&path, pack.clone(), store.clone(), true);
        full.key = k;
        full.target = CULL_EDGE * 2;
        full.aesthetic = service.interest(PhotoId(1), k);
        let full = run(full)?;
        assert_eq!(full.picture.quality, Quality::StandIn);
        assert!(full.aesthetic.as_ref().and_then(|a| a.prepared_for_test()).is_none());
        drop(pack);
        drop(store);
        std::fs::remove_dir_all(dir).map_err(|e| e.to_string())?;
        Ok(())
    }
    #[test]
    fn a_tight_pack_refuses_new_run_picture_instead_of_evicting_pinned_one() {
        let dir = crate::tests_xmp::temp_dir("survey-pin-budget");
        let mut options = PackOptions::default();
        options.culls.budget = 4096;
        let pack = PackStore::open(&dir, &options).unwrap();
        let bytes = vec![0u8; 1024];
        let mut kept = Vec::new();
        for id in 0..8 {
            let key = Hash128(id);
            match put_pack_bytes(&pack, Kind::Cull, key, (1, 1), &bytes, Class::Run) {
                Ok(()) => kept.push(key),
                Err(_) => break,
            }
        }
        assert!(!kept.is_empty() && kept.len() < 8);
        for key in kept {
            assert!(pack.contains(Kind::Cull, key));
        }
        drop(pack);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn actual_jpeg_and_raw_embedded_preview_make_packs_reopen_without_original() {
        let jpg = encode_jpeg(&img()).unwrap();
        for jpeg in [true, false] {
            let dir = crate::tests_xmp::temp_dir(if jpeg { "survey-jpeg" } else { "survey-raw" });
            let path = dir.join(if jpeg { "sample.jpg" } else { "sample.raf" });
            if jpeg {
                std::fs::write(&path, &jpg).unwrap();
            } else {
                let mut raw = vec![0u8; 160];
                raw[..16].copy_from_slice(b"FUJIFILMCCD-RAW ");
                raw[84..88].copy_from_slice(&160u32.to_be_bytes());
                raw[88..92].copy_from_slice(&(jpg.len() as u32).to_be_bytes());
                raw.extend(&jpg);
                raw.extend(std::iter::repeat_n(0x33, 1 << 20));
                std::fs::write(&path, &raw).unwrap();
            }
            let pack = Arc::new(PackStore::open(&dir.join("packs"), &PackOptions::default()).unwrap());
            let store = Arc::new(Store::open(&dir.join("reads"), true).unwrap());
            let start = std::time::Instant::now();
            let product = run(job(&path, pack.clone(), store.clone(), jpeg)).unwrap();
            assert!(product.decoded);
            assert_eq!(product.picture.source, if jpeg { Source::File } else { Source::Preview });
            assert_eq!(product.picture.quality, if jpeg { Quality::Full } else { Quality::Decision });
            assert_eq!(product.thumb.width, THUMB_EDGE);
            assert!(product.frame.is_some());
            assert_eq!(store.get(PhotoId(1), Hash128(91)).unwrap().faces, Faces::NotAnalyzed);
            assert!(product.error.is_none(), "{:?}", product.error);
            eprintln!("survey {} first decode {:?}", if jpeg { "JPEG" } else { "embedded RAW" }, start.elapsed());
            drop(pack);
            drop(store);
            std::fs::remove_file(&path).unwrap();
            let pack = Arc::new(PackStore::open(&dir.join("packs"), &PackOptions::default()).unwrap());
            let store = Arc::new(Store::open(&dir.join("reads"), true).unwrap());
            let start = std::time::Instant::now();
            let product = run(job(&path, pack.clone(), store.clone(), jpeg)).unwrap();
            assert!(!product.decoded, "kept cull opens even when original absent");
            assert!(product.error.is_none(), "{:?}", product.error);
            eprintln!("survey {} warm pack {:?}", if jpeg { "JPEG" } else { "embedded RAW" }, start.elapsed());
            store.forget(PhotoId(1)).unwrap();
            assert!(store.get(PhotoId(1), Hash128(91)).is_none());
            drop(pack);
            drop(store);
            std::fs::remove_dir_all(dir).unwrap();
        }
    }
}
