// Proposed test-only module, include under aesthetic.rs. Not compiled.
// Explicitly run the ignored private fixture test on both native targets.
// No silent skip.
use super::{MODEL_BYTES, Nima, preprocess};
use serde::Deserialize;
use std::io::Read;
use std::path::PathBuf;

#[derive(Deserialize)]
struct Fixture {
    name: String,
    source_size: [usize; 2],
    source_rgb8_raw: String,
    input_rgb8_raw: String,
    logits: [f32; 10],
    distribution: [f32; 10],
    mean: f32,
    distribution_sd: f32,
}
#[test]
#[ignore = "requires the private reference asset directory; explicitly run before release"]
fn official_nima_native_parity() -> Result<(), Box<dyn std::error::Error>> {
    let dir =
        std::env::var_os("TESTSTRIP_NIMA_PROOF_DIR").map(PathBuf::from).ok_or("set TESTSTRIP_NIMA_PROOF_DIR to the isolated reference proof")?;
    let path = std::env::var_os("TESTSTRIP_NIMA_MODEL_PATH")
        .map(PathBuf::from)
        .ok_or("set TESTSTRIP_NIMA_MODEL_PATH to the accepted local canonical graph")?;
    let mut bytes = Vec::new();
    std::fs::File::open(path)?.take(MODEL_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    let model = Nima::from_accepted_model_bytes(&bytes)?;
    let root = dir.join("native-fixtures");
    let cases: Vec<Fixture> = serde_json::from_slice(&std::fs::read(root.join("expected.json"))?)?;
    assert_eq!(cases.len(), 6);
    for f in cases {
        let source = std::fs::read(root.join(&f.source_rgb8_raw))?;
        let fixed = std::fs::read(root.join(&f.input_rgb8_raw))?;
        let [w, h] = f.source_size;
        assert_eq!(preprocess(w, h, 3, &source)?, preprocess(224, 224, 3, &fixed)?, "{}", f.name);
        let actual = model.logits(224, 224, 3, &fixed)?;
        for (a, b) in actual.iter().zip(f.logits) {
            assert!((a - b).abs() <= 2e-4, "{} logits {a} != {b}", f.name);
        }
        let actual = model.score(w, h, 3, &source)?;
        for (a, b) in actual.distribution.iter().zip(f.distribution) {
            assert!((a - b).abs() <= 2e-5, "{} probabilities {a} != {b}", f.name);
        }
        assert!((actual.mean - f.mean).abs() <= 2e-4, "{} mean", f.name);
        assert!((actual.rating_dispersion - f.distribution_sd).abs() <= 2e-4, "{} dispersion", f.name);
    }
    Ok(())
}

// Append as test-only code to crates/faces/src/aesthetic/fixture_tests.rs.
// This harness is intentionally outside product source and not executed yet.
#[test]
#[ignore = "requires approved local reference model and an idle dedicated benchmark slot"]
fn native_nima_benchmark_idle() -> Result<(), Box<dyn std::error::Error>> {
    use std::hint::black_box;
    use std::time::Instant;
    const N: usize = 24;
    const WARM: usize = 4;
    let idle = std::env::var("TESTSTRIP_NIMA_BENCH_IDLE").unwrap_or_default();
    if idle != "1" {
        return Err("confirm no other compiler/tests/measurements are running, set TESTSTRIP_NIMA_BENCH_IDLE=1".into());
    }
    let dir = std::env::var_os("TESTSTRIP_NIMA_PROOF_DIR").map(PathBuf::from).ok_or("set TESTSTRIP_NIMA_PROOF_DIR")?;
    let path = std::env::var_os("TESTSTRIP_NIMA_MODEL_PATH").map(PathBuf::from).ok_or("set TESTSTRIP_NIMA_MODEL_PATH")?;
    let mut bytes = Vec::new();
    std::fs::File::open(path)?.take(MODEL_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    let load_started = Instant::now();
    let model = Nima::from_accepted_model_bytes(&bytes)?;
    let load_ms = load_started.elapsed().as_secs_f64() * 1000.0;
    drop(bytes);
    let cases: Vec<Fixture> = serde_json::from_slice(&std::fs::read(dir.join("native-fixtures/expected.json"))?)?;
    let fixed = cases.iter().find(|f| f.name == "pillow_tie_512x7").ok_or("missing authored reference")?;
    let [w, h] = fixed.source_size;
    let src = std::fs::read(dir.join("native-fixtures").join(&fixed.source_rgb8_raw))?;
    let expected = model.score(w, h, 3, &src)?;
    assert!((expected.mean - fixed.mean).abs() <= 2e-4);
    // Decision-size opaque RGBA authored from integer coordinates, no originals
    // or photo decode. Tests source preprocess/alpha scan as actual UI path does.
    let (dw, dh) = (2048usize, 1024usize);
    let rgba = (0..dw * dh)
        .flat_map(|i| {
            let (x, y) = (i % dw, i / dw);
            [((17 * x + 3 * y) % 256) as u8, ((7 * x + 19 * y) % 256) as u8, ((3 * x + 11 * y) % 256) as u8, 255]
        })
        .collect::<Vec<_>>();
    let inputs = [("authored_pillow_tie_rgb", w, h, 3usize, src), ("authored_decision_rgba", dw, dh, 4usize, rgba)];
    fn stats(mut times: Vec<f64>) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
        times.sort_by(f64::total_cmp);
        let n = times.len();
        if n != N || !times.iter().all(|v| v.is_finite() && *v >= 0.0) {
            return Err("wrong timing sample".into());
        }
        let median = (times.get(n / 2 - 1).ok_or("missing median")? + times.get(n / 2).ok_or("missing median")?) / 2.0;
        let p95 = *times.get((95 * n).div_ceil(100) - 1).ok_or("missing p95")?;
        Ok(serde_json::json!({"n": n, "p50_ms": median, "p95_ms": p95, "samples_ms": times}))
    }
    fn peak_rss_kib() -> Option<u64> {
        #[cfg(target_os = "linux")]
        {
            let status = std::fs::read_to_string("/proc/self/status").ok()?;
            status.lines().find_map(|l| l.strip_prefix("VmHWM:").and_then(|rest| rest.split_whitespace().next())?.parse::<u64>().ok())
        }
        #[cfg(not(target_os = "linux"))]
        {
            None
        }
    }
    println!("native_nima_model_parse_load_ms={load_ms:.3}");
    for (name, w, h, channels, src) in inputs {
        let input = preprocess(w, h, channels, &src)?;
        let expected = model.score(w, h, channels, &src)?;
        for _ in 0..WARM {
            black_box(model.net.run(input.clone())?);
            black_box(model.score(w, h, channels, &src)?);
        }
        let mut model_only = Vec::with_capacity(N);
        let mut full = Vec::with_capacity(N);
        for _ in 0..N {
            // Clone owned tensor before timer; include all actual Net::run
            // shape validation/CPU execution/allocating outputs, no resize.
            let owned = input.clone();
            let start = Instant::now();
            let out = black_box(model.net.run(owned)?);
            model_only.push(start.elapsed().as_secs_f64() * 1000.0);
            let [(_, tensor)] = out.as_slice() else { return Err("wrong output count".into()) };
            let got: [f32; 10] = tensor.data.as_slice().try_into()?;
            assert_eq!(super::read_logits(got)?, expected);
            let start = Instant::now();
            let result = black_box(model.score(w, h, channels, &src)?);
            full.push(start.elapsed().as_secs_f64() * 1000.0);
            assert_eq!(result, expected);
        }
        println!(
            "native_nima_benchmark {}",
            serde_json::json!({
                "case":name, "source_size":[w,h], "channels":channels,
                "warmups_per_mode":WARM, "model_only":stats(model_only)?,
                "source_to_score":stats(full)?, "mean":expected.mean,
                "peak_process_rss_kib":peak_rss_kib(),
                "note":"process high-water includes model load, both cases and native test executable; excludes source decode/UI/queue"
            })
        );
    }
    Ok(())
}
