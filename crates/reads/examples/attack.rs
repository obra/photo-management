//! Scratch: reads stacks from standard input, a line of JSON and then the pixels, and answers with a line of JSON each.
use lightcraft_reads::{FaceIn, Frame, Input, Rect, Source, Summary, compare, measure, verdict, verdict_stored, words, align};
use serde_json::{Value, json};
use std::io::{BufRead, Read, Write};

fn main() {
    let mut input = std::io::BufReader::new(std::io::stdin().lock());
    let mut line = String::new();
    while input.read_line(&mut line).unwrap() > 0 {
        let stack: Value = serde_json::from_str(&line).unwrap();
        line.clear();
        let n = |v: &Value| v.as_f64().unwrap_or(f64::NAN) as f32;
        let rect = |v: &Value| Rect::new(n(&v[0]), n(&v[1]), n(&v[2]), n(&v[3]));
        let mut ms = 0.0;
        let frames: Vec<Frame> = stack["frames"].as_array().unwrap().iter().map(|f| {
            let (w, h) = (f["w"].as_u64().unwrap() as usize, f["h"].as_u64().unwrap() as usize);
            let mut rgb = vec![0; w * h * 3];
            input.read_exact(&mut rgb).unwrap();
            let faces: Vec<FaceIn> = f["faces"].as_array().map(|a| a.iter().map(|a| {
                let m = &a["marks"];
                FaceIn { rect: rect(&a["rect"]), who: a["who"].as_u64(), landmarks: m.is_array().then(|| std::array::from_fn(|i| (n(&m[i][0]), n(&m[i][1])))) }
            }).collect()).unwrap_or_default();
            let t = std::time::Instant::now();
            let out = measure(&Input { rgb: &rgb, width: w, height: h, faces: &faces, focus_point: f["focus"].is_array().then(|| rect(&f["focus"])), source: Source::File, bias_thirds: f["bias"].as_i64().map(|b| b as i8) });
            ms += t.elapsed().as_secs_f64() * 1000.0;
            out
        }).collect();
        let t = std::time::Instant::now();
        let v = verdict(&frames.iter().collect::<Vec<_>>());
        let took = t.elapsed().as_secs_f64() * 1000.0;
        let kept: Vec<Option<&Summary>> = frames.iter().map(|f| Some(f.summary())).collect();
        let s = verdict_stored(&kept);
        let words: Vec<_> = (0..frames.len()).map(|i| words::standing(&v, i)).collect();
        let pairs: Vec<Value> = if stack["pairs"].is_null() { vec![] } else {
            (1..frames.len()).map(|i| compare(&frames[0], &frames[i]).map_or(json!(align(&frames[0], &frames[i]).map(|s| s.likeness)), |d| json!([d.detail, d.floor, format!("{:?}", d.region), d.tiles, d.elsewhere, format!("{:?}", d.softness), d.around.map(|a| a.detail)]))).collect()
        };
        println!("{}", json!({ "best": v.best, "reason": v.reason, "say": words::verdict(&v).to_string(), "words": words, "frames": v.frames, "people": v.people,
            "early": { "best": s.best, "reason": s.reason, "issues": s.frames.iter().map(|f| f.issues.clone()).collect::<Vec<_>>() }, "measure_ms": ms / frames.len() as f64, "verdict_ms": took, "pairs": pairs,
            "kept": if stack["pairs"].is_null() { Value::Null } else { json!(kept) } }));
        std::io::stdout().flush().unwrap();
    }
}
