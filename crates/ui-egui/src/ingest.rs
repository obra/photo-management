//! Keeps the engine's adding of folders in place going (`ingest.pump`): files are read on threads of its own, and what they
//! read becomes part of the library here, a few milliseconds of each frame. Its progress is its row in the activity stack.

use serde_json::json;

use crate::LightcraftApp;

/// How often a running import is asked for what it has read.
const BUSY_SECS: f64 = 0.05;
/// How often to look whether one began (a command from outside the window starts them too).
const IDLE_SECS: f64 = 0.25;

/// Called every frame. Idle, it costs a comparison and wakes nothing.
pub fn pump(app: &mut LightcraftApp, ctx: &egui::Context, now: f64) {
    if now < app.caches.ingest_next_pump {
        return;
    }
    let active = app.session.execute("ingest.pump", &json!({"budgetMs": 8})).is_ok_and(|v| v["active"] == true);
    app.caches.ingest_next_pump = now + if active { BUSY_SECS } else { IDLE_SECS };
    if active {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(BUSY_SECS));
    }
}
