//! Strict bounded streaming intake of one owner-approved official F32 file.
//! Metadata validation checks structure/shape, never authenticates origin.
use super::{DESCRIPTOR, Descriptor, Error, Result, Tower};
use candle_core::{Device, Tensor};
use safetensors::tensor::Dtype;
use serde::{
    Deserialize, Deserializer,
    de::{MapAccess, Visitor},
};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{Read, Seek, SeekFrom},
    os::unix::fs::MetadataExt,
};
pub(super) const MAX_HEADER: usize = 4 * 1024 * 1024;
pub(super) const MAX_BYTES: u64 = 1_600_000_000;
const MAX_ELEMENTS: usize = 200_000_000;
const MAX_NAMES: usize = 512;
const HEADROOM: u64 = 192 * 1024 * 1024;
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    dtype: Dtype,
    shape: Vec<usize>,
    data_offsets: [u64; 2],
}
#[derive(Debug)]
struct Header(BTreeMap<String, Entry>);
struct Metadata;
impl<'de> Deserialize<'de> for Metadata {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Metadata;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("unique string metadata")
            }
            fn visit_map<M: MapAccess<'de>>(self, mut m: M) -> std::result::Result<Metadata, M::Error> {
                let mut seen = BTreeMap::new();
                while let Some((k, v)) = m.next_entry::<String, String>()? {
                    if k.len() > 256 || v.len() > 4096 || seen.len() >= 32 || seen.insert(k, v).is_some() {
                        return Err(serde::de::Error::custom("metadata bounds/duplicate"));
                    }
                }
                Ok(Metadata)
            }
        }
        d.deserialize_map(V)
    }
}
impl<'de> Deserialize<'de> for Header {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Header;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("exact safetensors header map")
            }
            fn visit_map<M: MapAccess<'de>>(self, mut m: M) -> std::result::Result<Header, M::Error> {
                let mut out = BTreeMap::new();
                let mut seen_meta = false;
                while let Some(k) = m.next_key::<String>()? {
                    if k == "__metadata__" {
                        if seen_meta {
                            return Err(serde::de::Error::custom("duplicate metadata"));
                        }
                        seen_meta = true;
                        let _: Metadata = m.next_value()?;
                        continue;
                    }
                    if k.is_empty() || k.len() > 256 || out.len() >= MAX_NAMES || out.contains_key(&k) {
                        return Err(serde::de::Error::custom("name bound or duplicate"));
                    }
                    let entry: Entry = m.next_value()?;
                    out.insert(k, entry);
                }
                Ok(Header(out))
            }
        }
        d.deserialize_map(V)
    }
}
fn elements(shape: &[usize]) -> Result<usize> {
    if shape.len() > 8 || shape.iter().any(|d| *d == 0 || *d > 256_000) {
        return Err(Error::Model("tensor dimension bounds"));
    }
    let n = shape.iter().try_fold(1usize, |a, d| a.checked_mul(*d)).ok_or(Error::Model("tensor shape overflow"))?;
    if n > MAX_ELEMENTS {
        return Err(Error::Model("tensor element bounds"));
    }
    Ok(n)
}
fn bytes(shape: &[usize]) -> Result<u64> {
    let width = Dtype::F32.bitsize() / 8;
    let n = elements(shape)?.checked_mul(width).ok_or(Error::Model("tensor byte length overflow"))?;
    u64::try_from(n).map_err(|_| Error::Model("tensor byte length conversion"))
}
fn validate_header(header: &[u8], data_len: u64, expected: &BTreeMap<String, Vec<usize>>) -> Result<BTreeMap<String, Entry>> {
    if header.is_empty() || header.len() > MAX_HEADER || data_len > MAX_BYTES {
        return Err(Error::Model("header/payload bound"));
    }
    let Header(entries) = serde_json::from_slice(header)?;
    if entries.len() != expected.len() || entries.is_empty() {
        return Err(Error::Model("tensor count not exact"));
    }
    let mut ranges = Vec::with_capacity(entries.len());
    for (name, e) in &entries {
        if e.dtype != Dtype::F32 || expected.get(name) != Some(&e.shape) {
            return Err(Error::Model("tensor inventory shape/dtype mismatch"));
        }
        let [lo, hi] = e.data_offsets;
        if hi.checked_sub(lo) != Some(bytes(&e.shape)?) || hi > data_len {
            return Err(Error::Model("tensor data bounds"));
        }
        ranges.push((lo, hi));
    }
    ranges.sort_unstable();
    let mut pos = 0;
    for (lo, hi) in ranges {
        if lo != pos {
            return Err(Error::Model("overlap or gap in tensor data"));
        }
        pos = hi;
    }
    if pos != data_len {
        return Err(Error::Model("unclaimed tensor bytes"));
    }
    Ok(entries)
}
fn affine(map: &mut BTreeMap<String, Vec<usize>>, prefix: &str, output: usize, input: usize) {
    map.insert(format!("{prefix}.weight"), vec![output, input]);
    map.insert(format!("{prefix}.bias"), vec![output]);
}
fn norm(map: &mut BTreeMap<String, Vec<usize>>, prefix: &str, width: usize) {
    map.insert(format!("{prefix}.weight"), vec![width]);
    map.insert(format!("{prefix}.bias"), vec![width]);
}
fn mlp(map: &mut BTreeMap<String, Vec<usize>>, prefix: &str, d: Descriptor) {
    affine(map, &format!("{prefix}.fc1"), d.intermediate, d.width);
    affine(map, &format!("{prefix}.fc2"), d.width, d.intermediate);
}
fn encoder(map: &mut BTreeMap<String, Vec<usize>>, prefix: &str, d: Descriptor) {
    for i in 0..d.layers {
        let p = format!("{prefix}.layers.{i}");
        for name in ["q_proj", "k_proj", "v_proj", "out_proj"] {
            affine(map, &format!("{p}.self_attn.{name}"), d.width, d.width);
        }
        norm(map, &format!("{p}.layer_norm1"), d.width);
        norm(map, &format!("{p}.layer_norm2"), d.width);
        mlp(map, &format!("{p}.mlp"), d);
    }
}
/// Candidate exact schema from official built-in architecture, unverified against
/// actual checkpoint until independent approved reference job. Never accept extras.
pub(super) fn expected_schema() -> BTreeMap<String, Vec<usize>> {
    let d = DESCRIPTOR;
    let mut m = BTreeMap::new();
    m.insert("text_model.embeddings.token_embedding.weight".into(), vec![d.vocab, d.width]);
    m.insert("text_model.embeddings.position_embedding.weight".into(), vec![d.context, d.width]);
    encoder(&mut m, "text_model.encoder", d);
    norm(&mut m, "text_model.final_layer_norm", d.width);
    affine(&mut m, "text_model.head", d.width, d.width);
    m.insert("vision_model.embeddings.patch_embedding.weight".into(), vec![d.width, 3, d.patch, d.patch]);
    m.insert("vision_model.embeddings.patch_embedding.bias".into(), vec![d.width]);
    m.insert("vision_model.embeddings.position_embedding.weight".into(), vec![d.patches, d.width]);
    encoder(&mut m, "vision_model.encoder", d);
    norm(&mut m, "vision_model.post_layernorm", d.width);
    let p = "vision_model.head";
    m.insert(format!("{p}.probe"), vec![1, 1, d.width]);
    m.insert(format!("{p}.attention.in_proj_weight"), vec![3 * d.width, d.width]);
    m.insert(format!("{p}.attention.in_proj_bias"), vec![3 * d.width]);
    affine(&mut m, &format!("{p}.attention.out_proj"), d.width, d.width);
    norm(&mut m, &format!("{p}.layernorm"), d.width);
    mlp(&mut m, &format!("{p}.mlp"), d);
    // These learned scalars are not used for cosine search. Check exact payload
    // inventory (shape [1] is candidate from Candle; real reference must confirm).
    m.insert("logit_scale".into(), vec![1]);
    m.insert("logit_bias".into(), vec![1]);
    m
}
fn prefix(t: Tower) -> &'static str {
    match t {
        Tower::Image => "vision_model.",
        Tower::Text => "text_model.",
    }
}
pub(super) fn resident_bytes(t: Tower) -> Result<u64> {
    expected_schema().iter().filter(|(k, _)| k.starts_with(prefix(t))).try_fold(0u64, |a, (_, s)| a.checked_add(bytes(s)?).ok_or(Error::Memory))
}
/// A conservative declared qualification budget floor only, not measured RSS
/// or OS memory admission; caller must provide actual available headroom.
pub(super) fn admit(t: Tower, approved_budget: u64) -> Result<()> {
    let need = resident_bytes(t)?.checked_add(HEADROOM).ok_or(Error::Memory)?;
    if approved_budget < need {
        return Err(Error::Memory);
    }
    Ok(())
}
pub(super) struct Weights {
    file: File,
    entries: BTreeMap<String, Entry>,
    data_start: u64,
    tower: Tower,
}
impl Weights {
    pub(super) fn open(file: File, tower: Tower, budget: u64) -> Result<Self> {
        admit(tower, budget)?;
        let meta = file.metadata()?;
        if !meta.is_file() || meta.nlink() != 1 || meta.len() > MAX_BYTES || meta.len() < 9 {
            return Err(Error::Model("bounded owned regular file required"));
        }
        Self::open_admitted(file, meta.len(), tower)
    }

    #[cfg(all(feature = "anonymous-install-qualification", target_os = "linux", target_arch = "x86_64"))]
    pub(super) fn open_anonymous(file: super::AnonymousQualificationWeights, tower: Tower, budget: u64) -> Result<Self> {
        admit(tower, budget)?;
        let (file, len) = file.into_parts();
        Self::open_admitted(file, len, tower)
    }

    // The two distinct admissions above are the only entrances. Both use
    // the same bounded parser and exact full checkpoint tensor inventory.
    fn open_admitted(mut file: File, file_len: u64, tower: Tower) -> Result<Self> {
        file.seek(SeekFrom::Start(0))?;
        let mut b = [0u8; 8];
        file.read_exact(&mut b)?;
        let len = usize::try_from(u64::from_le_bytes(b)).map_err(|_| Error::Model("header length"))?;
        if len == 0 || len > MAX_HEADER {
            return Err(Error::Model("header length"));
        }
        let start = 8u64.checked_add(len as u64).ok_or(Error::Model("header overflow"))?;
        let data = file_len.checked_sub(start).ok_or(Error::Model("truncated header"))?;
        let mut h = vec![0u8; len];
        file.read_exact(&mut h)?;
        let entries = validate_header(&h, data, &expected_schema())?;
        Ok(Self { file, entries, data_start: start, tower })
    }
    pub(super) fn tensor(&mut self, name: &str) -> Result<Tensor> {
        if !name.starts_with(prefix(self.tower)) {
            return Err(Error::Model("cross-tower read refused"));
        }
        let e = self.entries.get(name).ok_or(Error::Model("missing approved tensor"))?;
        let n = elements(&e.shape)?;
        let mut data = Vec::new();
        data.try_reserve_exact(n).map_err(|_| Error::Memory)?;
        self.file.seek(SeekFrom::Start(self.data_start.checked_add(e.data_offsets[0]).ok_or(Error::Model("offset overflow"))?))?;
        let mut buf = [0u8; 64 * 1024];
        let mut left = n;
        while left > 0 {
            let count = left.min(buf.len() / 4);
            let span = count * 4;
            self.file.read_exact(&mut buf[..span])?;
            for bytes in buf[..span].as_chunks::<4>().0 {
                let v = f32::from_le_bytes(*bytes);
                if !v.is_finite() {
                    return Err(Error::Model("nonfinite weight"));
                }
                data.push(v);
            }
            left -= count;
        }
        Ok(Tensor::from_vec(data, e.shape.as_slice(), &Device::Cpu)?)
    }
}
#[cfg(test)]
#[path = "schema_tests.rs"]
mod tests;
