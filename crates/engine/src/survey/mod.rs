//! Read-only survey of the photos in a library. Jobs own their inputs, not a Session.
#[cfg(not(target_arch = "wasm32"))]
use lightcraft_catalog::Photo;
#[cfg(target_arch = "wasm32")]
use lightcraft_catalog::PhotoId;
#[cfg(not(target_arch = "wasm32"))]
use lightcraft_preview::{Hash128, Hasher128};
use lightcraft_raster::Rgba8;
use lightcraft_reads::Source;
#[cfg(target_arch = "wasm32")]
use lightcraft_reads::Verdict;
use std::sync::Arc;

pub const THUMB_EDGE: usize = 256;
pub const CULL_EDGE: usize = 2048;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Quality {
    StandIn,
    Decision,
    Full,
}

#[derive(Clone)]
pub struct CullPicture {
    pub image: Arc<Rgba8>,
    pub quality: Quality,
    pub source: Source,
    /// Exact derived-picture identity. Echo this only after displaying these pixels.
    pub stamp: lightcraft_preview::Hash128,
}

/// Opaque authority for one accepted visible Stage route, not a generic Cull
/// picture or a persisted mark. The holder must present this exact live owner.
#[derive(Clone, Debug)]
pub struct StageDisplayOwner {
    host: Arc<()>,
    generation: u64,
    run: u64,
    navigation: lightcraft_cull::run::NavigationWitness,
    member: lightcraft_catalog::PhotoId,
    recipe: lightcraft_preview::Hash128,
    revision: u64,
}
impl PartialEq for StageDisplayOwner {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.host, &other.host)
            && self.generation == other.generation
            && self.run == other.run
            && self.navigation == other.navigation
            && self.member == other.member
            && self.recipe == other.recipe
            && self.revision == other.revision
    }
}
impl Eq for StageDisplayOwner {}

/// A freshly decoded, process-local Stage-only picture. The serial cannot
/// be echoed through cull.presented, which accepts ordinary survey pixels.
#[derive(Clone)]
pub struct StageDisplayPicture {
    pub picture: CullPicture,
    pub serial: u64,
}

/// Historical cached catalog rendition. This deliberately carries no original,
/// analysis, Cull decision, semantic, or render-source authority.
pub struct OfflineKeeperDisplay(Arc<Rgba8>);

impl OfflineKeeperDisplay {
    pub fn image(&self) -> &Arc<Rgba8> {
        &self.0
    }
}

// The quick identity does not change when deferred whole-file hashing lands. Settings and
// recorded modification time distinguish a new render or an original replaced and reloaded.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn key(p: &Photo) -> Hash128 {
    let mut h = Hasher128::new();
    h.str("survey-v2")
        .str(p.quick_hash.as_deref().or(p.content_hash.as_deref()).unwrap_or(&p.file_name))
        .u64(p.id.0)
        .u64(p.file_size)
        .u64(p.modified.unwrap_or_default() as u64)
        .u64(p.develop.hash64())
        .u64(crate::media::decoder_key(p))
        .u64(crate::media::lens_key(p));
    if let Some(f) = &p.meta.focus {
        for x in [f.rect.x0, f.rect.y0, f.rect.x1, f.rect.y1] {
            h.u64(x.to_bits());
        }
    }
    if let Some(b) = p.meta.exposure_bias {
        h.u64(u64::from(b.to_bits()));
    }
    match &p.source {
        lightcraft_catalog::Source::File { path } => {
            h.str("file").str(path);
        }
        lightcraft_catalog::Source::Demo { scene } => {
            h.str("demo").u64(u64::from(*scene));
        }
    }
    h.finish()
}

/// A thumbnail and a decision picture of the same photo must not share an acknowledgment token.
/// Decision/Full are interchangeable for the quality gate, but neither is interchangeable with a stand-in.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn presentation_stamp(id: Hash128, quality: Quality) -> Hash128 {
    Hasher128::new().str("survey-present-v1").u64(id.0 as u64).u64((id.0 >> 64) as u64).u64(u64::from(quality != Quality::StandIn)).finish()
}

#[cfg(not(target_arch = "wasm32"))]
mod worker;

#[cfg(not(target_arch = "wasm32"))]
use native::cache_key;
#[cfg(not(target_arch = "wasm32"))]
mod native;

#[cfg(not(target_arch = "wasm32"))]
pub use native::Survey;

#[cfg(target_arch = "wasm32")]
#[derive(Default)]
pub struct Survey;

#[cfg(target_arch = "wasm32")]
impl crate::Session {
    pub fn survey_prioritize(&mut self, _warm: &[PhotoId], _visible: &[PhotoId]) {}
    pub fn survey_pump(&mut self, _pause: bool) -> bool {
        false
    }
    pub fn offline_keeper_waiting(&self) -> bool {
        false
    }
    pub fn offline_keeper_picture(&mut self, _requested: Option<(PhotoId, [u64; 3])>) -> Option<OfflineKeeperDisplay> {
        None
    }
    pub fn cull_picture(&mut self, _id: PhotoId, _target: usize) -> Option<CullPicture> {
        None
    }
    pub fn stage_display_owner(&self, _host: Arc<()>) -> Option<StageDisplayOwner> {
        None
    }
    pub fn stage_display_request(&mut self, _requested: Option<StageDisplayOwner>) {}
    pub fn stage_display_picture(&mut self, _owner: &StageDisplayOwner) -> Option<StageDisplayPicture> {
        None
    }
    pub fn stage_display_waiting(&self) -> bool {
        false
    }
    pub(crate) fn stage_display_seen(&self, _id: PhotoId) -> bool {
        false
    }
    pub(crate) fn stage_display_accept(&mut self, _owner: &StageDisplayOwner, _serial: u64) -> Option<PhotoId> {
        None
    }
    pub(crate) fn survey_stamp(&self, _id: PhotoId) -> Option<lightcraft_preview::Hash128> {
        None
    }
    pub(crate) fn survey_decision_stamp(&self, _id: PhotoId) -> Option<lightcraft_preview::Hash128> {
        None
    }
    pub fn cull_traits(&self, _id: PhotoId) -> Option<lightcraft_cull::taste::Traits> {
        None
    }

    pub(crate) fn survey_cached_verdict(&self, _frames: &[PhotoId]) -> Option<Verdict> {
        None
    }
    pub fn survey_comparing(&self) -> bool {
        false
    }
    pub fn survey_verdict(&mut self, frames: &[PhotoId]) -> Verdict {
        lightcraft_reads::judge(&vec![lightcraft_reads::Reading::Missing; frames.len()])
    }
}

impl crate::Session {
    /// The live catalog stop's current verdict. A culling run must instead pass its frozen ids
    /// to survey_verdict so a newly measured look-alike cannot silently change that run.
    pub fn verdict_of(&mut self, stop: usize) -> lightcraft_reads::Verdict {
        let stops = self.catalog.stops();
        let ids = if stop < stops.len() { stops.frames(stop).iter().copied().map(lightcraft_catalog::PhotoId).collect::<Vec<_>>() } else { vec![] };
        self.survey_verdict(&ids)
    }
}
