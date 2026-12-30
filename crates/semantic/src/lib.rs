//! Dormant typed local CPU SigLIP2 qualification. Not connected to Session.
//! No installer, remote code, network, product activation or arbitrary model path.
//! Fixed architecture based on the Google SigLIP2 config and Hugging Face
//! Transformers/Candle implementation (Apache-2.0); see NOTICE.
#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::todo, clippy::unimplemented, clippy::unreachable)]

pub const DIM: usize = 768;
pub const SIDE: usize = 224;
pub const CONTEXT: usize = 64;
pub const VOCAB: usize = 256_000;
const PIXELS: usize = SIDE * SIDE;
const MAX_DIM: usize = 8192;
const MAX_PIXELS: usize = 16 * 1024 * 1024;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Descriptor {
    pub id: &'static str,
    pub repo: &'static str,
    pub revision: &'static str,
    pub precision: &'static str,
    pub width: usize,
    pub layers: usize,
    pub heads: usize,
    pub intermediate: usize,
    pub vocab: usize,
    pub context: usize,
    pub side: usize,
    pub patch: usize,
    pub patches: usize,
    pub preprocess_revision: u32,
    pub tokenizer_revision: u32,
}
pub const DESCRIPTOR: Descriptor = Descriptor {
    id: "google-siglip2-fixed224-candle-cpu-f32-qualification-v2",
    repo: "google/siglip2-base-patch16-224",
    revision: "75de2d55ec2d0b4efc50b3e9ad70dba96a7b2fa2",
    precision: "f32",
    width: DIM,
    layers: 12,
    heads: 12,
    intermediate: 3072,
    vocab: VOCAB,
    context: CONTEXT,
    side: SIDE,
    patch: 16,
    patches: 196,
    preprocess_revision: 2,
    tokenizer_revision: 2,
};
/// Always false in this source-only qualification slice, even when the optional
/// mathematical provider is built. No path from this API to product enable.
pub const fn production_available() -> bool {
    false
}
pub const fn qualification_compiled() -> bool {
    cfg!(all(feature = "native-siglip2", any(all(target_os = "linux", target_arch = "x86_64"), all(target_os = "macos", target_arch = "aarch64"))))
}
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid semantic input: {0}")]
    Input(&'static str),
    #[error("unqualified model or invalid model data: {0}")]
    Model(&'static str),
    #[error("model memory admission refused")]
    Memory,
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[cfg(all(feature = "native-siglip2", any(all(target_os = "linux", target_arch = "x86_64"), all(target_os = "macos", target_arch = "aarch64"))))]
    #[error(transparent)]
    Candle(#[from] candle_core::Error),
    #[cfg(all(feature = "native-siglip2", any(all(target_os = "linux", target_arch = "x86_64"), all(target_os = "macos", target_arch = "aarch64"))))]
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}
pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Debug)]
pub struct PreparedImage(Vec<f32>);
impl PreparedImage {
    /// Prepared CHW RGB float32, exactly [1,3,224,224] normalized to [-1,1].
    /// Mathematical parity route, not a source-identity claim.
    pub fn from_chw(x: Vec<f32>) -> Result<Self> {
        if x.len() != 3 * PIXELS || x.iter().any(|v| !v.is_finite() || !(-1.0..=1.0).contains(v)) {
            return Err(Error::Input("fixed CHW bounds"));
        }
        Ok(Self(x))
    }
    /// Oriented opaque RGB8 only. A bounded separable antialias-bilinear
    /// recipe matching Pillow 12.2: widened triangle support, 22-bit
    /// quantized positive weights, horizontal then vertical u8 rounding.
    /// Exact independent native parity remains a qualification gate.
    pub fn from_rgb(w: usize, h: usize, rgb: &[u8]) -> Result<Self> {
        let n = w.checked_mul(h).ok_or(Error::Input("image dimensions overflow"))?;
        if w == 0 || h == 0 || w > MAX_DIM || h > MAX_DIM || n > MAX_PIXELS || n.checked_mul(3) != Some(rgb.len()) {
            return Err(Error::Input("RGB bounds"));
        }
        let out = resize_rgb(w, h, rgb)?;
        let mut chw = vec![0.0; 3 * PIXELS];
        for (i, p) in out.as_chunks::<3>().0.iter().enumerate() {
            for c in 0..3 {
                chw[c * PIXELS + i] = 2.0 * f32::from(p[c]) / 255.0 - 1.0;
            }
        }
        Self::from_chw(chw)
    }
    pub fn as_chw(&self) -> &[f32] {
        &self.0
    }
}
// Pillow 12.2 RGB bilinear uses quantized 22-bit normalized coefficients
// and integer half-up rounding for each separable pass. The reference's
// version is intentionally fixed; Pillow 13 may use a different pass order.
const RESAMPLE_SCALE: i64 = 1 << 22;
fn coefficients(n: usize) -> Vec<Vec<(usize, i64)>> {
    let scale = n as f64 / SIDE as f64;
    let support = scale.max(1.0);
    let inv = 1.0 / support;
    (0..SIDE)
        .map(|i| {
            let center = (i as f64 + 0.5) * scale;
            let start = ((center - support + 0.5).floor().max(0.0) as usize).min(n);
            let end = ((center + support + 0.5).floor().max(0.0) as usize).min(n);
            let p: Vec<_> = (start..end).map(|k| (k, (1.0 - ((k as f64 - center + 0.5) * inv).abs()).max(0.0))).collect();
            let sum = p.iter().map(|(_, a)| a).sum::<f64>();
            p.into_iter().map(|(k, a)| (k, (a / sum * RESAMPLE_SCALE as f64 + 0.5) as i64)).collect()
        })
        .collect()
}
fn resize_rgb(w: usize, h: usize, rgb: &[u8]) -> Result<Vec<u8>> {
    if w == SIDE && h == SIDE {
        return Ok(rgb.to_vec());
    }
    let cx = coefficients(w);
    let cy = coefficients(h);
    let mut tmp = vec![0u8; h * SIDE * 3];
    let mut out = vec![0u8; PIXELS * 3];
    for y in 0..h {
        for (x, ws) in cx.iter().enumerate() {
            for c in 0..3 {
                let v = ws.iter().map(|(k, a)| i64::from(rgb[(y * w + *k) * 3 + c]) * a).sum::<i64>();
                tmp[(y * SIDE + x) * 3 + c] = ((v + RESAMPLE_SCALE / 2) >> 22).clamp(0, 255) as u8;
            }
        }
    }
    for (y, ws) in cy.iter().enumerate() {
        for x in 0..SIDE {
            for c in 0..3 {
                let v = ws.iter().map(|(k, a)| i64::from(tmp[(*k * SIDE + x) * 3 + c]) * a).sum::<i64>();
                out[(y * SIDE + x) * 3 + c] = ((v + RESAMPLE_SCALE / 2) >> 22).clamp(0, 255) as u8;
            }
        }
    }
    Ok(out)
}
#[derive(Clone, Debug)]
pub struct PreparedTokens([u32; CONTEXT]);
impl PreparedTokens {
    /// Fixed candidate contract: Gemma JSON BPE, EOS1, PAD0, no BOS; verify
    /// against the official processor before product activation. No mask in this
    /// contract. Reject unsupported masks rather than silently drop them.
    pub fn from_ids(ids: &[u32]) -> Result<Self> {
        let a: [u32; CONTEXT] = ids.try_into().map_err(|_| Error::Input("token count"))?;
        if a.iter().any(|i| *i >= VOCAB as u32) {
            return Err(Error::Input("vocabulary bounds"));
        }
        let last = a.iter().rposition(|i| *i != 0).ok_or(Error::Input("missing EOS"))?;
        if a[last] != 1 || a[..=last].contains(&0) {
            return Err(Error::Input("EOS/right padding contract"));
        }
        Ok(Self(a))
    }
    pub fn as_ids(&self) -> &[u32; CONTEXT] {
        &self.0
    }
}
/// Finite f64-normalized result for derived retrieval, not a probability or decision.
#[derive(Clone, Debug)]
pub struct Embedding([f32; DIM]);
impl Embedding {
    pub fn from_raw(v: &[f32]) -> Result<Self> {
        let a: [f32; DIM] = v.try_into().map_err(|_| Error::Input("embedding dimension"))?;
        if a.iter().any(|i| !i.is_finite()) {
            return Err(Error::Input("nonfinite feature"));
        }
        let n = a.iter().map(|i| f64::from(*i) * f64::from(*i)).sum::<f64>().sqrt();
        if !n.is_finite() || n <= 1e-12 {
            return Err(Error::Input("zero feature"));
        }
        Ok(Self(a.map(|x| (f64::from(x) / n) as f32)))
    }
    pub fn values(&self) -> &[f32; DIM] {
        &self.0
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tower {
    Image,
    Text,
}
#[cfg(all(feature = "native-siglip2", any(all(target_os = "linux", target_arch = "x86_64"), all(target_os = "macos", target_arch = "aarch64"))))]
mod native;
#[cfg(all(feature = "native-siglip2", any(all(target_os = "linux", target_arch = "x86_64"), all(target_os = "macos", target_arch = "aarch64"))))]
mod schema;
#[cfg(all(
    feature = "native-siglip2",
    any(all(target_os = "linux", target_arch = "x86_64"), all(target_os = "macos", target_arch = "aarch64"))
))]
pub use native::{QualificationTokenizer, QualificationTower};
#[cfg(all(feature = "anonymous-install-qualification", target_os = "linux", target_arch = "x86_64"))]
mod anonymous;
#[cfg(all(feature = "anonymous-install-qualification", target_os = "linux", target_arch = "x86_64"))]
pub use anonymous::{AnonymousQualificationTokenizer, AnonymousQualificationWeights};
#[cfg(test)]
mod tests;
