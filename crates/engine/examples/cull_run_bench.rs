//! Synthetic in-memory archive: cargo run --release -p lightcraft-engine --example cull_run_bench -- 1000000
//! No real files or settings, no sidecar writes; timing includes registered command dispatch.
use std::time::Instant;

use lightcraft_catalog::{Op, Photo, PhotoId, Source};
use lightcraft_engine::Session;
use serde_json::{Value, json};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let n: usize = std::env::args().nth(1).map(|x| x.parse()).transpose()?.unwrap_or(1_000_000);
    let mut session = Session::new();
    for i in 0..n {
        let id = PhotoId(i as u64 + 1);
        let group = i / 4;
        let base = 1_104_537_600 + group as i64 * 12;
        let at = base + (i % 4) as i64;
        let date = lightcraft_catalog::dates::civil(at);
        let name = format!("IMG_{i:07}.jpg");
        let mut p = Photo::new(id, Source::File { path: format!("/fixture/{}/{name}", group / 1000) }, &name, "JPEG", 6000, 4000, &date);
        p.captured = Some(date);
        p.meta.camera = "FixtureCamera".into();
        p.meta.serial_number = "1".into();
        session.catalog.apply(Op::AddPhoto { photo: Box::new(p) })?;
    }
    let mut timed = |command: &str, params: &Value| -> Result<Value, Box<dyn std::error::Error>> {
        let begin = Instant::now();
        let result = session.execute(command, params)?;
        println!("{command}\t{:.3} ms", begin.elapsed().as_secs_f64() * 1000.0);
        Ok(result)
    };
    let start = timed("cull.start", &json!({}))?;
    println!("photos={} stops={} (sidecar auto-write off)", start["counts"]["photos"], start["counts"]["stops"]);
    for _ in 0..10 {
        let state = timed("cull.state", &json!({}))?;
        timed("cull.commit", &json!({"photo":state["photo"]}))?;
        timed("edit.undo", &json!({}))?;
        timed("edit.redo", &json!({}))?;
        timed("cull.nextStop", &json!({}))?;
    }
    Ok(())
}
