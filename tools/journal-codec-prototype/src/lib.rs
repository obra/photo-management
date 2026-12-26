//! Isolated diagnostic codec. Never opens a catalog or performs journal recovery.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use flate2::{Compression, Decompress, FlushDecompress, Status, write::ZlibEncoder};
use serde::{Deserialize, Serialize};
use std::io::Write;
pub const CAP: usize = 1024 * 1024;
const MIN_BODY: usize = 512;
const VERSION: u32 = 1005;
const WIRE_CAP: usize = 4 * (CAP + CAP / 1000 + 64).div_ceil(3) + 1024;
const CODEC3: &str = "zlib3-v1";
const CODEC1: &str = "zlib1-v1";
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Bad,
    Newer(u64),
    ProtectedDamage(u64),
    Gap(u64),
}
#[derive(Clone, Copy)]
pub struct VersionGate {
    pub durable_snapshot: u32,
    pub opt_in: bool,
}
impl VersionGate {
    pub fn reader_accepts(max: u32, version: u32) -> bool {
        version <= 30 || (1001..=max).contains(&version)
    }
}
#[derive(Deserialize)]
struct CodecTag {
    codec: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    codec: String,
    n: usize,
    data: String,
}
/// Existing catalog journal framing; CRC over exact stored body.
pub fn record(seq: u64, body: &str) -> String {
    format!("{{\"seq\":{seq},\"crc\":{},\"op\":{body}}}\n", crc32fast::hash(body.as_bytes()))
}
/// Existing selected serialized body (shared/protected/plain).
/// This diagnostic never writes a header; opt-in requires a durable v1005 header.
#[derive(Clone, Copy)]
pub enum Level {
    One,
    Three,
}
#[derive(Clone, Copy)]
pub struct Policy {
    pub level: Level,
    pub min_body: usize,
    pub min_savings_percent: u8,
}
pub const BASELINE_POLICY: Policy = Policy { level: Level::Three, min_body: MIN_BODY, min_savings_percent: 0 };
pub fn encode(seq: u64, body: &str, gate: VersionGate) -> Result<String, Error> {
    encode_with_policy(seq, body, gate, BASELINE_POLICY)
}
pub fn encode_with_policy(seq: u64, body: &str, gate: VersionGate, policy: Policy) -> Result<String, Error> {
    if !VersionGate::reader_accepts(VERSION, gate.durable_snapshot) {
        return Err(Error::Newer(seq));
    }
    if gate.durable_snapshot == VERSION && gate.opt_in && (policy.min_body.max(MIN_BODY)..=CAP).contains(&body.len()) {
        let (level, codec) = match policy.level {
            Level::One => (1, CODEC1),
            Level::Three => (3, CODEC3),
        };
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::new(level));
        encoder.write_all(body.as_bytes()).map_err(|_| Error::ProtectedDamage(seq))?;
        let data = encoder.finish().map_err(|_| Error::ProtectedDamage(seq))?;
        let candidate = serde_json::to_string(&Envelope { codec: codec.into(), n: body.len(), data: STANDARD.encode(data) })
            .map_err(|_| Error::ProtectedDamage(seq))?;
        // CRC decimal widths vary; compare full records.
        let packed = record(seq, &candidate);
        let plain = record(seq, body);
        if packed.len() < plain.len() && packed.len() * 100 <= plain.len() * usize::from(100u8.saturating_sub(policy.min_savings_percent)) {
            return Ok(packed);
        }
        return Ok(plain);
    }
    Ok(record(seq, body))
}
fn split(line: &str) -> Result<(u64, &str), Error> {
    let line = line.strip_suffix('\n').unwrap_or(line);
    let line = line.strip_suffix('\r').unwrap_or(line);
    let x = line.strip_prefix("{\"seq\":").ok_or(Error::Bad)?;
    let (seq, rest) = x.split_once(",\"crc\":").ok_or(Error::Bad)?;
    let (crc, b) = rest.split_once(",\"op\":").ok_or(Error::Bad)?;
    let b = b.strip_suffix('}').ok_or(Error::Bad)?;
    let seq: u64 = seq.parse().map_err(|_| Error::Bad)?;
    let crc: u32 = crc.parse().map_err(|_| Error::Bad)?;
    if crc != crc32fast::hash(b.as_bytes()) {
        return Err(Error::Bad);
    }
    Ok((seq, b))
}
fn unpack(seq: u64, text: &str) -> Result<String, Error> {
    if text.len() > WIRE_CAP {
        return Err(Error::ProtectedDamage(seq));
    }
    let tag: CodecTag = serde_json::from_str(text).map_err(|_| Error::ProtectedDamage(seq))?;
    if !matches!(tag.codec.as_str(), CODEC1 | CODEC3) {
        return Err(Error::Newer(seq));
    }
    let env: Envelope = serde_json::from_str(text).map_err(|_| Error::ProtectedDamage(seq))?;
    if env.n == 0 || env.n > CAP {
        return Err(Error::ProtectedDamage(seq));
    }
    let data = STANDARD.decode(env.data).map_err(|_| Error::ProtectedDamage(seq))?;
    let mut out = vec![0u8; env.n + 1];
    let mut decoder = Decompress::new(true);
    let status = decoder.decompress(&data, &mut out, FlushDecompress::Finish).map_err(|_| Error::ProtectedDamage(seq))?;
    if status != Status::StreamEnd || decoder.total_out() != env.n as u64 || decoder.total_in() != data.len() as u64 {
        return Err(Error::ProtectedDamage(seq));
    }
    out.truncate(env.n);
    String::from_utf8(out).map_err(|_| Error::ProtectedDamage(seq))
}
/// Future app substitutes its actual serde Op/shared/protected reader for the callback.
/// CRC-valid protected data that cannot expand never returns ordinary Bad/torn tail.
pub fn decode(line: &str, max: u32, known: impl Fn(&serde_json::Value) -> bool) -> Result<(u64, String), Error> {
    let (seq, b) = split(line)?;
    // Canonical writer always puts codec first. Bound before envelope parsing.
    let expanded = if b.starts_with("{\"codec\":") {
        if max < VERSION {
            return Err(Error::Newer(seq));
        }
        unpack(seq, b)?
    } else {
        let v: serde_json::Value = serde_json::from_str(b).map_err(|_| Error::Newer(seq))?;
        if v.get("codec").is_some() {
            // Noncanonical protected object, still refuse invalid data.
            if max < VERSION {
                return Err(Error::Newer(seq));
            }
            unpack(seq, b)?
        } else {
            if !known(&v) {
                return Err(Error::Newer(seq));
            }
            return Ok((seq, b.into()));
        }
    };
    let v: serde_json::Value = serde_json::from_str(&expanded).map_err(|_| Error::ProtectedDamage(seq))?;
    if !known(&v) {
        return Err(Error::Newer(seq));
    }
    Ok((seq, expanded))
}
/// Strict synthetic replay check only. No application recovery or mutation.
pub fn replay_sequence<'a>(lines: impl IntoIterator<Item = &'a str>, max: u32, known: impl Fn(&serde_json::Value) -> bool) -> Result<u64, Error> {
    let mut last: u64 = 0;
    for line in lines {
        let (seq, _) = decode(line, max, &known)?;
        if seq <= last {
            continue;
        }
        if last.checked_add(1) != Some(seq) {
            return Err(Error::Gap(seq));
        }
        last = seq;
    }
    Ok(last)
}
