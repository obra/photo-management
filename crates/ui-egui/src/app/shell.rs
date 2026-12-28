//! Framework-owned window geometry over LightCraft's live regions.
//!
//! The shell owns the title/search bar, tool rail and remaining workspace rectangle. The
//! existing docking workspace is still the only saved panel arrangement; its callbacks own
//! the Library, Tools, Presets and photo bodies, including detail rendering and filmstrip.

use craft::ui::contract::Bind;
use craft::ui::runtime::env::{RootEnv, Scale, WindowKey};
use craft::ui::runtime::frame::{FrameInput, set_input};
use craft::ui::shell::{AppShell, ScreenMode, Slot, SlotSize};
use std::sync::{Arc, LazyLock};

use super::LightcraftApp;

/// The embedded sizes, as JSON.
const SIZES_JSON: &[u8] = br#"{
    "all": {
        "size.rail.width": 48,
        "typography.caption.size": 11,
        "typography.caption.line_height": 14,
        "typography.label.size": 12,
        "typography.label.line_height": 16,
        "typography.body.size": 13,
        "typography.body.line_height": 18,
        "typography.body_strong.size": 13,
        "typography.body_strong.line_height": 18,
        "typography.mono.size": 12,
        "typography.mono.line_height": 16,
        "typography.title.size": 14,
        "typography.title.line_height": 18,
        "typography.heading.size": 16,
        "typography.heading.line_height": 22
    }
}"#;

/// Sizes describe existing chrome, not a second persisted layout. Keep one Arc for the SDK's
/// token cache. Dock widths and resize gestures remain in `UiState::docking`. They also set the
/// type roles, in whole-point steps, for LightCraft's own text and the framework's controls alike.
static SIZES: LazyLock<Arc<craft::theme::AppSizes>> = LazyLock::new(|| {
    let mut sizes = craft::theme::AppSizes::parse_or_default(SIZES_JSON);
    sizes.all.insert("size.bar.title".into(), craft::theme::SizeValue::Number(crate::theme::SHELL_TITLE_HEIGHT));
    Arc::new(sizes)
});

/// The size LightCraft sets for a type role, from the same table the shell gives the framework, so its own text has
/// the same sizes wherever it is drawn, also in a context the shell has not prepared (a test frame). `None` for a role
/// the table leaves to the framework.
pub(crate) fn role_size(role: craft::theme::TypeRole) -> Option<f32> {
    use craft::theme::TypeRole;
    let key = match role {
        TypeRole::Caption | TypeRole::SectionCaption => "typography.caption.size",
        TypeRole::Label => "typography.label.size",
        TypeRole::Body => "typography.body.size",
        TypeRole::BodyStrong => "typography.body_strong.size",
        TypeRole::Mono => "typography.mono.size",
        TypeRole::Title => "typography.title.size",
        TypeRole::Heading => "typography.heading.size",
        _ => return None,
    };
    SIZES.all.get(key).map(|craft::theme::SizeValue::Number(size)| *size)
}

/// One current derived size set per context. Changes replace it rather than accumulating
/// width/theme/scale entries, while an unchanged extent retains the SDK token-cache identity.
fn shell_sizes(ctx: &egui::Context, title_height: f32) -> Arc<craft::theme::AppSizes> {
    let extent = crate::panels::strip::shell_extent(ctx);
    let key = egui::Id::unique("lightcraft-shell-sizes");
    ctx.data_mut(|data| {
        if let Some((previous, sizes)) = data.get_temp::<((f32, f32), Arc<craft::theme::AppSizes>)>(key)
            && previous == (extent, title_height)
        {
            return sizes;
        }
        let mut sizes = SIZES.as_ref().clone();
        sizes.all.insert("size.rail.width".into(), craft::theme::SizeValue::Number(extent));
        sizes.all.insert("size.bar.title".into(), craft::theme::SizeValue::Number(title_height));
        let sizes = Arc::new(sizes);
        data.insert_temp(key, ((extent, title_height), Arc::clone(&sizes)));
        sizes
    })
}

/// Supply presentation values before the runtime's pass hooks. LightCraft retains its own
/// shortcut dispatcher and panel visibility commands; the framework must not add a Tab toggle.
pub(super) fn prepare(app: &LightcraftApp, ctx: &egui::Context) {
    let kind = crate::theme::current(ctx).unwrap_or_else(|| app.ui.settings.theme(app.system_theme(ctx)));
    // The framework's controls, docks and dialogs in LightCraft's own colours (`theme::framework_theme`).
    let mut root = match crate::theme::framework_theme(kind) {
        Some(theme) => RootEnv::new().library_theme(theme),
        None => RootEnv::new(),
    };
    root.sizes = shell_sizes(ctx, crate::panels::topbar::title_height(app, ctx));
    root.mode = if kind.is_dark() { craft::theme::ModeChoice::Dark } else { craft::theme::ModeChoice::Light };
    root.scale = Scale::new(ctx.zoom_factor());
    root.tab_toggles_chrome = false;
    let mut input = FrameInput::new(root).commands(crate::shortcuts::framework_commands(&app.ui.settings.keymap));
    // The framework's own words (menus, tooltips, dialog titles, table headers) in LightCraft's language, for the
    // whole window; English keeps the framework's own, with a host that names the app.
    let host = crate::i18n::framework_host(app.ui.language).unwrap_or_else(crate::i18n::english_host);
    input = input.host(host);
    set_input(ctx, input);
}

fn show_editor_strip(app: &LightcraftApp) -> bool {
    app.ui.editor_task()
}

pub(super) fn show(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    // The window's shell is never content to measure: a caller's measuring run (a test that measures the whole UI)
    // draws nothing here, so no region registers or claims its id twice in the pass.
    if craft::ui::runtime::measure::active(ui.ctx()) {
        return;
    }
    // Fullscreen preview and its reveal rules remain LightCraft's existing presentation path.
    // A given Standard mode prevents a separate framework-owned screen-mode preference.
    // The migrated shell owns placement, not the spacing of still-unported controls.
    // Reservations use intrinsic frame/content metrics. Running legacy panels to measure would
    // register phantom hits and handle real input twice, at different origins.
    let host_style = ui.style().clone();
    crate::search_assist::clear_idle(app, ui);
    let show_context = crate::panels::topbar::context_row_needed(app, ui);
    AppShell::new(WindowKey::main())
        .screen_mode(Bind::given(ScreenMode::Standard))
        .allow_reveal(false)
        .edge_reveal(false)
        .document_tabs(false)
        .body_label(crate::i18n::tr("Photos"))
        .title_bar(
            |_| None,
            |ui, _cx, app| {
                if craft::ui::runtime::measure::active(ui.ctx()) {
                    return;
                }
                ui.set_style(host_style.clone());
                crate::panels::topbar::show_title(app, ui);
            },
        )
        // The title slot owns task controls; headers, compact host menus, assistance
        // and diagnostics wrap to their own height and reserve room for both
        // rails and canvas. Measuring with the title's fixed rect clips them.
        .top(
            Slot::new("lightcraft.source-nav").size(SlotSize::Content).visible(show_context).label(crate::i18n::tr("Source and search context")),
            |_| None,
            |ui, _cx, app| {
                ui.set_style(host_style.clone());
                crate::panels::topbar::show_below_title(app, ui);
                crate::panels::library_problem::banner_in_shell(app, ui);
            },
        )
        .end(
            Slot::new("lightcraft.tools").visible(show_editor_strip(app)).label(crate::i18n::tr("Tool strip")),
            |_| None,
            |ui, cx, app| {
                if craft::ui::runtime::measure::active(ui.ctx()) {
                    return;
                }
                ui.set_style(host_style.clone());
                if show_editor_strip(app) {
                    crate::panels::strip::show_in_shell(app, ui, cx.env.direction().is_rtl());
                }
            },
        )
        .body(|ui, _cx, app| {
            if craft::ui::runtime::measure::active(ui.ctx()) {
                return;
            }
            ui.set_style(host_style.clone());
            let chrome = if matches!(app.ui.view, crate::state::ViewMode::PhotoGrid | crate::state::ViewMode::SquareGrid) {
                crate::theme::ShellPalette::current(ui.ctx()).chrome
            } else {
                crate::theme::Tokens::get(ui.ctx()).chrome
            };
            egui::CentralPanel::default().frame(egui::Frame::NONE.fill(chrome)).show(ui, |ui| {
                if app.ui.view == crate::state::ViewMode::Cull {
                    // Reserve inside the framework's actual body, not its
                    // whole-window mount: no overlay on the photo or controls.
                    let interactive = !crate::panels::notices::blocks_input(app)
                        && !crate::library_open::blocks_input(app)
                        && !crate::panels::library_problem::blocks_dialog_input(app)
                        && app.ui.dialog.is_none();
                    crate::panels::activity::cull_dock(app, ui, interactive);
                    crate::panels::cull::show(app, ui);
                } else {
                    crate::docking::show(app, ui);
                }
            });
        })
        .show(ui, app);
    // The title callback can change focus, a route, or the warning in this
    // pass. Reconcile the reservation on a fresh pass even without more input.
    if show_context != crate::panels::topbar::context_row_needed(app, ui) {
        ui.ctx().request_repaint();
    }
}

#[cfg(test)]
mod sizes_tests {
    /// `parse_or_default` only logs an error and falls back to the defaults, so a bad path in the embedded sizes
    /// would be easy to miss.
    #[test]
    fn embedded_sizes_parse() {
        assert!(craft::theme::AppSizes::parse(super::SIZES_JSON).is_ok());
    }
}

#[cfg(test)]
mod intrinsic_shell_tests {
    use super::*;
    use crate::headless::HeadlessView;

    fn capture(width: f32, scale: f32, zoom: f32, legacy: bool) -> (egui::Rect, Vec<(String, egui::Rect)>) {
        let mut app = LightcraftApp::new(lightcraft_engine::Session::new(), crate::Services::default());
        app.ui.view = crate::state::ViewMode::Detail;
        app.ui.left_panel = true;
        app.ui.right = crate::state::RightPanel::Edit;
        let mut view = HeadlessView::new();
        view.ctx.set_zoom_factor(zoom);
        let mut widgets = Vec::new();
        for frame in 0..4 {
            app.install_framework(&view.ctx);
            let raw = HeadlessView::raw_input(egui::vec2(width, 1000.0) * zoom, scale, frame as f64 / 60.0, vec![]);
            view.run(raw, |ui| {
                if legacy {
                    crate::panels::topbar::show(&mut app, ui);
                    crate::panels::library_problem::banner(&mut app, ui);
                    crate::panels::strip::show(&mut app, ui);
                    egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| crate::docking::show(&mut app, ui));
                } else {
                    show(&mut app, ui);
                }
            });
            widgets = crate::widgets::take_registry(&view.ctx);
        }
        (app.canvas_rect.expect("the empty detail view still allocates its canvas"), widgets)
    }

    /// Compare the actual old and new drawing paths. The compact source/lens chrome is now a
    /// content-sized SDK slot, not an egui Panel with its separator in the outer margin.
    /// Its height is intentionally allowed to differ; the unchanged canvas width and bottom,
    /// real lens targets above that canvas, and rail geometry anchored to the actual chrome
    /// boundary must still agree exactly. This catches a clipped/omitted source slot and the
    /// previous incorrect horizontal reservation without padding the new chrome to the old one.
    #[test]
    fn shell_matches_actual_legacy_canvas_and_rail_rectangles() {
        const RAIL: &[&str] = &[
            "icon:presets",
            "icon:edit",
            "icon:crop",
            "icon:remove",
            "icon:masking",
            "icon:redeye",
            "icon:versions",
            "icon:activity",
            "icon:more",
            "icon:keywords",
            "icon:info",
        ];
        for width in [1025.0, 1400.0] {
            for scale in [1.0, 1.25] {
                for zoom in [1.0, 1.25] {
                    let (legacy_canvas, legacy_widgets) = capture(width, scale, zoom, true);
                    let (shell_canvas, shell_widgets) = capture(width, scale, zoom, false);
                    let context = format!("width={width} scale={scale} zoom={zoom}");
                    let rect = |ws: &[(String, egui::Rect)], id: &str| ws.iter().find(|(name, _)| name == id).map(|(_, r)| *r).expect("real control");
                    assert_eq!(shell_canvas.x_range(), legacy_canvas.x_range(), "{context}");
                    assert_eq!(shell_canvas.bottom(), legacy_canvas.bottom(), "{context}");
                    assert!(shell_canvas.top() <= legacy_canvas.top(), "compact chrome consumed more room: {context}");
                    // Both paths must reserve actual room for all seven live navigation
                    // controls. Testing only canvas size would miss the original zero-height
                    // content slot and a canvas that covered the lenses.
                    for (canvas, widgets) in [(shell_canvas, &shell_widgets), (legacy_canvas, &legacy_widgets)] {
                        for id in ["lens:cull", "lens:grid", "workspace:develop", "archive:open"] {
                            let r = rect(widgets, id);
                            assert!(r.is_positive() && r.bottom() <= canvas.top(), "{id} {r:?} overlaps canvas {canvas:?}: {context}");
                        }
                    }
                    let dy = legacy_canvas.top() - shell_canvas.top();
                    for id in RAIL {
                        // Presets through More follow the top of the workspace.
                        // Keywords and Info are anchored to its unchanged bottom.
                        let new = rect(&shell_widgets, id);
                        let old = rect(&legacy_widgets, id);
                        let anchored = if matches!(*id, "icon:keywords" | "icon:info") { new } else { new.translate(egui::vec2(0.0, dy)) };
                        assert_eq!(anchored, old, "{id} {context}");
                    }
                }
            }
        }
    }

    #[test]
    fn unchanged_intrinsic_extent_reuses_one_size_identity() {
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let a = shell_sizes(&ctx, crate::theme::SHELL_TITLE_HEIGHT);
        let b = shell_sizes(&ctx, crate::theme::SHELL_TITLE_HEIGHT);
        assert!(Arc::ptr_eq(&a, &b));
    }
    fn capture_side(width: f32, scale: f32, zoom: f32, rtl: bool, adapted: bool) -> (egui::Rect, Vec<(String, egui::Rect, egui::Rect)>) {
        let mut app = LightcraftApp::new(lightcraft_engine::Session::new(), crate::Services::default());
        let mut view = HeadlessView::new();
        view.ctx.set_zoom_factor(zoom);
        let mut body = egui::Rect::NOTHING;
        let mut hits = Vec::new();
        for frame in 0..4 {
            app.install_framework(&view.ctx);
            let mut root = RootEnv::new();
            root.sizes = if adapted { shell_sizes(&view.ctx, crate::theme::SHELL_TITLE_HEIGHT) } else { Arc::clone(&SIZES) };
            root.scale = Scale::new(zoom);
            root.direction = if rtl { craft::i18n::Direction::Rtl } else { craft::i18n::Direction::Ltr };
            set_input(&view.ctx, FrameInput::new(root));
            let raw = HeadlessView::raw_input(egui::vec2(width, 768.0) * zoom, scale, frame as f64 / 60.0, vec![]);
            view.run(raw, |ui| {
                let host_style = ui.style().clone();
                AppShell::new(WindowKey::main())
                    .screen_mode(Bind::given(ScreenMode::Standard))
                    .allow_reveal(false)
                    .edge_reveal(false)
                    .document_tabs(false)
                    .title_bar(
                        |_| None,
                        |ui, _cx, app| {
                            if craft::ui::runtime::measure::active(ui.ctx()) {
                                return;
                            }
                            ui.set_style(host_style.clone());
                            crate::panels::topbar::show_title(app, ui);
                        },
                    )
                    .top(
                        Slot::new("lightcraft.source-nav").size(SlotSize::Content),
                        |_| None,
                        |ui, _cx, app| {
                            ui.set_style(host_style.clone());
                            crate::panels::topbar::show_below_title(app, ui);
                            crate::panels::library_problem::banner_in_shell(app, ui);
                        },
                    )
                    .end(
                        Slot::new("lightcraft.tools"),
                        |_| None,
                        |ui, cx, app| {
                            if craft::ui::runtime::measure::active(ui.ctx()) {
                                return;
                            }
                            ui.set_style(host_style.clone());
                            if adapted {
                                crate::panels::strip::show_in_shell(app, ui, cx.env.direction().is_rtl());
                            } else {
                                crate::panels::strip::show(app, ui);
                            }
                        },
                    )
                    .body(|ui, cx, _app| {
                        if craft::ui::runtime::measure::active(ui.ctx()) {
                            return;
                        }
                        body = cx.shell().expect("shell body").regions().body;
                    })
                    .show(ui, &mut app);
            });
            let (rects, registered) = crate::widgets::take_registries(&view.ctx);
            hits = registered
                .iter()
                .filter(|(id, _)| {
                    matches!(
                        id.as_str(),
                        "icon:presets"
                            | "icon:edit"
                            | "icon:crop"
                            | "icon:remove"
                            | "icon:masking"
                            | "icon:redeye"
                            | "icon:versions"
                            | "icon:activity"
                            | "icon:more"
                            | "icon:keywords"
                            | "icon:info"
                    )
                })
                .map(|(id, hit)| (id.clone(), rects.iter().find(|(name, _)| name == id).expect("registered rect").1, hit.interact_rect))
                .collect();
        }
        (body, hits)
    }

    #[test]
    fn unified_workspace_toolbar_large_text_and_rtl_real_hit_geometry() {
        use crate::i18n::Locale;
        let previous = crate::i18n::language();
        // The existing French captions include Bibliothèque and Développement
        // (over 40% longer than their corresponding English labels). Render
        // these actual words and synthetic host RTL because the app currently
        // has no RTL language catalog.
        crate::i18n::set_language(Locale::Fr);
        for (width, height, zoom, native, rtl) in [
            (1440.0, 900.0, 1.25, false, false),
            (1100.0, 700.0, 1.5, false, true),
            (1025.0, 700.0, 1.5, true, false),
            (1025.0, 700.0, 1.25, true, true),
        ] {
            let mut app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), crate::Services::default());
            app.ui.language = Locale::Fr;
            app.native_menu = native;
            app.integrated_titlebar = native;
            let mut view = HeadlessView::new();
            view.ctx.set_zoom_factor(zoom);
            let mut regs = Vec::new();
            for frame in 0..4 {
                app.install_framework(&view.ctx);
                let mut root = RootEnv::new();
                root.sizes = shell_sizes(&view.ctx, crate::theme::SHELL_TITLE_HEIGHT);
                root.scale = Scale::new(zoom);
                root.direction = if rtl { craft::i18n::Direction::Rtl } else { craft::i18n::Direction::Ltr };
                set_input(&view.ctx, FrameInput::new(root));
                let raw = HeadlessView::raw_input(egui::vec2(width, height), 1.0, frame as f64 / 60.0, vec![]);
                view.run(raw, |ui| {
                    crate::panels::topbar::show(&mut app, ui);
                });
                regs = crate::widgets::take_registry(&view.ctx);
            }
            let viewport = view.ctx.content_rect();
            let names = ["lens:grid", "lens:cull", "workspace:develop", "archive:open", "field:search", "icon:filter", "icon:sidebar", "icon:import"];
            let rects: Vec<_> = names
                .iter()
                .map(|name| {
                    let r =
                        regs.iter().find(|(id, _)| id == *name).unwrap_or_else(|| panic!("missing {name}, width={width}, zoom={zoom}, RTL={rtl}")).1;
                    assert!(viewport.contains_rect(r), "{name} {r:?} outside {viewport:?}, zoom={zoom} rtl={rtl}");
                    r
                })
                .collect();
            for (a, r) in rects.iter().enumerate() {
                for b in &rects[a + 1..] {
                    assert!(!r.intersect(*b).is_positive(), "overlapping controls {r:?}/{b:?}");
                }
            }
            if native {
                for r in &rects[..4] {
                    assert!(r.left() >= 78.0, "workspaces cannot use real traffic-light reserve");
                }
            }
            if rtl {
                assert!(rects[0].center().x > rects[1].center().x);
            } else {
                assert!(rects[0].center().x < rects[1].center().x);
            }
        }
        crate::i18n::set_language(previous);
    }

    #[test]
    fn quiet_review_toolbar_long_labels_large_text_rtl_and_native_reserve() {
        use crate::i18n::Locale;
        let previous = crate::i18n::language();
        crate::i18n::set_language(Locale::Fr);
        for (width, zoom, native, rtl) in
            [(1440.0, 1.25, false, false), (1025.0, 1.5, false, true), (1025.0, 1.5, true, false), (1025.0, 1.25, true, true)]
        {
            let mut app = LightcraftApp::new(lightcraft_engine::Session::new(), crate::Services::default());
            app.ui.language = Locale::Fr;
            app.ui.view = crate::state::ViewMode::Cull;
            app.native_menu = native;
            app.integrated_titlebar = native;
            let mut view = HeadlessView::new();
            view.ctx.set_zoom_factor(zoom);
            let mut regs = Vec::new();
            for frame in 0..4 {
                app.install_framework(&view.ctx);
                let mut root = RootEnv::new();
                root.sizes = shell_sizes(&view.ctx, crate::panels::topbar::title_height(&app, &view.ctx));
                root.scale = Scale::new(zoom);
                root.direction = if rtl { craft::i18n::Direction::Rtl } else { craft::i18n::Direction::Ltr };
                set_input(&view.ctx, FrameInput::new(root));
                let raw = HeadlessView::raw_input(egui::vec2(width, 700.0), 1.0, frame as f64 / 60.0, vec![]);
                view.run(raw, |ui| crate::panels::topbar::show(&mut app, ui));
                regs = crate::widgets::take_registry(&view.ctx);
            }
            let names = ["lens:grid", "lens:cull", "workspace:develop", "archive:open", "review:finish"];
            let mut rects = names
                .iter()
                .map(|id| regs.iter().find(|(key, _)| key == *id).unwrap_or_else(|| panic!("missing {id}, {width}, {zoom}, {native}, {rtl}")).1)
                .collect::<Vec<_>>();
            if !native {
                rects.push(regs.iter().find(|(key, _)| key == "menu:all").expect("real menu overflow").1);
            }
            for (i, r) in rects.iter().enumerate() {
                assert!(
                    view.ctx.content_rect().contains_rect(*r) && r.width() >= 32.0 && r.height() >= 32.0,
                    "{r:?} outside compact toolbar {width}/{zoom}"
                );
                if native {
                    assert!(r.left() >= 78.0);
                }
                for b in &rects[i + 1..] {
                    assert!(!r.intersect(*b).is_positive(), "overlap: {r:?}/{b:?}");
                }
            }
            assert_eq!(rects[0].center().x > rects[1].center().x, rtl);
            assert_eq!(regs.iter().any(|(key, _)| key == "menu:all"), !native);
            assert!(!regs.iter().any(|(key, _)| key == "field:search" || key == "icon:import"));
        }
        crate::i18n::set_language(previous);
    }

    #[test]
    fn intrinsic_slot_preserves_real_rail_hits_and_clipping_in_both_directions() {
        for width in [1025.0, 1400.0] {
            for scale in [1.0, 1.25] {
                for zoom in [1.0, 1.25] {
                    for rtl in [false, true] {
                        let (old_body, old_hits) = capture_side(width, scale, zoom, rtl, false);
                        let (new_body, new_hits) = capture_side(width, scale, zoom, rtl, true);
                        assert_eq!(old_hits.len(), 11);
                        assert_eq!(new_hits, old_hits, "rectangles AND clipped interaction areas: width={width} scale={scale} zoom={zoom} rtl={rtl}");
                        assert_eq!((old_body.top(), old_body.bottom()), (new_body.top(), new_body.bottom()));
                        assert!(new_body.width() >= old_body.width(), "the workspace cannot lose more width");
                        if rtl {
                            assert_eq!(old_body.right(), new_body.right());
                        } else {
                            assert_eq!(old_body.left(), new_body.left());
                        }
                    }
                }
            }
        }
    }
}
