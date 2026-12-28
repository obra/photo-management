//! Optional model-only aesthetic inference using the existing bounded graph executor.
//! No file or network IO. Call only with accepted, source-pinned canonical model bytes.
use crate::{
    graph,
    net::{Net, Tensor},
};

#[cfg(any(
    test,
    all(
        feature = "embedded-aesthetics-v1",
        any(all(target_os = "linux", target_arch = "x86_64"), all(target_os = "macos", target_arch = "aarch64"))
    )
))]
mod ci_reference;

#[cfg(all(
    feature = "embedded-aesthetics-v1",
    any(all(target_os = "linux", target_arch = "x86_64"), all(target_os = "macos", target_arch = "aarch64"))
))]
pub use ci_reference::ReferenceProof;

pub const MODEL_ID: &str = "idealo-nima-mobilenetv1-aesthetic-keras216-canonical-v1";
pub const MODEL_BYTES: usize = 12_978_595;
pub const PREPROCESS_REV: u32 = 1;
/// A supported opt-in build contains the exact model in immutable binary data.
/// There is no runtime file path, environment lookup, downloader or import.
pub const fn embedded_model_available() -> bool {
    cfg!(all(
        feature = "embedded-aesthetics-v1",
        any(all(target_os = "linux", target_arch = "x86_64"), all(target_os = "macos", target_arch = "aarch64"))
    ))
}

#[cfg(all(
    feature = "embedded-aesthetics-v1",
    any(all(target_os = "linux", target_arch = "x86_64"), all(target_os = "macos", target_arch = "aarch64"))
))]
static EMBEDDED_NIMA_V1: &[u8; MODEL_BYTES] = include_bytes!(env!("TESTSTRIP_NIMA_EMBEDDED_MODEL"));

#[cfg(all(
    feature = "embedded-aesthetics-v1",
    any(all(target_os = "linux", target_arch = "x86_64"), all(target_os = "macos", target_arch = "aarch64"))
))]
pub fn load_embedded_model(cancelled: impl Fn() -> bool) -> Result<(Nima, ReferenceProof), String> {
    ci_reference::run(EMBEDDED_NIMA_V1, cancelled)
}

const SIDE: usize = 224;
const PLANE: usize = SIDE * SIDE;
const INPUT: [usize; 4] = [1, 3, SIDE, SIDE];
const MAX_SOURCE_PIXELS: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    pub mean: f32,
    /// Predicted rater disagreement, NOT confidence.
    pub rating_dispersion: f32,
    pub distribution: [f32; 10],
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("aesthetics model unavailable or invalid: {0}")]
    Model(String),
    #[error("invalid rendered aesthetic input")]
    Input,
    #[error("aesthetics model failed: {0}")]
    Inference(String),
    #[error("invalid aesthetics score distribution")]
    Distribution,
}

/// Bounded, opaque input created only by the checked whole-frame preprocessor.
#[derive(Clone, Debug, PartialEq)]
pub struct PreparedInput(Tensor);

pub struct Nima {
    net: Net,
}

impl Nima {
    /// Caller owns optional-model provenance, accepted license and approved
    /// install validation. Shape/size checks are NOT source authentication.
    pub fn from_accepted_model_bytes(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() != MODEL_BYTES {
            return Err(Error::Model("unexpected model byte length".into()));
        }
        let g = graph::load(bytes).map_err(|e| Error::Model(e.to_string()))?;
        if g.inputs.len() != 1
            || g.inputs.first().is_none_or(|(name, shape)| name != "input" || shape.as_slice() != INPUT)
            || g.outputs.len() != 1
            || g.outputs.first().is_none_or(|name| name != "logits")
            || g.nodes.len() != 165
            || g.weights.len() != 138
            || g.nodes
                .iter()
                .any(|n| !matches!(n.op.as_str(), "Conv" | "BatchNormalization" | "Relu" | "Sub" | "GlobalAveragePool" | "Flatten" | "Gemm"))
        {
            return Err(Error::Model("unexpected model signature".into()));
        }
        Self::from_graph(g)
    }

    // Separate checked graph boundary; tests generate tiny graphs in memory.
    fn from_graph(g: graph::Graph) -> Result<Self, Error> {
        if g.inputs.len() != 1
            || g.inputs.first().is_none_or(|(name, shape)| name != "input" || shape.as_slice() != INPUT)
            || g.outputs.len() != 1
            || g.outputs.first().is_none_or(|name| name != "logits")
        {
            return Err(Error::Model("unexpected graph input/output signature".into()));
        }
        let net = Net::new(g).map_err(|e| Error::Model(e.to_string()))?;
        let shapes = net.validate_input(&INPUT).map_err(|e| Error::Model(e.to_string()))?;
        if shapes.len() != 1 || shapes.first().is_none_or(|s| s.as_slice() != [1, 10]) {
            return Err(Error::Model("expected one [1,10] logit output".into()));
        }
        Ok(Self { net })
    }

    pub fn logits(&self, width: usize, height: usize, channels: usize, rendered: &[u8]) -> Result<[f32; 10], Error> {
        self.logits_prepared(prepare(width, height, channels, rendered)?)
    }

    fn logits_prepared(&self, input: PreparedInput) -> Result<[f32; 10], Error> {
        let result = self.net.run(input.0).map_err(|e| Error::Inference(e.to_string()))?;
        let [(name, tensor)] = result.as_slice() else {
            return Err(Error::Inference("expected one output".into()));
        };
        if name != "logits" || tensor.shape.as_slice() != [1, 10] || tensor.data.iter().any(|v| !v.is_finite()) {
            return Err(Error::Inference("malformed logits".into()));
        }
        tensor.data.as_slice().try_into().map_err(|_| Error::Inference("wrong logit count".into()))
    }

    pub fn score(&self, width: usize, height: usize, channels: usize, rendered: &[u8]) -> Result<Reading, Error> {
        self.score_prepared(prepare(width, height, channels, rendered)?)
    }

    pub fn score_prepared(&self, input: PreparedInput) -> Result<Reading, Error> {
        read_logits(self.logits_prepared(input)?)
    }
}

pub fn prepare(width: usize, height: usize, channels: usize, rendered: &[u8]) -> Result<PreparedInput, Error> {
    preprocess(width, height, channels, rendered).map(PreparedInput)
}

/// Pillow 13 nearest affine sampling. Repeated f64 increment intentionally
/// matches boundary ties at e.g. 512→224, unlike the naive integer formula.
fn nearest_axis(n: usize) -> [usize; SIDE] {
    let scale = n as f64 / SIDE as f64;
    let mut pos = scale * 0.5;
    std::array::from_fn(|_| {
        let i = (pos as usize).min(n.saturating_sub(1));
        pos += scale;
        i
    })
}

/// Input is CURRENT oriented, color-managed, opaque display pixels, not raw
/// original data/EXIF. Reject RGBA transparency rather than score hidden RGB.
pub fn preprocess(width: usize, height: usize, channels: usize, rendered: &[u8]) -> Result<Tensor, Error> {
    if !matches!(channels, 3 | 4)
        || width == 0
        || height == 0
        || width.checked_mul(height).is_none_or(|p| p > MAX_SOURCE_PIXELS)
        || width.checked_mul(height).and_then(|p| p.checked_mul(channels)) != Some(rendered.len())
        || (channels == 4 && rendered.as_chunks::<4>().0.iter().any(|p| p.last() != Some(&255)))
    {
        return Err(Error::Input);
    }
    let xs = nearest_axis(width);
    let ys = nearest_axis(height);
    let mut data = vec![0.0f32; PLANE * 3];
    for (y, sy) in ys.into_iter().enumerate() {
        for (x, sx) in xs.into_iter().enumerate() {
            let source = (sy * width + sx) * channels;
            let rgb = rendered.get(source..source + 3).ok_or(Error::Input)?;
            for (c, &v) in rgb.iter().enumerate() {
                let to = data.get_mut(c * PLANE + y * SIDE + x).ok_or(Error::Input)?;
                *to = f32::from(v) / 127.5 - 1.0;
            }
        }
    }
    Tensor::new(INPUT.to_vec(), data).map_err(|_| Error::Input)
}

pub fn read_logits(logits: [f32; 10]) -> Result<Reading, Error> {
    if logits.iter().any(|v| !v.is_finite()) {
        return Err(Error::Distribution);
    }
    let max = logits.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let w = logits.map(|v| (f64::from(v) - f64::from(max)).exp());
    let den: f64 = w.iter().sum();
    if !den.is_finite() || den <= 0.0 {
        return Err(Error::Distribution);
    }
    let p = w.map(|v| v / den);
    // Ten nonnegative terms, bounded by normalized exponentials. Allow
    // only tiny f64 summation roundoff, not a materially invalid score.
    const ROUNDOFF: f64 = 128.0 * f64::EPSILON;
    let total: f64 = p.iter().sum();
    if p.iter().any(|v| !v.is_finite() || !(0.0..=1.0).contains(v)) || (total - 1.0).abs() > ROUNDOFF {
        return Err(Error::Distribution);
    }
    let mean: f64 = p.iter().enumerate().map(|(i, &v)| (i + 1) as f64 * v).sum();
    if !mean.is_finite() || !(1.0 - ROUNDOFF..=10.0 + ROUNDOFF).contains(&mean) {
        return Err(Error::Distribution);
    }
    let mean = mean.clamp(1.0, 10.0);
    let variance: f64 = p.iter().enumerate().map(|(i, &v)| ((i + 1) as f64 - mean).powi(2) * v).sum();
    if !variance.is_finite() || variance < 0.0 {
        return Err(Error::Distribution);
    }
    Ok(Reading { distribution: p.map(|v| v as f32), mean: mean as f32, rating_dispersion: variance.sqrt() as f32 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distribution_is_not_a_confidence_or_rating_override() -> Result<(), Error> {
        let r = read_logits([0.0; 10])?;
        assert!((r.mean - 5.5).abs() < 1e-6);
        assert!((r.distribution.iter().sum::<f32>() - 1.0).abs() < 1e-6);
        assert!((r.rating_dispersion - 8.25f32.sqrt()).abs() < 1e-6);
        assert!(read_logits([f32::NAN; 10]).is_err());
        assert!(read_logits([f32::INFINITY; 10]).is_err());
        let mut logits = [-f32::MAX; 10];
        if let Some(last) = logits.last_mut() {
            *last = f32::MAX;
        }
        assert_eq!(read_logits(logits)?.mean, 10.0);
        Ok(())
    }

    #[test]
    fn valid_finite_near_terminal_distribution_survives_f64_roundoff() -> Result<(), Error> {
        // Finite f32 logits give a normalized distribution near bin 10. In
        // f64 the computed mean may round to 10.000000000000002, not a
        // malformed distribution. No tolerance for NaN/Inf.
        let mut logits = [-83.00877, -83.50587, -77.29285, -86.81061, -77.08698, -67.2521, -52.63873, -38.48366, -35.74891, 0.0];
        let last = read_logits(logits)?;
        assert_eq!(last.mean, 10.0);
        assert!(last.rating_dispersion.is_finite() && last.rating_dispersion >= 0.0);
        assert!(last.distribution.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v)));
        assert!((last.distribution.iter().sum::<f32>() - 1.0).abs() <= 1e-6);
        logits.reverse();
        let first = read_logits(logits)?;
        assert_eq!(first.mean, 1.0);
        assert!(first.rating_dispersion.is_finite() && first.rating_dispersion >= 0.0);
        assert!(read_logits([f32::NAN; 10]).is_err());
        assert!(read_logits([f32::INFINITY; 10]).is_err());
        assert!(read_logits([f32::NEG_INFINITY; 10]).is_err());
        Ok(())
    }

    #[test]
    fn preprocessor_fails_closed_and_normalizes_rgb() -> Result<(), Error> {
        let t = preprocess(1, 1, 3, &[0, 128, 255])?;
        assert_eq!(t.shape, INPUT);
        let mut planes = t.data.as_chunks::<PLANE>().0.iter();
        assert!(planes.next().is_some_and(|p| p.iter().all(|&v| v == -1.0)));
        assert!(planes.next().is_some_and(|p| p.iter().all(|&v| v == 128.0f32 / 127.5 - 1.0)));
        assert!(planes.next().is_some_and(|p| p.iter().all(|&v| v == 1.0)));
        assert!(preprocess(1, 1, 4, &[0, 0, 0, 0]).is_err());
        assert!(preprocess(1, 1, 3, &[0, 0]).is_err());
        assert!(preprocess(0, 10, 3, &[]).is_err());
        assert!(preprocess(usize::MAX, 10, 3, &[]).is_err());
        assert!(Nima::from_accepted_model_bytes(&[]).is_err());
        Ok(())
    }
    // Test-only tiny in-memory graph. No asset fetch. For a solid RGB
    // [-1,+1,-1], pooled channels equal the constants exactly.
    fn tiny_graph(output_count: usize) -> graph::Graph {
        use crate::graph::{Attr, Data, Node, Weight};
        use std::collections::HashMap;
        let node = |op: &str, inputs: &[&str], output: &str, attrs| Node {
            op: op.into(),
            inputs: inputs.iter().map(|s| (*s).into()).collect(),
            outputs: vec![output.into()],
            attrs,
        };
        let mut dense = Vec::with_capacity(3 * output_count);
        for c in [1.0, 2.0, 3.0] {
            dense.extend(std::iter::repeat_n(c, output_count));
        }
        let bias = (0..output_count).map(|i| i as f32 * 0.25).collect();
        graph::Graph {
            inputs: vec![("input".into(), INPUT.to_vec())],
            outputs: vec!["logits".into()],
            nodes: vec![
                node("GlobalAveragePool", &["input"], "pool", HashMap::new()),
                node("Flatten", &["pool"], "flat", HashMap::from([("axis".into(), Attr::Int(1))])),
                node("Gemm", &["flat", "dense", "bias"], "logits", HashMap::new()),
            ],
            weights: HashMap::from([
                ("dense".into(), Weight { dims: vec![3, output_count], data: Data::F32(dense) }),
                ("bias".into(), Weight { dims: vec![output_count], data: Data::F32(bias) }),
            ]),
        }
    }

    #[test]
    fn generated_graph_runs_real_native_executor() -> Result<(), Error> {
        let model = Nima::from_graph(tiny_graph(10))?;
        let got = model.logits(1, 1, 3, &[0, 255, 0])?;
        let expected = std::array::from_fn(|i| -2.0 + i as f32 * 0.25);
        for (a, b) in got.iter().zip(expected) {
            assert!((a - b).abs() <= 1e-6);
        }
        let score = model.score(1, 1, 4, &[0, 255, 0, 255])?;
        assert_eq!(score, read_logits(expected)?);
        assert!(model.score(1, 1, 4, &[0, 255, 0, 254]).is_err());
        Ok(())
    }

    #[test]
    fn prepared_input_runs_the_same_native_model_without_another_source_parse() -> Result<(), Error> {
        let model = Nima::from_graph(tiny_graph(10))?;
        let rgb = [3, 80, 249, 20, 150, 5];
        let prepared = prepare(2, 1, 3, &rgb)?;
        assert_eq!(model.score_prepared(prepared)?, model.score(2, 1, 3, &rgb)?);
        assert!(prepare(1, 1, 4, &[0, 0, 0, 0]).is_err());
        Ok(())
    }

    #[test]
    fn malformed_generated_graph_fails_before_inference() {
        assert!(Nima::from_graph(tiny_graph(9)).is_err());
        let mut g = tiny_graph(10);
        if let Some(node) = g.nodes.first_mut() {
            node.op = "UnknownUnsafeOp".into();
        }
        assert!(Nima::from_graph(g).is_err());
        let mut g = tiny_graph(10);
        if let Some(weight) = g.weights.get_mut("bias") {
            weight.data = graph::Data::F32(vec![f32::NAN; 10]);
        }
        assert!(Nima::from_graph(g).is_err());
        let mut g = tiny_graph(10);
        if let Some((_, shape)) = g.inputs.first_mut() {
            *shape = vec![1, 3, 64, 64];
        }
        assert!(Nima::from_graph(g).is_err());
    }
}

#[cfg(test)]
mod fixture_tests;
