use super::{LightcraftApp, SCREEN_PROFILE, theme};

impl LightcraftApp {
    /// The system's appearance: the host's answer first, then egui's (none: unknown).
    pub fn system_theme(&self, ctx: &egui::Context) -> Option<egui::Theme> {
        self.services.system_theme.as_ref().and_then(|read| read(ctx)).or_else(|| ctx.system_theme())
    }

    /// Whether motion is reduced: the user's choice, else the system's Reduce Motion (off when unknown).
    pub fn reduce_motion(&self) -> bool {
        self.ui.settings.reduce_motion.unwrap_or(self.system_reduce_motion.unwrap_or(false))
    }

    /// Whether there is a system Reduce Motion to follow: a reader that has answered.
    pub(crate) fn system_reduce_motion_available(&self) -> bool {
        self.services.system_reduce_motion.is_some() && self.system_reduce_motion.is_some()
    }

    /// Read the system's Reduce Motion (`services.system_reduce_motion`) at most once a second.
    fn follow_system_reduce_motion(&mut self) {
        let now = self.tick_now();
        if self.system_reduce_motion_read.is_some_and(|t| (0.0..1.0).contains(&(now - t))) {
            return;
        }
        let Some(read) = self.services.system_reduce_motion.as_mut() else { return };
        self.system_reduce_motion_read = Some(now);
        self.system_reduce_motion = read();
    }

    /// Restyle `ctx` when the theme the settings select (Appearance Mode, the dark and light
    /// themes, the system's appearance in Auto) is not the one it shows. A no-op otherwise.
    pub fn sync_theme(&mut self, ctx: &egui::Context) {
        self.follow_system_reduce_motion();
        crate::motion::sync(ctx, self.reduce_motion());
        let wanted = self.ui.settings.theme(self.system_theme(ctx));
        if theme::current(ctx) != Some(wanted) {
            theme::apply_kind(ctx, wanted);
        }
    }

    /// Back from an external editor: pick up the files it saved. Reads `i.focused`, which
    /// `run_logic` does not refresh, so it belongs to the UI phase.
    pub(crate) fn check_external_editor(&mut self, ctx: &egui::Context) {
        let focused = ctx.input(|i| i.focused);
        if focused && !self.ui.was_focused && !self.ui.external_edits.is_empty() {
            let ids = self.ui.external_edits.clone();
            if let Ok(r) = self.session.execute("photo.reload", &serde_json::json!({"ids": ids})) {
                if r["reloaded"].as_array().is_some_and(|a| !a.is_empty()) {
                    self.toast(ctx, crate::i18n::tr("Updated the edits saved in the external editor"));
                }
                // only failures not reported yet; one that reads again is forgotten
                let failed = r["failed"].as_array().map(Vec::as_slice).unwrap_or_default();
                let new: Vec<_> = failed.iter().filter(|f| !f["id"].as_u64().is_some_and(|id| self.ui.external_failed.contains(&id))).collect();
                if let Some(first) = new.first() {
                    crate::reload::report_read_failures(self, ctx, new.len(), first["error"].as_str().unwrap_or_default());
                }
                self.ui.external_failed = failed.iter().filter_map(|f| f["id"].as_u64()).collect();
            }
        }
        self.ui.was_focused = focused;
    }

    fn apply_gpu_preference(&mut self) {
        if self.gpu_applied != Some(self.ui.settings.gpu) {
            self.gpu_applied = Some(self.ui.settings.gpu);
            lightcraft_engine::gpu::set_enabled(self.ui.settings.gpu);
        }
    }

    fn apply_memory_preference(&mut self) {
        let mb = self.ui.settings.memory_mb;
        // automatic at startup: leave the engine's default alone
        if self.memory_applied != Some(mb) && (mb > 0 || self.memory_applied.is_some()) {
            // 0 = automatic: the default may be under the 64 MB an explicit budget needs
            let _ = self.session.execute("app.memoryBudget", &serde_json::json!({"mb": mb}));
        }
        self.memory_applied = Some(mb);
    }

    fn apply_hot_pixel_preference(&mut self) {
        let limit = self.ui.settings.hot_pixel_limit;
        if self.hot_pixels_applied != Some(limit) {
            self.hot_pixels_applied = Some(limit);
            // (a value the engine refuses, from a hand-edited file, leaves its limit as it was)
            let _ = self.session.execute("app.hotPixelLimit", &serde_json::json!({"percent": limit}));
        }
    }

    /// Establish the initial compute preferences before the first control
    /// request can set those same engine values. This is not a general
    /// readiness or model lease; an attempted setting may still be refused.
    /// No GPU warm-up, renderer/profile or per-frame effects are run here.
    pub(super) fn initialize_compute_preferences(&mut self) {
        if self.gpu_applied.is_none() {
            self.apply_gpu_preference();
        }
        if self.memory_applied.is_none() {
            self.apply_memory_preference();
        }
        if self.hot_pixels_applied.is_none() {
            self.apply_hot_pixel_preference();
        }
    }

    /// Apply settings that act outside the UI state: GPU rendering and window full screen.
    pub(super) fn apply_settings(&mut self, ctx: &egui::Context) {
        use lightcraft_engine::gpu;
        self.apply_gpu_preference();
        // Apply the preference even in an empty window. Warm up off the UI thread once a library
        // has photos to render, including photos added after startup.
        if !self.session.catalog.is_empty() && !gpu::ready() {
            gpu::warm_up();
        }
        self.apply_memory_preference();
        self.apply_hot_pixel_preference();
        // the monitor profile (Settings ▸ Display): previews follow it from the next frame
        if self.display_applied.as_ref() != Some(&self.ui.settings.display_profile) {
            let path = self.ui.settings.display_profile.clone();
            match lightcraft_engine::display::Display::load_opt(&path) {
                Ok(d) => {
                    self.renderer.set_display(d);
                    self.display_error = None;
                }
                Err(msg) => {
                    // a profile that can't be used: previews are sRGB, the setting is kept
                    self.renderer.set_display(None);
                    log::warn!("display profile: {msg}");
                    self.toast_error(ctx, format!("{}: {msg}", crate::i18n::tr("Display profile not used")));
                    self.display_error = Some(msg);
                }
            }
            self.display_applied = Some(path);
            // none chosen again: the screen's profile is read afresh
            self.screen_profile = None;
            self.screen_profile_read = None;
        }
        self.follow_screen_profile(ctx);
        if let Some(fs) = ctx.input(|i| i.viewport().fullscreen) {
            self.window_is_fullscreen = fs;
        }
        if let Some(on) = self.ui.window_fullscreen.take() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(on));
            self.window_is_fullscreen = on;
        }
    }

    /// Follow the host's screen profile while no display profile is chosen.
    fn follow_screen_profile(&mut self, ctx: &egui::Context) {
        if matches!(self.services.screen_profile, Some(crate::ScreenProfile::Poll(_))) {
            if !self.ui.settings.display_profile.is_empty() {
                return;
            }
            // Detect monitor and profile changes on hosts that need to be polled, even when idle.
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
            let now = self.tick_now();
            if self.screen_profile_read.is_some_and(|t| (0.0..1.0).contains(&(now - t))) {
                return;
            }
            self.screen_profile_read = Some(now);
        }
        self.apply_screen_profile();
    }

    /// Read the screen's profile now and show previews through it (sRGB without one).
    pub(crate) fn apply_screen_profile(&mut self) {
        let automatic = self.ui.settings.display_profile.is_empty();
        let icc = match self.services.screen_profile.as_mut() {
            Some(crate::ScreenProfile::Poll(read)) if automatic => read(),
            Some(crate::ScreenProfile::Watch(watch)) => {
                let icc = watch(automatic);
                if !automatic {
                    return;
                }
                icc
            }
            _ => return,
        };
        if icc == self.screen_profile {
            return;
        }
        let display = icc.as_deref().and_then(|bytes| match lightcraft_engine::display::Display::from_bytes(SCREEN_PROFILE, bytes) {
            Ok(d) => Some(std::sync::Arc::new(d)),
            Err(msg) => {
                // a profile we can't use: previews stay sRGB, as before #787
                log::warn!("screen profile: {msg}");
                None
            }
        });
        self.renderer.set_display(display);
        self.screen_profile = icc;
    }
}
#[cfg(all(test, not(target_arch = "wasm32")))]
mod startup_preference_tests {
    use super::*;
    use crate::headless::Headless;
    use serde_json::{Value, json};
    use std::time::Duration;

    fn command(h: &mut Headless, id: &str, params: Value) -> Value {
        let reply = h.request("engine.execute", json!({"command": id, "params": params}), Duration::from_secs(10));
        assert_eq!(reply["ok"], true, "{reply}");
        reply["result"].clone()
    }

    fn host(gpu: bool, memory_mb: u32) -> Headless {
        let mut app = LightcraftApp::new(lightcraft_engine::Session::new(), Default::default());
        app.ui.settings.gpu = gpu;
        app.ui.settings.memory_mb = memory_mb;
        app.ui.settings.hot_pixel_limit = 0.2;
        Headless::new(app, [900., 560.], 1.)
    }

    fn near(value: &Value, expected: f64) {
        assert!(value.as_f64().is_some_and(|v| (v - expected).abs() < 1e-6), "{value}, expected {expected}");
    }

    /// Engine preferences are process-wide. Exercise genuine first-frame
    /// control requests in a fresh child, never changing parallel tests'
    /// GPUs, cache budget or render keys. No catalog or image work is needed.
    #[test]
    fn first_control_is_not_overwritten_by_initial_compute_preferences() {
        const CHILD: &str = "TESTSTRIP_TEST_FIRST_CONTROL_PREFS";
        if std::env::var_os(CHILD).is_none() {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "app::prefs::startup_preference_tests::first_control_is_not_overwritten_by_initial_compute_preferences",
                    "--nocapture",
                ])
                .env(CHILD, "1")
                .env("LIGHTCRAFT_GPU", "1")
                .env_remove("LIGHTCRAFT_GPU_BACKEND")
                .env_remove("WGPU_BACKEND")
                .output()
                .unwrap();
            let (out, err) = (String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
            assert!(output.status.success() && out.contains("1 passed"), "{out}\n{err}");
            return;
        }

        {
            let mut h = host(false, 0);
            assert!(h.app.hot_pixels_applied.is_none());
            near(&command(&mut h, "app.hotPixelLimit", json!({"percent": 1.5}))["percent"], 1.5);
            near(&command(&mut h, "app.hotPixelLimit", json!({}))["percent"], 1.5);
            near(&command(&mut h, "app.hotPixelLimit", json!({"percent": 1.5}))["percent"], 1.5);
            near(&command(&mut h, "app.hotPixelLimit", json!({}))["percent"], 1.5);
            assert_eq!(h.app.hot_pixels_applied, Some(0.2));
            // The startup baseline being initialized is not permission to
            // ignore a later genuine UI setting change.
            h.app.ui.settings.hot_pixel_limit = 0.4;
            h.step();
            near(&command(&mut h, "app.hotPixelLimit", json!({}))["percent"], 0.4);
            assert_eq!(h.app.hot_pixels_applied, Some(0.4));
        }
        {
            let mut h = host(false, 128);
            assert!(h.app.memory_applied.is_none());
            assert_eq!(command(&mut h, "app.memoryBudget", json!({"mb": 256}))["budget"], 256 * 1024 * 1024);
            assert_eq!(command(&mut h, "app.memoryBudget", json!({}))["budget"], 256 * 1024 * 1024);
            assert_eq!(h.app.memory_applied, Some(128));
            h.app.ui.settings.memory_mb = 192;
            h.step();
            assert_eq!(command(&mut h, "app.memoryBudget", json!({}))["budget"], 192 * 1024 * 1024);
        }
        {
            let mut h = host(true, 0);
            assert!(h.app.gpu_applied.is_none());
            assert_eq!(command(&mut h, "app.gpu", json!({"enabled": false, "wait": false}))["enabled"], false);
            // Check policy directly; a status query with a mistakenly
            // enabled GPU could start a driver even in this empty fixture.
            assert!(!lightcraft_engine::gpu::enabled());
            assert_eq!(h.app.gpu_applied, Some(true));
            assert!(h.app.session.catalog.is_empty());
        }
    }
}
