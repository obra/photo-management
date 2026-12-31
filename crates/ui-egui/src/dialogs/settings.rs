//! The Settings dialog (⌘,): General, Import, Performance (incl. where AI masks run), Display,
//! Interface, Slideshow, Map, Faces, AI Denoise, AI Defringe, AI Agents.
//!
//! Changes apply immediately (no OK/Cancel). Where they are stored:
//! - **app settings** ([`crate::state::AppSettings`]: startup view, delete confirmation, GPU,
//!   preview size, filmstrip/grid badges, last library, monitor profile, whether Import Lightroom
//!   Catalog… asks where a catalog goes) and Auto Advance live in
//!   the UI state,
//!   saved by the host in its config folder (`ui.json`);
//! - **library settings** (import defaults, XMP sidecars, thumbnail cache size, slideshow
//!   playback) go through the `library.preferences` / `library.xmpPreferences` /
//!   `slideshow.playback` commands into the library's `prefs.json`,
//!   so they travel with the library;
//! - **agent settings** (AI Agents) in `agent-settings.json` in the config folder, where
//!   `lightcraft-cli mcp` reads them too (`lightcraft_engine::agent_settings`).

use egui::RichText;
use serde_json::{Value, json};

use crate::LightcraftApp;
use crate::state::{GridBadges, HOT_PIXEL_LIMIT_DEFAULT, HOT_PIXEL_LIMITS, PREVIEW_LIMITS, StartupView};
use crate::theme::Tokens;
use crate::widgets::register;

mod agents;
mod appearance;
pub(crate) mod controls;
mod display;
mod general;
pub(crate) use general::{program_field_focused, program_field_targeted};
mod import;
mod libraries;
mod map;
pub(crate) mod models;
mod performance;
mod slideshow;
mod widgets;

use agents::agents_tab;
pub use display::display_profile;
pub(super) use display::view_options;
use display::{display_tab, interface_tab};
use general::general_tab;
use import::import_tab;
pub(crate) use libraries::{can_switch_library, check_new_library, free_name};
pub use libraries::{
    forget_library, library_name, new_library, open_library, open_library_name, recent_libraries, recent_library_labels, remember_library,
};
use map::map_tab;
use performance::performance_tab;
use slideshow::slideshow_tab;
pub(crate) use widgets::{check, choices, heading, hint, row};

pub mod slide_layout;
pub mod slide_overlays;
pub mod slide_templates;
pub mod slide_titles;

/// (id, label) of the tabs, in order.
pub const TABS: &[(&str, &str)] = &[
    ("general", "General"),
    ("import", "Import"),
    ("performance", "Performance"),
    ("display", "Display"),
    ("interface", "Interface"),
    ("slideshow", "Slideshow"),
    ("map", "Map"),
    ("models", "AI Models"),
    ("agents", "AI Agents"),
];

pub(crate) const MODEL_DETAILS: &[(&str, &str)] = &[
    ("faces", "Faces"),
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    ("aesthetics", "Aesthetics"),
    ("denoise", "AI Denoise"),
    ("aidefringe", "AI Defringe"),
];
pub(crate) fn known_tab(tab: &str) -> bool {
    TABS.iter().chain(MODEL_DETAILS).any(|(id, _)| *id == tab)
}
fn model_detail(tab: &str) -> bool {
    MODEL_DETAILS.iter().any(|(id, _)| *id == tab)
}
fn canonical_tab(tab: &str) -> &str {
    if model_detail(tab) { "models" } else { tab }
}

/// Preview cache sizes offered (MB; 0 = automatic: room for every photo of the library).
const CACHE_SIZES: [u32; 8] = [512, 1024, 2048, 4096, 8192, 51_200, 204_800, 0];

const LABEL_W: f32 = 150.0;

/// The page of `tab` (the tab bar in [`window`] switches `tab`).
pub fn body(app: &mut LightcraftApp, ui: &mut egui::Ui, tab: &str) {
    let t = Tokens::get(ui.ctx());
    match tab {
        "import" => import_tab(app, ui, &t),
        "performance" => performance_tab(app, ui, &t),
        "display" => display_tab(app, ui, &t),
        "interface" => interface_tab(app, ui, &t),
        "slideshow" => slideshow_tab(app, ui, &t, true),
        "map" => map_tab(app, ui, &t),
        "models" => {
            let _ = models::draw(app, ui, &t);
        }
        "faces" => crate::panels::faces::settings_tab(app, ui, &t),
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        "aesthetics" => crate::panels::aesthetics::settings_tab(app, ui, &t),
        "denoise" => crate::panels::denoise::settings_tab(app, ui, &t),
        "aidefringe" => crate::panels::aidefringe::settings_tab(app, ui, &t),
        "agents" => agents_tab(app, ui, &t),
        _ => general_tab(app, ui, &t),
    }
}

/// The widest the Settings window's content gets, and the tallest its pages get: the window is
/// one size on every tab, so it stays where it is as the tabs are gone through.
const PAGE_SIZE: egui::Vec2 = egui::vec2(560.0, 640.0);

/// The least room in which a page scrolls by itself. In a window with less (far below the
/// desktop minimum), the tabs and the page scroll together in the dialog's own scroll area.
const PAGE_MIN_HEIGHT: f32 = 120.0;

/// The share of the page's room the pinned slide preview of the Slideshow tab takes, when the page
/// has more room than it needs to keep [`PINNED_PAGE_MIN_HEIGHT`] for itself.
const PINNED_PREVIEW_SHARE: f32 = 0.4;

/// What the preview's heading, the one-line hint under the slide, its Photo / Intro / Ending
/// choice and the rule under it take around the slide (at the default spacing, about 82 pt).
const PREVIEW_CHROME: f32 = 82.0;

/// What the same takes once the page has been drawn a second time (measured, at the default
/// spacing: 104 pt). The room a pinned preview leaves for the page is checked against this, not
/// against [`PREVIEW_CHROME`], so a window just tall enough never ends up with a page below
/// its least and a dialog that grows a point on this tab.
const PREVIEW_CHROME_DRAWN: f32 = 104.0;

/// The least room the page keeps under the pinned preview: a few rows, with the filter row above
/// them in the smallest window (900 x 560) that the preview is still pinned in.
const PINNED_PAGE_MIN_HEIGHT: f32 = 100.0;

/// The Settings window's content: the tab bar, which stays put, above the page of `tab`
/// ([`body`]), which scrolls when it is taller than the room for it, with a scroll handle that
/// shows without the pointer on it. `max_height` is the room the app window leaves for both: the
/// two together never take more, so the scroll area every dialog is drawn in has nothing to
/// scroll (but for a window with less than [`PAGE_MIN_HEIGHT`] for the page, where that area
/// scrolls the two together). Every page gets the same room whatever it holds (but for the pinned
/// preview of Slideshow), and each keeps a scroll position of its own. Nothing here is wider than the window from 640 pt of app window
/// up: a row's controls wrap ([`row`]) and paths are shortened ([`path_label`]).
/// On Slideshow the slide preview is pinned between the tab bar and the page (where the room
/// allows), and comes off that page's room.
pub fn window(app: &mut LightcraftApp, ui: &mut egui::Ui, tab: &mut String, max_height: f32) {
    ui.set_width((ui.ctx().content_rect().width() - 64.0).clamp(240.0, PAGE_SIZE.x));
    let top = ui.cursor().top();
    // The page drawn is the one that was open when the frame began: a tab clicked now opens on
    // the next frame, so a text box on the page being left is drawn once more and saves what was
    // typed in it (the click took the focus from it).
    // The landing is a one-host-frame opportunity, not a follow request.
    // Retire expired view-only owners even on sizing passes. Creating a
    // request or clearing selection still requires the original live gate.
    face_landing_begin(ui.ctx(), app.ai_models_settings_epoch, tab == "models");
    if controls::live(ui) && ui.is_enabled() && !ui.ctx().will_discard() {
        // The explicit face setup route owns its own one-shot landing. The
        // shared filter-result GOTO below is still consumed by its existing
        // page-draw contract; we do not change other Settings sections.
        if tab == "models"
            && let Some(group) = app.ai_models_ui.focus.take()
        {
            ui.ctx().data_mut(|d| {
                d.remove::<Filter>(egui::Id::unique("settings-filter"));
                if group == "Face readings" {
                    d.remove::<(&'static str, String)>(egui::Id::unique(GOTO));
                } else {
                    d.remove::<FaceLanding>(face_landing_id());
                    d.insert_temp(egui::Id::unique(GOTO), ("models", group.to_owned()));
                }
            });
            if group == "Face readings" {
                face_landing_start(ui.ctx(), app.ai_models_settings_epoch);
            }
            models::clear_review(ui.ctx());
        }
    }
    let shown = tab.clone();
    // The filter, above the tabs it looks through. What is typed is kept from one frame of the
    // window to the next only: Settings opened again starts with it empty.
    let filter_id = egui::Id::unique("settings-filter");
    let pass = ui.ctx().cumulative_pass_nr();
    let kept: Option<Filter> = ui.data(|d| d.get_temp(filter_id));
    let mut filter = kept.filter(|k| k.pass == pass || k.pass.checked_add(1) == Some(pass)).unwrap_or_default();
    filter.pass = pass;
    let had_text = !filter.text.is_empty();
    let to_first = controls::live(ui) && ui.is_enabled() && crate::text_field::focused(ui.ctx(), "field:settingsFilter") && {
        use craft::ui::runtime::keys::{self, Intent, MoveMods, NavMove};
        let id = Some(crate::text_field::id("field:settingsFilter"));
        let mut intents = keys::intents_of(ui.ctx(), id, false);
        let down = intents.take_exact(&Intent::Move(NavMove::Down, MoveMods::PLAIN));
        if down {
            keys::settle(ui.ctx(), id, &intents);
        }
        down || ui.input(|i| i.key_pressed(egui::Key::ArrowDown))
    };
    let escape_pressed = ui.input(|i| i.key_pressed(egui::Key::Escape))
        || (controls::live(ui)
            && ui.is_enabled()
            && had_text
            && !crate::dialogs::popup_open(ui.ctx())
            && craft::ui::runtime::keys::with_window_intents(ui.ctx(), false, |intents| intents.take(craft::ui::runtime::keys::Intent::Cancel)));
    let typed = crate::text_field::TextField::singleline("field:settingsFilter", &mut filter.text)
        .hint(crate::i18n::tr("Filter settings"))
        .width(ui.available_width())
        .show(ui);
    let filter_row = ui.cursor().top() - top;
    // Esc with something typed empties the filter and is used up by that, wherever the focus is
    // (in the box, or on a section that was found); the focus goes back to the box. Not while the
    // dialog is disabled behind a prompt or the library window: that owns the keys (`dialogs::show`).
    let owns_keys = ui.is_enabled();
    let escape = owns_keys && had_text && !crate::widgets::escape_taken(ui.ctx()) && escape_pressed;
    if owns_keys && (typed.cancelled() || escape) {
        filter.text.clear();
        if had_text {
            crate::widgets::take_escape(ui.ctx());
            crate::text_field::focus(ui.ctx(), "field:settingsFilter");
        }
    }
    // (an emptied filter forgets what it read: the pages are read afresh the next time it is
    // used, so what is found is what they show then)
    if filter.text.trim().is_empty() {
        filter.sections = None;
    }
    // ↓ in the box goes to the first section found
    let open_first = typed.ending == Some(crate::text_field::Ending::Return);
    // (with something typed the page is what was found, of any tab: no tab is the open one)
    let filtering = !filter.text.trim().is_empty();
    let gap = craft::ui::runtime::env::Env::of(ui).tokens.space.gap;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(gap.inline, gap.row);
        for (id, label) in TABS {
            if crate::widgets::text_button(ui, &format!("settingsTab-{id}"), label, canonical_tab(&shown) == *id && !filtering).clicked() {
                if *id != "models" || shown != "models" {
                    models::retire_local_if_pending(app);
                    app.ai_models_settings_epoch = app.ai_models_settings_epoch.wrapping_add(1);
                    models::clear_review(ui.ctx());
                }
                *tab = id.to_string();
                app.ai_models_ui.dirty = true;
                ui.ctx().request_repaint();
                // (a tab opened is its page asked for: the filter gives way)
                filter.text.clear();
            }
        }
    });
    ui.separator();
    // With something typed, the page gives way to the sections found, of whatever tab.
    let words = filter.text.trim().to_lowercase();
    if !words.is_empty() && controls::live(ui) && !ui.ctx().will_discard() {
        // A new user filter owns the page instead of the explicit landing.
        ui.ctx().data_mut(|d| d.remove::<FaceLanding>(face_landing_id()));
        models::retire_local_if_pending(app);
        models::clear_review(ui.ctx());
    }
    let now = ui.input(|i| i.time);
    let found = (!words.is_empty()).then(|| filter.found(app, &words, now));
    let mut goto = None;
    // (a point less than the room left, so rounding never makes the dialog's own scroll area scroll)
    let room = max_height - (ui.cursor().top() - top) - 1.0;
    let mut height = room.min(PAGE_SIZE.y);
    // The slide preview stays above the page on Slideshow: hovering a template in the Template
    // Browser previews it there, so it has to stay in view however far down the templates are
    // scrolled to. With its heading and choice it takes [`PINNED_PREVIEW_SHARE`] of the room
    // (at least the least tall slide); where that leaves less than [`PINNED_PAGE_MIN_HEIGHT`] for the
    // page, it scrolls with the page instead (as in the short window above). What was found
    // is drawn in its place while the filter has something typed.
    let mut pinned = false;
    if shown == "slideshow" && found.is_none() && room >= PAGE_MIN_HEIGHT {
        // (the filter row is taken off the page, not off the preview: the slide is as large as it was)
        let slide_h = ((room + filter_row).min(PAGE_SIZE.y) * PINNED_PREVIEW_SHARE - PREVIEW_CHROME).max(crate::panels::slide_layout::PREVIEW_MIN_H);
        if height - (slide_h + PREVIEW_CHROME_DRAWN) >= PINNED_PAGE_MIN_HEIGHT {
            let before = ui.cursor().top();
            crate::panels::slide_layout::preview(app, ui, &Tokens::get(ui.ctx()), slide_h);
            ui.add_space(gap.tight);
            ui.separator();
            height = (height - (ui.cursor().top() - before)).max(PINNED_PAGE_MIN_HEIGHT);
            pinned = true;
        }
    }
    let mut model_action = None;
    let pin_models = shown == "models" && found.is_none() && height >= 260.0 && ui.available_width() >= 360.0;
    if pin_models {
        model_action = models::draw_pinned(app, ui, &Tokens::get(ui.ctx()), height);
    } else {
        let mut page = |ui: &mut egui::Ui| match &found {
            Some(found) => goto = results(ui, found, &words, open_first, to_first),
            None => {
                // (a section chosen that starts its tab, with no heading of its own: the page goes to its top)
                if ui
                    .data(|d| d.get_temp::<(&'static str, String)>(egui::Id::unique(GOTO)))
                    .is_some_and(|(to, section)| to == tab.as_str() && section.is_empty())
                {
                    ui.scroll_to_cursor(Some(egui::Align::TOP));
                }
                if pinned {
                    slideshow_tab(app, ui, &Tokens::get(ui.ctx()), false);
                } else if shown == "models" {
                    model_action = models::draw(app, ui, &Tokens::get(ui.ctx()));
                } else {
                    body(app, ui, shown.as_str());
                }
                // (what the page took: wider than the room for it would mean a control is cut off)
                register(ui, "settings:page", ui.min_rect());
            }
        };
        if room < PAGE_MIN_HEIGHT {
            page(ui);
        } else {
            // A page that goes on below shows its scroll handle all the time: without it, a page a
            // line or two too long looks cut off, not scrollable.
            ui.spacing_mut().scroll.dormant_handle_opacity = 0.6;
            let salt = if found.is_some() { "found" } else { shown.as_str() };
            let area = egui::ScrollArea::vertical()
                .id_salt(("settings-page", salt))
                .max_height(height)
                .min_scrolled_height(height)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add_space(gap.tight);
                    page(ui);
                });
            register(ui, "settings:pageRoom", area.inner_rect);
        }
    }
    if let Some(action) = model_action {
        if *tab == "models"
            && matches!(&app.ui.dialog,Some(crate::state::Dialog::Settings{tab}) if tab=="models")
            && ui.is_enabled()
            && !ui.ctx().will_discard()
            && !reading_for_filter(ui.ctx())
        {
            models::dispatch(app, ui.ctx(), tab, action);
        } else {
            models::clear_review(ui.ctx());
        }
    }
    // A section chosen from what was found: its tab opens (on the next frame, as a clicked tab
    // does), the filter is emptied, and the section's heading is scrolled to when it is drawn.
    let goto_id = egui::Id::unique(GOTO);
    if let Some((to, section)) = goto {
        models::retire_local_if_pending(app);
        app.ai_models_settings_epoch = app.ai_models_settings_epoch.wrapping_add(1);
        *tab = to.to_string();
        app.ai_models_ui.dirty = true;
        models::clear_review(ui.ctx());
        filter.text.clear();
        ui.data_mut(|d| d.insert_temp(goto_id, (to, section)));
        ui.ctx().request_repaint();
    } else if ui.data(|d| d.get_temp::<(&'static str, String)>(goto_id)).is_some_and(|(to, _)| to == tab.as_str()) {
        // (the page it was for has been drawn: its heading has had its chance)
        ui.data_mut(|d| d.remove::<(&'static str, String)>(goto_id));
    }
    if controls::live(ui)
        && ui.is_enabled()
        && (*tab != shown || face_landing_epoch(ui.ctx()).is_some_and(|epoch| epoch != app.ai_models_settings_epoch))
    {
        // A same-frame Settings tab/detail/epoch replacement retires an old
        // explicit face landing before any next matching page.
        ui.ctx().data_mut(|d| d.remove::<FaceLanding>(face_landing_id()));
    }
    ui.data_mut(|d| d.insert_temp(filter_id, filter));
}

/// View-only explicit face-landing opportunity. The actual live request may
/// be replayed in discarded layout passes belonging to this host frame, but
/// never in a later frame (including after an absent row, hidden body or a
/// skipped Settings frame). No view-follow or polling state.
#[derive(Clone, Copy)]
struct FaceLanding {
    epoch: u64,
    frame: u64,
}

fn face_landing_id() -> egui::Id {
    egui::Id::unique("settings-face-model-landing")
}

fn face_landing_motion_id() -> egui::Id {
    egui::Id::unique("settings-face-model-motion")
}

fn face_landing_start(ctx: &egui::Context, epoch: u64) {
    let frame = ctx.cumulative_frame_nr();
    ctx.data_mut(|d| {
        if d.get_temp::<(u64, u64)>(face_landing_motion_id()) != Some((epoch, frame)) {
            d.insert_temp(face_landing_id(), FaceLanding { epoch, frame });
        }
    });
}

fn face_landing_epoch(ctx: &egui::Context) -> Option<u64> {
    ctx.data(|d| d.get_temp::<FaceLanding>(face_landing_id())).map(|owner| owner.epoch)
}

fn face_landing_begin(ctx: &egui::Context, epoch: u64, models_page: bool) {
    let frame = ctx.cumulative_frame_nr();
    ctx.data_mut(|d| {
        let id = face_landing_id();
        if d.get_temp::<FaceLanding>(id).is_some_and(|owner| !models_page || owner.epoch != epoch || owner.frame != frame) {
            d.remove::<FaceLanding>(id);
        }
        if !models_page || d.get_temp::<(u64, u64)>(face_landing_motion_id()).is_some_and(|stamp| stamp != (epoch, frame)) {
            d.remove::<(u64, u64)>(face_landing_motion_id());
        }
    });
}

fn face_landing_pending(ctx: &egui::Context) -> bool {
    let frame = ctx.cumulative_frame_nr();
    ctx.data(|d| d.get_temp::<FaceLanding>(face_landing_id())).is_some_and(|owner| owner.frame == frame)
}

fn face_landing_note_motion(ctx: &egui::Context, epoch: u64) {
    // Caller is the actual Models scroll body, using its current layer and
    // clip to witness that this wheel event belongs to that body. No generic
    // pointer press inference: a CTA release might still be on the backdrop.
    let manual = ctx.input(|i| {
        i.events.iter().any(|event| {
            matches!(event,
                egui::Event::MouseWheel { delta, .. } if delta.length_sq() > 0.0
            )
        })
    });
    if manual {
        let frame = ctx.cumulative_frame_nr();
        ctx.data_mut(|d| {
            d.insert_temp(face_landing_motion_id(), (epoch, frame));
            d.remove::<FaceLanding>(face_landing_id());
        });
    }
}

/// Where the section to scroll to is kept between the click on a result and its page being drawn.
const GOTO: &str = "settings-goto";

/// A section of Settings as the filter knows it: the tab it is on, its heading's English name
/// (empty for what a tab draws above its first heading) and every piece of text it draws.
#[derive(Clone)]
struct Section {
    tab: &'static str,
    name: String,
    texts: Vec<String>,
}

/// The filter's state between frames: what is typed, and the sections of every tab with their
/// text, read once for the language, library and display profile they were read in. (What is
/// typed is kept only from one pass to the next: a pass in which Settings is not drawn loses it.)
#[derive(Clone, Default)]
struct Filter {
    pass: u64,
    text: String,
    sections: Option<(String, std::sync::Arc<Vec<Section>>)>,
}

impl Filter {
    /// The sections that have every word of `words` (lower case), in the order of the tabs.
    fn found(&mut self, app: &mut LightcraftApp, words: &str, now: f64) -> Vec<Section> {
        let of = format!(
            "{}|{}|{:?}",
            app.ui.language.code(),
            app.session.library.as_ref().map(|l| l.dir.display().to_string()).unwrap_or_default(),
            // (the Display page says which profile is in use)
            app.renderer.display_id()
        );
        let sections = match &self.sections {
            Some((read_for, sections)) if *read_for == of => sections.clone(),
            _ => {
                let sections = std::sync::Arc::new(sections(app, now));
                self.sections = Some((of, sections.clone()));
                sections
            }
        };
        sections.iter().filter(|section| section.has(words)).cloned().collect()
    }
}

impl Section {
    /// The name of the section's tab, in the language shown.
    fn tab_name(&self) -> &'static str {
        TABS.iter().chain(MODEL_DETAILS).find(|(id, _)| *id == self.tab).map_or("", |(_, label)| crate::i18n::tr(label))
    }

    /// Whether the section, with the name of its tab, has every word of `words` (lower case).
    fn has(&self, words: &str) -> bool {
        let all = format!("{} {}", self.tab_name(), self.texts.join(" ")).to_lowercase();
        words.split_whitespace().all(|word| all.contains(word))
    }

    /// What the section is called in the list of what was found: its tab, then its heading.
    fn title(&self) -> String {
        let tab = self.tab_name();
        if self.name.is_empty() { tab.to_string() } else { format!("{tab} › {}", crate::i18n::tr(&self.name)) }
    }
}

/// The key [`sections`] sets in the context it reads the pages in.
const READING_FOR_FILTER: &str = "settingsReadingForFilter";

/// Whether `ctx` is the context the filter reads the pages in ([`sections`]): a page draws as usual but starts no work
/// (a render, say) for text nobody sees.
pub(crate) fn reading_for_filter(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(egui::Id::unique(READING_FOR_FILTER))).unwrap_or(false)
}

/// Every section of every tab with the text it draws, read by drawing each tab's page once in a
/// context of its own: nothing of it reaches the screen, the list of widgets or the window's own
/// memory, and whatever a tab draws is found without a list kept by hand. Drawing a page asks
/// what opening its tab asks (the smart previews folder, the installed models): the answers the
/// app keeps (the installed denoise models) are filled as opening the tab fills them, and those a
/// page keeps in its own context (the smart previews folder, the face models) are asked again.
/// The pages know they are only being read ([`reading_for_filter`]): the slide preview of
/// Slideshow is not asked to render, as nothing of it is shown. No setting is
/// changed by it, as nothing is clicked. What a page does not draw is not found: the choices of
/// a closed list, tooltips, and rows scrolled out of a list inside a page.
fn sections(app: &mut LightcraftApp, now: f64) -> Vec<Section> {
    fn texts(shape: &egui::Shape, out: &mut Vec<(f32, String)>) {
        match shape {
            egui::Shape::Text(text) => out.push((text.pos.y, text.galley.job.text.clone())),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| texts(shape, out)),
            _ => {}
        }
    }
    let scratch = egui::Context::default();
    if let Err(error) = app.try_install_framework(&scratch) {
        log::warn!("Settings filter: {error}");
        return Vec::new();
    }
    scratch.data_mut(|d| d.insert_temp(egui::Id::unique(READING_FOR_FILTER), true));
    crate::theme::install_fonts(&scratch);
    // (tall enough that no page is cut off: what is outside the screen is not drawn)
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(PAGE_SIZE.x + 32.0, 20_000.0));
    let mut all = Vec::new();
    for (tab, _) in TABS.iter().chain(MODEL_DETAILS) {
        // (on the window's clock: what a page remembers with the time it asked is not left stamped
        // with another)
        let input = egui::RawInput { screen_rect: Some(screen), time: Some(now), ..Default::default() };
        let mut output = scratch.run_ui(input, |ui| {
            ui.set_width(PAGE_SIZE.x);
            body(app, ui, tab);
        });
        // (the font atlas this context made is for no screen: said so, or dropping it is an error)
        output.textures_delta.clear();
        // the page's headings, top to bottom, and each text under the last heading above it
        let mut headings: Vec<(f32, String)> = crate::widgets::take_registry(&scratch)
            .into_iter()
            .filter_map(|(id, r)| Some((r.top(), id.strip_prefix("heading:")?.to_string())))
            .collect();
        headings.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut drawn = Vec::new();
        output.shapes.iter().for_each(|clipped| texts(&clipped.shape, &mut drawn));
        drawn.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut of_tab: Vec<Section> = std::iter::once(String::new())
            .chain(headings.iter().map(|(_, name)| name.clone()))
            .map(|name| Section { tab, name, texts: Vec::new() })
            .collect();
        for (y, text) in drawn {
            // (a text counts as under a heading from a little above the heading's own top)
            let under = headings.iter().take_while(|(top, _)| *top <= y + 1.0).count();
            if let Some(section) = of_tab.get_mut(under)
                && !text.trim().is_empty()
            {
                section.texts.push(text);
            }
        }
        all.extend(of_tab.into_iter().filter(|section| !section.texts.is_empty()));
    }
    all
}

/// The sections found, each a row to choose (`settingsFound:{tab}:{section}`): its tab and
/// heading, and under them the first texts of it that have a word of `words`. Gives the section
/// chosen, by a click, by Return or Space with the focus on it, or (`open_first`) by Return in
/// the filter, which chooses the first. `focus_first` gives the first row the keyboard focus.
fn results(ui: &mut egui::Ui, found: &[Section], words: &str, open_first: bool, focus_first: bool) -> Option<(&'static str, String)> {
    let t = Tokens::get(ui.ctx());
    if found.is_empty() {
        let gap = craft::ui::runtime::env::Env::of(ui).tokens.space.gap;
        ui.add_space(gap.item);
        ui.label(RichText::new(crate::i18n::tr("No setting matches what is typed.")).color(t.text_label));
        hint(ui, &t, "Try one word, or part of one: the names of tabs and sections, labels and explanations are all looked through.");
        return None;
    }
    use craft::ui::buttons::Button;
    use craft::ui::contract::{Props as _, Show as _, Sizing};
    use craft::ui::runtime::focus::{self, FocusTarget};

    let real = controls::live(ui);
    let mut chosen = (real && ui.is_enabled() && open_first).then(|| found.first().map(|first| (first.tab, first.name.clone()))).flatten();
    for (place, section) in found.iter().enumerate() {
        let heading = crate::i18n::tr(&section.name);
        let detail = section
            .texts
            .iter()
            .map(String::as_str)
            .filter(|text| *text != heading && words.split_whitespace().any(|word| text.to_lowercase().contains(word)))
            .take(2)
            .collect::<Vec<_>>()
            .join("\n");
        let id = egui::Id::unique(("settings-result", section.tab, &section.name));
        if real && ui.is_enabled() && focus_first && place == 0 {
            focus::request(ui.ctx(), FocusTarget::Id(id));
        }
        let row = Button::new(section.title()).id(id).detail(detail).align(craft::ui::primitives::HAlign::Start).sizing(Sizing::FillWidth).show(ui);
        if real {
            crate::widgets::register_response(format!("settingsFound:{}:{}", section.tab, section.name), row.response.rect, &row.response);
            if ui.is_enabled() && row.clicked() {
                chosen = Some((section.tab, section.name.clone()));
            }
        }
    }
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Services;

    /// One pass of the Settings window with the filter holding `text` and Escape pressed, in a ui
    /// that is disabled (`dialogs::show` does that while a prompt or the library window owns input)
    /// or not; what the filter holds afterwards.
    fn text_after_escape(enabled: bool) -> String {
        let mut app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), Services { png: None, ..Default::default() });
        let ctx = egui::Context::default();
        crate::app::install_runtime(&ctx).expect("fresh filter test runtime");
        crate::theme::install_fonts(&ctx);
        let mut tab = "general".to_string();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 900.0));
        let mut pass = |app: &mut LightcraftApp, events: Vec<egui::Event>, enabled: bool| {
            let input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
            let mut output = ctx.run_ui(input, |ui| {
                if !enabled {
                    ui.disable();
                }
                window(app, ui, &mut tab, 800.0);
            });
            output.textures_delta.clear();
        };
        let filter_id = egui::Id::unique("settings-filter");
        // (a pass draws the window, which keeps its filter for the pass after it)
        pass(&mut app, Vec::new(), true);
        ctx.data_mut(|d| {
            let mut kept: Filter = d.get_temp(filter_id).expect("the window keeps its filter");
            kept.text = "sidecar".into();
            d.insert_temp(filter_id, kept);
        });
        let escape = egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: Some(egui::Key::Escape),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        pass(&mut app, vec![escape], enabled);
        let kept: Filter = ctx.data(|d| d.get_temp(filter_id)).expect("the filter is kept");
        kept.text
    }

    #[test]
    fn escape_empties_the_filter_only_while_the_dialog_owns_the_keys() {
        assert_eq!(text_after_escape(true), "", "Escape empties what was typed");
        assert_eq!(text_after_escape(false), "sidecar", "behind a prompt or the library window it is not the dialog's");
    }
}

#[cfg(test)]
mod face_landing_tests {
    use super::*;

    #[test]
    fn explicit_face_landing_owner_retires_on_replacement_route() {
        use crate::{Services, headless::Headless};
        use std::time::Duration;
        let timeout = Duration::from_secs(20);
        let mut h = Headless::new(LightcraftApp::new(lightcraft_engine::Session::new().with_fs(), Services::default()), [1025.0, 700.0], 1.0);
        assert!(h.settle(timeout));
        h.app.run("app.settings", json!({"tab":"models","model":"yunet-2023mar"})).unwrap();
        let epoch = h.app.ai_models_settings_epoch;
        // Observe the actual owner stored by the explicit route at the end
        // of its one opportunity frame; it is already logically expired.
        let mut observed = false;
        for _ in 0..8 {
            h.step();
            if face_landing_epoch(&h.view.ctx) == Some(epoch) {
                observed = true;
                break;
            }
        }
        assert!(observed, "real explicit model focus produced its view-only landing owner");
        assert!(!face_landing_pending(&h.view.ctx), "no late model or skipped host frame can revive the landing");
        h.app.run("app.settings", json!({"tab":"general"})).unwrap();
        assert!(h.settle(timeout));
        for _ in 0..4 {
            h.step();
        }
        assert!(!face_landing_pending(&h.view.ctx));
        h.app.run("app.settings", json!({"tab":"models"})).unwrap();
        assert!(h.settle(timeout));
        for _ in 0..4 {
            h.step();
        }
        assert!(!face_landing_pending(&h.view.ctx), "ordinary Models open must not revive replaced face focus");
        assert_eq!(h.app.session.ai_models_snapshot()["batch"]["state"], "idle");
    }

    // A bare context still emits texture updates (including its font
    // atlas). Apply each frame's real delta as HeadlessView does; dropping
    // FullOutput with pending updates violates epaint's host contract.
    fn face_test_frame(ctx: &egui::Context, textures: &mut crate::softpaint::TextureStore, raw: egui::RawInput, draw: impl FnMut(&mut egui::Ui)) {
        let mut output = ctx.run_ui(raw, draw);
        textures.apply(std::mem::take(&mut output.textures_delta));
    }

    #[test]
    fn face_landing_expires_with_no_row_and_manual_motion_wins() {
        let ctx = egui::Context::default();
        let mut textures = crate::softpaint::TextureStore::default();
        ctx.options_mut(|o| o.max_passes = std::num::NonZeroUsize::new(2).unwrap());
        let mut passes = 0;
        face_test_frame(&ctx, &mut textures, egui::RawInput::default(), |ui| {
            let ctx = ui.ctx();
            if passes == 0 {
                let frame = ctx.cumulative_frame_nr();
                ctx.data_mut(|d| d.insert_temp(face_landing_id(), FaceLanding { epoch: 7, frame }));
                ctx.request_discard("test missing detector row: second pass in same frame");
            }
            passes += 1;
            face_landing_begin(ctx, 7, true);
            assert!(face_landing_pending(ctx), "matching discarded retry has same host frame");
            // Deliberately draw no detector row: there is no scroll request.
        });
        assert_eq!(passes, 2);
        assert!(!face_landing_pending(&ctx));
        // Skip Settings entirely for one host frame; a later model status
        // publication cannot resurrect the stale owner.
        face_test_frame(&ctx, &mut textures, egui::RawInput::default(), |_| {});
        face_test_frame(&ctx, &mut textures, egui::RawInput::default(), |ui| {
            face_landing_begin(ui.ctx(), 7, true);
            assert!(face_landing_epoch(ui.ctx()).is_none());
        });
        let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 400.0)));
        face_test_frame(&ctx, &mut textures, egui::RawInput { screen_rect, ..Default::default() }, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.allocate_space(ui.available_size());
            });
        });
        let mut wheel = egui::RawInput { screen_rect, ..Default::default() };
        wheel.events.push(egui::Event::PointerMoved(egui::pos2(100.0, 100.0)));
        wheel.events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -120.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: egui::Modifiers::NONE,
        });
        let mut wheel_passes = 0;
        face_test_frame(&ctx, &mut textures, wheel, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let ctx = ui.ctx();
                // Wheel is only witnessed on discard pass zero before the
                // live owner creation. A same-frame retry cannot revive it.
                if wheel_passes == 0 {
                    assert!(ui.rect_contains_pointer(ui.clip_rect()), "body owns input pointer");
                    face_landing_note_motion(ctx, 8);
                    ctx.request_discard("test real wheel before face owner creation");
                } else {
                    face_landing_start(ctx, 8);
                    assert!(!face_landing_pending(ctx), "real wheel input preempts same-frame landing");
                }
                let frame = ctx.cumulative_frame_nr();
                assert_eq!(ctx.data(|d| d.get_temp::<(u64, u64)>(face_landing_motion_id())), Some((8, frame)));
                wheel_passes += 1;
                ui.allocate_space(ui.available_size());
            });
        });
        assert_eq!(wheel_passes, 2);
    }
}
