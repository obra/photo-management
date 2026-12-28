//! Frozen, wholly authored data-only native qualification. No source-photo
//! paths, external corpora or network; reference numbers are from independent
//! prior HDF5/NumPy evaluation, not produced from the graph under test.
use super::{MODEL_BYTES, MODEL_ID, Nima, PREPROCESS_REV, read_logits};

#[derive(serde::Deserialize)]
struct Expected {
    name: String,
    source_size: [usize; 2],
    logits: [f64; 10],
    distribution: [f64; 10],
    mean: f64,
    distribution_sd: f64,
}

#[derive(Debug, serde::Serialize)]
pub struct ReferenceRow {
    pub name: String,
    pub logit_max_error: f64,
    pub distribution_max_error: f64,
    pub mean_error: f64,
    pub dispersion_error: f64,
}

#[derive(Debug, serde::Serialize)]
pub struct ReferenceProof {
    pub model_id: &'static str,
    pub model_bytes: usize,
    pub preprocess_revision: u32,
    pub count: usize,
    pub rows: Vec<ReferenceRow>,
}

fn expected() -> Result<Vec<Expected>, String> {
    let rows: Vec<Expected> = serde_json::from_str(include_str!("authored_expected.json")).map_err(|e| e.to_string())?;
    let expected = ["black_5x7", "white_5x7", "asymmetric_7x5", "pillow_tie_512x7"];
    if rows.iter().map(|r| r.name.as_str()).eq(expected) { Ok(rows) } else { Err("expected exactly four frozen authored cases".into()) }
}

fn source_pixels(row: &Expected) -> Result<Vec<u8>, String> {
    let [width, height] = row.source_size;
    let shape = match row.name.as_str() {
        "black_5x7" | "white_5x7" => [5, 7],
        "asymmetric_7x5" => [7, 5],
        "pillow_tie_512x7" => [512, 7],
        _ => return Err("unknown authored case".into()),
    };
    if row.source_size != shape {
        return Err("incorrect authored geometry".into());
    }
    let mut out = Vec::with_capacity(width * height * 3);
    for y in 0..height {
        for x in 0..width {
            for c in 0..3 {
                let v = match row.name.as_str() {
                    "black_5x7" => 0,
                    "white_5x7" => 255,
                    "asymmetric_7x5" => (29 * y + 47 * x + 61 * c) % 256,
                    "pillow_tie_512x7" => (11 * y + 37 * x + 71 * c) % 256,
                    _ => return Err("unknown authored case".into()),
                };
                out.push(u8::try_from(v).map_err(|e| e.to_string())?);
            }
        }
    }
    Ok(out)
}

/// Qualification only. The caller admits an approved exact generated model;
/// a graph passing four numerical cases is not an arbitrary model trust root.
pub(super) fn run(bytes: &[u8], cancelled: impl Fn() -> bool) -> Result<(Nima, ReferenceProof), String> {
    if cancelled() {
        return Err("native reference cancelled".into());
    }
    let model = Nima::from_accepted_model_bytes(bytes).map_err(|e| e.to_string())?;
    let mut results = Vec::new();
    for expected in expected()? {
        if cancelled() {
            return Err("native reference cancelled".into());
        }
        let pixels = source_pixels(&expected)?;
        let [width, height] = expected.source_size;
        let logits = model.logits(width, height, 3, &pixels).map_err(|e| e.to_string())?;
        let score = read_logits(logits).map_err(|e| e.to_string())?;
        let max_error = |a: [f32; 10], b: [f64; 10]| a.into_iter().zip(b).map(|(a, b)| (f64::from(a) - b).abs()).fold(0.0_f64, f64::max);
        let row = ReferenceRow {
            name: expected.name,
            logit_max_error: max_error(logits, expected.logits),
            distribution_max_error: max_error(score.distribution, expected.distribution),
            mean_error: (f64::from(score.mean) - expected.mean).abs(),
            dispersion_error: (f64::from(score.rating_dispersion) - expected.distribution_sd).abs(),
        };
        if ![(row.logit_max_error, 2e-4), (row.distribution_max_error, 2e-5), (row.mean_error, 2e-4), (row.dispersion_error, 2e-4)]
            .into_iter()
            .all(|(value, limit)| value.is_finite() && value < limit)
        {
            return Err(format!("authored reference mismatch: {row:?}"));
        }
        results.push(row);
    }
    if cancelled() {
        return Err("native reference cancelled".into());
    }
    Ok((
        model,
        ReferenceProof { model_id: MODEL_ID, model_bytes: MODEL_BYTES, preprocess_revision: PREPROCESS_REV, count: results.len(), rows: results },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs::File,
        io::{Read, Write},
        path::PathBuf,
    };

    #[test]
    fn authored_reference_fixture_recipes_are_bounded() -> Result<(), String> {
        for row in expected()? {
            let bytes = source_pixels(&row)?;
            assert_eq!(bytes.len(), row.source_size[0] * row.source_size[1] * 3);
            assert!(row.logits.iter().all(|x| x.is_finite()));
            assert!((row.distribution.iter().sum::<f64>() - 1.0).abs() < 1e-10);
            assert!((1.0..=10.0).contains(&row.mean));
            assert!((0.0..=4.5).contains(&row.distribution_sd));
        }
        Ok(())
    }

    #[cfg(all(
        feature = "embedded-aesthetics-v1",
        any(all(target_os = "linux", target_arch = "x86_64"), all(target_os = "macos", target_arch = "aarch64"))
    ))]
    #[test]
    fn embedded_nima_binary_data_matches_all_authored_references() -> Result<(), String> {
        let (_, proof) = super::super::load_embedded_model(|| false)?;
        assert_eq!(proof.count, 4);
        Ok(())
    }

    #[test]
    #[ignore = "explicit pinned model qualification job only; requires exact freshly generated CI model"]
    fn pinned_nima_ci_reference_qualification() -> Result<(), String> {
        let path = PathBuf::from(std::env::var_os("TESTSTRIP_NIMA_CI_MODEL").ok_or("exact pinned CI model path required")?);
        let meta = std::fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
        if !meta.is_file() || meta.len() != MODEL_BYTES as u64 {
            return Err("wrong CI model object or length".into());
        }
        let mut bytes = Vec::with_capacity(MODEL_BYTES);
        File::open(&path).map_err(|e| e.to_string())?.take(MODEL_BYTES as u64 + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
        let (_, proof) = run(&bytes, || false)?;
        assert_eq!(proof.count, 4);
        let report = serde_json::json!({
            "status": "PASS", "scope": "native four authored frozen cases, no production installer or user consent",
            "source": std::env::var("GITHUB_SHA").map_err(|e| e.to_string())?,
            "workflowRun": std::env::var("GITHUB_RUN_ID").map_err(|e| e.to_string())?,
            "os": std::env::consts::OS, "arch": std::env::consts::ARCH, "native": proof,
        });
        let output = PathBuf::from(std::env::var_os("TESTSTRIP_NIMA_CI_NATIVE_REPORT").ok_or("native report path required")?);
        let mut f = std::fs::OpenOptions::new().create_new(true).write(true).open(output).map_err(|e| e.to_string())?;
        writeln!(f, "{}", serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        Ok(())
    }
}
