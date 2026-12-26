//! Standalone diagnostic bench: no writes of encoded streams or actual catalogs.
use serde_json::Value;
use std::{
    env,
    fs::File,
    io::{BufRead, BufReader},
    time::Instant,
};
use teststrip_journal_codec_prototype::{BASELINE_POLICY, Level, Policy, VersionGate, decode, encode_with_policy};

fn known(v: &Value) -> bool {
    match v.get("op").and_then(Value::as_str) {
        Some("addPhoto") => v.get("photo").is_some_and(Value::is_object),
        Some("setRating") => v.get("id").is_some_and(Value::is_u64) && v.get("rating").is_some_and(Value::is_u64),
        Some("setDevelop") => v.get("id").is_some_and(Value::is_u64) && v.get("settings").is_some_and(Value::is_object),
        _ => false,
    }
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args().collect();
    if args.len() != 4 {
        return Err("usage: journal-codec-prototype body-jsonl plain|adaptive|level1|level1-large|level1-ratio|level3-large records".into());
    }
    let limit: usize = args[3].parse()?;
    if !(1..=200_000).contains(&limit) {
        return Err("1..=200000 records only".into());
    }
    let mode = args[2].as_str();
    let (opt_in, policy) = match mode {
        "plain" => (false, BASELINE_POLICY),
        "adaptive" => (true, BASELINE_POLICY),
        "level1" => (true, Policy { level: Level::One, ..BASELINE_POLICY }),
        "level1-large" => (true, Policy { level: Level::One, min_body: 4096, min_savings_percent: 40 }),
        "level1-ratio" => (true, Policy { level: Level::One, min_savings_percent: 50, ..BASELINE_POLICY }),
        "level3-large" => (true, Policy { level: Level::Three, min_body: 4096, min_savings_percent: 40 }),
        _ => return Err("unknown mode".into()),
    };
    let mut source = Vec::new();
    let mut source_bytes = 0;
    for line in BufReader::new(File::open(&args[1])?).lines() {
        let line = line?;
        source_bytes += line.len();
        if line.len() > 2 * 1024 * 1024 || source_bytes > 64 * 1024 * 1024 || source.len() >= 6000 {
            return Err("fixture budget exceeded".into());
        }
        let v: Value = serde_json::from_str(&line)?;
        if !known(&v) {
            return Err("fixture is not a known synthetic operation".into());
        }
        source.push(line);
    }
    if source.is_empty() {
        return Err("empty fixture".into());
    }
    let gate = VersionGate { durable_snapshot: 1005, opt_in };
    let mut enc = 0.0;
    let mut dec = 0.0;
    let mut bytes = 0usize;
    let mut compressed = 0usize;
    let start = Instant::now();
    for lo in (0..limit).step_by(250) {
        let hi = (lo + 250).min(limit);
        let t = Instant::now();
        let mut batch = Vec::with_capacity(hi - lo);
        for i in lo..hi {
            let body = &source[i % source.len()];
            let line = encode_with_policy((i + 1) as u64, body, gate, policy).map_err(|e| format!("encode: {e:?}"))?;
            bytes += line.len();
            compressed += usize::from(line.contains(",\"op\":{\"codec\":"));
            batch.push(line);
        }
        enc += t.elapsed().as_secs_f64();
        let t = Instant::now();
        for (offset, line) in batch.iter().enumerate() {
            let (seq, _) = decode(line, 1005, known).map_err(|e| format!("decode: {e:?}"))?;
            if seq != (lo + offset + 1) as u64 {
                return Err("sequence gap".into());
            }
        }
        dec += t.elapsed().as_secs_f64();
    }
    println!(
        "{}",
        serde_json::json!({"mode":mode,"records":limit,"input_records":source.len(),"input_bytes":source_bytes,"output_bytes":bytes,"compressed_records":compressed,"encode_s":enc,"decode_s":dec,"elapsed_s":start.elapsed().as_secs_f64(),"batch":250})
    );
    Ok(())
}
