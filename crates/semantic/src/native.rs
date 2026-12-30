//! Fixed B1 CPU model implementation adapted from SigLIP architecture described
//! in HF Transformers v4.50.3 and upstream Candle's siglip.rs (see NOTICE).
//! The implementation intentionally does not support other config/precision/device.
use super::{CONTEXT, DESCRIPTOR, DIM, Embedding, Error, PreparedImage, PreparedTokens, Result, SIDE, Tower, VOCAB, schema::Weights};
use candle_core::{DType, Device, Module, Tensor};
use candle_nn::{Activation, Conv2d, Conv2dConfig, Embedding as Lookup, LayerNorm, Linear};
use std::fs::File;
use tokenizers::{PaddingDirection, PaddingParams, PaddingStrategy, Tokenizer, TruncationParams};
const EPS: f64 = 1e-6;
pub(super) const TOKENIZER_CAP: usize = 36_000_000;
const QUERY_CAP: usize = 2048;

#[derive(Clone, Copy)]
#[allow(dead_code)] // Keep is exercised by synthetic tests; actual fixed input has no mask.
enum Mask<'a> {
    None,
    Keep(&'a [bool]),
}
/// Bounded query/key/value tensors, no causal masking; only explicit keep mask
/// is supported for tiny operator proof. Production candidate uses no mask;
/// if official processor emits one, extend the typed input contract before proof.
fn attention_values(q: &Tensor, k: &Tensor, v: &Tensor, heads: usize, mask: Mask<'_>) -> Result<Tensor> {
    let (b, n, d) = q.dims3()?;
    let (kb, m, kd) = k.dims3()?;
    if b != 1
        || kb != 1
        || v.dims3()? != (1, m, d)
        || d != kd
        || d == 0
        || heads == 0
        || heads > 12
        || d % heads != 0
        || n == 0
        || m == 0
        || n > 196
        || m > 196
        || d > DIM
    {
        return Err(Error::Input("attention fixed bounds"));
    }
    let head = d / heads;
    let split = |t: &Tensor, l: usize| -> Result<Tensor> { Ok(t.reshape((1, l, heads, head))?.transpose(1, 2)?.contiguous()?) };
    let qs = split(q, n)?;
    let ks = split(k, m)?;
    let vs = split(v, m)?;
    let mut scores = (qs.matmul(&ks.t()?)? * (head as f64).sqrt().recip())?;
    if let Mask::Keep(ok) = mask {
        if ok.len() != m || !ok.iter().any(|v| *v) {
            return Err(Error::Input("attention mask bounds"));
        }
        let bias = ok.iter().map(|v| if *v { 0.0f32 } else { f32::MIN }).collect::<Vec<_>>();
        scores = scores.broadcast_add(&Tensor::from_vec(bias, (1, 1, 1, m), &Device::Cpu)?)?;
    }
    let p = candle_nn::ops::softmax_last_dim(&scores)?;
    Ok(p.matmul(&vs)?.transpose(1, 2)?.contiguous()?.reshape((1, n, d))?)
}
fn last_position(x: &Tensor) -> Result<Tensor> {
    let (b, l, _) = x.dims3()?;
    if b != 1 || l == 0 || l > CONTEXT {
        return Err(Error::Input("last position shape"));
    }
    Ok(x.narrow(1, l - 1, 1)?.squeeze(1)?)
}
fn packed_qkv(w: &Tensor, b: &Tensor, h: usize) -> Result<[Linear; 3]> {
    if h == 0 || h > DIM || w.dims() != [3 * h, h] || b.dims() != [3 * h] {
        return Err(Error::Model("packed QKV shape"));
    }
    let one = |i: usize| -> Result<Linear> { Ok(Linear::new(w.narrow(0, i * h, h)?.contiguous()?, Some(b.narrow(0, i * h, h)?.contiguous()?))) };
    Ok([one(0)?, one(1)?, one(2)?])
}
fn linear(w: &mut Weights, p: &str) -> Result<Linear> {
    Ok(Linear::new(w.tensor(&format!("{p}.weight"))?, Some(w.tensor(&format!("{p}.bias"))?)))
}
fn norm(w: &mut Weights, p: &str) -> Result<LayerNorm> {
    Ok(LayerNorm::new(w.tensor(&format!("{p}.weight"))?, w.tensor(&format!("{p}.bias"))?, EPS))
}
struct Attention {
    q: Linear,
    k: Linear,
    v: Linear,
    o: Linear,
}
impl Attention {
    fn separate(w: &mut Weights, p: &str) -> Result<Self> {
        Ok(Self {
            q: linear(w, &format!("{p}.q_proj"))?,
            k: linear(w, &format!("{p}.k_proj"))?,
            v: linear(w, &format!("{p}.v_proj"))?,
            o: linear(w, &format!("{p}.out_proj"))?,
        })
    }
    fn packed(w: &mut Weights, p: &str) -> Result<Self> {
        let qkv = w.tensor(&format!("{p}.in_proj_weight"))?;
        let bias = w.tensor(&format!("{p}.in_proj_bias"))?;
        let [q, k, v] = packed_qkv(&qkv, &bias, DIM)?;
        Ok(Self { q, k, v, o: linear(w, &format!("{p}.out_proj"))? })
    }
    fn forward(&self, q: &Tensor, k: &Tensor, v: &Tensor) -> Result<Tensor> {
        let q = self.q.forward(q)?;
        let k = self.k.forward(k)?;
        let v = self.v.forward(v)?;
        Ok(self.o.forward(&attention_values(&q, &k, &v, DESCRIPTOR.heads, Mask::None)?)?)
    }
}
struct Mlp {
    first: Linear,
    second: Linear,
}
impl Mlp {
    fn load(w: &mut Weights, p: &str) -> Result<Self> {
        Ok(Self { first: linear(w, &format!("{p}.fc1"))?, second: linear(w, &format!("{p}.fc2"))? })
    }
    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        let z = self.first.forward(x)?;
        Ok(self.second.forward(&Activation::GeluPytorchTanh.forward(&z)?)?)
    }
}
struct Layer {
    n1: LayerNorm,
    attention: Attention,
    n2: LayerNorm,
    mlp: Mlp,
}
impl Layer {
    fn load(w: &mut Weights, p: &str) -> Result<Self> {
        Ok(Self {
            n1: norm(w, &format!("{p}.layer_norm1"))?,
            attention: Attention::separate(w, &format!("{p}.self_attn"))?,
            n2: norm(w, &format!("{p}.layer_norm2"))?,
            mlp: Mlp::load(w, &format!("{p}.mlp"))?,
        })
    }
    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        let n = self.n1.forward(x)?;
        let a = (x + &self.attention.forward(&n, &n, &n)?)?;
        let m = self.mlp.forward(&self.n2.forward(&a)?)?;
        Ok((&a + &m)?)
    }
}
struct Encoder(Vec<Layer>);
impl Encoder {
    fn load(w: &mut Weights, p: &str) -> Result<Self> {
        let mut layers = Vec::with_capacity(DESCRIPTOR.layers);
        for i in 0..DESCRIPTOR.layers {
            layers.push(Layer::load(w, &format!("{p}.layers.{i}"))?)
        }
        Ok(Self(layers))
    }
    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        let mut z = x.clone();
        for n in &self.0 {
            z = n.forward(&z)?;
        }
        Ok(z)
    }
}
struct Text {
    embedding: Lookup,
    positions: Tensor,
    encoder: Encoder,
    final_ln: LayerNorm,
    head: Linear,
}
impl Text {
    fn load(w: &mut Weights) -> Result<Self> {
        Ok(Self {
            embedding: Lookup::new(w.tensor("text_model.embeddings.token_embedding.weight")?, DIM),
            positions: w.tensor("text_model.embeddings.position_embedding.weight")?,
            encoder: Encoder::load(w, "text_model.encoder")?,
            final_ln: norm(w, "text_model.final_layer_norm")?,
            head: linear(w, "text_model.head")?,
        })
    }
    fn forward(&self, t: &PreparedTokens) -> Result<Tensor> {
        let ids = Tensor::from_slice(t.as_ids(), (1, CONTEXT), &Device::Cpu)?;
        let x = self.embedding.forward(&ids)?.broadcast_add(&self.positions.unsqueeze(0)?)?;
        let x = self.final_ln.forward(&self.encoder.forward(&x)?)?;
        Ok(self.head.forward(&last_position(&x)?)?)
    }
}
struct MapHead {
    probe: Tensor,
    attn: Attention,
    n: LayerNorm,
    mlp: Mlp,
}
impl MapHead {
    fn load(w: &mut Weights) -> Result<Self> {
        let p = "vision_model.head";
        Ok(Self {
            probe: w.tensor(&format!("{p}.probe"))?,
            attn: Attention::packed(w, &format!("{p}.attention"))?,
            n: norm(w, &format!("{p}.layernorm"))?,
            mlp: Mlp::load(w, &format!("{p}.mlp"))?,
        })
    }
    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        let a = self.attn.forward(&self.probe, x, x)?;
        let z = self.mlp.forward(&self.n.forward(&a)?)?;
        Ok((&a + &z)?.squeeze(1)?)
    }
}
struct Vision {
    patches: Conv2d,
    positions: Tensor,
    encoder: Encoder,
    final_ln: LayerNorm,
    head: MapHead,
}
impl Vision {
    fn load(w: &mut Weights) -> Result<Self> {
        let p = "vision_model.embeddings.patch_embedding";
        let cfg = Conv2dConfig { stride: DESCRIPTOR.patch, ..Default::default() };
        Ok(Self {
            patches: Conv2d::new(w.tensor(&format!("{p}.weight"))?, Some(w.tensor(&format!("{p}.bias"))?), cfg),
            positions: w.tensor("vision_model.embeddings.position_embedding.weight")?,
            encoder: Encoder::load(w, "vision_model.encoder")?,
            final_ln: norm(w, "vision_model.post_layernorm")?,
            head: MapHead::load(w)?,
        })
    }
    fn forward(&self, image: &PreparedImage) -> Result<Tensor> {
        let x = Tensor::from_slice(image.as_chw(), (1, 3, SIDE, SIDE), &Device::Cpu)?;
        let p = self.patches.forward(&x)?;
        if p.dims() != [1, DIM, 14, 14] {
            return Err(Error::Model("patch output shape"));
        }
        let x = p.flatten_from(2)?.transpose(1, 2)?.contiguous()?.broadcast_add(&self.positions.unsqueeze(0)?)?;
        let x = self.final_ln.forward(&self.encoder.forward(&x)?)?;
        self.head.forward(&x)
    }
}
enum Loaded {
    Text(Box<Text>),
    Image(Box<Vision>),
}
/// Qualification only; no Session access, download path, model registry activation,
/// or catalog work. Owns exactly one CPU tower, rejects the other modality.
pub struct QualificationTower {
    loaded: Loaded,
}
impl QualificationTower {
    /// Header-only full typed checkpoint schema admission; no tower allocation.
    pub fn validate_opened_file(file: File, revision: &str, budget: u64) -> Result<()> {
        if revision != DESCRIPTOR.revision { return Err(Error::Model("unapproved source revision")); }
        let _ = Weights::open(file, Tower::Text, budget)?;
        Ok(())
    }

    /// Caller supplies an owned read-only handle to the reviewed explicit staging
    /// file; scope/provenance is outside this math API, not inferred from header.
    /// Budget is approved conservative resident allocation ceiling; not a system
    /// memory measurement. Do not call from product. One tower per process first.
    pub fn load_from_opened_file(file: File, revision: &str, tower: Tower, budget_bytes: u64) -> Result<Self> {
        if revision != DESCRIPTOR.revision {
            return Err(Error::Model("unapproved source revision"));
        }
        let weights = Weights::open(file, tower, budget_bytes)?;
        Self::load_admitted(weights, tower)
    }

    /// Explicit Linux research qualification, not product enablement. This
    /// consumes only a typed already-open anonymous descriptor, never a path.
    /// Caller must own the supervised acquisition and serial worker lifetime;
    /// descriptor admission alone is not installation provenance.
    #[cfg(all(feature = "anonymous-install-qualification", target_os = "linux", target_arch = "x86_64"))]
    pub fn load_from_anonymous_fixture(file: super::AnonymousQualificationWeights, tower: Tower, budget_bytes: u64) -> Result<Self> {
        let weights = Weights::open_anonymous(file, tower, budget_bytes)?;
        Self::load_admitted(weights, tower)
    }

    fn load_admitted(mut weights: Weights, tower: Tower) -> Result<Self> {
        let loaded = match tower {
            Tower::Image => Loaded::Image(Box::new(Vision::load(&mut weights)?)),
            Tower::Text => Loaded::Text(Box::new(Text::load(&mut weights)?)),
        };
        Ok(Self { loaded })
    }
    pub fn raw_image_features(&self, x: &PreparedImage) -> Result<[f32; DIM]> {
        let Loaded::Image(model) = &self.loaded else {
            return Err(Error::Input("wrong provider tower"));
        };
        feature(model.forward(x)?)
    }
    pub fn raw_text_features(&self, x: &PreparedTokens) -> Result<[f32; DIM]> {
        let Loaded::Text(model) = &self.loaded else {
            return Err(Error::Input("wrong provider tower"));
        };
        feature(model.forward(x)?)
    }
    pub fn image_embedding(&self, x: &PreparedImage) -> Result<Embedding> {
        Embedding::from_raw(&self.raw_image_features(x)?)
    }
    pub fn text_embedding(&self, x: &PreparedTokens) -> Result<Embedding> {
        Embedding::from_raw(&self.raw_text_features(x)?)
    }
}
fn feature(x: Tensor) -> Result<[f32; DIM]> {
    if x.dims() != [1, DIM] || x.dtype() != DType::F32 {
        return Err(Error::Model("feature output shape"));
    }
    let v: [f32; DIM] = x.flatten_all()?.to_vec1::<f32>()?.try_into().map_err(|_| Error::Model("feature count"))?;
    Embedding::from_raw(&v)?; // reject nonfinite or zero without losing raw oracle output
    Ok(v)
}
/// Candidate exact public tokenizer data loader. No thread-batch inference or
/// arbitrary remote calls. Rule is intentionally marked qualification pending:
/// official AutoProcessor output is authority on case/padding and mask.
pub struct QualificationTokenizer(Tokenizer);
fn configure(mut t: Tokenizer, expected_vocab: usize) -> Result<QualificationTokenizer> {
    if t.get_vocab_size(true) != expected_vocab || t.token_to_id("<pad>") != Some(0) || t.token_to_id("<eos>") != Some(1) {
        return Err(Error::Model("tokenizer vocabulary/special IDs"));
    }
    t.with_truncation(Some(TruncationParams { max_length: CONTEXT, stride: 0, ..Default::default() }))
        .map_err(|_| Error::Model("tokenizer truncation"))?;
    t.with_padding(Some(PaddingParams {
        strategy: PaddingStrategy::Fixed(CONTEXT),
        direction: PaddingDirection::Right,
        pad_to_multiple_of: None,
        pad_id: 0,
        pad_type_id: 0,
        pad_token: "<pad>".into(),
    }));
    Ok(QualificationTokenizer(t))
}
impl QualificationTokenizer {
    pub fn from_approved_json(bytes: &[u8], revision: &str) -> Result<Self> {
        if revision != DESCRIPTOR.revision || bytes.is_empty() || bytes.len() > TOKENIZER_CAP {
            return Err(Error::Model("tokenizer source/size"));
        }
        // This is trusted staged JSON data, not an arbitrary user-supplied
        // tokenizer file; no network feature. Exact official processor parity
        // remains an explicit release blocker.
        configure(Tokenizer::from_bytes(bytes).map_err(|_| Error::Model("tokenizer JSON"))?, VOCAB)
    }
    /// Same fixed tokenizer parser, with a bounded, typed anonymous
    /// descriptor obtained from this session's supervised fixture acquisition.
    #[cfg(all(feature = "anonymous-install-qualification", target_os = "linux", target_arch = "x86_64"))]
    pub fn from_anonymous_fixture(file: super::AnonymousQualificationTokenizer) -> Result<Self> {
        use std::os::unix::fs::FileExt;
        let (file, len) = file.into_parts();
        let len = usize::try_from(len).map_err(|_| Error::Memory)?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(len).map_err(|_| Error::Memory)?;
        bytes.resize(len, 0);
        file.read_exact_at(&mut bytes, 0)?;
        Self::from_approved_json(&bytes, DESCRIPTOR.revision)
    }

    pub fn prepare(&self, text: &str) -> Result<PreparedTokens> {
        if text.len() > QUERY_CAP {
            return Err(Error::Input("query byte length"));
        }
        // The pinned GemmaTokenizerFast and SiglipProcessor preserve input
        // case despite do_lower_case in the publisher metadata. Let the
        // authored tokenizer JSON perform its own normalization only.
        let output = self.0.encode(text, true).map_err(|_| Error::Input("tokenization failed"))?;
        PreparedTokens::from_ids(output.get_ids())
    }
}
#[cfg(test)]
#[path = "native_tests.rs"]
mod tests;
