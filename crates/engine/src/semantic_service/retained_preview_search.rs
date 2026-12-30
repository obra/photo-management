//! Explicit preview-only proof on supported native runtimes. The whole
//! synchronous test owns an immutable Session borrow; no event loop may
//! restore a selection during it. Not an asynchronous UI worker or installer.
#[cfg(test)]
use super::{MAX_PILOT_EXPOSURES, MAX_QUERY_BYTES, ModelSpace, RankedHit, Scope, Session};
use super::{Refusal, RetainedPreviewWitness};
#[cfg(test)]
use lightcraft_catalog::PhotoId;
#[cfg(test)]
use lightcraft_semantic::DIM;
use lightcraft_semantic::PreparedImage;
#[cfg(test)]
use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

pub(crate) const DISPLAY_SCOPE: &str = "Retained previews only — original availability not verified";

#[cfg(test)]
pub(crate) struct PreviewResult {
    pub(crate) eligible: usize,
    pub(crate) hits: Vec<(PhotoId, f64)>,
    pub(crate) display_scope: &'static str,
}

pub(super) struct PreviewInput {
    pub(super) image: PreparedImage,
    pub(super) rgb: Vec<u8>,
    pub(super) size: [usize; 2],
}

#[cfg(test)]
struct Request<'a> {
    session: &'a Session,
    scope: Scope,
    rows: BTreeMap<PhotoId, RetainedPreviewWitness>,
    deadline: Instant,
    cancelled: &'a AtomicBool,
}

#[cfg(test)]
impl<'a> Request<'a> {
    fn new(session: &'a Session, consent: bool, query: &str, cancelled: &'a AtomicBool) -> Result<Self, Refusal> {
        if !consent || cancelled.load(Ordering::Acquire) {
            return Err(Refusal::Consent);
        }
        if query.trim().is_empty() || query.len() > MAX_QUERY_BYTES {
            return Err(Refusal::BadQuery);
        }
        if !session.semantic_survey_idle() {
            return Err(Refusal::Busy);
        }
        let scope = Scope::capture_explicit(session)?;
        if scope.members.is_empty() || scope.members.len() > MAX_PILOT_EXPOSURES {
            return Err(Refusal::Capacity);
        }
        let deadline = Instant::now() + Duration::from_secs(15);
        let rows = scope
            .members
            .iter()
            .map(|&id| session.semantic_retained_preview_witness(id).map(|w| (id, w)).ok_or(Refusal::NoWitness))
            .collect::<Result<_, _>>()?;
        let request = Self { session, scope, rows, deadline, cancelled };
        request.current()?;
        Ok(request)
    }

    fn current(&self) -> Result<(), Refusal> {
        if self.cancelled.load(Ordering::Acquire) || Instant::now() >= self.deadline || !self.session.semantic_survey_idle() {
            return Err(Refusal::Stale);
        }
        if !Scope::capture_explicit(self.session)?.same(&self.scope)
            || self.rows.iter().any(|(&id, witness)| self.session.semantic_retained_preview_witness(id).is_none_or(|now| !witness.same(&now)))
        {
            return Err(Refusal::Stale);
        }
        Ok(())
    }

    fn prepared(&self, witness: &RetainedPreviewWitness) -> Result<PreviewInput, Refusal> {
        self.current()?;
        let preview = prepare_retained(witness)?;
        self.current()?;
        Ok(preview)
    }
}

/// Same qualified exact retained-pixel preparation, reusable by the
/// worker without a Session or original path.
pub(super) fn prepare_retained(witness: &RetainedPreviewWitness) -> Result<PreviewInput, Refusal> {
    let kept = witness.pack.read_exact_resident(&witness.resident).ok_or(Refusal::NoWitness)?;
    let (w, h) = (kept.width as usize, kept.height as usize);
    if lightcraft_preview::jpeg_dims(kept.bytes()) != Some((w, h)) || w.checked_mul(h).is_none() {
        return Err(Refusal::NoWitness);
    }
    let decoded = lightcraft_preview::decode_jpeg(kept.bytes()).ok_or(Refusal::NoWitness)?;
    if decoded.width != w || decoded.height != h || decoded.data.len() != w * h || decoded.data.iter().any(|p| p[3] != 255) {
        return Err(Refusal::NoWitness);
    }
    let rgb: Vec<_> = decoded.data.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
    let image = PreparedImage::from_rgb(w, h, &rgb).map_err(|_| Refusal::NoWitness)?;
    Ok(PreviewInput { image, rgb, size: [w, h] })
}

/// Trait private to this test-only pilot. Qualification source cannot mint
/// product installation authority. Image model is loaded once, then retired
/// before the text model; callbacks check cancellation between rows.
#[cfg(test)]
pub(super) trait PreviewMath {
    fn image(&mut self, member: PhotoId, image: &PreviewInput) -> Result<[f32; DIM], Refusal>;
    fn text(&mut self, query: &str) -> Result<[f32; DIM], Refusal>;
}

/// One explicit computation, no Session mutation, no automatic survey,
/// no presence probe, no original access. Returned ids label historical
/// preview hits only, never imply the originals are online or editable.
#[cfg(test)]
pub(super) fn rank_previews(
    session: &Session,
    consent: bool,
    query: &str,
    cancelled: &AtomicBool,
    math: &mut impl PreviewMath,
) -> Result<PreviewResult, Refusal> {
    let request = Request::new(session, consent, query, cancelled)?;
    let model = ModelSpace::new(DIM).ok_or(Refusal::BadVector)?;
    let mut vectors = Vec::with_capacity(request.rows.len());
    for (&member, witness) in &request.rows {
        let prepared = request.prepared(witness)?;
        let vector = math.image(member, &prepared)?;
        request.current()?;
        vectors.push((member, model.normalize(&vector)?));
    }
    let text = model.normalize(&math.text(query)?)?;
    request.current()?;
    let mut hits =
        vectors.into_iter().map(|(member, image)| Ok(RankedHit { member, score: image.dot(&text)? })).collect::<Result<Vec<_>, Refusal>>()?;
    hits.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| a.member.cmp(&b.member)));
    request.current()?;
    Ok(PreviewResult { eligible: request.rows.len(), hits: hits.into_iter().map(|h| (h.member, h.score)).collect(), display_scope: DISPLAY_SCOPE })
}

#[cfg(test)]
pub(crate) fn model_free_lifecycle(session: &Session, members: [PhotoId; 2]) -> Result<(), String> {
    struct Toy<'a> {
        first: PhotoId,
        called: usize,
        abort: Option<&'a AtomicBool>,
    }
    impl PreviewMath for Toy<'_> {
        fn image(&mut self, member: PhotoId, _: &PreviewInput) -> Result<[f32; DIM], Refusal> {
            self.called += 1;
            let mut row = [0.; DIM];
            row[usize::from(member != self.first)] = 1.;
            if let Some(cancel) = self.abort {
                cancel.store(true, Ordering::Release);
            }
            Ok(row)
        }
        fn text(&mut self, _: &str) -> Result<[f32; DIM], Refusal> {
            let mut row = [0.; DIM];
            row[0] = 1.;
            Ok(row)
        }
    }
    let cancelled = AtomicBool::new(false);
    let mut model = Toy { first: members[0], called: 0, abort: None };
    assert!(matches!(rank_previews(session, false, "red", &cancelled, &mut model), Err(Refusal::Consent)));
    assert_eq!(model.called, 0);
    let report = rank_previews(session, true, "red", &cancelled, &mut model).map_err(|e| format!("{e:?}"))?;
    assert_eq!(report.eligible, 2);
    assert_eq!(report.hits, vec![(members[0], 1.), (members[1], 0.)]);
    assert_eq!(report.display_scope, DISPLAY_SCOPE);
    assert_eq!(model.called, 2);
    let mut model = Toy { first: members[0], called: 0, abort: Some(&cancelled) };
    assert!(matches!(rank_previews(session, true, "red", &cancelled, &mut model), Err(Refusal::Stale)));
    assert_eq!(model.called, 1, "cancelled before next preview");
    assert!(matches!(rank_previews(session, true, "red", &cancelled, &mut model), Err(Refusal::Consent)));
    Ok(())
}
