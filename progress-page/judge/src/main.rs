//! judge STACK.json ... : each file lists frames (raw rgb path, size, faces with landmarks, bias); prints what the reads crate says of them.
use lightcraft_reads::*;
use serde_json::{Value, json};
fn main() {
    for path in std::env::args().skip(1) {
        let stack: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let frames: Vec<Frame> = stack["frames"].as_array().unwrap().iter().map(|f| {
            let rgb = std::fs::read(f["raw"].as_str().unwrap()).unwrap();
            let n = |v: &Value| v.as_f64().unwrap() as f32;
            let faces: Vec<FaceIn> = f["faces"].as_array().unwrap().iter().map(|a| {
                let r = a["rect"].as_array().unwrap();
                let m = a["marks"].as_array().unwrap();
                FaceIn { rect: Rect::new(n(&r[0]), n(&r[1]), n(&r[2]), n(&r[3])), who: None,
                         landmarks: Some(std::array::from_fn(|i| (n(&m[i][0]), n(&m[i][1])))) }
            }).collect();
            measure(&Input { rgb: &rgb, width: f["w"].as_u64().unwrap() as usize, height: f["h"].as_u64().unwrap() as usize, faces: &faces, focus_point: None,
                             about: About { source: Source::File, bias_thirds: f["bias"].as_i64().map(|b| b as i8), ..About::default() } })
        }).collect();
        let v = verdict(&frames.iter().collect::<Vec<_>>());
        let cue = |c: &Cue| json!({ "level": c.level, "gap": c.gap.map(words::gap) });
        let out: Vec<Value> = v.frames.iter().enumerate().map(|(i, f)| json!({ "standing": f.standing, "word": words::standing(&v, i),
            "note": f.issues.iter().map(|x| words::issue(*x)).collect::<Vec<_>>().join(". "), "focus": cue(&f.focus), "motion": cue(&f.motion), "light": cue(&f.light),
            "faces": f.faces.iter().map(|c| json!({ "eyes": cue(&c.eyes), "sharpness": cue(&c.sharpness), "facing": cue(&c.facing), "light": cue(&c.light) })).collect::<Vec<_>>() })).collect();
        let best = match v.best { Best::Clear(i) => Some(i), _ => None };
        println!("{}", json!({ "stack": stack["name"], "best": best, "reason": words::verdict(&v).to_string(), "frames": out }));
    }
}
