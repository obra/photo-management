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
    if let Ok(state) = app.session.execute("ingest.state", &json!({})) {
        crate::import_shell::observe(app, ctx, state);
    }
    app.caches.ingest_next_pump = now + if active { BUSY_SECS } else { IDLE_SECS };
    if active {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(BUSY_SECS));
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use std::time::Duration;

    use serde_json::json;

    use crate::headless::Headless;
    use crate::tests::fixtures::SyntheticLibrary;
    use crate::{LightcraftApp, Services};

    /// Given a folder of photos, when it is added and the window does nothing but draw its frames, then the photos arrive,
    /// and the grid shows them.
    #[test]
    fn photos_arrive_while_the_window_draws() {
        let files = SyntheticLibrary::with_photos("ingest-window", 5);
        let mut app = LightcraftApp::new(lightcraft_engine::Session::new().with_fs(), Services::default());
        app.ui.view = crate::state::ViewMode::PhotoGrid;
        let mut h = Headless::new(app, [1000.0, 700.0], 1.0);
        h.step();
        let folder = files.paths()[0].parent().unwrap();
        h.app.session.execute("ingest.start", &json!({"paths": [folder]})).unwrap();
        assert!(h.app.session.catalog.is_empty(), "nothing is added before a frame asks for it");
        assert!(h.step_until(Duration::from_secs(30), |h| h.app.session.catalog.len() == 5 && h.app.session.activity.list().is_empty()));
        assert!(h.step_until(Duration::from_secs(30), |h| {
            let mut cells = h.app.widgets.iter().filter_map(|(id, _)| id.strip_prefix("thumb:")?.parse::<u64>().ok()).collect::<Vec<_>>();
            cells.sort_unstable();
            let mut photos = h.app.session.catalog.photos().map(|p| p.id.0).collect::<Vec<_>>();
            photos.sort_unstable();
            cells.len() == 5 && cells == photos
        }));
    }
}
