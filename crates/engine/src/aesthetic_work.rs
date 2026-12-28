//! Pure bounded aesthetic work identities and receipt scheduling.
//! No model load, rendering, network, cache IO, Session mutation or GUI here.
//! Canonical provider must pass the fixed <=CULL_EDGE whole-frame cull, not
//! cull_picture(target), stand-ins or the Decision/Full presentation stamp.
use crate::survey::{CULL_EDGE, Quality};
use lightcraft_catalog::{Photo, PhotoId};
use lightcraft_preview::Hash128;
use lightcraft_reads::Source;
use std::{collections::VecDeque, sync::Arc};

pub const MAX_PENDING: usize = 8;
pub const CANONICAL_RENDER_REV: u32 = 1;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ModelIdentity {
    id: &'static str,
    preprocess_rev: u32,
}
impl ModelIdentity {
    /// Only internal known model descriptors should construct this value.
    /// A model identity is not acceptance/authentication.
    pub fn new(id: &'static str, preprocess_rev: u32) -> Option<Self> {
        (!id.is_empty()
            && id.len() <= 96
            && preprocess_rev > 0
            && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'.')))
        .then_some(Self { id, preprocess_rev })
    }
    pub fn id(self) -> &'static str {
        self.id
    }
    pub fn preprocess_rev(self) -> u32 {
        self.preprocess_rev
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SurveyRecipe {
    member: PhotoId,
    key: Hash128,
}
impl SurveyRecipe {
    /// Reuse the existing survey metadata/render recipe key, not
    /// presentation_stamp or a new content-identity pass over photo bytes.
    pub fn for_photo(photo: &Photo) -> Option<Self> {
        photo.in_library().then(|| Self { member: photo.id, key: crate::survey::key(photo) })
    }
    pub fn member(self) -> PhotoId {
        self.member
    }
    pub fn key(self) -> Hash128 {
        self.key
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CanonicalEvidence {
    /// Provider obtained the exact matching kept canonical JPEG.
    KeptPack,
    /// Fixed whole-frame cull was successfully encoded/decoded canonically.
    JpegRoundTrip,
}
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum KnownSource {
    CameraPreview,
    File,
    Developed,
}
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct CanonicalRender {
    recipe: SurveyRecipe,
    source: KnownSource,
    dimensions: [u16; 2],
    format_rev: u32,
}
impl CanonicalRender {
    /// Source-level boundary for survey::worker's fixed canonical cull ONLY.
    /// The later provider supplies evidence after actual kept-pack read or
    /// JPEG roundtrip succeeds. This is not a substitute for that provider's
    /// provenance checks, and never accepts a generic CullPicture/stamp.
    pub fn from_survey_cull(
        recipe: SurveyRecipe,
        source: Source,
        quality: Quality,
        dimensions: [usize; 2],
        evidence: Option<CanonicalEvidence>,
    ) -> Option<Self> {
        evidence?;
        if quality == Quality::StandIn || dimensions.into_iter().any(|d| d == 0 || d > CULL_EDGE) {
            return None;
        }
        let source = match source {
            Source::Unknown => return None,
            Source::Preview => KnownSource::CameraPreview,
            Source::File => KnownSource::File,
            Source::Render => KnownSource::Developed,
        };
        let [width, height] = dimensions;
        Some(Self { recipe, source, dimensions: [u16::try_from(width).ok()?, u16::try_from(height).ok()?], format_rev: CANONICAL_RENDER_REV })
    }
    pub fn recipe(self) -> SurveyRecipe {
        self.recipe
    }
    pub fn source(self) -> Source {
        match self.source {
            KnownSource::CameraPreview => Source::Preview,
            KnownSource::File => Source::File,
            KnownSource::Developed => Source::Render,
        }
    }
    pub fn dimensions(self) -> [u16; 2] {
        self.dimensions
    }
    pub fn format_rev(self) -> u32 {
        self.format_rev
    }
}
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct CacheKey {
    exposure: PhotoId,
    render: CanonicalRender,
    model: ModelIdentity,
}
impl CacheKey {
    pub fn new(exposure: PhotoId, render: CanonicalRender, model: ModelIdentity) -> Self {
        Self { exposure, render, model }
    }
    pub fn exposure(self) -> PhotoId {
        self.exposure
    }
    pub fn render(self) -> CanonicalRender {
        self.render
    }
    pub fn model(self) -> ModelIdentity {
        self.model
    }
}

#[derive(Clone, Debug)]
pub struct ActiveScope {
    library: Arc<()>,
    activation: Arc<()>,
    model: ModelIdentity,
}
impl ActiveScope {
    /// Create once for a live library and accepted enabled model. Retire this
    /// token on close/disable/model swap; don't make a fresh token every tick.
    pub fn new(library: Arc<()>, model: ModelIdentity) -> Self {
        Self { library, activation: Arc::new(()), model }
    }
    pub(super) fn same_library(&self, library: &Arc<()>) -> bool {
        Arc::ptr_eq(&self.library, library)
    }
    pub(super) fn same(&self, other: &Self) -> bool {
        self.model == other.model && Arc::ptr_eq(&self.library, &other.library) && Arc::ptr_eq(&self.activation, &other.activation)
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Disposition {
    Discard,
    CacheOnly,
    Display,
}

#[derive(Clone, Debug)]
pub struct Receipt {
    scope: ActiveScope,
    request: Arc<()>,
    key: CacheKey,
}
impl Receipt {
    fn new(scope: &ActiveScope, key: CacheKey) -> Self {
        Self { scope: scope.clone(), request: Arc::new(()), key }
    }
    pub fn cache_key(&self) -> CacheKey {
        self.key
    }
    fn same_job(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.request, &other.request)
    }
    fn matches_scope(&self, scope: &ActiveScope) -> bool {
        self.scope.same(scope)
    }
    /// authoritative key is the currently valid canonical identity of the
    /// *submitted* asset (not necessarily visible). The provider must derive
    /// it from current catalog/member/recipe/source/model and availability;
    /// None means missing/deleted/stand-in. visible is separate; an inactive
    /// valid result may cache for A, never display on B. Disk writer must also
    /// recheck library gate/retirement before append.
    pub fn disposition(&self, current: Option<&ActiveScope>, authoritative: Option<CacheKey>, visible: Option<CacheKey>) -> Disposition {
        if !current.is_some_and(|scope| self.matches_scope(scope)) || authoritative != Some(self.key) {
            return Disposition::Discard;
        }
        if visible == Some(self.key) { Disposition::Display } else { Disposition::CacheOnly }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Offer {
    Disabled,
    WrongModel,
    Duplicate,
    Promoted,
    Queued,
    Full,
    /// Visible request replaced the least recent pending background key.
    /// Future payload storage must drop any associated prepared tensor.
    Evicted(CacheKey),
}
/// Metadata-only queue. No model/image/Tensor payload stored here. One running
/// receipt remains occupied even on scope retirement until actual completion.
/// Future prepared tensors must follow the same caps (plus memory gate).
#[derive(Default)]
pub struct WorkQueue {
    pending: VecDeque<Receipt>,
    flight: Option<Receipt>,
}
impl WorkQueue {
    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }
    pub(super) fn contains(&self, scope: &ActiveScope, key: CacheKey) -> bool {
        self.flight.iter().chain(self.pending.iter()).any(|receipt| receipt.matches_scope(scope) && receipt.key == key)
    }
    pub fn in_flight(&self) -> bool {
        self.flight.is_some()
    }
    pub fn retire_pending(&mut self, current: Option<&ActiveScope>) {
        self.pending.retain(|r| current.is_some_and(|s| r.matches_scope(s)));
    }
    /// Cancel only queued work. A running receipt still owns its worker slot.
    pub(super) fn cancel_pending(&mut self, key: CacheKey) {
        self.pending.retain(|receipt| receipt.key != key);
    }
    pub fn enqueue(&mut self, current: Option<&ActiveScope>, key: CacheKey, visible: bool) -> Offer {
        self.retire_pending(current);
        let Some(scope) = current else { return Offer::Disabled };
        if key.model != scope.model {
            return Offer::WrongModel;
        }
        if self.flight.as_ref().is_some_and(|r| r.matches_scope(scope) && r.key == key) {
            return Offer::Duplicate;
        }
        if let Some(pos) = self.pending.iter().position(|r| r.key == key) {
            if visible
                && pos > 0
                && let Some(old) = self.pending.remove(pos)
            {
                self.pending.push_front(old);
                return Offer::Promoted;
            }
            return Offer::Duplicate;
        }
        let mut offer = Offer::Queued;
        if self.pending.len() >= MAX_PENDING {
            if !visible {
                return Offer::Full;
            }
            if let Some(old) = self.pending.pop_back() {
                offer = Offer::Evicted(old.key);
            }
        }
        let receipt = Receipt::new(scope, key);
        if visible {
            self.pending.push_front(receipt);
        } else {
            self.pending.push_back(receipt);
        }
        offer
    }
    pub fn take_next(&mut self) -> Option<Receipt> {
        if self.flight.is_some() {
            return None;
        }
        let receipt = self.pending.pop_front()?;
        self.flight = Some(receipt.clone());
        Some(receipt)
    }
    /// Only the exact running receipt releases the occupied worker slot.
    pub fn complete(&mut self, receipt: &Receipt) -> bool {
        if self.flight.as_ref().is_some_and(|r| r.same_job(receipt)) {
            self.flight = None;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests;
